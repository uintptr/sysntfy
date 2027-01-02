//! The state of the program and its rules, as seen by a user interface.

use std::{
    collections::HashMap,
    fmt::Display,
    path::PathBuf,
    sync::{Arc, mpsc::Receiver},
    time::Duration,
};

use anyhow::{Context, Result};
use image::RgbaImage;
use jiff::ZonedDateTime;

use super::{
    actions::{ActionRunner, ActionStatus},
    clock,
    config::{Config, Server, ServerId, TopicId},
    deletions::{self, DeletionSender, Occasion, Outcome, Report},
    images::ImageLoader,
    quiet_hours::QuietPeriods,
    store::{Deletion, Store, StoredMessage, Unread, Waiting},
    stream::{self, StreamEvent},
    topic_icons::{IconClient, IconReport, IconUrls},
};

/// Messages older than this are deleted from the history.
pub const HISTORY_DAYS: i64 = 30;
/// Messages loaded at first, and added by each [`Session::load_older`].
const PAGE_LENGTH: u32 = 100;

/// Files used by the program.
pub struct Paths {
    /// Configuration file.
    pub config: PathBuf,
    /// History database.
    pub database: PathBuf,
}

/// State of the connection to a server, or to all of them.
#[derive(Debug, Clone, PartialEq)]
pub enum ConnectionStatus {
    /// Nothing to connect to yet.
    NoTopics,
    /// The first connection attempt is in progress.
    Connecting,
    /// Messages are being received.
    Online,
    /// The connection failed, with the reason.
    Offline(String),
}

/// A subscription to the topics of one server.
struct Connection {
    server: ServerId,
    events: Receiver<StreamEvent>,
    status: ConnectionStatus,
}

/// Receives, stores, and answers messages.
///
/// The slow work happens on background threads. They call the `wake` function given to
/// [`Session::open`] when there is something new, and [`Session::poll`] then collects it.
pub struct Session {
    paths: Paths,
    // `Arc<dyn Fn()>` is a shared pointer to a function that is only known at run time.
    wake: Arc<dyn Fn() + Send + Sync>,
    config: Config,
    store: Store,
    connections: Vec<Connection>,
    unread: Unread,
    messages: Vec<StoredMessage>,
    /// How many messages to load: none while the history is not on screen.
    limit: u32,
    quiet_periods: QuietPeriods,
    actions: ActionRunner,
    deletions: DeletionSender,
    /// The pauses before new attempts to send a deletion, which tests replace.
    pauses: &'static [Duration],
    /// Why a server refused the last deletion, if it did.
    failed_deletion: Option<String>,
    has_waiting_deletions: bool,
    icon_client: IconClient,
    /// Addresses of the pictures of topics, by the address of their server. Only our own server has
    /// them, so others are not in here.
    topic_icons: HashMap<String, IconUrls>,
    /// Why the picture of a topic could not be changed, until the user interface asks.
    topic_icon_error: Option<String>,
    /// The clock, which tests replace.
    now: fn() -> ZonedDateTime,
}

/// Log a failure that the user can do nothing about.
fn logged<T, E>(result: Result<T, E>) -> Option<T>
where
    E: Display,
{
    result.inspect_err(|error| tracing::error!("{error}")).ok()
}

fn open_store(paths: &Paths) -> Result<Store> {
    Store::open(&paths.database).with_context(|| format!("opening {}", paths.database.display()))
}

impl Session {
    /// Load the configuration and the history, and connect to the servers.
    ///
    /// # Arguments
    ///
    /// * `paths` - Files to use
    /// * `wake` - Called from other threads when [`Session::poll`] has something to collect
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration or the database is unusable.
    pub fn open<F>(paths: Paths, wake: F) -> Result<Self>
    where
        F: Fn() + Send + Sync + 'static,
    {
        let config = Config::load(&paths.config)
            .with_context(|| format!("loading {}", paths.config.display()))?;
        let store = open_store(&paths)?;
        let mut session = Self {
            paths,
            wake: Arc::new(wake),
            config,
            store,
            connections: Vec::new(),
            unread: Unread::default(),
            messages: Vec::new(),
            limit: 0,
            quiet_periods: QuietPeriods::new(),
            actions: ActionRunner::new(),
            deletions: DeletionSender::new(),
            pauses: deletions::PAUSES,
            failed_deletion: None,
            has_waiting_deletions: false,
            icon_client: IconClient::new(),
            topic_icons: HashMap::new(),
            topic_icon_error: None,
            now: ZonedDateTime::now,
        };
        session.subscribe()?;
        session.refresh();
        Ok(session)
    }

    // `use<>` says that the returned function does not borrow the session.
    fn waker(&self) -> impl Fn() + Send + use<> {
        let wake = Arc::clone(&self.wake);
        move || wake()
    }

    fn connect(&self, server: &Server) -> Result<Connection> {
        let since = self.store.latest_id(&server.id)?;
        Ok(Connection {
            server: server.id.clone(),
            events: stream::subscribe(server.clone(), since, self.waker())?,
            status: ConnectionStatus::Connecting,
        })
    }

    /// Replace the subscriptions. Dropping an old receiver ends its thread.
    fn subscribe(&mut self) -> Result<()> {
        let servers = self.config.servers.iter();
        self.connections = servers
            .filter(|server| !server.topics.is_empty())
            .map(|server| self.connect(server))
            .collect::<Result<_>>()?;
        Ok(())
    }

