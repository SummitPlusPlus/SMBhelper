//! Connecting and disconnecting network drives through the Windows network API (WNet).
//!
//! Passwords go straight to `WNetAddConnection2W` and never appear on a command line.
//! Drives are mapped with `CONNECT_TEMPORARY`, so Windows doesn't try to restore them at sign-in
//! by itself; SMBhelper does that, which avoids the "Could not reconnect all network drives" notice.

/// Why a drive operation failed, in terms the UI can explain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveError {
    /// Server not found or not reachable (53, 64, 1203, 1231, 1232, 121).
    Unreachable,
    /// Server reachable, but the share name doesn't exist (67).
    ShareNotFound,
    /// Wrong user name or password, or the account can't sign in (86, 1326, 1327, 1330, 1909).
    SignInFailed,
    /// The account has no access to the share (5).
    AccessDenied,
    /// Already connected to this server with a different account (1219).
    AccountConflict,
    /// The drive letter is already used by another drive (85, 1202).
    LetterInUse,
    /// Windows blocks guest access without user name and password (1272).
    GuestBlocked,
    /// The server doesn't support SMB signing, which Windows 11 24H2 requires (950).
    SigningRequired,
    /// Files are open on the drive; disconnecting would close them (2401, 2404).
    OpenFiles,
    /// Anything else, with the Windows error code.
    Other(u32),
}

impl DriveError {
    pub fn from_code(code: u32) -> DriveError {
        match code {
            53 | 64 | 121 | 1203 | 1231 | 1232 => DriveError::Unreachable,
            67 => DriveError::ShareNotFound,
            86 | 1326 | 1327 | 1330 | 1909 => DriveError::SignInFailed,
            5 => DriveError::AccessDenied,
            1219 => DriveError::AccountConflict,
            85 | 1202 => DriveError::LetterInUse,
            1272 => DriveError::GuestBlocked,
            950 => DriveError::SigningRequired,
            2401 | 2404 => DriveError::OpenFiles,
            other => DriveError::Other(other),
        }
    }
}

/// What is currently behind a drive letter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LetterState {
    /// Nothing uses the letter.
    Free,
    /// A network drive to this path is connected.
    Network { path: String, available: bool },
    /// A local disk, USB stick or optical drive uses the letter.
    Local,
}

/// A network drive that is connected on this PC right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedDrive {
    pub letter: char,
    pub path: String,
    pub user: String,
}

