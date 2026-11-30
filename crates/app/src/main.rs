// SMBhelper: manage SMB network drives on Windows 11 with profiles.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod platform;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::{
    CloseRequestResponse, ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel,
};
use smbhelper_core::drives::{self, DriveError, LetterState};
use smbhelper_core::settings::{self, Drive, Language, LoadError, Profile, Settings, Theme};
use smbhelper_core::{autostart, windows_language};

slint::include_modules!();

const VERSION: &str = env!("CARGO_PKG_VERSION");
const GUEST_URL: &str = "https://learn.microsoft.com/windows-server/storage/file-server/enable-insecure-guest-logons-smb2-and-smb3";
const SIGNING_URL: &str =
    "https://learn.microsoft.com/windows-server/storage/file-server/smb-signing";

/// Drive letters offered in the drive dialog. A to C are left out on purpose.
fn letters() -> Vec<char> {
    ('D'..='Z').collect()
}

// UI state codes, see app.slint.
const ST_OFF: i32 = 0;
const ST_CONNECTING: i32 = 1;
const ST_CONNECTED: i32 = 2;
const ST_ERROR: i32 = 3;
const ST_DISCONNECTING: i32 = 4;

fn error_kind(e: DriveError) -> (i32, i32) {
    match e {
        DriveError::Unreachable => (1, 0),
        DriveError::AccountConflict => (2, 0),
        DriveError::LetterInUse => (3, 0),
        DriveError::SignInFailed => (4, 0),
        DriveError::ShareNotFound => (5, 0),
        DriveError::AccessDenied => (6, 0),
        DriveError::GuestBlocked => (7, 0),
        DriveError::SigningRequired => (8, 0),
        DriveError::OpenFiles => (10, 0),
        DriveError::Other(code) => (9, code as i32),
    }
}

/// Short-lived state of a drive that the PC itself can't tell us: busy or failed.
#[derive(Clone, Copy)]
struct Transient {
    state: i32,
    error: i32,
    code: i32,
}

/// What the message bar shows. Texts are built in Slint so they follow the language.
#[derive(Default, Clone)]
struct Info {
    kind: i32,
    error: i32,
    name: String,
    server: String,
    letter: String,
    code: i32,
    count: i32,
    path: String,
}

struct App {
    dir: PathBuf,
    exe: PathBuf,
    settings: Settings,
    /// Settings couldn't be read; never overwrite the file in this session.
    locked: bool,
    current: usize,
    /// Keyed by (profile name, drive letter).
    transient: HashMap<(String, char), Transient>,
    /// Drive whose open files were reported, for "Disconnect anyway".
    pending_force: Option<(String, char)>,
    info_action_url: Option<&'static str>,
    drive_model: Rc<VecModel<DriveItem>>,
    profile_model: Rc<VecModel<ProfileItem>>,
    tray_model: Rc<VecModel<TrayProfile>>,
    window: slint::Weak<MainWindow>,
    tray: Option<Tray>,
    told_readonly: bool,
}

thread_local! {
    static APP: RefCell<Option<Rc<RefCell<App>>>> = const { RefCell::new(None) };
}

fn app() -> Rc<RefCell<App>> {
    APP.with(|a| a.borrow().clone().expect("app not initialized"))
}

/// The app state, or `None` while SMBhelper starts or after it quit.
fn try_app() -> Option<Rc<RefCell<App>>> {
    APP.with(|a| a.borrow().clone())
}

/// Runs `f` on the UI thread with the app state. Used by worker threads.
fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        let a = app();
        let mut a = a.borrow_mut();
        f(&mut a);
        a.refresh();
    });
}

impl App {
    fn ui(&self) -> MainWindow {
        self.window.upgrade().expect("window gone")
    }

    fn key(&self, profile: usize, letter: char) -> (String, char) {
        (self.settings.profiles[profile].name.to_lowercase(), letter)
    }

    fn status_of(&self, profile: usize, d: &Drive) -> (i32, i32, i32) {
        let t = self.transient.get(&self.key(profile, d.letter)).copied();
        if let Some(t) = t
            && (t.state == ST_CONNECTING || t.state == ST_DISCONNECTING)
        {
            return (t.state, 0, 0);
        }
        let connected = matches!(drives::letter_state(d.letter),
            LetterState::Network { ref path, available: true } if drives::same_path(path, &d.path));
        if connected {
            return (ST_CONNECTED, 0, 0);
        }
        match t {
            Some(t) if t.state == ST_ERROR => (ST_ERROR, t.error, t.code),
            _ => (ST_OFF, 0, 0),
        }
    }

