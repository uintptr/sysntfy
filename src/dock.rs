//! Window Maker dock tile, speaking the X11 protocol directly.
//!
//! A "dockapp" is a window that starts in the withdrawn state and names a second window as its
//! icon. Window Maker then swallows that icon window into a dock tile.

use std::{
    env, io,
    os::unix::ffi::OsStrExt,
    sync::{Arc, Mutex, PoisonError},
    thread,
};

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};
use thiserror::Error;
use x11rb::{
    COPY_DEPTH_FROM_PARENT,
    connection::Connection,
    errors::{ConnectError, ConnectionError, ParseError, ReplyError, ReplyOrIdError},
    image::{Image, PixelLayout},
    protocol::{
        Event,
        randr::ConnectionExt as _,
        xproto::{
            AtomEnum, ButtonPressEvent, ConnectionExt as _, CreateGCAux, CreateWindowAux,
            EventMask, Gcontext, PropMode, Window, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

use crate::face::{FACE_SIZE, Face};

const LEFT_BUTTON: u8 = 1;
const RIGHT_BUTTON: u8 = 3;

/// Bits of the `WM_HINTS` flags field, from the ICCCM.
const STATE_HINT: u32 = 1 << 1;
const ICON_WINDOW_HINT: u32 = 1 << 3;
const WINDOW_GROUP_HINT: u32 = 1 << 6;
const WITHDRAWN_STATE: u32 = 0;

/// Reasons the dock tile can fail.
#[derive(Debug, Error)]
pub enum DockError {
    /// There is no usable X server.
    #[error("cannot connect to the X server: {0}")]
    Connect(#[from] ConnectError),
    /// The connection to the X server broke.
    #[error("lost the X server: {0}")]
    Connection(#[from] ConnectionError),
    /// The X server refused a request.
    #[error("X server error: {0}")]
    Reply(#[from] ReplyError),
    /// The X server refused to create a window.
    #[error("X server error: {0}")]
    ReplyOrId(#[from] ReplyOrIdError),
    /// The screen uses an unsupported pixel format.
    #[error("unsupported screen format: {0}")]
    Parse(#[from] ParseError),
    /// The screen has no true-color visual.
    #[error("the default X visual is missing")]
    MissingVisual,
    /// The event thread could not be started, or the program path is unknown.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// What the user did with the tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DockEvent {
    /// Left click: show or hide the history.
    History(Anchor),
    /// Right click: show or hide the settings.
    Settings(Anchor),
    /// The tile is gone, for example because Window Maker killed it.
    Closed,
}

/// Where the tile is on screen, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    tile: Rect,
    monitor: Rect,
}

impl Anchor {
    /// Choose the top-left corner of a window next to the tile, inside the same monitor.
    ///
    /// # Arguments
    ///
    /// * `size` - Size of the window in egui points
    /// * `scale` - Physical pixels per point
    ///
    /// # Returns
    ///
    /// The corner in egui points
    pub fn popover_origin(&self, size: Vec2, scale: f32) -> Pos2 {
        let (width, height) = (size.x * scale, size.y * scale);
        let x = if self.tile.center().x < self.monitor.center().x {
            self.tile.right()
        } else {
            self.tile.left() - width
        };
        // `f32::clamp` panics if the window is taller than the monitor; `min` then `max` does not.
        let y = self
            .tile
            .top()
            .min(self.monitor.bottom() - height)
            .max(self.monitor.top());
        pos2(x / scale, y / scale)
    }
}

/// State shared by the UI thread and the X event thread.
struct Tile {
    connection: RustConnection,
    root: Window,
    window: Window,
    context: Gcontext,
    depth: u8,
    layout: PixelLayout,
    face: Mutex<Face>,
}

impl Tile {
    fn paint(&self, face: Face) -> Result<(), DockError> {
        let mut image =
            Image::allocate_native(FACE_SIZE, FACE_SIZE, self.depth, self.connection.setup())?;
        for (x, y, (red, green, blue)) in face.render().pixels() {
            // X11 color components have 16 bits; 255 * 257 is 65535.
            let widen = |component: u8| u16::from(component) * 257;
            let pixel = self.layout.encode((widen(red), widen(green), widen(blue)));
            image.put_pixel(x, y, pixel);
        }
        image.put(&self.connection, self.window, self.context, 0, 0)?;
        self.connection.flush()?;
        Ok(())
    }

    /// Find the monitor under a point, falling back to a zero-sized one at that point.
    fn monitor_at(&self, point: Pos2) -> Result<Rect, DockError> {
        let reply = self
            .connection
            .randr_get_monitors(self.root, true)?
            .reply()?;
        Ok(reply
            .monitors
            .iter()
            .map(|monitor| {
                Rect::from_min_size(
                    pos2(monitor.x.into(), monitor.y.into()),
                    vec2(monitor.width.into(), monitor.height.into()),
                )
            })
            .find(|monitor| monitor.contains(point))
            .unwrap_or_else(|| Rect::from_min_max(point, point)))
    }

    fn anchor(&self, click: &ButtonPressEvent) -> Result<Anchor, DockError> {
        let origin = pos2(
            f32::from(click.root_x) - f32::from(click.event_x),
            f32::from(click.root_y) - f32::from(click.event_y),
        );
        let tile = Rect::from_min_size(origin, Vec2::splat(FACE_SIZE.into()));
        Ok(Anchor {
            tile,
            monitor: self.monitor_at(tile.center())?,
        })
    }

    fn handle_events<F>(&self, on_event: &F) -> Result<(), DockError>
    where
        F: Fn(DockEvent),
    {
        loop {
            match self.connection.wait_for_event()? {
                Event::Expose(expose) if expose.count == 0 => {
                    let face = *self.face.lock().unwrap_or_else(PoisonError::into_inner);
                    self.paint(face)?;
                }
                Event::ButtonPress(click) if click.detail == LEFT_BUTTON => {
                    on_event(DockEvent::History(self.anchor(&click)?));
                }
                Event::ButtonPress(click) if click.detail == RIGHT_BUTTON => {
                    on_event(DockEvent::Settings(self.anchor(&click)?));
                }
                Event::DestroyNotify(_) => return Ok(()),
                Event::Error(error) => tracing::warn!("X error: {error:?}"),
                // X11 has dozens of event types, and the rest are irrelevant here.
                _ => {}
            }
        }
    }
}

/// Tell Window Maker that `window` is a dockapp whose tile shows `icon`.
fn set_dock_properties(
    connection: &RustConnection,
    window: Window,
    icon: Window,
) -> Result<(), DockError> {
    let flags = STATE_HINT | ICON_WINDOW_HINT | WINDOW_GROUP_HINT;
    // Fields: flags, input, state, icon pixmap, icon window, icon x, icon y, icon mask, group.
    let hints = [flags, 0, WITHDRAWN_STATE, 0, icon, 0, 0, 0, window];
    // Window Maker saves this command when the tile is docked, to start it at the next login.
    let mut command = env::current_exe()?.as_os_str().as_bytes().to_vec();
    command.push(0);
    for target in [window, icon] {
        for (property, value) in [
            (AtomEnum::WM_NAME, b"sysntfy".as_slice()),
            (AtomEnum::WM_CLASS, b"sysntfy\0DockApp\0"),
            (AtomEnum::WM_COMMAND, &command),
        ] {
            connection.change_property8(
                PropMode::REPLACE,
                target,
                property,
                AtomEnum::STRING,
                value,
            )?;
        }
    }
    connection.change_property32(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_HINTS,
        AtomEnum::WM_HINTS,
        &hints,
    )?;
    Ok(())
}

fn create_tile() -> Result<Tile, DockError> {
    let (connection, screen_number) = x11rb::connect(None)?;
    let screen = connection
        .setup()
        .roots
        .get(screen_number)
        .ok_or(DockError::MissingVisual)?;
    let (root, root_visual, depth) = (screen.root, screen.root_visual, screen.root_depth);
    let visual = screen
        .allowed_depths
        .iter()
        .flat_map(|allowed| &allowed.visuals)
        .find(|visual| visual.visual_id == root_visual)
        .ok_or(DockError::MissingVisual)?;
    let layout = PixelLayout::from_visual_type(*visual)?;

    let window = connection.generate_id()?;
    let icon = connection.generate_id()?;
    let attributes = CreateWindowAux::new()
        .event_mask(EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::STRUCTURE_NOTIFY);
    for (id, parent) in [(window, root), (icon, window)] {
        connection
            .create_window(
                COPY_DEPTH_FROM_PARENT,
                id,
                parent,
                0,
                0,
                FACE_SIZE,
                FACE_SIZE,
                0,
                WindowClass::INPUT_OUTPUT,
                root_visual,
                &attributes,
            )?
            .check()?;
    }
    set_dock_properties(&connection, window, icon)?;
    let context = connection.generate_id()?;
    connection.create_gc(context, icon, &CreateGCAux::new())?;
    connection.map_window(window)?;
    connection.flush()?;

    Ok(Tile {
        connection,
        root,
        window: icon,
        context,
        depth,
        layout,
        face: Mutex::default(),
    })
}

/// Handle to the dock tile.
pub struct Dock {
    // `Arc` is a thread-safe reference count: both threads keep the tile alive.
    tile: Arc<Tile>,
}

impl Dock {
    /// Create the tile and start handling its events on a background thread.
    ///
    /// # Arguments
    ///
    /// * `on_event` - Called on the background thread for every click
    ///
    /// # Errors
    ///
    /// Returns `DockError` if the X server is unavailable or refuses the tile.
    pub fn spawn<F>(on_event: F) -> Result<Self, DockError>
    where
        F: Fn(DockEvent) + Send + 'static,
    {
        let tile = Arc::new(create_tile()?);
        let event_tile = Arc::clone(&tile);
        thread::Builder::new()
            .name("dock-events".to_owned())
            .spawn(move || {
                if let Err(error) = event_tile.handle_events(&on_event) {
                    tracing::error!("dock tile: {error}");
                }
                on_event(DockEvent::Closed);
            })?;
        Ok(Self { tile })
    }

    /// Change what the tile shows. Nothing is redrawn if the face is unchanged.
    ///
    /// # Errors
    ///
    /// Returns `DockError` if the X server cannot be reached.
    pub fn show(&self, face: Face) -> Result<(), DockError> {
        let mut current = self
            .tile
            .face
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *current == face {
            return Ok(());
        }
        *current = face;
        self.tile.paint(face)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POPOVER: Vec2 = vec2(400.0, 600.0);

    fn anchor(tile_x: f32, tile_y: f32) -> Anchor {
        Anchor {
            tile: Rect::from_min_size(pos2(tile_x, tile_y), Vec2::splat(56.0)),
            monitor: Rect::from_min_size(pos2(1920.0, 0.0), vec2(1920.0, 1080.0)),
        }
    }

    #[test]
    fn popover_opens_toward_the_middle_of_the_monitor() {
        assert_eq!(
            anchor(1924.0, 100.0).popover_origin(POPOVER, 1.0),
            pos2(1980.0, 100.0)
        );
        assert_eq!(
            anchor(3780.0, 100.0).popover_origin(POPOVER, 1.0),
            pos2(3380.0, 100.0)
        );
    }

    #[test]
    fn popover_accounts_for_the_display_scale() {
        // At 2x, the 400x600 window covers 800x1200 pixels, which is taller than the monitor.
        let origin = anchor(3780.0, 100.0).popover_origin(POPOVER, 2.0);

        assert_eq!(origin, pos2(1490.0, 0.0));
    }

    #[test]
    fn popover_stays_inside_the_monitor() {
        assert_eq!(anchor(1924.0, 1000.0).popover_origin(POPOVER, 1.0).y, 480.0);
        assert_eq!(
            anchor(1924.0, 0.0)
                .popover_origin(vec2(400.0, 2000.0), 1.0)
                .y,
            0.0
        );
    }
}