    /// Drop expired messages, then bring the unread count and the loaded messages up to date.
    ///
    /// Each connection reports something every minute or two, even if it is only a failure. So
    /// hidden messages show up soon after the quiet hours, without a timer.
    fn refresh(&mut self) {
        let now = (self.now)();
        let cutoff = now
            .timestamp()
            .as_second()
            .saturating_sub(HISTORY_DAYS * clock::DAY);
        logged(self.store.prune(cutoff));
        self.quiet_periods = self.config.quiet_periods(&now);
        if let Some(unread) = logged(self.store.unread(&self.quiet_periods)) {
            self.unread = unread;
        }
        if let Some(messages) = logged(self.store.recent(self.limit, &self.quiet_periods)) {
            self.messages = messages;
        }
        if let Some(deletions) = logged(self.store.deletions(Waiting::Failed)) {
            // Without topics, there is no connection that says when the server can be reached.
            self.has_waiting_deletions = deletions.iter().any(|deletion| {
                let server = self.config.server(&deletion.server);
                server.is_some_and(|server| !server.topics.is_empty())
            });
        }
    }

    /// The Unix time in seconds.
    fn time(&self) -> i64 {
        (self.now)().timestamp().as_second()
    }

    /// Send a deletion, if its server is still in the settings.
    fn send_deletion(&mut self, deletion: Deletion, occasion: Occasion) {
        let wake = self.waker();
        if let Some(server) = self.config.server(&deletion.server) {
            self.deletions.send(server, deletion, occasion, wake);
        }
    }

    /// Send the next deletion that is waiting for a server.
    ///
    /// This is only right after everything has arrived from the server. Otherwise, it could delete a
    /// newer update of a message, which would have made the program forget the deletion.
    fn send_next_deletion(&mut self, server: &ServerId) {
        let next = logged(self.store.deletions(Waiting::All)).and_then(|deletions| {
            deletions
                .into_iter()
                .find(|deletion| deletion.server == *server && !self.deletions.is_sending(deletion))
        });
        if let Some(next) = next {
            self.send_deletion(next, Occasion::CaughtUp);
        }
    }

    /// Process what happened with a deletion.
    fn handle_deletion(&mut self, report: Report) {
        let Report {
            deletion,
            occasion,
            outcome,
        } = report;
        match outcome {
            Outcome::Sent | Outcome::Refused(_) => {
                if let Outcome::Refused(reason) = outcome {
                    self.failed_deletion = Some(reason);
                }
                // If it cannot be forgotten, going on would send it again forever.
                if logged(self.store.forget(&deletion)).is_some() && occasion == Occasion::CaughtUp
                {
                    self.send_next_deletion(&deletion.server);
                }
            }
            Outcome::Unreachable => {
                logged(self.store.mark_failed(&deletion));
                if let Occasion::New {
                    at,
                    pauses: [pause, pauses @ ..],
                } = occasion
                {
                    let wake = self.waker();
                    self.deletions
                        .wait(*pause, deletion, Occasion::New { at, pauses }, wake);
                }
            }
            Outcome::Due => {
                if let Occasion::New { at, .. } = occasion
                    && self.time().saturating_sub(at) >= deletions::RETRY_TIME
                {
                    // It waits for the connection, which first gets what was missed.
                    return;
                }
                // A newer update of the message ends this.
                let waiting = logged(self.store.deletions(Waiting::All)).unwrap_or_default();
                if waiting.contains(&deletion) {
                    self.send_deletion(deletion, occasion);
                }
            }
        }
    }

    /// Process what a server said about the pictures of its topics.
    fn handle_topic_icons(&mut self, address: String, report: IconReport) {
        let icons = match report {
            IconReport::List(icons) => icons,
            IconReport::Changed(topic, url) => {
                let mut icons = self.topic_icons.remove(&address).unwrap_or_default();
                match url {
                    Some(url) => icons.insert(topic.name, url),
                    None => icons.remove(&topic.name),
                };
                Some(icons)
            }
            IconReport::Failed(topic, reason) => {
                let error = format!("The picture of {} was not changed: {reason}", topic.name);
                self.topic_icon_error = Some(error);
                return;
            }
        };
        logged(self.store.save_topic_icons(&address, icons.as_ref()));
        match icons {
            Some(icons) => self.topic_icons.insert(address, icons),
            None => self.topic_icons.remove(&address),
        };
    }

    fn loaded(&self, id: &str) -> Option<&StoredMessage> {
        self.messages.iter().find(|stored| stored.message.id == id)
    }

    /// Collect what the background threads have done. Call it after every wake-up.
    pub fn poll(&mut self) {
        self.actions.poll();
        let mut changed = false;
        let mut caught_up = Vec::new();
        for connection in &mut self.connections {
            let server = &connection.server;
            for event in connection.events.try_iter() {
                changed = true;
                match event {
                    StreamEvent::Online => connection.status = ConnectionStatus::Online,
                    StreamEvent::CaughtUp => {
                        connection.status = ConnectionStatus::Online;
                        caught_up.push(server.clone());
                    }
                    StreamEvent::Offline(reason) => {
                        connection.status = ConnectionStatus::Offline(reason);
                    }
                    StreamEvent::Message(message) => {
                        let settings = self.config.server(server);
                        let is_ignored = settings.is_some_and(|it| it.ignores(&message.topic));
                        logged(if is_ignored {
                            self.store.discard(server, &message)
                        } else {
                            self.store.insert(server, &message)
                        });
                    }
                    StreamEvent::Deletion(deletion) => {
                        logged(self.store.apply_deletion(server, &deletion));
                    }
                    StreamEvent::Reading(reading) => {
                        logged(self.store.apply_reading(server, &reading));
                    }
                }
            }
        }
        // After the messages, because a newer update ends a deletion.
        while let Some(report) = self.deletions.next_report() {
            self.handle_deletion(report);
            changed = true;
        }
        for server in caught_up {
            self.send_next_deletion(&server);
        }
        while let Some((address, report)) = self.icon_client.next_report() {
            self.handle_topic_icons(address, report);
        }
        if changed {
            self.refresh();
        }
    }

