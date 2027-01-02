//! A test of a native Window Maker window, drawn with WINGs.
//!
//! It takes the place of `ui` when the program is built with the `wings` feature. It only lists
//! and shows messages: there are no answer buttons, pictures, or settings yet.

mod ffi;
mod toolkit;

use std::{
    cell::RefCell,
    io::{self, PipeWriter, Read, Write},
    os::fd::OwnedFd,
    process,
    rc::Rc,
    sync::mpsc::{self, Receiver},
};

use anyhow::{Context, Result};

use crate::{
    backend::{Config, ConnectionStatus, Paths, Session, StoredMessage},
    dock::{Anchor, Dock, DockEvent, Face},
};

use toolkit::{Button, Label, List, Mark, Screen, Text, Window};

/// Width and height in pixels, without the title bar.
const WINDOW_SIZE: (u32, u32) = (484, 408);
/// The same as [`WINDOW_SIZE`], with room for a title bar of up to 40 pixels.
const OUTER_SIZE: [f32; 2] = [484.0, 448.0];

/// The widgets that change after they are created.
struct Widgets {
    window: Window,
    list: List,
    text: Text,
    status: Label,
    mark_all: Button,
    delete: Button,
}

/// The application, owned by the thread that runs WINGs.
struct App {
    session: Session,
    dock: Dock,
    dock_events: Receiver<DockEvent>,
    widgets: Widgets,
    visible: bool,
    /// Identifier of the selected message.
    selected: Option<String>,
    /// Rows on screen, to redraw the list only when it changes.
    rows: Vec<String>,
}

