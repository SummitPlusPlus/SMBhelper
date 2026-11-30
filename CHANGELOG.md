# Changelog

## 1.0.0-beta.2

Fixes and changes:

- The app theme "Use system setting" works with Windows in dark mode. Buttons, lists and the About section were hard to read before. SMBhelper now also follows a switch between light and dark mode while it runs, and the title bar matches the app theme.
- Drives connect each time SMBhelper starts, not only when it starts at sign-in. The drive option is now called "Connect when SMBhelper starts", and the profile it uses is "Profile at start" in Settings, shown even when "Start when I sign in" is off. Only the start at sign-in waits for the network.
- If no start profile was chosen yet, the first profile is used. Before, Settings showed the first profile but nothing was connected.
- At sign-in, a server that's switched off no longer holds up drives on other servers. All drives share one wait of up to 3 minutes for the network.
- The tooltip of the notification area icon now also shows drives that couldn't connect. Beta 1's notes said it did, but it only counted connected drives.
- Starting SMBhelper a second time brings its window to the front.

Settings files from beta 1 keep working.

Known limits of this beta:

- The exe isn't code-signed, so Windows SmartScreen may warn on first start.
- Errors at sign-in show in the window and in the tooltip of the notification area icon, not as pop-up notifications.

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
