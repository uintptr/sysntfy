//! Application state: connects the stream, the history, the dock tile, and the window.

use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use eframe::egui::{
    CentralPanel, Context, Frame, Key, OpenUrl, Ui, Vec2, ViewportBuilder, ViewportCommand,
    Visuals, X11WindowType, vec2,
};

use crate::{
    actions::{ActionRunner, RequestButton},
    clock,
    config::Config,
    dock::{self, Anchor, Dock, DockEvent, Face},
    history::{ConnectionStatus, HistoryPage, HistoryRequest},
    images::ImageLoader,
    settings::{SettingsForm, SettingsRequest},
    store::{Store, StoredMessage, Unread},
    stream::{self, StreamEvent},
    theme,
};

const WINDOW_SIZE: Vec2 = vec2(440.0, 640.0);
const WINDOW_MARGIN: i8 = 14;
/// Only macOS gets round corners, because other systems may not support transparent windows.
const WINDOW_RADIUS: u8 = if cfg!(target_os = "macos") { 12 } else { 0 };
const HISTORY_SECONDS: i64 = 30 * 24 * 60 * 60;
/// Messages loaded at first, and added by each "Show older messages".
const PAGE_LENGTH: u32 = 100;
/// Clicking the tile also takes the focus away from the window. A click this soon after the
/// window hid itself was meant to close it, not to open it again.
const REOPEN_DELAY: Duration = Duration::from_millis(300);
/// How long to keep asking for the focus after showing the window. Requests are ignored until
/// the X server reports the window as visible.
const FOCUS_ATTEMPTS: Duration = Duration::from_secs(1);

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

/// Files used by the program.
pub struct Paths {
    /// Configuration file.
    pub config: PathBuf,
    /// History database.
    pub database: PathBuf,
}

/// The application, owned by the UI thread.
pub struct App {
    config_path: PathBuf,
    config: Config,
    store: Store,
    dock: Dock,
    dock_events: Receiver<DockEvent>,
    stream: Option<Receiver<StreamEvent>>,
    status: ConnectionStatus,
    unread: Unread,
    messages: Vec<StoredMessage>,
    limit: u32,
    images: ImageLoader,
    actions: ActionRunner,
    form: SettingsForm,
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
        viewport
    }
}

/// Create a callback that makes egui call [`eframe::App::logic`] from any thread.
fn waker(ctx: &Context) -> impl Fn() + Send + 'static {
    let ctx = ctx.clone();
    move || ctx.request_repaint()
}

fn log_failure<E>(result: Result<(), E>)
where
    E: std::fmt::Display,
{
    if let Err(error) = result {
        tracing::error!("{error}");
    }
}

impl App {
    /// Load the configuration and history, and start the background threads.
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
        let config = Config::load(&paths.config)
            .with_context(|| format!("loading {}", paths.config.display()))?;
        let open_store = || {
            Store::open(&paths.database)
                .with_context(|| format!("opening {}", paths.database.display()))
        };
        let store = open_store()?;
        let images = ImageLoader::spawn(open_store()?, waker(ctx))?;

        let (dock_sender, dock_events) = mpsc::channel();
        let wake = waker(ctx);
        let dock = Dock::spawn(move |event| {
            if dock_sender.send(event).is_ok() {
                wake();
            }
        })
        .context("creating the dock tile")?;

        // Clicking the text of a message should mark it as read, not select the text.
        ctx.all_styles_mut(|style| style.interaction.selectable_labels = false);
        theme::apply(ctx);