    fn save(&mut self) {
        if self.locked {
            return;
        }
        if self.settings.save(&self.dir).is_err() && !self.told_readonly {
            self.told_readonly = true;
            let path = self.dir.display().to_string();
            self.show_info(Info {
                kind: 5,
                path,
                ..Default::default()
            });
        }
    }

    fn show_info(&mut self, info: Info) {
        let ui = self.ui();
        self.info_action_url = match (info.kind, info.error) {
            (1, 7) => Some(GUEST_URL),
            (1, 8) => Some(SIGNING_URL),
            _ => None,
        };
        if info.kind != 2 {
            self.pending_force = None;
        }
        ui.set_info_kind(info.kind);
        ui.set_info_error(info.error);
        ui.set_info_name(info.name.into());
        ui.set_info_server(info.server.into());
        ui.set_info_letter(info.letter.into());
        ui.set_info_code(info.code);
        ui.set_info_count(info.count);
        ui.set_info_path(info.path.into());
        ui.set_info_visible(true);
    }

    fn hide_info(&mut self) {
        self.ui().set_info_visible(false);
        self.pending_force = None;
    }

    /// Pushes the current state to the window and the tray.
    fn refresh(&mut self) {
        let ui = self.ui();
        if self.current >= self.settings.profiles.len() {
            self.current = 0;
        }
        let mut profiles = Vec::new();
        let mut total_connected = 0;
        let mut total_failed = 0;
        for (pi, p) in self.settings.profiles.iter().enumerate() {
            let states: Vec<i32> = p.drives.iter().map(|d| self.status_of(pi, d).0).collect();
            let connected = states.iter().filter(|s| **s == ST_CONNECTED).count() as i32;
            total_failed += states.iter().filter(|s| **s == ST_ERROR).count() as i32;
            total_connected += connected;
            profiles.push(ProfileItem {
                name: p.name.clone().into(),
                drives: p.drives.len() as i32,
                connected,
            });
        }
        sync(&self.profile_model, profiles.clone());
        sync(
            &self.tray_model,
            profiles
                .iter()
                .map(|p| TrayProfile {
                    name: p.name.clone(),
                    connected: p.connected,
                    drives: p.drives,
                })
                .collect(),
        );
        let names: Vec<SharedString> = profiles.iter().map(|p| p.name.clone()).collect();
        ui.set_profile_names(ModelRc::new(VecModel::from(names)));

        let cur = self.current;
        let items = self.settings.profiles[cur]
            .drives
            .iter()
            .map(|d| {
                let (state, error, _) = self.status_of(cur, d);
                DriveItem {
                    letter: d.local_name().into(),
                    name: display_name(d).into(),
                    path: d.path.clone().into(),
                    user: d.user.clone().into(),
                    auto: d.connect_at_sign_in,
                    state,
                    error,
                }
            })
            .collect();
        sync(&self.drive_model, items);
        ui.set_current_profile(cur as i32);

        let busy = self.transient.values().any(|t| t.state == ST_CONNECTING);
        let status = ui
            .global::<Strings>()
            .invoke_tray_status(busy, total_connected, total_failed);
        if let Some(t) = &self.tray {
            t.set_status(status);
        }
    }

    /// Connects drives in the background. With `wait_for_network`, unreachable servers are tried
    /// again until a shared deadline (used at sign-in, when the network may not be ready yet).
    fn connect(&mut self, profile: usize, indices: Vec<usize>, wait_for_network: bool) {
        let mut jobs = Vec::new();
        for i in indices {
            let d = self.settings.profiles[profile].drives[i].clone();
            let key = self.key(profile, d.letter);
            if self.status_of(profile, &d).0 == ST_CONNECTED {
                continue;
            }
            if let Some(t) = self.transient.get(&key)
                && (t.state == ST_CONNECTING || t.state == ST_DISCONNECTING)
            {
                continue;
            }
            self.transient.insert(
                key.clone(),
                Transient {
                    state: ST_CONNECTING,
                    error: 0,
                    code: 0,
                },
            );
            jobs.push((key, d));
        }
        if jobs.is_empty() {
            return;
        }
        self.hide_info();
        let deadline = wait_for_network.then(|| Instant::now() + NETWORK_WAIT);
        // One worker per server: drives on the same server connect one after another, which
        // avoids clashes between their sign-ins, and a server that is off doesn't hold up the others.
        for group in settings::group_by_server(jobs, |(_, d)| d.server()) {
            std::thread::spawn(move || {
                for (key, d) in group {
                    let result = connect_drive(&d, deadline);
                    post(move |a| a.connect_done(key, d, result));
                }
            });
        }
    }

