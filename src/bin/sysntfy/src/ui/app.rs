//! The popover window: connects the session, the dock tile, and the pages.

use std::{
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use eframe::egui::{
    CentralPanel, Context, Frame, Key, OpenUrl, Ui, ViewportBuilder, ViewportCommand, Visuals,
    X11WindowType,
};
#[cfg(target_os = "linux")]
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

use crate::{
    backend::{ConnectionStatus, Paths, Session},
    dock::{Anchor, Dock, DockEvent, Face},
};

use super::{
    file_dialog::PictureDialog,
    history::{self, HistoryRequest},
    settings::{Pictures, SettingsForm, SettingsRequest},
    textures::Textures,
    theme,
};

/// Width and height in egui points.
const WINDOW_SIZE: [f32; 2] = [440.0, 640.0];
const WINDOW_MARGIN: i8 = 14;
/// Only macOS gets round corners, because other systems may not support transparent windows.
const WINDOW_RADIUS: u8 = if cfg!(target_os = "macos") { 12 } else { 0 };
/// Clicking the tile also takes the focus away from the window. A click this soon after the
/// window hid itself was meant to close it, not to open it again.
const REOPEN_DELAY: Duration = Duration::from_millis(300);
/// How long to keep asking for the focus after showing the window. Requests are ignored until
/// the X server reports the window as visible.
const FOCUS_ATTEMPTS: Duration = Duration::from_secs(1);
/// How often to check whether the window manager is done with the keyboard. If it then gives the
/// focus to another window, nothing else reports that.
const GRAB_CHECK_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    History,
    Settings,
}

/// Visibility of the popover window.
#[derive(Debug, Clone, Copy)]
enum WindowState {
    /// `since` is `None` at startup, until the first frame has hidden the window.
    Hidden { since: Option<Instant> },
    /// `focused` becomes true once the window manager has given it the focus.
    Visible { since: Instant, focused: bool },
}

/// The application, owned by the UI thread.
pub struct App {
    session: Session,
    dock: Dock,
    dock_events: Receiver<DockEvent>,
    textures: Textures,
    form: SettingsForm,
    picture_dialog: PictureDialog,
    page: Page,
    window: WindowState,
    quitting: bool,
}

/// Describe the popover window.
pub fn viewport() -> ViewportBuilder {
    let viewport = ViewportBuilder::default()
        .with_title("sysntfy")
        .with_app_id("sysntfy-window")
        .with_inner_size(WINDOW_SIZE)
        .with_resizable(false)
        .with_decorations(false)
        .with_taskbar(false)
        .with_window_type(X11WindowType::Utility)
        .with_visible(false);
    if cfg!(target_os = "macos") {
        // macOS often refuses to bring a menu bar program to the front, which would open the
        // window behind the ones of the active program. Floating windows are above those.
        viewport.with_always_on_top().with_transparent(true)
    } else {
        // Window Maker chooses the position itself, unless the window is created with one. The
        // values do not matter: `show_window` moves the window next to the tile.
        viewport.with_position([0.0, 0.0])
    }
}

/// Whether the window only seems to have lost the focus, because the window manager borrows the
/// keyboard while the user moves the window.
#[cfg(target_os = "linux")]
fn is_keyboard_borrowed(dock: &Dock, frame: &eframe::Frame) -> bool {
    let Ok(RawWindowHandle::Xlib(handle)) = frame.window_handle().map(|handle| handle.as_raw())
    else {
        return false;
    };
    // X11 identifiers have 32 bits, but the C type in the handle has 64.
    u32::try_from(handle.window).is_ok_and(|window| {
        dock.has_focus(window).unwrap_or_else(|error| {
            tracing::error!("{error}");
            false
        })
    })
}

/// macOS does not take the focus away while the user moves a window.
#[cfg(not(target_os = "linux"))]
fn is_keyboard_borrowed(_dock: &Dock, _frame: &eframe::Frame) -> bool {
    false
}

/// Units of an [`Anchor`] per egui point.
fn anchor_units_per_point(ctx: &Context) -> f32 {
    if cfg!(target_os = "macos") {
        // `AppKit` already hides the pixel density of each display, so only egui's zoom remains.
        ctx.zoom_factor()
    } else {
        ctx.pixels_per_point()
    }
}

