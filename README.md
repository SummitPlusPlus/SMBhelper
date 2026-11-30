# SMBhelper

SMBhelper is a small, portable app for Windows 11 that takes care of your network drives. You put drives into profiles like Home or Office, then connect or disconnect a whole profile, or just one drive, with a click. If you like, SMBhelper starts when you sign in and connects your drives for you.

There's no installer. SMBhelper keeps its settings in a file next to SMBhelper.exe, so everything stays in one folder that you can move wherever you want.

> **This is a beta.** It works, but it hasn't been used on many PCs yet. If something doesn't behave the way you expect, please [open an issue](https://github.com/SummitPlusPlus/SMBhelper/issues).

## What it does

- Keeps your drives in profiles. Each drive has a network path, a drive letter, a name, and its own user name and password if it needs one.
- Connects or disconnects one drive, or every drive in a profile.
- Connects the drives you pick each time it starts. If it starts when you sign in, it waits for the network if it isn't ready yet.
- Shows which drives are connected, including the ones you connected or disconnected in File Explorer.
- Lets you test a connection before you save it.
- Warns you when a drive letter is already taken, or when two drives use the same server with different accounts, which Windows doesn't allow.
- Explains errors in plain words, including the Windows 11 24H2 changes to guest access and SMB signing that stop many NAS devices from connecting.
- Imports the network drives that are already connected on your PC.
- Sits in the notification area, where you can connect or disconnect a profile without opening the window.
- Asks before it disconnects a drive that has open files.
- Speaks English and German, in light or dark, and can follow the Windows setting.

## Get started

1. Download `SMBhelper_<version>.zip` from [Releases](https://github.com/SummitPlusPlus/SMBhelper/releases).
2. Extract it to a folder you can write to, for example `D:\Tools\SMBhelper`.
3. Run `SMBhelper.exe`.

The exe isn't signed yet, so Windows SmartScreen may stop it the first time. Select **More info**, then **Run anyway**.

To add a drive, select **Add drive**, enter the network path (for example `\\nas\photos`), pick a letter, and save. Leave the user name empty to sign in with your Windows account. If your drives are already mapped, **Import connected drives** saves you the typing.

SMBhelper connects drives each time it starts. It opens the profile chosen under **Profile at start** in **Settings** and connects the drives in it that have **Connect when SMBhelper starts** checked. To have this happen when you sign in to Windows, turn on **Start when I sign in**.

Closing the window keeps SMBhelper running in the notification area. To quit, right-click its icon and select **Exit**.

## How it works

SMBhelper maps drives through the Windows network API, so they show up in File Explorer like any other network drive. Passwords go straight to Windows and never appear on a command line.

Drives are mapped for the current session only, and SMBhelper reconnects them itself at the next sign-in. That way you don't get the "Could not reconnect all network drives" message from Windows.

SMBhelper runs with normal user rights and never asks to run as administrator. Mapped drives belong to your normal session, and an app running as administrator can't see them.

## About your passwords

Passwords are saved in `SMBhelper.settings.json`, encrypted with a key that's built into SMBhelper. Someone who opens the file can't read them, but someone who has both the file and SMBhelper.exe can. So keep the folder on your own PC.

That's a deliberate trade-off. SMBhelper can connect your drives at sign-in without asking for a master password, and the folder keeps working if you move it to another PC or Windows account.

## Build it yourself

You need Rust (stable) with the MSVC toolchain on Windows.

```
cargo build --release
cargo test --workspace
```

You'll find the exe in `target\release\SMBhelper.exe`.

## Credits

Made with [Slint](https://slint.dev). Icons from Microsoft's [Fluent UI System Icons](https://github.com/microsoft/fluentui-system-icons). Details are in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