    fn connect_done(&mut self, key: (String, char), d: Drive, result: Result<(), DriveError>) {
        match result {
            Ok(()) => {
                self.transient.remove(&key);
            }
            Err(e) => {
                let (error, code) = error_kind(e);
                self.transient.insert(
                    key.clone(),
                    Transient {
                        state: ST_ERROR,
                        error,
                        code,
                    },
                );
                let on_screen = self
                    .settings
                    .profiles
                    .get(self.current)
                    .is_some_and(|p| p.name.to_lowercase() == key.0);
                if on_screen {
                    self.show_info(Info {
                        kind: 1,
                        error,
                        code,
                        name: display_name(&d),
                        server: d.server(),
                        letter: d.local_name(),
                        ..Default::default()
                    });
                }
            }
        }
    }

    fn disconnect(&mut self, profile: usize, indices: Vec<usize>, force: bool) {
        let mut jobs = Vec::new();
        for i in indices {
            let d = self.settings.profiles[profile].drives[i].clone();
            let key = self.key(profile, d.letter);
            if self.status_of(profile, &d).0 != ST_CONNECTED {
                // Not ours or not connected: just clear a stale error.
                self.transient.remove(&key);
                continue;
            }
            self.transient.insert(
                key.clone(),
                Transient {
                    state: ST_DISCONNECTING,
                    error: 0,
                    code: 0,
                },
            );
            jobs.push((key, d));
        }
        if jobs.is_empty() {
            self.refresh();
            return;
        }
        self.hide_info();
        std::thread::spawn(move || {
            for (key, d) in jobs {
                let result = drives::disconnect(d.letter, force);
                post(move |a| a.disconnect_done(key, d, result));
            }
        });
    }

    fn disconnect_done(&mut self, key: (String, char), d: Drive, result: Result<(), DriveError>) {
        self.transient.remove(&key);
        if let Err(e) = result {
            let on_screen = self
                .settings
                .profiles
                .get(self.current)
                .is_some_and(|p| p.name.to_lowercase() == key.0);
            if e == DriveError::OpenFiles {
                if on_screen {
                    self.show_info(Info {
                        kind: 2,
                        name: display_name(&d),
                        ..Default::default()
                    });
                    self.pending_force = Some(key);
                }
            } else if on_screen {
                let (error, code) = error_kind(e);
                self.show_info(Info {
                    kind: 8,
                    error,
                    code,
                    name: display_name(&d),
                    ..Default::default()
                });
            }
        }
    }

    // ----- drive dialog -----

    fn open_editor(&mut self, index: i32) {
        let ui = self.ui();
        let letters = letters();
        ui.set_letters(ModelRc::new(VecModel::from(
            letters
                .iter()
                .map(|l| SharedString::from(format!("{l}:")))
                .collect::<Vec<_>>(),
        )));
        ui.set_dialog_index(index);
        ui.set_d_start_profile(self.current == self.settings.start_profile());
        ui.set_d_password(SharedString::new());
        ui.set_d_test(0);
        let p = &self.settings.profiles[self.current];
        if index >= 0 {
            let d = &p.drives[index as usize];
            ui.set_d_path(d.path.clone().into());
            ui.set_d_name(d.name.clone().into());
            ui.set_d_user(d.user.clone().into());
            ui.set_d_auto(d.connect_at_sign_in);
            ui.set_d_has_password(!d.password.is_empty());
            ui.set_d_letter_index(letters.iter().position(|l| *l == d.letter).unwrap_or(0) as i32);
        } else {
            ui.set_d_path(SharedString::new());
            ui.set_d_name(SharedString::new());
            ui.set_d_user(SharedString::new());
            ui.set_d_auto(true);
            ui.set_d_has_password(false);
            // Suggest the highest letter that is free on this PC and in this profile, like Explorer does.
            let used: Vec<char> = p.drives.iter().map(|d| d.letter).collect();
            let pick = letters
                .iter()
                .rev()
                .position(|l| !used.contains(l) && drives::letter_state(*l) == LetterState::Free)
                .map(|i| letters.len() - 1 - i)
                .unwrap_or(letters.len() - 1);
            ui.set_d_letter_index(pick as i32);
        }
        self.validate();
        ui.set_dialog_open(true);
    }