    /// The configuration in use.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Save a new configuration, and reconnect with it.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be written, which leaves the old configuration in use,
    /// or if the connection cannot be started.
    pub fn save_config(&mut self, config: Config) -> Result<()> {
        config.save(&self.paths.config)?;
        self.config = config;
        self.refresh();
        self.subscribe()
    }

    /// State of the connection to the server, or the worst one if there are several. If that is a
    /// failure, its reason then starts with the name of the server.
    pub fn status(&self) -> ConnectionStatus {
        let mut status = ConnectionStatus::NoTopics;
        for connection in &self.connections {
            match &connection.status {
                ConnectionStatus::Offline(reason) => {
                    let server = self.config.server(&connection.server);
                    return ConnectionStatus::Offline(match server {
                        Some(server) if self.connections.len() > 1 => {
                            format!("{}: {reason}", server.name())
                        }
                        Some(_) | None => reason.clone(),
                    });
                }
                ConnectionStatus::Connecting => status = ConnectionStatus::Connecting,
                ConnectionStatus::Online if status == ConnectionStatus::NoTopics => {
                    status = ConnectionStatus::Online;
                }
                ConnectionStatus::Online | ConnectionStatus::NoTopics => {}
            }
        }
        status
    }

    /// Summary of the unread messages, including ones that are not loaded.
    pub fn unread(&self) -> Unread {
        self.unread
    }

    /// The loaded messages, newest first.
    pub fn messages(&self) -> &[StoredMessage] {
        &self.messages
    }

    /// The quiet hours in progress, by topic.
    ///
    /// The messages that they hide are not in [`Session::unread`] or [`Session::messages`].
    pub fn quiet_periods(&self) -> &QuietPeriods {
        &self.quiet_periods
    }

    /// Whether [`Session::load_older`] may find more messages.
    pub fn has_older(&self) -> bool {
        self.messages.len() >= self.limit as usize
    }

    /// Load the newest messages, and keep them up to date until [`Session::unload_history`].
    pub fn load_history(&mut self) {
        self.limit = PAGE_LENGTH;
        self.refresh();
    }

    /// Load more messages.
    pub fn load_older(&mut self) {
        self.limit = self.limit.saturating_add(PAGE_LENGTH);
        self.refresh();
    }

    /// Free the loaded messages, and forget the refused deletion that the user has now seen.
    pub fn unload_history(&mut self) {
        self.limit = 0;
        self.messages = Vec::new();
        self.failed_deletion = None;
    }

    /// Mark one message as read.
    pub fn mark_read<S>(&mut self, id: S)
    where
        S: AsRef<str>,
    {
        logged(self.store.mark_read(id));
        self.refresh();
    }

    /// Mark every message as read, except hidden ones, which the user has not seen yet.
    pub fn mark_all_read(&mut self) {
        logged(self.store.mark_all_read(&self.quiet_periods));
        self.refresh();
    }

    /// Delete a loaded message here at once, and on the user's other devices in the background.
    ///
    /// This includes the other updates of the message, because the server deletes them together. If
    /// the server cannot be reached, it gets this later, even after a restart. If it is not in the
    /// settings anymore, the message is only deleted here.
    pub fn delete<S>(&mut self, id: S)
    where
        S: AsRef<str>,
    {
        let Some(StoredMessage {
            message, server, ..
        }) = self.loaded(id.as_ref()).cloned()
        else {
            return;
        };
        self.failed_deletion = None;
        if self.config.server(&server).is_some() {
            let deletion = Deletion::new(&server, &message);
            let at = self.time();
            logged(self.store.remember(&deletion, at));
            self.deletions.repeat(&deletion);
            let pauses = self.pauses;
            self.send_deletion(deletion, Occasion::New { at, pauses });
        }
        logged(self.store.delete(&server, &message));
        self.refresh();
    }

    /// Why a server refused the last deletion, if it did.
    pub fn failed_deletion(&self) -> Option<&str> {
        self.failed_deletion.as_deref()
    }

    /// Whether a deletion could not be sent yet, because its server cannot be reached.
    pub fn has_waiting_deletions(&self) -> bool {
        self.has_waiting_deletions
    }

    /// Send the request behind a [`MessageButton::Send`] in the background.
    ///
    /// The message then counts as read.
    ///
    /// # Arguments
    ///
    /// * `id` - Identifier of a loaded message
    /// * `index` - Position given by the button
    ///
    /// [`MessageButton::Send`]: super::message::MessageButton::Send
    pub fn answer<S>(&mut self, id: S, index: usize)
    where
        S: AsRef<str>,
    {
        let id = id.as_ref();
        let request = self
            .loaded(id)
            .and_then(|stored| stored.message.request(index));
        if let Some(request) = request.cloned() {
            let key = (id.to_owned(), index);
            let wake = self.waker();
            self.actions.run(key, request, wake);
        }
        self.mark_read(id);
    }

