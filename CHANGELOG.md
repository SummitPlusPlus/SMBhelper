# Changelog

## 1.0.0-beta.1

The first public beta of SMBhelper.

- Profiles of network drives, each with a network path, drive letter, name, and optional user name and password.
- Connect or disconnect a single drive or a whole profile, from the window or the notification area icon.
- Start when you sign in: connects the chosen profile's drives and waits for the network if it isn't ready yet.
- Live status of every drive, also for changes made in File Explorer.
- Test connection, plus warnings for a drive letter in use and for two accounts on the same server (Windows error 1219).
- Plain-language messages for common errors, including the Windows 11 24H2 rules for guest access and SMB signing.
- Import the network drives that are already connected on the PC.
- Asks before disconnecting a drive with open files.
- English and German, light and dark theme.
- Portable: settings stay in `SMBhelper.settings.json` next to SMBhelper.exe, with passwords stored obfuscated.

Known limits of this beta:

- The exe isn't code-signed, so Windows SmartScreen may warn on first start.
- Errors at sign-in show in the window and in the tooltip of the notification area icon, not as pop-up notifications.