    fn dialog_letter(&self) -> char {
        let l = letters();
        l[(self.ui().get_d_letter_index().max(0) as usize).min(l.len() - 1)]
    }

    fn validate(&self) {
        let ui = self.ui();
        let path = ui.get_d_path().trim().to_string();
        let user = ui.get_d_user().trim().to_string();
        let letter = self.dialog_letter();
        let index = ui.get_dialog_index();
        let p = &self.settings.profiles[self.current];
        let others = p
            .drives
            .iter()
            .enumerate()
            .filter(|(i, _)| *i as i32 != index)
            .map(|(_, d)| d);
        let (mut issue, mut name, mut server) = (0, String::new(), String::new());
        if !path.is_empty() && !settings::is_valid_unc(&path) {
            issue = 1;
        } else if let Some(d) = others.clone().find(|d| d.letter == letter) {
            issue = 2;
            name = display_name(d);
        } else if let Some(d) = others.clone().find(|d| {
            !path.is_empty()
                && d.server() == settings::server_of(&path)
                && !d.user.eq_ignore_ascii_case(&user)
        }) {
            issue = 4;
            name = display_name(d);
            server = d.server();
        } else {
            let own = index >= 0 && p.drives[index as usize].letter == letter;
            match drives::letter_state(letter) {
                LetterState::Free => {}
                LetterState::Network { path: ref np, .. }
                    if drives::same_path(np, &path) || own => {}
                _ => issue = 3,
            }
        }
        ui.set_d_issue(issue);
        ui.set_d_issue_name(name.into());
        ui.set_d_issue_server(server.into());
    }

    fn save_drive(&mut self) {
        let ui = self.ui();
        let path = ui.get_d_path().trim().trim_end_matches('\\').to_string();
        if !settings::is_valid_unc(&path) {
            self.validate();
            return;
        }
        let index = ui.get_dialog_index();
        let user = ui.get_d_user().trim().to_string();
        let mut name = ui.get_d_name().trim().to_string();
        if name.is_empty() {
            name = path.rsplit('\\').next().unwrap_or("").to_string();
        }
        let letter = self.dialog_letter();
        let password = ui.get_d_password().to_string();
        let cur = self.current;
        let mut d = if index >= 0 {
            self.settings.profiles[cur].drives[index as usize].clone()
        } else {
            Drive::default()
        };
        let old_key = (index >= 0).then(|| self.key(cur, d.letter));
        d.letter = letter;
        d.name = name;
        d.path = path;
        d.user = user;
        d.connect_at_sign_in = ui.get_d_auto();
        if d.user.is_empty() {
            d.set_password_plain("");
        } else if !password.is_empty() {
            d.set_password_plain(&password);
        }
        if let Some(k) = old_key {
            self.transient.remove(&k);
        }
        if index >= 0 {
            self.settings.profiles[cur].drives[index as usize] = d;
        } else {
            self.settings.profiles[cur].drives.push(d);
        }
        ui.set_dialog_open(false);
        self.save();
        self.refresh();
    }

    fn remove_drive(&mut self) {
        let ui = self.ui();
        let index = ui.get_dialog_index();
        if index < 0 {
            return;
        }
        let cur = self.current;
        let d = self.settings.profiles[cur].drives.remove(index as usize);
        let key = self.key(cur, d.letter);
        self.transient.remove(&key);
        ui.set_dialog_open(false);
        self.save();
        self.refresh();
    }

