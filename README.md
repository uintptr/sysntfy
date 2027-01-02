# sysntfy

Small apps for [ntfy](https://ntfy.sh) notifications: in the menu bar on macOS, on the iPhone, and in the
Window Maker dock on Linux. With them come [`ntfy`](#ntfy-command-line), a program for the command line, and
[a server](#server) of our own.

<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/macos-dark.png">
    <img src="assets/screenshots/macos-light.png" width="360" alt="The list of notifications on macOS, with a picture for each topic">
  </picture>
  <img src="assets/screenshots/iphone.png" width="210" alt="The same list on the iPhone">
  <img src="assets/screenshots/iphone-lock-screen.png" width="210" alt="The lock screen of an iPhone, with the pictures of the topics in the notifications">
</p>

These work with ntfy.sh, and with any other ntfy server from version 2.16 on:

- **Delete it once.** A notification that you delete on one device goes away on the others. Without a
  connection, the apps [keep the deletion](#deleting) until the server has it.
- **Quiet hours** for each topic, such as nights and weekends.
- **Several servers**, such as your own and ntfy.sh.

These need [our own server](#server), and **do not work with ntfy.sh**:

- **Notifications on the [iPhone](#iphone)**, which also go away from its lock screen when you delete them on
  another device. With other servers, the iPhone app only shows messages while it is open.
- **A [picture](#pictures) for each topic**, in the lists and in the notifications on the iPhone.
- **Questions** with buttons, or with an answer that you type, also from scripts.

On Linux, the number in the dock counts the unread notifications, and turns red when one of them is urgent:

<p>
  <img src="assets/screenshots/linux.png" width="300" alt="The list of notifications on Linux">
  <img src="assets/screenshots/linux-settings.png" width="300" alt="The settings on Linux, with quiet hours for one topic">
  <img src="assets/screenshots/linux-dock.png" width="144" alt="Two dock tiles: 2 unread in teal, and 3 unread in red">
</p>

## Install

This installs the latest release, or updates to it, on macOS 14 or newer and on Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/uintptr/sysntfy/main/install.sh | sh
```

It puts the app for macOS in `/Applications`, and the one for Linux in `~/.local/bin`, which needs glibc
2.35 or newer. The command line program [`ntfy`](#ntfy-command-line) goes to `~/.local/bin` on both. To install
only that one, for example on a server:

```sh
curl -fsSL https://raw.githubusercontent.com/uintptr/sysntfy/main/install.sh | sh -s -- ntfy
```

To put it in another directory, add `--location`:

```sh
curl -fsSL https://raw.githubusercontent.com/uintptr/sysntfy/main/install.sh | sudo sh -s -- ntfy --location /usr/local/bin
```

To install the app as well, leave out `ntfy`, and on macOS also `sudo`: the installer then asks for your
password itself if it needs it. The app for macOS still goes to `/Applications`, or to
`SYSNTFY_INSTALL_DIR` if you set it.

### From source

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

### iPhone

The app in `ios/` shows notifications, and takes them off the screen when their messages are deleted
on another device, also while the phone is locked. Here, "Nightly backup finished" is deleted on a computer:

<img src="assets/screenshots/iphone-deletion.gif" width="390" alt="A notification disappears from the lock screen of an iPhone">

The short "Messages were read or deleted" is how the phone learns about it. It makes no sound, and does
not light up the screen.

Apple delivers the notifications, but does not get their text: the phone fetches that from your server.
This needs:

- [our own server](src/bin/ntfy-server/README.md),
- a paid Apple developer account, which Xcode is signed in to,
- a bundle ID of your own, in `APP_BUNDLE_ID` in `ios/Config/Base.xcconfig`, and your team ID in a new
  file `ios/Local.xcconfig`, as `DEVELOPMENT_TEAM = ...`,
- an iPhone with iOS 17 or newer, in Developer Mode, connected with a cable.

Then this builds the app, and installs it on the phone:

```sh
ios/install.sh
```

Run it on the Mac itself, because the keychain is locked over SSH. In the app, enter the address of the
server as in its `base-url`, which has to be in lowercase, and without the usual port `:443`.

Buttons and pictures of messages need an `https://` address. In your home network, `http://` also works
with an IP address such as `192.168.1.5`, or a name that ends in `.local`.

## Use

1. Start sysntfy.
2. Right-click its icon to open the settings. Enter your server and topics, and an access token if
   the server needs one.
3. Left-click the icon to see your notifications. The red bubble on macOS, or the number on Linux,
   counts the unread ones.

To follow topics on more than one server, such as your own and ntfy.sh, click "Add Server" in the
settings. Each server has its own topics and access token, which no other server gets. If two servers
have a topic with the same name, each notification also shows its server. On the iPhone, messages from
ntfy.sh and other servers that are not [our own](src/bin/ntfy-server/README.md) only show up when you open the app.

Turn a topic off in the settings to ignore its new messages for a while. The version that is running
is at the bottom of the settings.

The settings are in `~/Library/Application Support/sysntfy/config.json` on a Mac, and in
`~/.config/sysntfy/config.json` on Linux. The format is the same, so you can share one file, for example
in a repository with a link to it on each computer. The apps only read it when they start, so start them
again after it changed elsewhere. It includes the access tokens.

A topic can also have quiet hours: click the moon next to it, and choose the hours and days. Its new
messages then stay hidden until the quiet hours end, unless their priority is high or urgent.

On the iPhone, the red number on the app's icon counts the unread messages, also while the app is
closed. Messages that were deleted on another device are no longer counted once their notification is
taken off the screen, or the app is opened.

On the iPhone, quiet hours do not hide messages, because an app cannot hide notifications: they arrive
without a sound, and do not light up the screen.

A message can ask a question, if it is on [our own server](src/bin/ntfy-server/README.md#questions). Pick an
answer or type one, on the Mac, in the iPhone app, or in the notification on the iPhone. The first
answer counts, and then all your devices show it. The Linux app cannot answer questions yet.

A message that is marked as read in ntfy's web app also counts as read here.

On macOS, the settings and notifications are stored in `~/Library/Application Support/sysntfy`.

### Pictures

On [our own server](src/bin/ntfy-server/README.md#pictures-of-topics), each topic can have a picture, which
the settings show next to its name. To set, change or remove it, right-click it there. On the iPhone, hold it
instead. Any picture works, also a photo: the app makes a small square one from its middle. On Linux, this
needs `zenity` or `kdialog`, which show the window to choose a file.

[`ntfy icon`](#ntfy-command-line) does the same on the command line:

```sh
ntfy icon set builds hammer.png
```

The picture is for everyone who uses the server. All new messages of the topic have it, in the lists on all
devices, and in the notifications on the iPhone in place of the app's icon.

A message can also bring an icon of its own, which then counts instead, and works with any server:

```sh
ntfy send builds "Backup finished" -i https://example.com/disk.png
```

The notification on the iPhone shows it if it is a PNG or JPEG file of at most 1024 by 1024 pixels and 1 MB.

### Deleting

The trash can deletes a notification from this device, and asks the server to delete it from your other
ones: computers and iPhones with sysntfy, and the ntfy apps for Android and the web. ntfy's own app for
iPhone does not support this yet. A computer that is off deletes it later, as long as the server still has
the request, which is 12 hours by default.

On the iPhone, hold the notification and choose "Delete", for example on the lock screen, where this needs
Face ID or the passcode. In the app, hold the message, or swipe it to the left.

If the server cannot be reached, for example while a phone changes from Wi-Fi to the mobile network, the
deletion is tried again a few times, and then whenever the connection to the server works again. This also
works after a restart of the app. On the iPhone, iOS decides when the app may try this in the background, or
it happens when you open the app. A newer update of the message ends this, so that it is not deleted as well.

## ntfy (command line)

`ntfy` sends notifications, asks questions, deletes notifications, shows the ones of a topic as they
arrive, and sets the pictures of topics. The [installer](#install) has it.

<img src="assets/screenshots/ntfy.gif" width="720" alt="A terminal in which ntfy sets a picture, sends a notification, asks a question, and deletes the notification">

To play this in your own terminal, where you can also pause it and copy the commands, use
[asciinema](https://asciinema.org): `asciinema play assets/ntfy.cast`.

```sh
ntfy send builds "tests are green" -t CI
ntfy listen builds --since 1h
```

`ntfy send` prints the ID of the notification. With it, you can delete the notification on all devices:

```sh
id=$(ntfy send builds "Deploying...")
./deploy.sh
ntfy delete builds "$id"
```

`ntfy ask` waits for an answer, and prints it. People answer on the iPhone or in the macOS app. This
needs [our own server](src/bin/ntfy-server/README.md#questions):

```sh
ntfy ask builds "Deploy to production?" --timeout 120 && ./deploy.sh
ntfy ask builds "Which branch?" --choices main,dev,staging
ntfy ask builds "Which disks?" --choices sda,sdb,sdc --multiple
ntfy ask builds "Which branch?" --choices main,dev --text    # Or type another answer
name=$(ntfy ask builds "Name of the release?" --text)
```

Without `--choices` and `--text`, the answers are yes and no. Its exit status says what happened:

| Status | Meaning |
|---|---|
| 0 | The first choice. With `--multiple` or only `--text`: any answer |
| 1 | Another answer |
| 2 | Nobody answered in time, which is 5 minutes without `--timeout`, or the question was deleted |
| 3 | An error |

`ntfy icon` manages the pictures of topics, which messages without an icon get. They are on
[our own server](src/bin/ntfy-server/README.md#pictures-of-topics):

```sh
ntfy icon set builds hammer.png    # PNG or JPEG, at most 1024 by 1024 pixels and 1 MB, best a square one
ntfy icon list                     # The topics that have one, and its address
ntfy icon delete builds
```

`ntfy --help`, and for example `ntfy ask --help`, have all the options.

`ntfy` uses the first server in the settings of the app, with its access token. For another server, or
for a topic to use when none is given, write a file `cli.toml` in the same directory, which is
`~/.config/sysntfy` on Linux and `~/Library/Application Support/sysntfy` on a Mac:

```toml
server = "https://ntfy.example.com"
topic = "builds"
```

If a server from this file needs an access token, put it in the environment variable `NTFY_TOKEN`.

To build the program yourself, `cargo install --path src/bin/ntfy` needs only Rust. For another computer with
Linux, [cross](https://github.com/cross-rs/cross) makes a program that runs on any distribution:

```sh
cross build --release --package ntfy --target aarch64-unknown-linux-musl     # Or x86_64
```

The program replaces a script, `ntfy_send`. With a link of that name to it, it has the same options as the
script.

## Server

The apps and `ntfy` work with any [ntfy](https://ntfy.sh) server, but some features need the one in
`src/bin/ntfy-server/`:

| | ntfy.sh and other ntfy servers | Our own server |
|---|---|---|
| Notifications on macOS and Linux | Yes | Yes |
| Deleting on all devices | Yes, from ntfy 2.16 on | Yes |
| An icon for a single message | Yes | Yes |
| Access tokens | Yes | No, it has no logins |
| Notifications on the iPhone | No, messages only show up in the open app | Yes |
| A picture for each topic (`ntfy icon`) | No | Yes |
| Questions (`ntfy ask`) | No | Yes |

Our server is one program without logins, for a network at home. See
[its documentation](src/bin/ntfy-server/README.md).

## Version

All apps show their version at the bottom of the settings, with the commit that they were built from, such
as `1.0.2 (da859f2)`. If it ends with `-dirty`, there were changes that were not committed. The Linux app
also logs it when it starts.

`ntfy --version` prints it too.

The version is in `Cargo.toml` for all of them. Raise it for every build that someone is going to test. Then
run `cargo build`, which also updates `Cargo.lock`, and commit both files.

## Releases

GitHub checks every push. For a tag with the version in `Cargo.toml`, it also builds the programs, and
makes a draft of a release that only we can see:

```sh
git tag -m "sysntfy 1.0.6" v1.0.6
git push origin v1.0.6
```

GitHub does not have the certificate for macOS. So when the draft is there, run this on a Mac with the
"Developer ID Application" certificate, a login for Apple that `xcrun notarytool store-credentials sysntfy`
saved, and the GitHub program `gh`:

```sh
macos/sign_github.py
```

It makes sure that the programs are the ones that GitHub built, signs them, lets Apple notarize them,
replaces them in the release, and publishes it. From then on, the installer uses this release.

## Credits

The icon is from [ntfy](https://github.com/binwiederhier/ntfy), under the
[Apache License 2.0](assets/ntfy-LICENSE).

The documentation of the server uses [Pico CSS](https://picocss.com), under the
[MIT License](assets/pico-LICENSE), and the fonts
[Space Grotesk](https://github.com/floriankarsten/space-grotesk) and
[Hanken Grotesk](https://github.com/marcologous/hanken-grotesk), under the
SIL Open Font License ([1](assets/space-grotesk-LICENSE), [2](assets/hanken-grotesk-LICENSE)).
