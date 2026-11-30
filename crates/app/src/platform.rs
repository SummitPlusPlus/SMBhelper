//! Small Windows helpers: single instance, bringing the window forward, opening folders and links,
//! and following the Windows light or dark mode.

use std::path::PathBuf;

/// `canonicalize` on Windows returns `\\?\C:\...`; turn it back into a normal path.
pub fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p
    }
}

/// Microsoft's quick check whether a color counts as light ("Support Dark and Light themes in
/// Win32 apps"). Windows is in dark mode when its text (foreground) color is light.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_color_light(r: u8, g: u8, b: u8) -> bool {
    5 * g as u32 + 2 * r as u32 + b as u32 > 8 * 128
}

#[cfg(windows)]
mod imp {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use windows::Foundation::TypedEventHandler;
    use windows::UI::ViewManagement::{UIColorType, UISettings};
    use windows_sys::Win32::Foundation::{
        ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM,
    };
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::{
        DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, ShellExecuteW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL, SetForegroundWindow, WM_NCDESTROY,
        WM_SETTINGCHANGE,
    };

    struct Handle(HANDLE);
    unsafe impl Send for Handle {}
    unsafe impl Sync for Handle {}
    static SHOW_EVENT: OnceLock<Handle> = OnceLock::new();
    static MUTEX_HANDLE: OnceLock<Handle> = OnceLock::new();

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    // One SMBhelper per Windows session and user.
    const MUTEX: &str = r"Local\SMBhelper.SingleInstance";
    const EVENT: &str = r"Local\SMBhelper.ShowWindow";

