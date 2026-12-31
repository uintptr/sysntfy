# sysntfy

A small desktop client for [ntfy](https://ntfy.sh) notifications. It lives in the menu bar on macOS,
and in the Window Maker dock on Linux.

<p>
  <img src="assets/screenshots/notifications.png" width="380" alt="The list of notifications">
  <img src="assets/screenshots/settings.png" width="380" alt="The settings, with quiet hours for one topic">
</p>

These are from Linux. In the dock, the number counts the unread notifications, and turns red when one
of them is urgent:

<img src="assets/screenshots/tile.png" width="144" alt="Two dock tiles: 2 unread in teal, and 3 unread in red">

## Install

First, get the source:

```sh
git clone --branch main https://github.com/uintptr/sysntfy.git
cd sysntfy
```

On macOS, with Xcode (27.3 is known to work), this builds the app, installs it in `/Applications`,
and starts it:

```sh
macos/install.sh
```

On Linux, with [Rust](https://rustup.rs) 1.95 or newer:

```sh
cargo run --release
```

To update, run `git pull` and then the same command again.

### Signing on macOS

If your Mac has a "Developer ID Application" certificate, `macos/install.sh` signs the app with it, and
Apple notarizes it. Such an app also starts on Macs that download it. This needs a login for Apple,
which you save in the keychain once:

```sh
xcrun notarytool store-credentials sysntfy
```

It asks for your Apple ID, an [app-specific password](https://support.apple.com/102654), and your team
ID. Over SSH, the keychain is locked: run `security unlock-keychain` before this command. The installer
asks for the password of the keychain by itself.

Notarizing takes a few minutes. To skip both steps, for example while you work on the app:

```sh
SYSNTFY_SIGN_IDENTITY=- macos/install.sh
```

## Use

1. Start sysntfy.
2. Right-click its icon to open the settings. Enter your server and topics, and an access token if
   the server needs one.
3. Left-click the icon to see your notifications. The red bubble on macOS, or the number on Linux,
   counts the unread ones.

Turn a topic off in the settings to ignore its new messages for a while. The version that is running
is at the bottom of the settings.

A topic can also have quiet hours: click the moon next to it, and choose the hours and days. Its new
messages then stay hidden until the quiet hours end, unless their priority is high or urgent.

The trash can deletes a notification from this computer, and asks the server to delete it from your
other devices: other computers with sysntfy, and the ntfy apps for Android and the web. The one for
iPhone does not support this yet. A computer that is off deletes it later, as long as the server still
has the request, which is 12 hours by default.

On macOS, the settings and notifications are stored in `~/Library/Application Support/sysntfy`.

## Version

Both apps have the version in `Cargo.toml`. After changing it there, run `cargo build`, which also
updates `Cargo.lock`, and commit both files.

## Credits

The icon is from [ntfy](https://github.com/binwiederhier/ntfy), under the
[Apache License 2.0](assets/ntfy-LICENSE).