    fn test_connection(&mut self) {
        let ui = self.ui();
        let path = ui.get_d_path().trim().trim_end_matches('\\').to_string();
        if !settings::is_valid_unc(&path) {
            ui.set_d_issue(1);
            return;
        }
        let user = ui.get_d_user().trim().to_string();
        let mut password = ui.get_d_password().to_string();
        let index = ui.get_dialog_index();
        if password.is_empty() && index >= 0 && !user.is_empty() {
            password = self.settings.profiles[self.current].drives[index as usize].password_plain();
        }
        ui.set_d_test(1);
        std::thread::spawn(move || {
            let result = drives::test(&path, &user, &password);
            post(move |a| {
                let ui = a.ui();
                match result {
                    Ok(()) => ui.set_d_test(2),
                    Err(e) => {
                        let (error, code) = error_kind(e);
                        ui.set_d_test_error(error);
                        ui.set_d_test_code(code);
                        ui.set_d_test(3);
                    }
                }
            });
        });
    }

    fn import_drives(&mut self) {
        let cur = self.current;
        let mut added = 0;
        for m in drives::mapped_drives() {
            let p = &mut self.settings.profiles[cur];
            if p.drives
                .iter()
                .any(|d| d.letter == m.letter || drives::same_path(&d.path, &m.path))
            {
                continue;
            }
            p.drives.push(Drive {
                letter: m.letter,
                name: m
                    .path
                    .trim_end_matches('\\')
                    .rsplit('\\')
                    .next()
                    .unwrap_or("")
                    .to_string(),
                path: m.path.clone(),
                user: m.user.clone(),
                password: String::new(),
                connect_at_sign_in: true,
            });
            added += 1;
        }
        if added > 0 {
            self.save();
            self.show_info(Info {
                kind: 3,
                count: added,
                ..Default::default()
            });
        } else {
            self.show_info(Info {
                kind: 4,
                ..Default::default()
            });
        }
        self.refresh();
    }

    // ----- profiles -----

    fn open_profile_dialog(&mut self, index: i32) {
        let ui = self.ui();
        ui.set_profile_dialog_index(index);
        let name = if index >= 0 {
            self.settings.profiles[index as usize].name.clone()
        } else {
            String::new()
        };
        ui.set_p_name(name.into());
        ui.set_p_name_taken(false);
        ui.set_profile_dialog_open(true);
    }

    fn profile_name_taken(&self) -> bool {
        let ui = self.ui();
        let name = ui.get_p_name().trim().to_string();
        let index = ui.get_profile_dialog_index();
        self.settings
            .profile_index(&name)
            .is_some_and(|i| i as i32 != index)
    }

    fn save_profile(&mut self) {
        let ui = self.ui();
        let name = ui.get_p_name().trim().to_string();
        if name.is_empty() || self.profile_name_taken() {
            ui.set_p_name_taken(self.profile_name_taken());
            return;
        }
        let index = ui.get_profile_dialog_index();
        if index >= 0 {
            let i = index as usize;
            let old = std::mem::replace(&mut self.settings.profiles[i].name, name.clone());
            if self.settings.sign_in_profile.eq_ignore_ascii_case(&old) {
                self.settings.sign_in_profile = name.clone();
            }
            // Keep busy and error states with the renamed profile.
            let old_key = old.to_lowercase();
            let moved: Vec<_> = self
                .transient
                .iter()
                .filter(|(k, _)| k.0 == old_key)
                .map(|(k, v)| (k.clone(), *v))
                .collect();
            for (k, v) in moved {
                self.transient.remove(&k);
                self.transient.insert((name.to_lowercase(), k.1), v);
            }
        } else {
            self.settings.profiles.push(Profile {
                name,
                drives: vec![],
            });
            self.current = self.settings.profiles.len() - 1;
            ui.set_settings_open(false);
        }
        ui.set_profile_dialog_open(false);
        self.hide_info();
        self.save();
        self.refresh();
    }

    fn delete_profile(&mut self) {
        let ui = self.ui();
        let index = ui.get_profile_dialog_index();
        if index < 0 || self.settings.profiles.len() <= 1 {
            return;
        }
        let removed = self.settings.profiles.remove(index as usize);
        let key = removed.name.to_lowercase();
        self.transient.retain(|k, _| k.0 != key);
        if self
            .settings
            .sign_in_profile
            .eq_ignore_ascii_case(&removed.name)
        {
            self.settings.sign_in_profile = self.settings.profiles[0].name.clone();
        }
        self.current = 0;
        ui.set_profile_dialog_open(false);
        self.hide_info();
        self.save();
        self.refresh();
    }

    // ----- settings page -----

