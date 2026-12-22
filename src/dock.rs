//! The dock tile: a Window Maker dockapp on Linux, and a menu bar icon on macOS.

#[cfg(target_os = "macos")]
mod menu_bar;
#[cfg(target_os = "linux")]
mod window_maker;

use eframe::egui::Rect;

// Both modules offer the same names, so the rest of the program does not care which one it gets.
#[cfg(target_os = "macos")]
pub use menu_bar::{Dock, screen_units_per_point};
#[cfg(target_os = "linux")]
pub use window_maker::{Dock, screen_units_per_point};

/// What the user did with the tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DockEvent {
    /// Left click: show or hide the history.
    History(Anchor),
    /// Right click: show or hide the settings.
    Settings(Anchor),
    /// The tile is gone, for example because Window Maker killed it.
    #[cfg(target_os = "linux")]
    Closed,
}

/// Where the tile is on screen: in physical pixels on Linux, and in `AppKit` points on macOS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    tile: Rect,
    monitor: Rect,
}
