//! macOS menu bar icon.

use std::cell::Cell;

use eframe::egui::{Context, Pos2, Rect, Vec2, pos2, vec2};
use objc2_app_kit::{NSEvent, NSScreen};
use objc2_foundation::MainThreadMarker;
use thiserror::Error;
use tray_icon::{
    BadIcon, Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    dpi::{LogicalPosition, LogicalSize},
};

use super::{Anchor, DockEvent};
use crate::face::{FACE_SIZE, Face};

/// Reasons the menu bar icon can fail.
#[derive(Debug, Error)]
pub enum DockError {
    /// The picture was rejected.
    #[error("cannot draw the menu bar icon: {0}")]
    Icon(#[from] BadIcon),
    /// macOS refused the icon.
    #[error("cannot show the menu bar icon: {0}")]
    Tray(#[from] tray_icon::Error),
}

/// Screen units of an [`Anchor`] per egui point.
///
/// `AppKit` already hides the pixel density of each display, so only egui's own zoom remains.
pub fn screen_units_per_point(ctx: &Context) -> f32 {
    ctx.zoom_factor()
}

impl Anchor {
    /// Choose the top-left corner of a window just below the icon, inside the same monitor.
    ///
    /// # Arguments
    ///
    /// * `size` - Size of the window in egui points
    /// * `scale` - Result of [`screen_units_per_point`]
    ///
    /// # Returns
    ///
    /// The corner in egui points
    pub fn popover_origin(&self, size: Vec2, scale: f32) -> Pos2 {
        // `f32::clamp` panics if the window is wider than the monitor; `min` then `max` does not.
        let x = self
            .tile
            .left()
            .min(self.monitor.right() - size.x * scale)
            .max(self.monitor.left());
        pos2(x / scale, self.tile.bottom() / scale)
    }
}

fn to_rect(position: LogicalPosition<f32>, size: LogicalSize<f32>) -> Rect {
    Rect::from_min_size(pos2(position.x, position.y), vec2(size.width, size.height))
}

/// Locate a clicked icon, or return `None` if the mouse is not on any screen.
fn anchor(icon: tray_icon::Rect) -> Option<Anchor> {
    // AppKit may only be used on the main thread. The marker is a compile-time proof of that.
    let screens = NSScreen::screens(MainThreadMarker::new()?);
    // AppKit measures upward from the bottom of the first screen, but egui downward from its top.
    let top = screens.firstObject()?.frame().size.height;
    let mouse = NSEvent::mouseLocation();
    let mouse = LogicalPosition::new(mouse.x, top - mouse.y).cast();
    screens.iter().find_map(|screen| {
        let frame = screen.frame();
        let (origin, size) = (frame.origin, frame.size);
        let monitor = to_rect(
            LogicalPosition::new(origin.x, top - origin.y - size.height).cast(),
            LogicalSize::new(size.width, size.height).cast(),
        );
        // The icon is measured in pixels of the screen it is on, which can differ between screens.
        let scale = screen.backingScaleFactor();
        monitor.contains(pos2(mouse.x, mouse.y)).then(|| Anchor {
            tile: to_rect(icon.position.to_logical(scale), icon.size.to_logical(scale)),
            monitor,
        })
    })
}

fn draw(face: Face) -> Result<Icon, BadIcon> {
    let pixels = face
        .render()
        .pixels()
        .flat_map(|(_, _, (red, green, blue))| [red, green, blue, u8::MAX])
        .collect();
    Icon::from_rgba(pixels, FACE_SIZE.into(), FACE_SIZE.into())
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
        let face = Face::default();
        Ok(Self {
            icon: TrayIconBuilder::new().with_icon(draw(face)?).build()?,
            face: Cell::new(face),
        })
    }

    /// Change what the icon shows. Nothing is redrawn if the face is unchanged.
    ///
    /// # Errors
    ///
    /// Returns `DockError` if macOS refuses the picture.
    pub fn show(&self, face: Face) -> Result<(), DockError> {
        if self.face.replace(face) != face {
            self.icon.set_icon(Some(draw(face)?))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POPOVER: Vec2 = vec2(400.0, 600.0);

    fn anchor(icon_x: f32) -> Anchor {
        Anchor {
            tile: Rect::from_min_size(pos2(icon_x, 0.0), vec2(30.0, 24.0)),
            monitor: Rect::from_min_size(pos2(-1920.0, 0.0), vec2(1920.0, 1080.0)),
        }
    }

    #[test]
    fn popover_opens_below_the_icon() {
        assert_eq!(
            anchor(-1000.0).popover_origin(POPOVER, 1.0),
            pos2(-1000.0, 24.0)
        );
    }

    #[test]
    fn popover_stays_inside_the_monitor() {
        assert_eq!(anchor(-100.0).popover_origin(POPOVER, 1.0).x, -400.0);
        assert_eq!(
            anchor(-100.0).popover_origin(vec2(2000.0, 600.0), 1.0).x,
            -1920.0
        );
    }

    #[test]
    fn popover_accounts_for_the_zoom() {
        // At 2x, the 400x600 window covers 800x1200 units.
        assert_eq!(
            anchor(-100.0).popover_origin(POPOVER, 2.0),
            pos2(-400.0, 12.0)
        );
    }

    #[test]
    fn every_face_is_a_valid_icon() {
        assert!(draw(Face::default()).is_ok());
    }
}