    pub fn claim_single_instance() -> bool {
        let m = wide(MUTEX);
        // SAFETY: valid null-terminated name; the handle is kept for the life of the process.
        let h = unsafe { CreateMutexW(std::ptr::null(), 0, m.as_ptr()) };
        let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if h.is_null() {
            return true;
        }
        if already {
            // The user just started this copy, so it may bring a window to the front. Pass that
            // right on to the running SMBhelper before asking it to show its window.
            // SAFETY: plain call; failing only means Windows flashes the taskbar button instead.
            unsafe { AllowSetForegroundWindow(ASFW_ANY) };
            let e = wide(EVENT);
            let ev = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, e.as_ptr()) };
            if !ev.is_null() {
                unsafe { SetEvent(ev) };
            }
            return false;
        }
        // The mutex handle stays open for the life of the process; Windows closes it on exit.
        let _ = MUTEX_HANDLE.set(Handle(h));
        let e = wide(EVENT);
        // Auto-reset event that a second start sets.
        let ev = unsafe { CreateEventW(std::ptr::null(), 0, 0, e.as_ptr()) };
        let _ = SHOW_EVENT.set(Handle(ev));
        true
    }

    pub fn show_requested() -> bool {
        match SHOW_EVENT.get() {
            Some(h) if !h.0.is_null() => unsafe { WaitForSingleObject(h.0, 0) == WAIT_OBJECT_0 },
            _ => false,
        }
    }

    pub fn open(target: &str) {
        let verb = wide("open");
        let t = wide(target);
        // SAFETY: null-terminated strings; ShellExecuteW opens folders in Explorer and links in the browser.
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                t.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
    }

    /// The Win32 window behind the Slint window, once it exists.
    fn hwnd_of(ui: &crate::MainWindow) -> Option<HWND> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use slint::ComponentHandle;
        let handle = ui.window().window_handle();
        match handle.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(w) => Some(w.hwnd.get() as HWND),
            _ => None,
        }
    }

    pub fn set_foreground(ui: &crate::MainWindow) {
        if let Some(hwnd) = hwnd_of(ui) {
            // SAFETY: valid window handle. Windows only allows this when SMBhelper may take the
            // foreground (tray click, or a second start that passed the right on); otherwise it
            // flashes the taskbar button, which is the expected behavior.
            unsafe { SetForegroundWindow(hwnd) };
        }
    }

    // ----- light or dark mode -----

    /// Kept for the life of the process, so the change notification stays registered.
    fn ui_settings() -> Option<&'static UISettings> {
        static SETTINGS: OnceLock<Option<UISettings>> = OnceLock::new();
        SETTINGS.get_or_init(|| UISettings::new().ok()).as_ref()
    }

    pub fn system_dark() -> bool {
        ui_settings()
            .and_then(|s| s.GetColorValue(UIColorType::Foreground).ok())
            .is_some_and(|c| super::is_color_light(c.R, c.G, c.B))
    }

    pub fn on_system_theme_changed(f: impl Fn() + Send + 'static) {
        if let Some(s) = ui_settings() {
            // Windows calls this on a background thread; `f` hands the work to the UI thread.
            let _ = s.ColorValuesChanged(&TypedEventHandler::new(move |_, _| {
                f();
                Ok(())
            }));
        }
    }

    /// Title bar color the app wants, and the window that has our message hook.
    static TITLE_DARK: AtomicBool = AtomicBool::new(false);
    static HOOKED: AtomicIsize = AtomicIsize::new(0);
    const SUBCLASS_ID: usize = 0x534D_4248;

    fn apply_title_bar(hwnd: HWND, dark: bool) {
        let value: i32 = dark.into();
        // SAFETY: valid window handle; the attribute takes a BOOL.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&value as *const i32).cast(),
                size_of::<i32>() as u32,
            )
        };
    }

    // winit sets the title bar back to the Windows setting whenever a WM_SETTINGCHANGE arrives.
    // This hook runs after winit and puts our choice back.
    unsafe extern "system" fn subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        // SAFETY: forwards the message unchanged to the next handler in the chain.
        let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        match msg {
            WM_SETTINGCHANGE => apply_title_bar(hwnd, TITLE_DARK.load(Ordering::Relaxed)),
            WM_NCDESTROY => {
                // SAFETY: removes the hook this module installed on this window.
                unsafe { RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID) };
                let _ =
                    HOOKED.compare_exchange(hwnd as isize, 0, Ordering::Relaxed, Ordering::Relaxed);
            }
            _ => {}
        }
        result
    }

    pub fn set_title_bar_dark(ui: &crate::MainWindow, dark: bool) {
        TITLE_DARK.store(dark, Ordering::Relaxed);
        let Some(hwnd) = hwnd_of(ui) else {
            // The window doesn't exist yet; `keep_title_bar` applies the color once it does.
            return;
        };
        if HOOKED.swap(hwnd as isize, Ordering::Relaxed) != hwnd as isize {
            // SAFETY: valid window handle; the hook is removed again in WM_NCDESTROY.
            unsafe { SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0) };
        }
        apply_title_bar(hwnd, dark);
    }

    pub fn keep_title_bar(ui: &crate::MainWindow) {
        if let Some(hwnd) = hwnd_of(ui)
            && HOOKED.load(Ordering::Relaxed) != hwnd as isize
        {
            set_title_bar_dark(ui, TITLE_DARK.load(Ordering::Relaxed));
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn claim_single_instance() -> bool {
        true
    }
    pub fn show_requested() -> bool {
        false
    }
    pub fn open(_: &str) {}
    pub fn set_foreground(_: &crate::MainWindow) {}
    pub fn system_dark() -> bool {
        false
    }
    pub fn on_system_theme_changed(_: impl Fn() + Send + 'static) {}
    pub fn set_title_bar_dark(_: &crate::MainWindow, _: bool) {}
    pub fn keep_title_bar(_: &crate::MainWindow) {}
}

pub use imp::{
    claim_single_instance, keep_title_bar, on_system_theme_changed, open, set_title_bar_dark,
    show_requested, system_dark,
};

/// Brings the window in front of other windows after it was shown from the tray or by a second start.
pub fn bring_to_front(ui: &crate::MainWindow) {
    use slint::ComponentHandle;
    ui.window().set_minimized(false);
    imp::set_foreground(ui);
}

#[cfg(test)]
mod tests {
    use super::is_color_light;

    #[test]
    fn foreground_colors() {
        // Windows' text color: white in dark mode, black in light mode.
        assert!(is_color_light(255, 255, 255));
        assert!(!is_color_light(0, 0, 0));
    }
}