/// Compares UNC paths the way Windows does: case-insensitive, ignoring a trailing backslash.
pub fn same_path(a: &str, b: &str) -> bool {
    a.trim_end_matches('\\')
        .eq_ignore_ascii_case(b.trim_end_matches('\\'))
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ptr::null;
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::WNet::{
        CONNECT_TEMPORARY, NETRESOURCEW, RESOURCETYPE_DISK, WNetAddConnection2W,
        WNetCancelConnection2W, WNetGetConnectionW, WNetGetUserW,
    };
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn from_wide(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    fn add(local: Option<&str>, path: &str, user: &str, password: &str) -> Result<(), DriveError> {
        let local_w = local.map(wide);
        let path_w = wide(path);
        let user_w = wide(user);
        let pass_w = wide(password);
        let mut nr: NETRESOURCEW = unsafe { std::mem::zeroed() };
        nr.dwType = RESOURCETYPE_DISK;
        nr.lpLocalName = local_w
            .as_ref()
            .map_or(std::ptr::null_mut(), |v| v.as_ptr() as *mut u16);
        nr.lpRemoteName = path_w.as_ptr() as *mut u16;
        // An empty user name means: use the Windows sign-in. Windows expects NULL for that.
        let (u, p) = if user.is_empty() {
            (null(), null())
        } else {
            (user_w.as_ptr(), pass_w.as_ptr())
        };
        // SAFETY: all strings are null-terminated and live until the call returns.
        let rc = unsafe { WNetAddConnection2W(&nr, p, u, CONNECT_TEMPORARY) };
        if rc == NO_ERROR {
            Ok(())
        } else {
            Err(DriveError::from_code(rc))
        }
    }

    pub fn connect(letter: char, path: &str, user: &str, password: &str) -> Result<(), DriveError> {
        add(
            Some(&format!("{}:", letter.to_ascii_uppercase())),
            path,
            user,
            password,
        )
    }

    pub fn disconnect(letter: char, force: bool) -> Result<(), DriveError> {
        let name = wide(&format!("{}:", letter.to_ascii_uppercase()));
        // SAFETY: null-terminated string.
        let rc = unsafe { WNetCancelConnection2W(name.as_ptr(), 0, force as i32) };
        match rc {
            NO_ERROR | 2250 => Ok(()), // 2250: not connected, which is what we wanted
            other => Err(DriveError::from_code(other)),
        }
    }

    pub fn test(path: &str, user: &str, password: &str) -> Result<(), DriveError> {
        add(None, path, user, password)?;
        let p = wide(path);
        // Drop the connection the test made; ignore errors, the test result is what counts.
        unsafe { WNetCancelConnection2W(p.as_ptr(), 0, 0) };
        Ok(())
    }

    /// Remote path behind a letter and whether it is connected right now.
    fn remote_of(letter: char) -> Option<(String, bool)> {
        let local = wide(&format!("{}:", letter.to_ascii_uppercase()));
        let mut buf = vec![0u16; 512];
        let mut len = buf.len() as u32;
        // SAFETY: buffer size is passed in `len`.
        let mut rc = unsafe { WNetGetConnectionW(local.as_ptr(), buf.as_mut_ptr(), &mut len) };
        if rc == ERROR_MORE_DATA {
            buf = vec![0u16; len as usize];
            rc = unsafe { WNetGetConnectionW(local.as_ptr(), buf.as_mut_ptr(), &mut len) };
        }
        match rc {
            NO_ERROR => Some((from_wide(&buf), true)),
            // 1201: remembered by Windows but not connected right now.
            1201 => Some((from_wide(&buf), false)),
            _ => None,
        }
    }

    pub fn letter_state(letter: char) -> LetterState {
        let l = letter.to_ascii_uppercase();
        if let Some((path, available)) = remote_of(l) {
            return LetterState::Network { path, available };
        }
        // SAFETY: plain call without arguments.
        let mask = unsafe { GetLogicalDrives() };
        let bit = 1u32 << ((l as u8 - b'A') as u32);
        if mask & bit == 0 {
            return LetterState::Free;
        }
        let root = wide(&format!("{l}:\\"));
        // DRIVE_REMOTE (4) without a WNet connection can happen with other network providers.
        let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
        if kind == 4 {
            LetterState::Network {
                path: String::new(),
                available: true,
            }
        } else {
            LetterState::Local
        }
    }

    fn user_of(letter: char) -> String {
        let local = wide(&format!("{}:", letter.to_ascii_uppercase()));
        let mut buf = vec![0u16; 256];
        let mut len = buf.len() as u32;
        let rc = unsafe { WNetGetUserW(local.as_ptr(), buf.as_mut_ptr(), &mut len) };
        if rc == NO_ERROR {
            from_wide(&buf)
        } else {
            String::new()
        }
    }

    pub fn mapped_drives() -> Vec<MappedDrive> {
        ('A'..='Z')
            .filter_map(|l| match letter_state(l) {
                LetterState::Network { path, .. } if !path.is_empty() => Some(MappedDrive {
                    letter: l,
                    path,
                    user: user_of(l),
                }),
                _ => None,
            })
            .collect()
    }
}

#[cfg(not(windows))]
mod imp {
    //! Stand-ins so the core can be built and tested on other systems. They never touch drives.
    use super::*;
    pub fn connect(_: char, _: &str, _: &str, _: &str) -> Result<(), DriveError> {
        Err(DriveError::Other(50))
    }
    pub fn disconnect(_: char, _: bool) -> Result<(), DriveError> {
        Ok(())
    }
    pub fn test(_: &str, _: &str, _: &str) -> Result<(), DriveError> {
        Err(DriveError::Other(50))
    }
    pub fn letter_state(_: char) -> LetterState {
        LetterState::Free
    }
    pub fn mapped_drives() -> Vec<MappedDrive> {
        Vec::new()
    }
}

/// Connects `path` to `letter` (for example `'Z'`). An empty `user` uses the Windows sign-in.
pub fn connect(letter: char, path: &str, user: &str, password: &str) -> Result<(), DriveError> {
    imp::connect(letter, path, user, password)
}

/// Disconnects the network drive at `letter`. Without `force`, open files make it fail with [`DriveError::OpenFiles`].
pub fn disconnect(letter: char, force: bool) -> Result<(), DriveError> {
    imp::disconnect(letter, force)
}

/// Checks that the share can be reached with these sign-in details, without assigning a letter.
pub fn test(path: &str, user: &str, password: &str) -> Result<(), DriveError> {
    imp::test(path, user, password)
}

pub fn letter_state(letter: char) -> LetterState {
    imp::letter_state(letter)
}

/// All network drives connected on this PC right now.
pub fn mapped_drives() -> Vec<MappedDrive> {
    imp::mapped_drives()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes() {
        assert_eq!(DriveError::from_code(1219), DriveError::AccountConflict);
        assert_eq!(DriveError::from_code(53), DriveError::Unreachable);
        assert_eq!(DriveError::from_code(67), DriveError::ShareNotFound);
        assert_eq!(DriveError::from_code(1326), DriveError::SignInFailed);
        assert_eq!(DriveError::from_code(85), DriveError::LetterInUse);
        assert_eq!(DriveError::from_code(1272), DriveError::GuestBlocked);
        assert_eq!(DriveError::from_code(950), DriveError::SigningRequired);
        assert_eq!(DriveError::from_code(2401), DriveError::OpenFiles);
        assert_eq!(DriveError::from_code(12345), DriveError::Other(12345));
    }

    #[test]
    fn path_compare() {
        assert!(same_path(r"\\NAS\Photos", r"\\nas\photos\"));
        assert!(!same_path(r"\\nas\photos", r"\\nas\music"));
    }
}
