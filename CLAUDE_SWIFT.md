# Agent Guidelines for Swift Code Quality

These rules apply to the macOS app in `macos/` and the iPhone app in `ios/`. The rules in `CLAUDE_RUST.md`, such as the ban on
`async`, are for Rust code only. Its general principles hold here too: no code beyond what the
problem needs, no secrets in code or logs, and tests for new behavior.

## Structure

- `SysntfyCore` is everything the apps do, without their user interface. It must not import SwiftUI,
  AppKit, or UIKit.
- `SysntfyViews` is the part of the user interface that both apps share.
- `sysntfy` is the user interface of the macOS app. It only talks to a `Session`, never to the
  database or network.
- `ios/App` is the same for the iPhone. `ios/NotificationService` gets the text of a notification
  before iOS shows it, and `ios/Shared` is in both. What can be tested belongs in `SysntfyCore`,
  whose tests run on the Mac.
- Never put a team ID, a server address, or a device token in git. `ios/Local.xcconfig` is ignored.
- The Rust and Swift apps follow the same rules for messages, expiry, deletion, and reconnection.
  When one of these rules changes in one app, change it and its test in the other.

## Code

- No third-party packages: use what macOS provides.
- Use Swift 6 language mode, with `async`/`await` and actors. No `DispatchQueue` unless a macOS API
  asks for one, no semaphores, and
  no `@unchecked Sendable` or `nonisolated(unsafe)` without a comment that says why it is safe.
- Never use `!`, `try!`, or `as!` outside of tests, except for a constant that cannot fail.
- Use standard controls, system colors, and system fonts, so that the app follows the user's
  settings.
- Assume the user is a Python expert, but a Swift novice. Explain what a Python developer may not
  recognize.
- Write a doc comment for everything that is used outside of its file.

## Before Committing

- [ ] `swift test --package-path macos` passes, without compiler warnings
- [ ] `swift format lint --strict --recursive macos ios` reports nothing
- [ ] `xcodebuild -project ios/sysntfy.xcodeproj -scheme sysntfy -destination generic/platform=iOS
      -derivedDataPath ios/.build CODE_SIGNING_ALLOWED=NO build` succeeds, without compiler warnings