    fn push_settings(&self) {
        let ui = self.ui();
        ui.set_language_index(match self.settings.language {
            Language::System => 0,
            Language::En => 1,
            Language::De => 2,
        });
        ui.set_theme_index(match self.settings.theme {
            Theme::System => 0,
            Theme::Light => 1,
            Theme::Dark => 2,
        });
        self.apply_theme();
        ui.set_autostart(autostart::is_enabled());
        ui.set_sign_in_profile(self.settings.start_profile() as i32);
        ui.set_show_window_at_sign_in(self.settings.show_window_at_sign_in);
        ui.set_settings_folder(self.dir.display().to_string().into());
        ui.set_version(VERSION.into());
    }

    /// Sets light or dark for the widgets, our own colors and the title bar from one decision,
    /// so they always match. "Use system setting" asks Windows each time.
    fn apply_theme(&self) {
        let dark = match self.settings.theme {
            Theme::Light => false,
            Theme::Dark => true,
            Theme::System => platform::system_dark(),
        };
        let ui = self.ui();
        ui.invoke_apply_theme(dark);
        platform::set_title_bar_dark(&ui, dark);
    }

    fn set_autostart(&mut self, on: bool) {
        let result = if on {
            autostart::enable(&self.exe)
        } else {
            autostart::disable()
        };
        if let Err(e) = result {
            self.show_info(Info {
                kind: 7,
                code: e.raw_os_error().unwrap_or(0),
                ..Default::default()
            });
        }
        self.push_settings();
    }
}

fn display_name(d: &Drive) -> String {
    if d.name.is_empty() {
        d.path.rsplit('\\').next().unwrap_or("").to_string()
    } else {
        d.name.clone()
    }
}

/// Updates a VecModel in place so rows keep their state when nothing changed.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, items: Vec<T>) {
    if model.row_count() != items.len() {
        model.set_vec(items);
        return;
    }
    for (i, it) in items.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&it) {
            model.set_row_data(i, it);
        }
    }
}

/// How long SMBhelper waits for the network at sign-in, shared by all drives started together.
const NETWORK_WAIT: Duration = Duration::from_secs(180);

/// Connects one drive. With a `deadline`, waits for the network: retries with growing pauses
/// while the server can't be reached, until the deadline (used at sign-in).
fn connect_drive(d: &Drive, deadline: Option<Instant>) -> Result<(), DriveError> {
    // Don't take over a letter that something else is using.
    match drives::letter_state(d.letter) {
        LetterState::Free => {}
        LetterState::Network { path, available } if drives::same_path(&path, &d.path) => {
            if available {
                return Ok(());
            }
            // Remembered by Windows but not connected: clear it so we can connect.
            let _ = drives::disconnect(d.letter, false);
        }
        _ => return Err(DriveError::LetterInUse),
    }
    let password = d.password_plain();
    let mut pause = Duration::from_secs(2);
    loop {
        match drives::connect(d.letter, &d.path, &d.user, &password) {
            Err(DriveError::Unreachable) => {
                let left = deadline.map_or(Duration::ZERO, |t| {
                    t.saturating_duration_since(Instant::now())
                });
                if left.is_zero() {
                    return Err(DriveError::Unreachable);
                }
                std::thread::sleep(pause.min(left));
                pause = (pause * 2).min(Duration::from_secs(30));
            }
            other => return other,
        }
    }
}

fn exe_dir() -> (PathBuf, PathBuf) {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("SMBhelper.exe"));
    let exe = std::fs::canonicalize(&exe)
        .map(platform::strip_verbatim)
        .unwrap_or(exe);
    let dir = exe
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    (exe, dir)
}

fn apply_language(lang: Language) {
    let code = match lang {
        Language::System => windows_language(),
        Language::En => "en",
        Language::De => "de",
    };
    let _ = slint::select_bundled_translation(code);
}

