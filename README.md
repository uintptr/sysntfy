# sysntfy

A small desktop client for [ntfy](https://ntfy.sh) notifications. It lives in the menu bar on macOS,
and in the Window Maker dock on Linux.

## Install

On macOS 14 or newer, with an Apple or Intel processor:

```sh
curl -fsSL https://raw.githubusercontent.com/uintptr/sysntfy/main/install.sh | sh
```

This installs the latest release in `/Applications` and starts it. Run the same command again to
update. To install somewhere else, set `SYSNTFY_INSTALL_DIR`:

```sh
curl -fsSL https://raw.githubusercontent.com/uintptr/sysntfy/main/install.sh | SYSNTFY_INSTALL_DIR=/some/directory sh
```

There is no download for Linux at the moment, but you can [build it yourself](#build-from-source).

## Use

1. Start sysntfy.
2. Right-click its icon to open the settings. Enter your server and topics, and an access token if
   the server needs one.
3. Left-click the icon to see your notifications. The red bubble counts the unread ones.

Turn a topic off in the settings to ignore its new messages for a while. The version that is running
is at the bottom of the settings.

On macOS, a topic can also have quiet hours: click the moon next to it, and choose the hours and
days. Its new messages then stay hidden until the quiet hours end, unless their priority is high or
urgent.

The trash can deletes a notification from this computer, and asks the server to delete it from your
other devices.

On macOS, the settings and notifications are stored in `~/Library/Application Support/sysntfy`.

## Build from source

```sh
git clone --branch main https://github.com/uintptr/sysntfy.git
cd sysntfy
```

On macOS, with Xcode 16 or newer, this builds the app, installs it in `/Applications`, and starts it:

```sh
macos/install.sh
```

On Linux, with [Rust](https://rustup.rs) 1.95 or newer:

```sh
cargo run --release
```

## Release

The version of both apps comes from `Cargo.toml`. To release a new one:

1. Change `version` in `Cargo.toml`.
2. Run `cargo build`, which also updates `Cargo.lock`.
3. Commit both files and push to `main`.

GitHub Actions then runs the checks, builds the macOS app, and publishes the release.

## Credits

The icon is from [ntfy](https://github.com/binwiederhier/ntfy), under the
[Apache License 2.0](assets/ntfy-LICENSE).