        let mut app = Self {
            config_path: paths.config,
            form: SettingsForm::new(&config),
            config,
            store,
            dock,
            dock_events,
            stream: None,
            status: ConnectionStatus::NoTopics,
            unread: Unread::default(),
            messages: Vec::new(),
            limit: PAGE_LENGTH,
            images,
            actions: ActionRunner::new(),
            page: Page::History,
            window: WindowState::Hidden { since: None },
            quitting: false,
        };
        app.subscribe(ctx)?;
        app.refresh();
        Ok(app)
    }

    /// Replace the subscription. Dropping the old receiver ends the old thread.
    fn subscribe(&mut self, ctx: &Context) -> Result<()> {
        if self.config.topics.is_empty() {
            self.stream = None;
            self.status = ConnectionStatus::NoTopics;
            return Ok(());
        }
        let since = self.store.latest_id()?;
        self.stream = Some(stream::subscribe(self.config.clone(), since, waker(ctx))?);
        self.status = ConnectionStatus::Connecting;
        Ok(())
    }

    /// Drop expired messages, then bring the tile and the visible list up to date.
    fn refresh(&mut self) {
        log_failure(
            self.store
                .prune(clock::now().saturating_sub(HISTORY_SECONDS)),
        );
        match self.store.unread() {
            Ok(unread) => self.unread = unread,
            Err(error) => tracing::error!("{error}"),
        }
        if matches!(self.window, WindowState::Visible { .. }) {
            match self.store.recent(self.limit) {
                Ok(messages) => self.messages = messages,
                Err(error) => tracing::error!("{error}"),
            }
        }
        log_failure(self.dock.show(Face {
            unread: self.unread.count,
            urgent: self.unread.urgent,
            online: self.status == ConnectionStatus::Online,
        }));
    }

    fn show_window(&mut self, ctx: &Context, page: Page, anchor: Anchor) {
        self.page = page;
        self.limit = PAGE_LENGTH;
        self.window = WindowState::Visible {
            since: Instant::now(),
            focused: false,
        };
        self.refresh();
        let origin = anchor.popover_origin(WINDOW_SIZE, dock::screen_units_per_point(ctx));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(origin));
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    }

    fn hide_window(&mut self, ctx: &Context) {
        self.window = WindowState::Hidden {
            since: Some(Instant::now()),
        };
        self.messages = Vec::new();
        self.images.clear();
        self.actions.forget_deletions();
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

    fn handle_stream(&mut self) {
        let Some(stream) = &self.stream else { return };
        let mut changed = false;
        for event in stream.try_iter() {
            changed = true;
            match event {
                StreamEvent::Online => self.status = ConnectionStatus::Online,
                StreamEvent::Offline(reason) => self.status = ConnectionStatus::Offline(reason),
                StreamEvent::Message(message) if self.config.ignores(&message.topic) => {
                    log_failure(self.store.discard(&message));
                }
                StreamEvent::Message(message) => log_failure(self.store.insert(&message)),
            }
        }
        if changed {
            self.refresh();
        }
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
        let read = match request {
            HistoryRequest::MarkRead(id) => self.store.mark_read(id),
            HistoryRequest::MarkAllRead => self.store.mark_all_read(),
            HistoryRequest::Delete(id) => {
                let mut messages = self.messages.iter().map(|stored| &stored.message);
                if let Some(message) = messages.find(|message| message.id == id) {
                    self.actions.delete(&self.config, message, waker(ctx));
                }
                self.store.delete(id)
            }
            HistoryRequest::OpenUrl { id, url } => {
                ctx.open_url(OpenUrl::new_tab(url));
                self.store.mark_read(id)
            }
            HistoryRequest::Copy { id, text } => {
                ctx.copy_text(text);
                self.store.mark_read(id)
            }
            HistoryRequest::Send { id, index, action } => {
                let key = (id.clone(), RequestButton::Answer(index));
                self.actions.run(key, action, waker(ctx));
                self.store.mark_read(id)
            }
            HistoryRequest::ShowOlder => {
                self.limit = self.limit.saturating_add(PAGE_LENGTH);
                Ok(())
            }
            HistoryRequest::OpenSettings => {
                self.page = Page::Settings;
                Ok(())
            }
        };
        log_failure(read);
        self.refresh();
    }

    fn handle_settings(&mut self, ctx: &Context, request: SettingsRequest) {
        match request {
            SettingsRequest::Save(config) => {
                if let Err(error) = config.save(&self.config_path) {
                    self.form.set_error(error.to_string());
                    return;
                }
                self.config = config;
                if let Err(error) = self.subscribe(ctx) {
                    self.form.set_error(error.to_string());
                    return;
                }
                self.page = Page::History;
                self.refresh();
            }
            SettingsRequest::Cancel => self.hide_window(ctx),
            SettingsRequest::Quit => {
                self.quit(ctx);
                return;
            }
        }
        self.form = SettingsForm::new(&self.config);
    }

    /// Obtain the focus for a new window, hide it on Escape, and hide the history when the user clicks elsewhere.
    ///
    /// The settings stay open so that a token can be copied from another window.
    fn track_focus(&mut self, ctx: &Context) {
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
        if escape || (lost_focus && self.page == Page::History) {
            self.hide_window(ctx);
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
        self.actions.poll();
        self.handle_stream();
        self.handle_dock(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let WindowState::Hidden { since } = self.window {
            // eframe shows every window after its first frame, even one created hidden.
            // Hide it once only: each command schedules a frame, so repeating it would loop.
            if since.is_none() {
                self.hide_window(&ctx);
            }
            return;
        }
        self.track_focus(&ctx);
        self.images.poll(&ctx);
        let frame = Frame::central_panel(ui.style())
            .inner_margin(WINDOW_MARGIN)
            .corner_radius(WINDOW_RADIUS);
        CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| match self.page {
                Page::History => {
                    let page = HistoryPage {
                        messages: &self.messages,
                        unread: self.unread.count,
                        has_older: self.messages.len() >= self.limit as usize,
                        status: &self.status,
                        images: &mut self.images,
                        actions: &self.actions,
                    };
                    if let Some(request) = page.show(ui) {
                        self.handle_history(&ctx, request);
                    }
                }
                Page::Settings => {
                    if let Some(request) = self.form.show(ui) {
                        self.handle_settings(&ctx, request);
                    }
                }
            });
    }
}