fn main() {
    let autostarted = std::env::args().any(|a| a == autostart::ARG);
    if !platform::claim_single_instance() {
        // Another SMBhelper is running: it brings its window forward.
        return;
    }
    let (exe, dir) = exe_dir();

    let mut startup_info = None;
    let (settings, locked) = match Settings::load(&dir) {
        Ok(s) => (s, false),
        Err(LoadError::Corrupt { path, .. }) | Err(LoadError::TooNew { path, .. }) => {
            startup_info = Some(Info {
                kind: 6,
                path: path.display().to_string(),
                ..Default::default()
            });
            (Settings::default(), true)
        }
    };
    if !locked && !settings::is_writable(&dir) {
        startup_info = Some(Info {
            kind: 5,
            path: dir.display().to_string(),
            ..Default::default()
        });
    }
    // If the folder moved, point "Start when I sign in" to the new place.
    autostart::repair(&exe);

    let ui = MainWindow::new().expect("can't create the window");
    apply_language(settings.language);
    let tray = Tray::new().ok();

    let drive_model = Rc::new(VecModel::<DriveItem>::default());
    let profile_model = Rc::new(VecModel::<ProfileItem>::default());
    let tray_model = Rc::new(VecModel::<TrayProfile>::default());
    ui.set_drives(ModelRc::from(drive_model.clone()));
    ui.set_profiles(ModelRc::from(profile_model.clone()));
    if let Some(t) = &tray {
        t.set_profiles(ModelRc::from(tray_model.clone()));
    }

    let start_profile = settings.start_profile();
    let show_window = !autostarted || settings.show_window_at_sign_in;
    let app_rc = Rc::new(RefCell::new(App {
        dir,
        exe,
        settings,
        locked,
        current: start_profile,
        transient: HashMap::new(),
        pending_force: None,
        info_action_url: None,
        drive_model,
        profile_model,
        tray_model,
        window: ui.as_weak(),
        tray,
        told_readonly: false,
    }));
    APP.with(|a| *a.borrow_mut() = Some(app_rc.clone()));
    {
        let mut a = app_rc.borrow_mut();
        a.push_settings();
        a.refresh();
        if let Some(info) = startup_info {
            a.told_readonly = info.kind == 5;
            a.show_info(info);
        }
    }

    wire_window(&ui);
    wire_tray(&app_rc);

    // "Use system setting" follows Windows when light or dark mode is switched while SMBhelper runs.
    platform::on_system_theme_changed(|| {
        let _ = slint::invoke_from_event_loop(|| {
            if let Some(a) = try_app() {
                a.borrow().apply_theme();
            }
        });
    });

    // Keep the status in sync with drives connected or disconnected outside SMBhelper.
    let poll = Timer::default();
    poll.start(TimerMode::Repeated, Duration::from_secs(3), || {
        app().borrow_mut().refresh()
    });
    // A second start of SMBhelper asks this one to show its window.
    let show_request = Timer::default();
    show_request.start(TimerMode::Repeated, Duration::from_millis(400), || {
        if platform::show_requested() {
            show_main_window();
        }
        // Windows creates the window only when it is first shown, and again if it is recreated.
        // Give each new window the title bar color of the app theme.
        if let Some(a) = try_app() {
            platform::keep_title_bar(&a.borrow().ui());
        }
    });

    // Every start connects the start profile's drives that are set to connect. Only the start at
    // sign-in waits for the network; after a manual start the network is normally up, so one try.
    // A settings file that couldn't be read gives defaults with no drives, so nothing happens then.
    {
        let mut a = app_rc.borrow_mut();
        let indices = a.settings.profiles[start_profile]
            .drives
            .iter()
            .enumerate()
            .filter(|(_, d)| d.connect_at_sign_in)
            .map(|(i, _)| i)
            .collect();
        a.connect(start_profile, indices, autostarted);
        a.refresh();
    }

    if show_window || app_rc.borrow().tray.is_none() {
        let _ = ui.show();
    }
    slint::run_event_loop_until_quit().expect("event loop failed");
    APP.with(|a| *a.borrow_mut() = None);
}

fn show_main_window() {
    let a = app();
    let a = a.borrow();
    let ui = a.ui();
    let _ = ui.show();
    platform::bring_to_front(&ui);
}