impl App {
    /// Open the session, and show the dock tile.
    ///
    /// # Arguments
    ///
    /// * `ctx` - egui context, used to wake the UI from other threads
    /// * `paths` - Files to use
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration, database, or dock tile is unusable.
    pub fn new(ctx: &Context, paths: Paths) -> Result<Self> {
        // A repaint makes egui call `logic` below, from any thread and even while hidden.
        let wake = ctx.clone();
        let session = Session::open(paths, move || wake.request_repaint())?;

        let (dock_sender, dock_events) = mpsc::channel();
        let wake = ctx.clone();
        let dock = Dock::spawn(move |event| {
            if dock_sender.send(event).is_ok() {
                wake.request_repaint();
            }
        })
        .context("creating the dock tile")?;

        // Clicking the text of a message should mark it as read, not select the text.
        ctx.all_styles_mut(|style| style.interaction.selectable_labels = false);
        theme::apply(ctx);

        let app = Self {
            textures: Textures::new(&session)?,
            form: SettingsForm::new(session.config()),
            picture_dialog: PictureDialog::new(),
            session,
            dock,
            dock_events,
            page: Page::History,
            window: WindowState::Hidden { since: None },
            quitting: false,
        };
        app.update_dock();
        Ok(app)
    }

    fn update_dock(&self) {
        let unread = self.session.unread();
        let face = Face {
            unread: unread.count,
            urgent: unread.urgent,
            online: self.session.status() == ConnectionStatus::Online,
        };
        if let Err(error) = self.dock.show(face) {
            tracing::error!("{error}");
        }
    }

    fn open_page(&mut self, page: Page) {
        self.page = page;
        if page == Page::Settings {
            self.session.update_topic_icons();
        }
    }

