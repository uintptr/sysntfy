# Agent Guidelines for Swift Code Quality

These rules apply to the macOS app in `macos/`. The rules in `CLAUDE_RUST.md`, such as the ban on
`async`, are for Rust code only. Its general principles hold here too: no code beyond what the
problem needs, no secrets in code or logs, and tests for new behavior.

## Structure

- `SysntfyCore` is everything the app does, without its user interface. It must not import SwiftUI
  or AppKit.
- `sysntfy` is the user interface. It only talks to a `Session`, never to the database or network.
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
- [ ] `swift format lint --strict --recursive macos` reports nothing
