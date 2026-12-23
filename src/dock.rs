//! The dock tile: a Window Maker dockapp on Linux, and a menu bar icon on macOS.

// Also built for tests, so that they cover the drawing on every platform.
#[cfg(any(target_os = "linux", test))]
mod lcd;
#[cfg(target_os = "macos")]
mod menu_bar;
#[cfg(target_os = "macos")]
mod menu_bar_icon;
#[cfg(target_os = "linux")]
mod window_maker;

// Both modules offer the same names, so the rest of the program does not care which one it gets.
#[cfg(target_os = "macos")]
pub use menu_bar::Dock;
#[cfg(target_os = "linux")]
pub use window_maker::Dock;

/// Highest count that fits; larger ones are shown as "99+".
const MAX_COUNT: u32 = 99;

/// What the tile shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Face {
    /// Number of unread messages.
    pub unread: u32,
    /// Whether an unread message is urgent.
    pub urgent: bool,
    /// Whether the server is reachable.
    pub online: bool,
}

impl Face {
    fn count_label(self) -> String {
        if self.unread > MAX_COUNT {
            format!("{MAX_COUNT}+")
        } else {
            self.unread.to_string()
        }
    }
}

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

/// A rectangle on screen, measured downward from the top: `top` is less than `bottom`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Area {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Area {
    fn new([left, top]: [f32; 2], [width, height]: [f32; 2]) -> Self {
        Self {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    fn contains(&self, [x, y]: [f32; 2]) -> bool {
        (self.left..=self.right).contains(&x) && (self.top..=self.bottom).contains(&y)
    }
}

/// Where the tile is on screen: in physical pixels on Linux, and in `AppKit` points on macOS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    tile: Area,
    monitor: Area,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn area_contains_its_edges_only() {
        let area = Area::new([-10.0, 5.0], [20.0, 10.0]);

        for inside in [[-10.0, 5.0], [10.0, 15.0], [0.0, 10.0]] {
            assert!(area.contains(inside), "{inside:?}");
        }
        for outside in [[-10.5, 10.0], [10.5, 10.0], [0.0, 4.5], [0.0, 15.5]] {
            assert!(!area.contains(outside), "{outside:?}");
        }
    }

    #[test]
    fn large_counts_are_capped() {
        for (unread, expected) in [(0, "0"), (99, "99"), (100, "99+")] {
            let face = Face {
                unread,
                ..Face::default()
            };
            assert_eq!(face.count_label(), expected);
        }
    }
}
