//! The settings file that lives next to SMBhelper.exe.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::obfuscate;

/// File name of the settings file, stored in the same folder as the exe.
pub const FILE_NAME: &str = "SMBhelper.settings.json";

/// Current schema version. Increase it when the format changes and add an upgrade step in [`Settings::upgrade`].
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    System,
    En,
    De,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Drive {
    /// Drive letter without colon, for example `Z`.
    pub letter: char,
    /// Display name shown in SMBhelper.
    pub name: String,
    /// UNC path of the share, for example `\\nas\photos`.
    pub path: String,
    /// User name. Empty means: use the Windows sign-in.
    pub user: String,
    /// Obfuscated password (see [`crate::obfuscate`]). Empty when no password is stored.
    pub password: String,
    /// Connect this drive when SMBhelper starts and this is the start profile.
    /// The name is kept from beta 1, when this only happened at sign-in, so old files keep working.
    pub connect_at_sign_in: bool,
}

impl Drive {
    pub fn password_plain(&self) -> String {
        obfuscate::reveal(&self.password).unwrap_or_default()
    }

    pub fn set_password_plain(&mut self, password: &str) {
        self.password = if password.is_empty() {
            String::new()
        } else {
            obfuscate::hide(password)
        };
    }

    /// `Z:` style local name.
    pub fn local_name(&self) -> String {
        format!("{}:", self.letter.to_ascii_uppercase())
    }

    /// Server part of the UNC path, lower case. `\\NAS\photos` gives `nas`.
    pub fn server(&self) -> String {
        server_of(&self.path)
    }
}

/// Server part of a UNC path, lower case.
pub fn server_of(path: &str) -> String {
    path.trim_start_matches(['\\', '/'])
        .split(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Splits items into groups by server, keeping their order. Drives on one server connect one
/// after another, while different servers don't wait for each other.
pub fn group_by_server<T>(items: Vec<T>, server: impl Fn(&T) -> String) -> Vec<Vec<T>> {
    let mut groups: Vec<(String, Vec<T>)> = Vec::new();
    for item in items {
        let s = server(&item);
        match groups.iter_mut().find(|(k, _)| *k == s) {
            Some((_, g)) => g.push(item),
            None => groups.push((s, vec![item])),
        }
    }
    groups.into_iter().map(|(_, g)| g).collect()
}

/// Checks that a path looks like `\\server\share`.
pub fn is_valid_unc(path: &str) -> bool {
    let p = path.trim();
    if !p.starts_with("\\\\") {
        return false;
    }
    let mut parts = p[2..].split('\\');
    let server = parts.next().unwrap_or("");
    let share = parts.next().unwrap_or("");
    !server.is_empty() && !share.is_empty() && !server.contains(['/', ' ']) && !share.contains('/')
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub drives: Vec<Drive>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    pub language: Language,
    pub theme: Theme,
    /// Profile SMBhelper opens when it starts and whose drives set to connect it connects.
    /// Empty or unknown means the first profile, see [`Settings::start_profile`].
    /// The name is kept from beta 1 so old files keep working.
    pub sign_in_profile: String,
    /// Open the window when SMBhelper starts at sign-in. Off means: stay in the notification area.
    pub show_window_at_sign_in: bool,
    pub profiles: Vec<Profile>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: SCHEMA_VERSION,
            language: Language::System,
            theme: Theme::System,
            sign_in_profile: String::new(),
            show_window_at_sign_in: false,
            profiles: vec![Profile {
                name: "Home".into(),
                drives: vec![],
            }],
        }
    }
}

#[derive(Debug)]
pub enum LoadError {
    /// The file exists but couldn't be read or parsed. The original file is left untouched.
    Corrupt { path: PathBuf, reason: String },
    /// The file was written by a newer SMBhelper.
    TooNew { path: PathBuf, version: u32 },
}

impl Settings {
    /// Path of the settings file inside `dir`.
    pub fn path_in(dir: &Path) -> PathBuf {
        dir.join(FILE_NAME)
    }

