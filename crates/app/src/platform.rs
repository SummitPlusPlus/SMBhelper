//! Small Windows helpers: single instance, bringing the window forward, opening folders and links.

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

#[cfg(windows)]
mod imp {
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{
        ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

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
}

pub use imp::{claim_single_instance, open, show_requested};

/// Brings the window in front of other windows after it was shown from the tray.
pub fn bring_to_front(ui: &crate::MainWindow) {
    use slint::ComponentHandle;
    // Minimized windows are restored; Windows may still only flash the taskbar button
    // if another app has the focus, which is the expected behavior.
    ui.window().set_minimized(false);
}