    /// Progress of [`Session::answer`], or `None` if that button was not used.
    pub fn answer_status<S>(&self, id: S, index: usize) -> Option<&ActionStatus>
    where
        S: AsRef<str>,
    {
        let key = (id.as_ref().to_owned(), index);
        self.actions.status(&key)
    }

    /// Bring the pictures of topics up to date: at once with the ones from the last time, and then
    /// in the background with what each server says. Without an answer, they stay as they are.
    pub fn update_topic_icons(&mut self) {
        if let Some(icons) = logged(self.store.topic_icons()) {
            self.topic_icons = icons;
        }
        for server in &self.config.servers {
            if !server.topics.is_empty() {
                self.icon_client.list(server, self.waker());
            }
        }
    }

    /// Whether a server has pictures of topics, which the user can then change.
    pub fn has_topic_icons(&self, server: &ServerId) -> bool {
        self.icons(server).is_some()
    }

    fn icons(&self, server: &ServerId) -> Option<&IconUrls> {
        self.topic_icons.get(&self.config.server(server)?.address)
    }

    /// Address of the picture of a topic, or `None` if it has none.
    pub fn topic_icon(&self, topic: &TopicId) -> Option<&str> {
        self.icons(&topic.server)?
            .get(&topic.name)
            .map(String::as_str)
    }

    /// Change the picture of a topic in the background, for everyone who uses its server.
    ///
    /// # Arguments
    ///
    /// * `topic` - The topic. Nothing happens if its server is not in the settings anymore
    /// * `file` - Any picture, or `None` to delete the one that the topic has
    pub fn change_topic_icon(&mut self, topic: TopicId, file: Option<PathBuf>) {
        let wake = self.waker();
        if let Some(server) = self.config.server(&topic.server) {
            self.icon_client.change(server, topic, file, wake);
        }
    }

    /// Whether the picture of a topic is being changed right now.
    pub fn is_changing_topic_icon(&self, topic: &TopicId) -> bool {
        self.icon_client.is_changing(topic)
    }

    /// Why the picture of a topic could not be changed. This is only returned once.
    pub fn take_topic_icon_error(&mut self) -> Option<String> {
        self.topic_icon_error.take()
    }

    /// Start a thread that downloads the pictures of messages and topics.
    ///
    /// # Arguments
    ///
    /// * `convert` - Turns pixels into what the user interface draws, on that thread
    ///
    /// # Errors
    ///
    /// Returns an error if the database is unusable or the thread cannot be started.
    pub fn image_loader<P, C>(&self, convert: C) -> Result<ImageLoader<P>>
    where
        P: Send + 'static,
        C: Fn(&RgbaImage) -> P + Send + 'static,
    {
        let store = open_store(&self.paths)?;
        Ok(ImageLoader::spawn(store, convert, self.waker())?)
    }
}

#[cfg(test)]
pub mod tests {
    use std::{
        env, fs,
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        process,
        sync::mpsc,
        thread::{self, JoinHandle},
    };

    use jiff::{civil, tz::TimeZone};

    use super::*;
    use crate::backend::{
        config::{
            Topic,
            tests::{config, line, server},
        },
        message::{Action, HttpAction, Message, tests::sample},
        quiet_hours::{QuietHours, tests::nights},
        topic_icons::tests::serve as serve_icons,
    };

    /// A time on a Thursday morning, when [`nights`] end at 9:00.
    fn morning(hour: i8, minute: i8) -> ZonedDateTime {
        let time = civil::date(2026, 12, 24).at(hour, minute, 0, 0);
        time.to_zoned_datetime(TimeZone::UTC).unwrap()
    }

    /// Open a session without topics, whose history is in memory. It never connects by itself.
    fn session() -> (Session, Receiver<()>) {
        let (sender, wakes) = mpsc::channel();
        let paths = Paths {
            config: "/nonexistent/config.json".into(),
            database: ":memory:".into(),
        };
        // Sending fails once a test is over, which does not matter.
        let wake = move || {
            let _ = sender.send(());
        };
        (Session::open(paths, wake).unwrap(), wakes)
    }

    /// Open a session that knows the pictures of its first server, without connecting to it.
    ///
    /// # Arguments
    ///
    /// * `config` - Its settings
    /// * `icons` - Topics and the addresses of their pictures
    pub fn session_with_icons<const N: usize>(config: Config, icons: [(&str, &str); N]) -> Session {
        let (mut session, _wakes) = session();
        let address = config.servers.first().unwrap().address.clone();
        let icons = icons.map(|(topic, url)| (topic.to_owned(), url.to_owned()));
        session.config = config;
        session.topic_icons = [(address, icons.into())].into();
        session
    }

    /// A connection that only reports some events, and that is never lost.
    fn connection<const N: usize>(server: ServerId, events: [StreamEvent; N]) -> Connection {
        let (sender, receiver) = mpsc::channel();
        for event in events {
            sender.send(event).unwrap();
        }
        Connection {
            server,
            events: receiver,
            status: ConnectionStatus::Connecting,
        }
    }

    /// Hand events to a session, as if they came from its first server.
    fn receive<const N: usize>(session: &mut Session, events: [StreamEvent; N]) {
        session.connections = vec![connection(ServerId::default(), events)];
        session.poll();
    }

