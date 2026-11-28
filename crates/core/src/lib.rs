//! SMBhelper core: settings, password obfuscation, drive mapping and autostart.
//! Nothing in here depends on the user interface.

pub mod autostart;
pub mod drives;
pub mod obfuscate;
pub mod settings;

/// Language of the Windows user interface: `"de"` for German, otherwise `"en"`.
pub fn windows_language() -> &'static str {
    #[cfg(windows)]
    {
        // SAFETY: plain call without arguments.
        let lang = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        // Primary language ID 0x07 is German (de-DE, de-AT, de-CH, ...).
        if lang & 0x3ff == 0x07 {
            return "de";
        }
    }
    "en"
}
