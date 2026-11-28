//! "Start when I sign in": an entry under the current user's Run key. No admin rights needed.
//!
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `SMBhelper`,
//! data `"<path to exe>" --autostart`. When the folder moves, [`repair`] updates the path.

pub const VALUE_NAME: &str = "SMBhelper";
pub const ARG: &str = "--autostart";

/// The command line written to the Run key for `exe`.
pub fn command_for(exe: &std::path::Path) -> String {
    format!("\"{}\" {ARG}", exe.display())
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
        RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn open(access: u32) -> std::io::Result<HKEY> {
        let path = wide(RUN);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: valid null-terminated path and out pointer.
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, access, &mut key) };
        if rc == ERROR_SUCCESS {
            Ok(key)
        } else {
            Err(std::io::Error::from_raw_os_error(rc as i32))
        }
    }

    pub fn get() -> std::io::Result<Option<String>> {
        let key = open(KEY_QUERY_VALUE)?;
        let name = wide(super::VALUE_NAME);
        let mut buf = vec![0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        let mut kind = 0u32;
        // SAFETY: buffer size in bytes is passed in `size`.
        let rc = unsafe {
            RegQueryValueExW(
                key,
                name.as_ptr(),
                std::ptr::null(),
                &mut kind,
                buf.as_mut_ptr() as *mut u8,
                &mut size,
            )
        };
        unsafe { RegCloseKey(key) };
        match rc {
            ERROR_SUCCESS => {
                let n = (size as usize / 2).min(buf.len());
                let end = buf[..n].iter().position(|&c| c == 0).unwrap_or(n);
                Ok(Some(String::from_utf16_lossy(&buf[..end])))
            }
            ERROR_FILE_NOT_FOUND => Ok(None),
            other => Err(std::io::Error::from_raw_os_error(other as i32)),
        }
    }

    pub fn set(command: &str) -> std::io::Result<()> {
        let key = open(KEY_SET_VALUE)?;
        let name = wide(super::VALUE_NAME);
        let data = wide(command);
        // SAFETY: data length in bytes includes the terminating null.
        let rc = unsafe {
            RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr() as *const u8,
                (data.len() * 2) as u32,
            )
        };
        unsafe { RegCloseKey(key) };
        if rc == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(std::io::Error::from_raw_os_error(rc as i32))
        }
    }

    pub fn remove() -> std::io::Result<()> {
        let key = open(KEY_SET_VALUE)?;
        let name = wide(super::VALUE_NAME);
        let rc = unsafe { RegDeleteValueW(key, name.as_ptr()) };
        unsafe { RegCloseKey(key) };
        if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(std::io::Error::from_raw_os_error(rc as i32))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn get() -> std::io::Result<Option<String>> {
        Ok(None)
    }
    pub fn set(_: &str) -> std::io::Result<()> {
        Ok(())
    }
    pub fn remove() -> std::io::Result<()> {
        Ok(())
    }
}

/// Whether SMBhelper starts at sign-in.
pub fn is_enabled() -> bool {
    matches!(imp::get(), Ok(Some(_)))
}

pub fn enable(exe: &std::path::Path) -> std::io::Result<()> {
    imp::set(&command_for(exe))
}

pub fn disable() -> std::io::Result<()> {
    imp::remove()
}

/// If the Run entry exists but points to another place (the folder was moved), point it to `exe`.
/// Returns `true` when the entry was updated.
pub fn repair(exe: &std::path::Path) -> bool {
    match imp::get() {
        Ok(Some(current)) if current != command_for(exe) => imp::set(&command_for(exe)).is_ok(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn command_quotes_path() {
        let c = super::command_for(std::path::Path::new(r"D:\My Tools\SMBhelper\SMBhelper.exe"));
        assert_eq!(c, r#""D:\My Tools\SMBhelper\SMBhelper.exe" --autostart"#);
    }
}