    fn first_server(session: &mut Session) -> &mut Server {
        session.config.servers.first_mut().unwrap()
    }

    fn message(id: &str) -> StreamEvent {
        StreamEvent::Message(Box::new(sample(id, clock::now(), 3)))
    }

    /// Address of a server that refuses connections.
    fn dead_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    }

    /// Start a server that gives each request the next of these replies.
    ///
    /// Returns its address, and a thread that ends with the paths after the last one.
    fn serve(replies: &'static [&'static str]) -> (String, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let paths = thread::spawn(move || {
            let answer = |reply: &&str| {
                let (mut socket, _) = listener.accept().unwrap();
                let lines = BufReader::new(socket.try_clone().unwrap()).lines();
                let head: Vec<String> = lines
                    .map(Result::unwrap)
                    .take_while(|line| !line.is_empty())
                    .collect();
                let end = "Connection: close\r\nContent-Length: 0\r\n\r\n";
                write!(socket, "HTTP/1.1 {reply}\r\n{end}").unwrap();
                let path = head.first().unwrap().split(' ').nth(1);
                path.unwrap().to_owned()
            };
            replies.iter().map(answer).collect()
        });
        (address, paths)
    }

    /// Wait for one thing that happens in the background, and process it.
    fn settle(session: &mut Session, wakes: &Receiver<()>) {
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        session.poll();
    }

    fn ids(session: &Session) -> Vec<&str> {
        let messages = session.messages().iter();
        messages.map(|stored| stored.message.id.as_str()).collect()
    }

    #[test]
    fn messages_are_counted_at_once_and_listed_while_the_history_is_loaded() {
        let (mut session, _wakes) = session();

        receive(&mut session, [StreamEvent::Online, message("a")]);
        assert_eq!(session.status(), ConnectionStatus::Online);
        assert_eq!(session.unread().count, 1);
        assert_eq!(session.messages(), []);

        session.load_history();
        receive(&mut session, [message("b")]);
        assert_eq!(ids(&session), ["b", "a"]);

        session.mark_read("a");
        assert_eq!(session.unread().count, 1);
        session.mark_all_read();
        assert_eq!(session.unread().count, 0);

        session.unload_history();
        assert_eq!(session.messages(), []);
    }

    #[test]
    fn ignored_and_expired_messages_are_dropped() {
        let (mut session, _wakes) = session();
        first_server(&mut session).topics = vec![Topic {
            enabled: false,
            ..line("noisy")
        }];
        session.load_history();
        let noisy = Message {
            topic: "noisy".to_owned(),
            ..sample("noisy", clock::now(), 5)
        };
        let day = |days| clock::now() - days * clock::DAY;
        let old = sample("old", day(HISTORY_DAYS + 1), 5);
        let recent = sample("recent", day(HISTORY_DAYS - 1), 3);

        let events = [noisy, old, recent].map(|message| StreamEvent::Message(Box::new(message)));
        receive(&mut session, events);

        assert_eq!(ids(&session), ["recent"]);
        assert_eq!(session.unread().count, 1);
        assert!(!session.unread().urgent);
    }

    #[test]
    fn hidden_messages_show_up_after_the_quiet_hours() {
        let (mut session, _wakes) = session();
        let work = Topic {
            quiet_hours: nights(),
            ..line("work")
        };
        session.config = Config::new(vec![server(&dead_server(), &[work], "")]).unwrap();
        session.now = || morning(8, 59);
        session.load_history();
        let time = morning(8, 59).timestamp().as_second();
        let work = Message {
            topic: "work".to_owned(),
            ..sample("work", time, 3)
        };

        let events = [work, sample("cron", time, 3)];
        receive(
            &mut session,
            events.map(|message| StreamEvent::Message(Box::new(message))),
        );
        session.mark_all_read();
        let period = session.quiet_periods().values().next().unwrap();
        assert_eq!(period.end, Some(morning(9, 0)));
        assert_eq!(ids(&session), ["cron"]);
        assert_eq!(session.unread().count, 0);

        session.now = || morning(9, 0);
        receive(&mut session, [StreamEvent::Online]);
        assert!(session.quiet_periods().is_empty());
        assert_eq!(ids(&session), ["cron", "work"]);
        assert_eq!(session.unread().count, 1);
    }

    #[test]
    fn older_messages_are_loaded_page_by_page() {
        let (mut session, _wakes) = session();
        for index in 0..=PAGE_LENGTH {
            let message = sample(&index.to_string(), clock::now(), 3);
            let server = ServerId::default();
            session.store.insert(&server, &message).unwrap();
        }

        session.load_history();
        assert_eq!(session.messages().len(), 100);
        assert!(session.has_older());

        session.load_older();
        assert_eq!(session.messages().len(), 101);
        assert!(!session.has_older());
    }

    #[test]
    fn deletion_is_immediate_here_even_if_the_server_is_unreachable() {
        let (mut session, wakes) = session();
        session.config = config(&[&dead_server()]);
        session.load_history();
        receive(&mut session, [message("a"), message("b")]);

        session.delete("a");
        assert_eq!(ids(&session), ["b"]);
        assert_eq!(session.unread().count, 1);
        assert_eq!(session.failed_deletion(), None);

        settle(&mut session, &wakes);
        assert!(session.has_waiting_deletions());
        assert_eq!(session.failed_deletion(), None);
    }

    /// For example, the computer changes to another network.
    #[test]
    fn deletion_is_tried_again_after_a_moment() {
        // A constant exists as long as the program.
        const PAUSES: &[Duration] = &[Duration::from_millis(1), Duration::from_millis(1)];
        let (mut session, wakes) = session();
        session.pauses = PAUSES;
        let (address, requests) = serve(&["502 Bad Gateway", "502 Bad Gateway", "200 OK"]);
        session.config = config(&[&address]);
        session.load_history();
        receive(&mut session, [message("a")]);

        session.delete("a");
        // Three attempts, and the pauses between them.
        for _ in 0..5 {
            settle(&mut session, &wakes);
        }

        assert!(!session.has_waiting_deletions());
        assert_eq!(session.store.deletions(Waiting::All).unwrap(), []);
        assert_eq!(requests.join().unwrap(), ["/cron/a"; 3]);
    }

    /// A session in which a deletion failed, and the pause before the next attempt is over.
    fn session_with_due_deletion() -> (Session, Receiver<()>) {
        const PAUSES: &[Duration] = &[Duration::from_millis(1)];
        let (mut session, wakes) = session();
        session.pauses = PAUSES;
        session.config = config(&[&dead_server()]);
        session.load_history();
        receive(&mut session, [message("a")]);
        session.delete("a");
        settle(&mut session, &wakes);
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        (session, wakes)
    }

    /// A newer message that is an update of "a".
    fn update(id: &str) -> Message {
        Message {
            sequence_id: Some("a".to_owned()),
            ..sample(id, clock::now(), 3)
        }
    }

    /// The computer slept during the pause, and may have missed a newer update.
    #[test]
    fn deletion_waits_for_the_connection_if_the_pause_was_too_long() {
        let (mut session, wakes) = session_with_due_deletion();
        session.now = || ZonedDateTime::now().saturating_add(jiff::Span::new().hours(1));

        session.poll();

        assert!(session.has_waiting_deletions());
        let (address, requests) = serve(&["200 OK"]);
        first_server(&mut session).address = address;
        receive(&mut session, [StreamEvent::CaughtUp]);
        settle(&mut session, &wakes);
        assert!(!session.has_waiting_deletions());
        assert_eq!(requests.join().unwrap(), ["/cron/a"]);
    }

    #[test]
    fn newer_update_that_arrives_at_the_end_of_a_pause_is_not_deleted() {
        let (mut session, _wakes) = session_with_due_deletion();
        let newer = update("b");
        let deletion = Deletion::new(&ServerId::default(), &newer);

        receive(&mut session, [StreamEvent::Message(Box::new(newer))]);

        assert!(!session.deletions.is_sending(&deletion));
        assert!(!session.has_waiting_deletions());
        assert_eq!(ids(&session), ["b"]);
    }

    /// The server may have got the newer update after the deletion of the older one.
    #[test]
    fn newer_update_that_is_deleted_during_a_deletion_is_sent_again() {
        let (mut session, wakes) = session();
        let (address, requests) = serve(&["200 OK", "200 OK"]);
        session.config = config(&[&address]);
        session.load_history();
        receive(&mut session, [message("a")]);
        session.delete("a");
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        // The session does not know yet that the server has the deletion.
        let server = ServerId::default();
        session.store.insert(&server, &update("b")).unwrap();
        session.refresh();

        session.delete("b");
        session.poll();
        settle(&mut session, &wakes);

        assert_eq!(session.store.deletions(Waiting::All).unwrap(), []);
        assert_eq!(requests.join().unwrap(), ["/cron/a"; 2]);
    }

    #[test]
    fn deletions_wait_until_everything_from_the_server_has_arrived() {
        let (mut session, wakes) = session();
        session.pauses = &[];
        session.config = config(&[&dead_server()]);
        session.load_history();
        receive(&mut session, [message("a"), message("b"), message("c")]);
        for id in ["a", "b"] {
            session.delete(id);
            settle(&mut session, &wakes);
        }
        let (address, requests) = serve(&["200 OK", "200 OK"]);
        first_server(&mut session).address = address;

        receive(&mut session, [StreamEvent::Online]);
        assert!(wakes.try_recv().is_err());
        assert!(session.has_waiting_deletions());
        receive(&mut session, [StreamEvent::CaughtUp]);
        for _ in 0..2 {
            settle(&mut session, &wakes);
        }

        assert!(!session.has_waiting_deletions());
        assert_eq!(requests.join().unwrap(), ["/cron/a", "/cron/b"]);
    }

    /// The server would delete them together, but the user has not seen the newer one.
    #[test]
    fn newer_update_of_the_message_ends_a_waiting_deletion() {
        let (mut session, wakes) = session();
        session.pauses = &[];
        session.config = config(&[&dead_server()]);
        session.load_history();
        receive(&mut session, [message("a")]);
        session.delete("a");
        settle(&mut session, &wakes);

        // The server can repeat the message itself.
        receive(&mut session, [message("a")]);
        assert!(session.has_waiting_deletions());
        let update = StreamEvent::Message(Box::new(update("b")));
        receive(&mut session, [update, StreamEvent::CaughtUp]);

        assert!(!session.has_waiting_deletions());
        assert_eq!(ids(&session), ["b"]);
        assert!(wakes.try_recv().is_err());
    }

    /// Other devices may show it.
    #[test]
    fn newer_update_from_an_ignored_topic_also_ends_a_waiting_deletion() {
        let (mut session, wakes) = session();
        session.pauses = &[];
        session.config = config(&[&dead_server()]);
        session.load_history();
        receive(&mut session, [message("a")]);
        session.delete("a");
        settle(&mut session, &wakes);
        let server = first_server(&mut session);
        server.topics.first_mut().unwrap().enabled = false;

        // The server can repeat the message itself.
        receive(&mut session, [message("a")]);
        assert!(session.has_waiting_deletions());
        let update = StreamEvent::Message(Box::new(update("b")));
        receive(&mut session, [update, StreamEvent::CaughtUp]);

        assert!(!session.has_waiting_deletions());
        assert!(wakes.try_recv().is_err());
    }

    /// The server got the deletion, but its reply was lost.
    #[test]
    fn deletion_that_comes_back_does_not_wait_anymore() {
        let (mut session, wakes) = session();
        session.pauses = &[];
        session.config = config(&[&dead_server()]);
        session.load_history();
        receive(&mut session, [message("a")]);
        session.delete("a");
        settle(&mut session, &wakes);
        assert!(session.has_waiting_deletions());

        let deletion = Message {
            sequence_id: Some("a".to_owned()),
            ..sample("deletion", clock::now(), 3)
        };
        receive(&mut session, [StreamEvent::Deletion(Box::new(deletion))]);

        assert!(!session.has_waiting_deletions());
    }

    #[test]
    fn refused_deletion_is_reported_until_the_history_is_closed() {
        let (mut session, wakes) = session();
        let (address, _) = serve(&["403 Forbidden"]);
        session.config = config(&[&address]);
        session.load_history();
        receive(&mut session, [message("a")]);

        session.delete("a");
        settle(&mut session, &wakes);

        assert!(session.failed_deletion().unwrap().contains("access denied"));
        assert!(!session.has_waiting_deletions());
        session.unload_history();
        assert_eq!(session.failed_deletion(), None);
    }

    #[test]
    fn deletion_and_reading_on_another_device_are_repeated_here() {
        let (mut session, _wakes) = session();
        session.load_history();
        let deletion = Message {
            sequence_id: Some("a".to_owned()),
            ..sample("deletion", clock::now(), 3)
        };

        receive(
            &mut session,
            [
                message("a"),
                message("b"),
                StreamEvent::Deletion(Box::new(deletion)),
            ],
        );

        assert_eq!(ids(&session), ["b"]);
        assert_eq!(session.unread().count, 1);

        let reading = Message {
            sequence_id: Some("b".to_owned()),
            ..sample("reading", clock::now(), 3)
        };
        receive(&mut session, [StreamEvent::Reading(Box::new(reading))]);

        assert_eq!(ids(&session), ["b"]);
        assert_eq!(session.unread().count, 0);
    }

    #[test]
    fn answers_are_sent_to_web_addresses_only() {
        let (mut session, wakes) = session();
        session.load_history();
        let request = |url: String| {
            Action::Http(HttpAction {
                label: "Yes".to_owned(),
                url,
                method: "POST".to_owned(),
                headers: [].into(),
                body: String::new(),
            })
        };
        let question = Message {
            actions: vec![
                request("ftp://example.com".to_owned()),
                request(dead_server()),
            ],
            ..sample("a", clock::now(), 3)
        };
        receive(&mut session, [StreamEvent::Message(Box::new(question))]);

        session.answer("a", 0);
        assert_eq!(session.answer_status("a", 0), None);

        session.answer("a", 1);
        assert_eq!(session.answer_status("a", 1), Some(&ActionStatus::Sending));
        assert_eq!(session.unread().count, 0);
        wakes.recv().unwrap();
        session.poll();
        assert!(matches!(
            session.answer_status("a", 1),
            Some(ActionStatus::Failed(_))
        ));
    }

    #[test]
    fn saving_a_configuration_reconnects_and_applies_quiet_hours() {
        let (mut session, wakes) = session();
        let directory = env::temp_dir().join(format!("sysntfy-session-{}", process::id()));
        session.paths.config = directory.join("config.json");

        session.save_config(config(&[&dead_server()])).unwrap();
        assert_eq!(session.status(), ConnectionStatus::Connecting);
        wakes.recv().unwrap();
        session.poll();
        assert!(matches!(session.status(), ConnectionStatus::Offline(_)));

        session.load_history();
        receive(&mut session, [message("a")]);
        let quiet = Topic {
            quiet_hours: QuietHours {
                days: [true; 7],
                ..nights()
            },
            ..line("cron")
        };
        let config = Config::new(vec![server(&dead_server(), &[quiet], "")]).unwrap();
        session.save_config(config).unwrap();
        assert_eq!(ids(&session), Vec::<&str>::new());

        session.save_config(Config::default()).unwrap();
        assert_eq!(session.status(), ConnectionStatus::NoTopics);
        assert_eq!(ids(&session), ["a"]);
        assert_eq!(first_server(&mut session).topics, []);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn configuration_that_cannot_be_saved_is_not_used() {
        let (mut session, _wakes) = session();
        // A directory cannot be created inside a file.
        session.paths.config = env::current_exe().unwrap().join("config.json");

        assert!(
            session
                .save_config(config(&["https://ntfy.example"]))
                .is_err()
        );
        assert_eq!(first_server(&mut session).topics, []);
    }

    #[test]
    fn messages_belong_to_the_server_they_came_from() {
        let (mut session, _wakes) = session();
        session.load_history();
        session.config = config(&["https://a.example", "https://b.example"]);
        for topic in &mut first_server(&mut session).topics {
            topic.enabled = false;
        }
        let second = session.config.servers.last().unwrap().id.clone();

        session.connections = vec![
            connection(ServerId::default(), [StreamEvent::Online, message("a")]),
            connection(second.clone(), [message("b")]),
        ];
        session.poll();

        // The topic is only turned off on the first server.
        assert_eq!(ids(&session), ["b"]);
        assert!(session.messages().iter().all(|it| it.server == second));
        assert_eq!(session.status(), ConnectionStatus::Connecting);
    }

    #[test]
    fn status_tells_which_server_has_a_problem() {
        let (mut session, _wakes) = session();
        session.config = config(&["https://a.example", "https://b.example"]);
        let second = session.config.servers.last().unwrap().id.clone();
        let offline = || StreamEvent::Offline("oops".to_owned());

        session.connections = vec![
            connection(ServerId::default(), [StreamEvent::Online]),
            connection(second.clone(), [offline()]),
        ];
        session.poll();
        let status = ConnectionStatus::Offline("b.example: oops".to_owned());
        assert_eq!(session.status(), status);

        session.connections = vec![connection(second, [offline()])];
        session.poll();
        let status = ConnectionStatus::Offline("oops".to_owned());
        assert_eq!(session.status(), status);
    }

    /// Its messages stay until they expire, but nobody can be told about them.
    #[test]
    fn messages_of_a_removed_server_are_only_deleted_here() {
        let (mut session, wakes) = session();
        session.load_history();
        session.config = config(&[&dead_server()]);
        let gone = ServerId::from("gone".to_owned());
        session.connections = vec![connection(gone, [message("a")])];
        session.poll();
        assert_eq!(ids(&session), ["a"]);

        session.delete("a");

        assert_eq!(ids(&session), Vec::<&str>::new());
        assert_eq!(session.failed_deletion(), None);
        assert!(wakes.try_recv().is_err());
    }

    #[test]
    fn only_servers_with_topics_are_connected() {
        let (mut session, _wakes) = session();
        session.config = config(&["http://127.0.0.1:1", "http://localhost:1"]);
        first_server(&mut session).topics.clear();

        session.subscribe().unwrap();

        let connected: Vec<_> = session.connections.iter().map(|it| &it.server).collect();
        let second = session.config.servers.last().unwrap();
        assert_eq!(connected, [&second.id]);
    }

    #[test]
    fn pictures_of_topics_are_kept_until_the_server_has_none() {
        let (address, requests) = serve_icons(&[
            (
                "200 OK",
                r#"[{"topic":"cron","url":"https://example.com/cron.png?v=1"}]"#,
            ),
            ("502 Bad Gateway", ""),
            ("404 Not Found", ""),
        ]);
        let (mut session, wakes) = session();
        let server = server(&address, &[line("cron")], "");
        let cron = TopicId {
            server: server.id.clone(),
            name: "cron".to_owned(),
        };
        // Another one without topics is not asked.
        let unused = Server {
            id: ServerId::unique(),
            ..Server::default()
        };
        session.config = Config::new(vec![server, unused]).unwrap();
        let url = Some("https://example.com/cron.png?v=1");

        session.update_topic_icons();
        assert_eq!(session.topic_icon(&cron), None);
        settle(&mut session, &wakes);
        assert_eq!(session.topic_icon(&cron), url);

        // As after a restart: they come from the database, even if the server has a problem.
        session.topic_icons.clear();
        session.update_topic_icons();
        assert_eq!(session.topic_icon(&cron), url);

        // Only this answer is about the pictures.
        session.update_topic_icons();
        settle(&mut session, &wakes);
        assert!(!session.has_topic_icons(&cron.server));
        assert!(session.store.topic_icons().unwrap().is_empty());
        assert_eq!(requests.join().unwrap().len(), 3);
    }

    #[test]
    fn changed_pictures_are_used_and_saved() {
        let (address, requests) = serve_icons(&[("200 OK", "{}"), ("403 Forbidden", "")]);
        let config = Config::new(vec![server(&address, &[line("cron")], "")]).unwrap();
        let mut session = session_with_icons(
            config,
            [("cron", "https://a/cron"), ("builds", "https://a/builds")],
        );
        let topic = |name: &str| TopicId {
            server: ServerId::default(),
            name: name.to_owned(),
        };
        let wait = |session: &mut Session| {
            while session.is_changing_topic_icon(&topic("cron")) {
                thread::sleep(Duration::from_millis(5));
                session.poll();
            }
        };

        session.change_topic_icon(topic("cron"), None);
        wait(&mut session);
        assert_eq!(session.topic_icon(&topic("cron")), None);
        assert_eq!(session.take_topic_icon_error(), None);

        session.change_topic_icon(topic("cron"), None);
        wait(&mut session);
        let error = session.take_topic_icon_error().unwrap();
        assert!(error.contains("cron") && error.contains("access denied"));
        assert_eq!(session.take_topic_icon_error(), None);

        let changed = IconReport::Changed(topic("cron"), Some("https://a/new".to_owned()));
        session.handle_topic_icons(address, changed);
        assert_eq!(session.topic_icon(&topic("cron")), Some("https://a/new"));
        assert_eq!(
            session.topic_icon(&topic("builds")),
            Some("https://a/builds")
        );
        assert_eq!(session.store.topic_icons().unwrap(), session.topic_icons);
        assert_eq!(requests.join().unwrap().len(), 2);
    }
}