/// The title as the phone app shows it: after the emoji.
fn title(stored: &StoredMessage) -> String {
    let (emoji, _) = stored.message.split_tags();
    let title = stored.message.title.as_deref().unwrap_or_default();
    [emoji.as_str(), title]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn list_row(config: &Config, stored: &StoredMessage) -> String {
    let message = &stored.message;
    let mark = match (stored.read, message.is_urgent()) {
        (true, _) => Mark::Read,
        (false, false) => Mark::Unread,
        (false, true) => Mark::Urgent,
    };
    let title = title(stored);
    // A message without a title is recognized by its text.
    let shown = if title.is_empty() {
        &message.text
    } else {
        &title
    };
    let topic = config.label(&stored.topic());
    toolkit::row(mark, &topic, &message.age(), shown)
}

fn status_text(status: ConnectionStatus) -> String {
    match status {
        ConnectionStatus::Online => String::new(),
        ConnectionStatus::NoTopics => "No topics yet.".to_owned(),
        ConnectionStatus::Connecting => "Connecting...".to_owned(),
        ConnectionStatus::Offline(reason) => format!("Offline: {reason}"),
    }
}

impl App {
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

    fn show_selected(&self) {
        let messages = self.session.messages();
        let selected = messages
            .iter()
            .find(|stored| Some(&stored.message.id) == self.selected.as_ref());
        self.widgets.delete.set_enabled(selected.is_some());
        let Some(stored) = selected else {
            return self.widgets.text.set("", "", "");
        };
        let message = &stored.message;
        let (_, labels) = message.split_tags();
        let topic = self.session.config().label(&stored.topic());
        let origin = [&[topic.as_str()], labels.as_slice()].concat();
        self.widgets
            .text
            .set(&origin.join(", "), &title(stored), &message.text);
    }

    /// Bring the tile and the window up to date with the session.
    fn refresh(&mut self) {
        self.update_dock();
        if !self.visible {
            return;
        }
        let messages = self.session.messages();
        let config = self.session.config();
        let rows: Vec<_> = messages
            .iter()
            .map(|stored| list_row(config, stored))
            .collect();
        if rows != self.rows {
            let selected = messages
                .iter()
                .position(|stored| Some(&stored.message.id) == self.selected.as_ref());
            self.widgets.list.set(&rows, selected);
            self.rows = rows;
        }
        let has_unread = self.session.unread().count > 0;
        self.widgets.mark_all.set_enabled(has_unread);
        self.widgets.status.set(&status_text(self.session.status()));
    }

    fn hide(&mut self) {
        self.visible = false;
        self.selected = None;
        self.rows.clear();
        self.session.unload_history();
        self.widgets.window.hide();
    }

    fn toggle(&mut self, anchor: Anchor) {
        if self.visible {
            return self.hide();
        }
        self.visible = true;
        self.session.load_history();
        self.refresh();
        self.show_selected();
        // Screen positions are whole pixels that fit in an `i32`.
        #[expect(clippy::cast_possible_truncation)]
        let [x, y] = anchor.popover_origin(OUTER_SIZE).map(|side| side as i32);
        self.widgets.window.show((x, y));
    }

    fn select(&mut self) {
        let row = self.widgets.list.selected();
        let stored = row.and_then(|row| self.session.messages().get(row));
        self.selected = stored.map(|stored| stored.message.id.clone());
        if let Some(id) = &self.selected {
            self.session.mark_read(id);
        }
        self.refresh();
        self.show_selected();
    }

    fn mark_all_read(&mut self) {
        self.session.mark_all_read();
        self.refresh();
    }

    fn delete(&mut self) {
        if let Some(id) = self.selected.take() {
            self.session.delete(id);
        }
        self.refresh();
        self.show_selected();
    }

    /// Collect what the other threads have done.
    fn wake(&mut self) {
        self.session.poll();
        while let Ok(event) = self.dock_events.try_recv() {
            match event {
                DockEvent::History(anchor) => self.toggle(anchor),
                // The settings are not part of this test.
                DockEvent::Settings(_) => {}
                // The main loop of WINGs never returns, and the database is always up to date.
                DockEvent::Closed => process::exit(0),
            }
        }
        self.refresh();
    }
}

fn create_widgets(screen: Screen, app: &Rc<RefCell<Option<App>>>) -> Widgets {
    // `Rc` is a reference count for one thread. Each closure keeps its own reference, and
    // `RefCell` checks at run time that only one of them changes the application at once.
    let on = |action: fn(&mut App)| {
        let app = Rc::clone(app);
        move || {
            if let Some(app) = app.borrow_mut().as_mut() {
                action(app);
            }
        }
    };
    let window = screen.window("Notifications", WINDOW_SIZE);
    window.on_close(on(App::hide));
    let widgets = Widgets {
        window,
        list: window.list((8, 8, 468, 144), on(App::select)),
        text: window.text((8, 162, 468, 176)),
        delete: window.button("Delete", (396, 346, 80, 24), on(App::delete)),
        status: window.label((8, 376, 340, 24)),
        mark_all: window.button("Mark all read", (356, 376, 120, 24), on(App::mark_all_read)),
    };
    window.realize();
    widgets
}

/// Wake the thread that runs WINGs, which watches the other end of the pipe.
fn ring(mut bell: &PipeWriter) {
    if let Err(error) = bell.write_all(&[0]) {
        tracing::error!("cannot wake the window: {error}");
    }
}

/// Show the dock tile and the window until the tile is closed.
///
/// # Arguments
///
/// * `paths` - Files to use
///
/// # Errors
///
/// Returns an error if the files, the dock tile, or the X server are unusable.
pub fn run(paths: Paths) -> Result<()> {
    let screen = Screen::open("sysntfy").context("cannot connect to the X server")?;
    // WINGs can only wait for file descriptors, so the other threads write to a pipe.
    let (wakes, bell) = io::pipe()?;
    let session_bell = bell.try_clone()?;
    let session = Session::open(paths, move || ring(&session_bell))?;
    let (dock_sender, dock_events) = mpsc::channel();
    let dock = Dock::spawn(move |event| {
        if dock_sender.send(event).is_ok() {
            ring(&bell);
        }
    })
    .context("creating the dock tile")?;

    let app = Rc::new(RefCell::new(None));
    let widgets = create_widgets(screen, &app);
    let new = App {
        session,
        dock,
        dock_events,
        widgets,
        visible: false,
        selected: None,
        rows: Vec::new(),
    };
    new.update_dock();
    *app.borrow_mut() = Some(new);

    let watched = OwnedFd::from(wakes.try_clone()?);
    toolkit::on_readable(watched, move || {
        // Several wake-ups at once need only one look at the session.
        if let Err(error) = (&wakes).read(&mut [0; 64]) {
            tracing::error!("cannot read wake-ups: {error}");
        }
        if let Some(app) = app.borrow_mut().as_mut() {
            app.wake();
        }
    });
    screen.run()
}
