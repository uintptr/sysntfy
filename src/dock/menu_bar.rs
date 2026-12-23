//! macOS menu bar icon.

use std::cell::Cell;

use objc2_app_kit::{NSEvent, NSScreen};
use objc2_foundation::MainThreadMarker;
use thiserror::Error;
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    dpi::{LogicalPosition, LogicalSize},
};

use super::{Anchor, Area, DockEvent, Face, menu_bar_icon};

/// Reasons the menu bar icon can fail.
#[derive(Debug, Error)]
pub enum DockError {
    /// macOS cannot read the logo.
    #[error("cannot draw the menu bar icon")]
    Logo,
    /// macOS refused the icon.
    #[error("cannot show the menu bar icon: {0}")]
    Tray(#[from] tray_icon::Error),
}

impl Anchor {
    /// Choose the top-left corner of a window just below the icon, inside the same monitor.
    ///
    /// # Arguments
    ///
    /// * `size` - Width and height of the window, in `AppKit` points
    ///
    /// # Returns
    ///
    /// The horizontal and vertical position, in `AppKit` points from the top left
    pub fn popover_origin(&self, [width, _]: [f32; 2]) -> [f32; 2] {
        // `f32::clamp` panics if the window is wider than the monitor; `min` then `max` does not.
        let x = self
            .tile
            .left
            .min(self.monitor.right - width)
            .max(self.monitor.left);
        [x, self.tile.bottom]
    }
}

fn to_area(position: LogicalPosition<f32>, size: LogicalSize<f32>) -> Area {
    Area::new([position.x, position.y], [size.width, size.height])
}

/// Locate a clicked icon, or return `None` if the mouse is not on any screen.
fn anchor(icon: tray_icon::Rect) -> Option<Anchor> {
    // AppKit may only be used on the main thread. The marker is a compile-time proof of that.
    let screens = NSScreen::screens(MainThreadMarker::new()?);
    // AppKit measures upward from the bottom of the first screen, but `Area` downward from its top.
    let top = screens.firstObject()?.frame().size.height;
    let mouse = NSEvent::mouseLocation();
    let mouse: LogicalPosition<f32> = LogicalPosition::new(mouse.x, top - mouse.y).cast();
    screens.iter().find_map(|screen| {
        let frame = screen.frame();
        let (origin, size) = (frame.origin, frame.size);
        let monitor = to_area(
            LogicalPosition::new(origin.x, top - origin.y - size.height).cast(),
            LogicalSize::new(size.width, size.height).cast(),
        );
        // The icon is measured in pixels of the screen it is on, which can differ between screens.
        let scale = screen.backingScaleFactor();
        monitor.contains([mouse.x, mouse.y]).then(|| Anchor {
            tile: to_area(icon.position.to_logical(scale), icon.size.to_logical(scale)),
            monitor,
        })
    })
}

fn tooltip(face: Face) -> String {
    match face {
        Face { online: false, .. } => "ntfy: offline".to_owned(),
        Face { unread: 0, .. } => "ntfy: no unread messages".to_owned(),
        Face { .. } => format!("ntfy: {} unread", face.count_label()),
    }
}

/// Handle to the menu bar icon. Dropping it removes the icon.
pub struct Dock {
    icon: TrayIcon,
    // `Cell` allows changing a value through `&self`, on a single thread only.
    face: Cell<Face>,
}

impl Dock {
    /// Create the icon. Must be called once, on the main thread, while the event loop runs.
    ///
    /// # Arguments
    ///
    /// * `on_event` - Called on the main thread for every click
    ///
    /// # Errors
    ///
    /// Returns `DockError` if macOS refuses the icon.
    pub fn spawn<F>(on_event: F) -> Result<Self, DockError>
    where
        F: Fn(DockEvent) + Send + Sync + 'static,
    {
        TrayIconEvent::set_event_handler(Some(move |event| {
            let TrayIconEvent::Click {
                rect,
                button,
                button_state: MouseButtonState::Down,
                ..
            } = event
            else {
                return;
            };
            let Some(anchor) = anchor(rect) else {
                tracing::warn!("cannot locate the menu bar icon");
                return;
            };
            match button {
                MouseButton::Left => on_event(DockEvent::History(anchor)),
                MouseButton::Right => on_event(DockEvent::Settings(anchor)),
                MouseButton::Middle => {}
            }
        }));
        let dock = Self {
            icon: TrayIconBuilder::new().build()?,
            face: Cell::default(),
        };
        dock.paint(Face::default())?;
        Ok(dock)
    }

    fn paint(&self, face: Face) -> Result<(), DockError> {
        let picture = menu_bar_icon::draw(face).ok_or(DockError::Logo)?;
        if let Some(main_thread) = MainThreadMarker::new()
            && let Some(item) = self.icon.ns_status_item()
            && let Some(button) = item.button(main_thread)
        {
            button.setImage(Some(&picture));
        }
        // This also makes tray-icon resize the area that senses clicks to the new picture.
        self.icon.set_tooltip(Some(tooltip(face)))?;
        Ok(())
    }

    /// Change what the icon shows. Nothing is redrawn if the face is unchanged.
    ///
    /// # Errors
    ///
    /// Returns `DockError` if macOS refuses the picture.
    pub fn show(&self, face: Face) -> Result<(), DockError> {
        if self.face.replace(face) != face {
            self.paint(face)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn popover_origin(icon_x: f32, width: f32) -> [f32; 2] {
        let anchor = Anchor {
            tile: Area::new([icon_x, 0.0], [30.0, 24.0]),
            monitor: Area::new([-1920.0, 0.0], [1920.0, 1080.0]),
        };
        anchor.popover_origin([width, 600.0])
    }

    #[test]
    fn popover_opens_below_the_icon() {
        assert_eq!(popover_origin(-1000.0, 400.0), [-1000.0, 24.0]);
    }

    #[test]
    fn popover_stays_inside_the_monitor() {
        assert_eq!(popover_origin(-100.0, 400.0), [-400.0, 24.0]);
        assert_eq!(popover_origin(-100.0, 2000.0), [-1920.0, 24.0]);
    }

    #[test]
    fn tooltip_describes_the_most_important_state() {
        let face = |unread, online| Face {
            unread,
            urgent: false,
            online,
        };

        assert_eq!(tooltip(face(3, false)), "ntfy: offline");
        assert_eq!(tooltip(face(0, true)), "ntfy: no unread messages");
        assert_eq!(tooltip(face(100, true)), "ntfy: 99+ unread");
    }
}