    /// Loads the settings from `dir`. A missing file gives the defaults.
    pub fn load(dir: &Path) -> Result<Settings, LoadError> {
        let path = Self::path_in(dir);
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
            Err(e) => {
                return Err(LoadError::Corrupt {
                    path,
                    reason: e.to_string(),
                });
            }
        };
        let mut s: Settings = serde_json::from_str(&text).map_err(|e| LoadError::Corrupt {
            path: path.clone(),
            reason: e.to_string(),
        })?;
        if s.version > SCHEMA_VERSION {
            return Err(LoadError::TooNew {
                path,
                version: s.version,
            });
        }
        s.upgrade();
        Ok(s)
    }

    fn upgrade(&mut self) {
        // Version 1 is the first format. Future upgrade steps go here.
        self.version = SCHEMA_VERSION;
        if self.profiles.is_empty() {
            self.profiles.push(Profile {
                name: "Home".into(),
                drives: vec![],
            });
        }
    }

    /// Saves atomically: writes a temporary file next to the real one, then replaces it.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let path = Self::path_in(dir);
        let tmp = dir.join(format!("{FILE_NAME}.tmp"));
        let json = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(json.as_bytes())?;
            f.sync_all()?;
        }
        replace_file(&tmp, &path)
    }

    pub fn profile_index(&self, name: &str) -> Option<usize> {
        self.profiles
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Index of the start profile: the saved one, or the first profile when none is saved
    /// (for example before "Start when I sign in" was ever turned on) or it no longer exists.
    pub fn start_profile(&self) -> usize {
        self.profile_index(&self.sign_in_profile).unwrap_or(0)
    }

    /// A unique name like "Profile 2" for a new profile.
    pub fn unique_profile_name(&self, base: &str) -> String {
        if self.profile_index(base).is_none() {
            return base.to_string();
        }
        (2..)
            .map(|n| format!("{base} {n}"))
            .find(|n| self.profile_index(n).is_none())
            .unwrap()
    }
}

#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    let w = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<u16>>()
    };
    let (a, b) = (w(from), w(to));
    // SAFETY: both buffers are null-terminated UTF-16 strings that outlive the call.
    let ok = unsafe {
        MoveFileExW(
            a.as_ptr(),
            b.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// Checks whether SMBhelper can write to `dir`.
pub fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(".smbhelper-write-test");
    match fs::File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings::load(dir.path()).unwrap();
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Settings::default();
        let mut d = Drive {
            letter: 'Z',
            name: "Photos".into(),
            path: r"\\nas\photos".into(),
            ..Default::default()
        };
        d.set_password_plain("geheim");
        s.profiles[0].drives.push(d);
        s.sign_in_profile = "Home".into();
        s.save(dir.path()).unwrap();
        let back = Settings::load(dir.path()).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.profiles[0].drives[0].password_plain(), "geheim");
        let raw = fs::read_to_string(Settings::path_in(dir.path())).unwrap();
        assert!(!raw.contains("geheim"));
    }

    #[test]
    fn corrupt_file_is_reported_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(Settings::path_in(dir.path()), "{ not json").unwrap();
        assert!(matches!(
            Settings::load(dir.path()),
            Err(LoadError::Corrupt { .. })
        ));
        assert_eq!(
            fs::read_to_string(Settings::path_in(dir.path())).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn newer_version_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(Settings::path_in(dir.path()), r#"{"version": 99}"#).unwrap();
        assert!(matches!(
            Settings::load(dir.path()),
            Err(LoadError::TooNew { version: 99, .. })
        ));
    }

    #[test]
    fn unc_checks() {
        assert!(is_valid_unc(r"\\nas\photos"));
        assert!(is_valid_unc(r"\\10.0.0.42\archive\sub"));
        assert!(!is_valid_unc(r"\\nas"));
        assert!(!is_valid_unc(r"C:\data"));
        assert!(!is_valid_unc("nas/photos"));
        assert_eq!(server_of(r"\\NAS\photos"), "nas");
    }

    #[test]
    fn start_profile_falls_back_to_first() {
        let mut s = Settings::default();
        s.profiles.push(Profile {
            name: "Office".into(),
            drives: vec![],
        });
        assert_eq!(s.start_profile(), 0);
        s.sign_in_profile = "office".into();
        assert_eq!(s.start_profile(), 1);
        s.sign_in_profile = "Gone".into();
        assert_eq!(s.start_profile(), 0);
    }

    #[test]
    fn beta1_file_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let beta1 = r#"{
  "version": 1,
  "language": "system",
  "theme": "system",
  "sign_in_profile": "Home",
  "show_window_at_sign_in": false,
  "profiles": [
    { "name": "Home", "drives": [
      { "letter": "Z", "name": "Photos", "path": "\\\\nas\\photos", "user": "", "password": "", "connect_at_sign_in": true }
    ] }
  ]
}"#;
        fs::write(Settings::path_in(dir.path()), beta1).unwrap();
        let s = Settings::load(dir.path()).unwrap();
        assert_eq!(s.start_profile(), 0);
        assert!(s.profiles[0].drives[0].connect_at_sign_in);
        assert_eq!(s.profiles[0].drives[0].path, r"\\nas\photos");
    }

    #[test]
    fn groups_keep_order() {
        let paths = vec![r"\\nas\a", r"\\srv\b", r"\\NAS\c"];
        let groups = group_by_server(paths, |p| server_of(p));
        assert_eq!(groups, vec![vec![r"\\nas\a", r"\\NAS\c"], vec![r"\\srv\b"]]);
    }

    #[test]
    fn unique_names() {
        let s = Settings::default();
        assert_eq!(s.unique_profile_name("Home"), "Home 2");
        assert_eq!(s.unique_profile_name("Office"), "Office");
    }
}