fn wire_window(ui: &MainWindow) {
    ui.window().on_close_requested(|| {
        // Closing the window keeps SMBhelper running in the notification area.
        if app().borrow().tray.is_some() {
            CloseRequestResponse::HideWindow
        } else {
            let _ = slint::quit_event_loop();
            CloseRequestResponse::HideWindow
        }
    });
    ui.on_select_profile(|i| {
        let a = app();
        let mut a = a.borrow_mut();
        a.current = i as usize;
        a.hide_info();
        a.refresh();
    });
    ui.on_toggle_drive(|i, on| {
        let a = app();
        let mut a = a.borrow_mut();
        let cur = a.current;
        if on {
            a.connect(cur, vec![i as usize], false);
        } else {
            a.disconnect(cur, vec![i as usize], false);
        }
        a.refresh();
    });
    ui.on_connect_all(|| {
        let a = app();
        let mut a = a.borrow_mut();
        let cur = a.current;
        let all = (0..a.settings.profiles[cur].drives.len()).collect();
        a.connect(cur, all, false);
        a.refresh();
    });
    ui.on_disconnect_all(|| {
        let a = app();
        let mut a = a.borrow_mut();
        let cur = a.current;
        let all = (0..a.settings.profiles[cur].drives.len()).collect();
        a.disconnect(cur, all, false);
        a.refresh();
    });
    ui.on_open_editor(|i| app().borrow_mut().open_editor(i));
    ui.on_edit_changed(|| app().borrow().validate());
    ui.on_save_drive(|| app().borrow_mut().save_drive());
    ui.on_remove_drive(|| app().borrow_mut().remove_drive());
    ui.on_test_connection(|| app().borrow_mut().test_connection());
    ui.on_import_drives(|| app().borrow_mut().import_drives());
    ui.on_open_profile_dialog(|i| app().borrow_mut().open_profile_dialog(i));
    ui.on_profile_name_changed(|| {
        let a = app();
        let a = a.borrow();
        a.ui().set_p_name_taken(a.profile_name_taken());
    });
    ui.on_save_profile(|| app().borrow_mut().save_profile());
    ui.on_delete_profile(|| app().borrow_mut().delete_profile());
    ui.on_info_action(|| {
        let a = app();
        let mut a = a.borrow_mut();
        if let Some(url) = a.info_action_url {
            platform::open(url);
            return;
        }
        if let Some(key) = a.pending_force.take() {
            if let Some(pi) = a
                .settings
                .profiles
                .iter()
                .position(|p| p.name.to_lowercase() == key.0)
                && let Some(di) = a.settings.profiles[pi]
                    .drives
                    .iter()
                    .position(|d| d.letter == key.1)
            {
                a.disconnect(pi, vec![di], true);
            }
            a.refresh();
        }
    });
    ui.on_language_changed(|i| {
        let a = app();
        let mut a = a.borrow_mut();
        a.settings.language = match i {
            1 => Language::En,
            2 => Language::De,
            _ => Language::System,
        };
        apply_language(a.settings.language);
        a.save();
        a.push_settings();
        a.refresh();
    });
    ui.on_theme_changed(|i| {
        let a = app();
        let mut a = a.borrow_mut();
        a.settings.theme = match i {
            1 => Theme::Light,
            2 => Theme::Dark,
            _ => Theme::System,
        };
        a.save();
        a.apply_theme();
    });
    ui.on_autostart_changed(|on| app().borrow_mut().set_autostart(on));
    ui.on_sign_in_profile_changed(|i| {
        let a = app();
        let mut a = a.borrow_mut();
        if let Some(p) = a.settings.profiles.get(i as usize) {
            a.settings.sign_in_profile = p.name.clone();
            a.save();
        }
    });
    ui.on_show_window_changed(|on| {
        let a = app();
        let mut a = a.borrow_mut();
        a.settings.show_window_at_sign_in = on;
        a.save();
    });
    ui.on_open_folder(|| {
        let dir = app().borrow().dir.clone();
        platform::open(&dir.display().to_string());
    });
}

fn wire_tray(app_rc: &Rc<RefCell<App>>) {
    let a = app_rc.borrow();
    let Some(tray) = &a.tray else { return };
    tray.on_open(show_main_window);
    tray.on_connect_profile(|i| {
        let a = app();
        let mut a = a.borrow_mut();
        let pi = i as usize;
        let all = (0..a.settings.profiles[pi].drives.len()).collect();
        a.connect(pi, all, false);
        a.refresh();
    });
    tray.on_disconnect_profile(|i| {
        let a = app();
        let mut a = a.borrow_mut();
        let pi = i as usize;
        let all = (0..a.settings.profiles[pi].drives.len()).collect();
        a.disconnect(pi, all, false);
        a.refresh();
    });
    tray.on_exit(|| {
        let _ = slint::quit_event_loop();
    });
}