    fn show_window(&mut self, ctx: &Context, page: Page, anchor: Anchor) {
        self.open_page(page);
        self.window = WindowState::Visible {
            since: Instant::now(),
            focused: false,
        };
        self.session.load_history();
        let scale = anchor_units_per_point(ctx);
        let origin = anchor
            .popover_origin(WINDOW_SIZE.map(|side| side * scale))
            .map(|position| position / scale);
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(origin.into()));
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    }

    fn hide_window(&mut self, ctx: &Context) {
        self.window = WindowState::Hidden {
            since: Some(Instant::now()),
        };
        self.session.unload_history();
        self.textures.clear();
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    }

    fn toggle_window(&mut self, ctx: &Context, page: Page, anchor: Anchor) {
        let same_page = self.page == page;
        match self.window {
            WindowState::Visible { .. } if same_page => self.hide_window(ctx),
            WindowState::Hidden { since: Some(since) }
                if same_page && since.elapsed() < REOPEN_DELAY => {}
            WindowState::Visible { .. } | WindowState::Hidden { .. } => {
                self.show_window(ctx, page, anchor);
            }
        }
    }

    fn quit(&mut self, ctx: &Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn handle_dock(&mut self, ctx: &Context) {
        while let Ok(event) = self.dock_events.try_recv() {
            match event {
                DockEvent::History(anchor) => self.toggle_window(ctx, Page::History, anchor),
                DockEvent::Settings(anchor) => self.toggle_window(ctx, Page::Settings, anchor),
                #[cfg(target_os = "linux")]
                DockEvent::Closed => self.quit(ctx),
            }
        }
    }

    fn handle_history(&mut self, ctx: &Context, request: HistoryRequest) {
        match request {
            HistoryRequest::MarkRead(id) => self.session.mark_read(id),
            HistoryRequest::MarkAllRead => self.session.mark_all_read(),
            HistoryRequest::Delete(id) => self.session.delete(id),
            HistoryRequest::OpenUrl { id, url } => {
                ctx.open_url(OpenUrl::new_tab(url));
                self.session.mark_read(id);
            }
            HistoryRequest::Copy { id, text } => {
                ctx.copy_text(text);
                self.session.mark_read(id);
            }
            HistoryRequest::Send { id, index } => self.session.answer(id, index),
            HistoryRequest::ShowOlder => self.session.load_older(),
            HistoryRequest::OpenSettings => self.open_page(Page::Settings),
        }
        self.update_dock();
    }

    fn handle_settings(&mut self, ctx: &Context, request: SettingsRequest) {
        match request {
            SettingsRequest::Save(config) => {
                if let Err(error) = self.session.save_config(config) {
                    self.form.set_error(error.to_string());
                    return;
                }
                self.page = Page::History;
                self.update_dock();
            }
            SettingsRequest::Cancel => self.hide_window(ctx),
            SettingsRequest::ChoosePicture(topic) => {
                let wake = ctx.clone();
                let opened = self
                    .picture_dialog
                    .open(topic, move || wake.request_repaint());
                if let Err(error) = opened {
                    self.form.set_error(error.to_string());
                }
                // What was typed stays.
                return;
            }
            SettingsRequest::RemovePicture(topic) => {
                self.session.change_topic_icon(topic, None);
                return;
            }
            SettingsRequest::Quit => {
                self.quit(ctx);
                return;
            }
        }
        self.form = SettingsForm::new(self.session.config());
    }

    /// Use the picture that the user chose for a topic, and show why one was refused.
    fn handle_pictures(&mut self) {
        if let Some((topic, choice)) = self.picture_dialog.closed() {
            match choice {
                Ok(Some(file)) => self.session.change_topic_icon(topic, Some(file)),
                Ok(None) => {}
                Err(error) => self.form.set_error(error.to_string()),
            }
        }
        if let Some(error) = self.session.take_topic_icon_error() {
            self.form.set_error(error);
        }
    }

    /// Obtain the focus for a new window, hide it on Escape, and hide the history when the user
    /// clicks elsewhere.
    ///
    /// The settings stay open so that a token can be copied from another window.
    fn track_focus(&mut self, ctx: &Context, frame: &eframe::Frame) {
        let WindowState::Visible { since, focused } = &mut self.window else {
            return;
        };
        let (has_focus, escape) = ctx.input(|input| {
            (
                input.viewport().focused == Some(true),
                input.key_pressed(Key::Escape),
            )
        });
        let lost_focus = *focused && !has_focus;
        *focused |= has_focus;
        if !*focused && since.elapsed() < FOCUS_ATTEMPTS {
            // Each viewport command also schedules another frame, which repeats this check.
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        if escape {
            self.hide_window(ctx);
        } else if lost_focus && self.page == Page::History {
            if is_keyboard_borrowed(&self.dock, frame) {
                ctx.request_repaint_after(GRAB_CHECK_INTERVAL);
            } else {
                self.hide_window(ctx);
            }
        }
    }
}

impl eframe::App for App {
    /// What shows behind the round corners: nothing.
    fn clear_color(&self, _visuals: &Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    /// Runs on every wake-up, even while the window is hidden.
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if !self.quitting && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide_window(ctx);
        }
        self.session.poll();
        self.handle_pictures();
        self.update_dock();
        self.handle_dock(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let WindowState::Hidden { since } = self.window {
            // eframe shows every window after its first frame, even one created hidden.
            // Hide it once only: each command schedules a frame, so repeating it would loop.
            if since.is_none() {
                self.hide_window(&ctx);
            }
            return;
        }
        self.track_focus(&ctx, frame);
        self.textures.poll(&ctx);
        let frame = Frame::central_panel(ui.style())
            .inner_margin(WINDOW_MARGIN)
            .corner_radius(WINDOW_RADIUS);
        CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| match self.page {
                Page::History => {
                    let request = history::show(ui, &self.session, &mut self.textures);
                    if let Some(request) = request {
                        self.handle_history(&ctx, request);
                    }
                }
                Page::Settings => {
                    let pictures = Pictures {
                        session: &self.session,
                        textures: &mut self.textures,
                        is_choosing: self.picture_dialog.is_open(),
                    };
                    if let Some(request) = self.form.show(ui, pictures) {
                        self.handle_settings(&ctx, request);
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn window_maker_does_not_choose_the_position() {
        assert!(viewport().position.is_some());
    }
}
