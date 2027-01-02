//! Messages of the last days, in the same SQLite database as ntfy.
//!
//! The table is the one of ntfy, and so has columns that are not used here. This way, ntfy can go on
//! with the same file, and the other way around. Only `for_phones` is not from ntfy, which does not
//! mind it.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, named_params, types::Type};

use crate::{
    event::{Attachment, Event, Kind},
    publish::Reach,
};

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS messages (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        mid TEXT NOT NULL,
        sequence_id TEXT NOT NULL,
        time INT NOT NULL,
        event TEXT NOT NULL,
        expires INT NOT NULL,
        topic TEXT NOT NULL,
        message TEXT NOT NULL,
        title TEXT NOT NULL,
        priority INT NOT NULL,
        tags TEXT NOT NULL,
        click TEXT NOT NULL,
        icon TEXT NOT NULL,
        actions TEXT NOT NULL,
        attachment_name TEXT NOT NULL,
        attachment_type TEXT NOT NULL,
        attachment_size INT NOT NULL,
        attachment_expires INT NOT NULL,
        attachment_url TEXT NOT NULL,
        attachment_deleted INT NOT NULL,
        sender TEXT NOT NULL,
        user TEXT NOT NULL,
        content_type TEXT NOT NULL,
        encoding TEXT NOT NULL,
        published INT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_mid ON messages (mid);
    CREATE INDEX IF NOT EXISTS idx_sequence_id ON messages (sequence_id);
    CREATE INDEX IF NOT EXISTS idx_topic_published_time ON messages (topic, published, time);
    CREATE INDEX IF NOT EXISTS idx_expires ON messages (expires);
";

/// For messages that wait: whether phones also get them.
const ADD_FOR_PHONES: &str = "ALTER TABLE messages ADD COLUMN for_phones INT NOT NULL DEFAULT 1";

const INSERT: &str = "
    INSERT INTO messages (
        mid, sequence_id, time, event, expires, topic, message, title, priority, tags, click, icon,
        actions, attachment_name, attachment_type, attachment_size, attachment_expires,
        attachment_url, attachment_deleted, sender, user, content_type, encoding, published,
        for_phones
    ) VALUES (
        :id, :sequence, :time, :event, :expires, :topic, :message, :title, :priority, :tags, :click,
        :icon, :actions, :attachment_name, :attachment_type, :attachment_size, :attachment_expires,
        :attachment_url, 0, '', '', :content_type, '', :published,
        :for_phones
    )
";

/// Events that are for everyone to see after a point, oldest first.
///
/// For a message, `:row` and `:time` are its own. What was stored after it counts, and also what was
/// scheduled before it but sent in the same second or later. That a question will close is nobody's
/// business before it happens, so only messages count as scheduled.
const SELECT_SINCE: &str = "
    SELECT * FROM messages
    WHERE topic = :topic AND (published = 1 OR (:scheduled AND event = 'message')) AND id <> :row
        AND (time >= :time OR (:row > 0 AND id > :row) OR (published = 0 AND :scheduled))
    ORDER BY time, id
";

const SELECT_LATEST: &str = "
    SELECT * FROM messages WHERE topic = :topic AND published = 1 ORDER BY time DESC, id DESC LIMIT 1
";

/// Where to start with old messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Since {
    /// With everything that is still there.
    All,
    /// With the last one.
    Latest,
    /// At a time, in seconds since the Unix epoch.
    Time(i64),
    /// After a message, or with everything if it is not there anymore.
    Message(String),
}

/// Whether messages for later are also meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheduled {
    /// Also those.
    Include,
    /// Only what was sent.
    Exclude,
}

/// The messages.
pub struct Store {
    database: Connection,
}

/// Turn a number that is 0 if there is none into an `Option`.
fn present<T>(number: T) -> Option<T>
where
    T: Default + PartialEq,
{
    (number != T::default()).then_some(number)
}

/// An error for content that this program cannot have written.
fn unreadable<E>(column: &str, error: E) -> rusqlite::Error
where
    E: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    tracing::error!("unreadable {column} in the database");
    rusqlite::Error::FromSqlConversionFailure(0, Type::Text, error.into())
}

fn read_event(row: &Row<'_>) -> rusqlite::Result<Event> {
    let id: String = row.get("mid")?;
    let sequence: String = row.get("sequence_id")?;
    let kind = match row.get_ref("event")?.as_str()? {
        "message_delete" => Kind::MessageDelete,
        "message_clear" => Kind::MessageClear,
        _ => Kind::Message,
    };
    let tags: String = row.get("tags")?;
    let actions: String = row.get("actions")?;
    let attachment = Attachment {
        name: row.get("attachment_name")?,
        media_type: row.get("attachment_type")?,
        size: present(row.get("attachment_size")?),
        expires: present(row.get("attachment_expires")?),
        url: row.get("attachment_url")?,
    };
    Ok(Event {
        sequence_id: (!sequence.is_empty() && sequence != id).then_some(sequence),
        id,
        time: row.get("time")?,
        expires: present(row.get("expires")?),
        kind,
        topic: row.get("topic")?,
        title: row.get("title")?,
        message: row.get("message")?,
        priority: present(row.get("priority")?),
        tags: tags
            .split(',')
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect(),
        click: row.get("click")?,
        icon: row.get("icon")?,
        actions: if actions.is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(&actions).map_err(|error| unreadable("actions", error))?
        },
        attachment: (!attachment.url.is_empty()).then_some(attachment),
        content_type: row.get("content_type")?,
    })
}

impl Store {
    fn new(database: Connection) -> rusqlite::Result<Self> {
        database.execute_batch(SCHEMA)?;
        if !database.column_exists(None, "messages", "for_phones")? {
            database.execute(ADD_FOR_PHONES, [])?;
        }
        Ok(Self { database })
    }

    /// Open the database, and create it if it does not exist.
    ///
    /// # Arguments
    ///
    /// * `file` - Its file, the "cache-file" of ntfy
    ///
    /// # Errors
    ///
    /// Returns an error if it cannot be opened, or is something else.
    pub fn open<P>(file: P) -> rusqlite::Result<Self>
    where
        P: AsRef<Path>,
    {
        Self::new(Connection::open(file)?)
    }

    /// A database that is only in memory.
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::new(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn select<P>(&self, query: &str, parameters: P) -> rusqlite::Result<Vec<Event>>
    where
        P: rusqlite::Params,
    {
        self.database
            .prepare_cached(query)?
            .query_map(parameters, read_event)?
            .collect()
    }

    /// Forget what was planned for `replaced`, and store events. If one thing fails, nothing is done.
    fn write(
        &mut self,
        replaced: Option<&Event>,
        events: &[&Event],
        reach: Reach,
        now: i64,
    ) -> rusqlite::Result<()> {
        // Without `commit` at the end, this undoes everything when it goes out of scope.
        let transaction = self.database.transaction()?;
        if let Some(event) = replaced {
            transaction
                .prepare_cached(
                    "DELETE FROM messages WHERE topic = ? AND sequence_id = ? AND published = 0",
                )?
                .execute([event.topic.as_str(), event.sequence()])?;
        }
        for event in events {
            let actions = if event.actions.is_empty() {
                String::new()
            } else {
                serde_json::to_string(&event.actions)
                    .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?
            };
            let attachment = event.attachment.clone().unwrap_or_default();
            transaction.prepare_cached(INSERT)?.execute(named_params! {
                ":id": event.id,
                ":sequence": event.sequence(),
                ":time": event.time,
                ":event": event.kind.name(),
                ":expires": event.expires.unwrap_or_default(),
                ":topic": event.topic,
                ":message": event.message,
                ":title": event.title,
                ":priority": event.priority.unwrap_or_default(),
                ":tags": event.tags.join(","),
                ":click": event.click,
                ":icon": event.icon,
                ":actions": actions,
                ":attachment_name": attachment.name,
                ":attachment_type": attachment.media_type,
                ":attachment_size": attachment.size.unwrap_or_default(),
                ":attachment_expires": attachment.expires.unwrap_or_default(),
                ":attachment_url": attachment.url,
                ":content_type": event.content_type,
                ":published": event.time <= now,
                ":for_phones": reach == Reach::Everyone,
            })?;
        }
        transaction.commit()
    }

    /// Store an event that changes nothing about what is planned for later.
    ///
    /// # Arguments
    ///
    /// * `event` - The event
    /// * `now` - The current time, in seconds since the Unix epoch
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be written.
    pub fn add(&mut self, event: &Event, now: i64) -> rusqlite::Result<()> {
        self.write(None, &[event], Reach::Everyone, now)
    }

    /// Store events in place of what was planned for later with the same message, such as an update
    /// of it. If one of both fails, the other one is not done either.
    ///
    /// # Arguments
    ///
    /// * `message` - The message, or an event about it. This does not store it
    /// * `events` - What to store. Events after `now` are for later
    /// * `reach` - Who gets those
    /// * `now` - The current time, in seconds since the Unix epoch
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be written.
    pub fn replace(
        &mut self,
        message: &Event,
        events: &[&Event],
        reach: Reach,
        now: i64,
    ) -> rusqlite::Result<()> {
        self.write(Some(message), events, reach, now)
    }

    /// Get the events of a topic that are still there, oldest first.
    ///
    /// # Arguments
    ///
    /// * `topic` - The topic
    /// * `since` - Where to start. Some events from the same second as that message can come again
    /// * `scheduled` - Whether to include messages for later
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read.
    pub fn events(
        &self,
        topic: &str,
        since: &Since,
        scheduled: Scheduled,
    ) -> rusqlite::Result<Vec<Event>> {
        let (row, time) = match since {
            Since::Latest => return self.select(SELECT_LATEST, named_params! {":topic": topic}),
            Since::All => (0, 0),
            Since::Time(time) => (0, *time),
            Since::Message(id) => self
                .database
                .prepare_cached("SELECT id, time FROM messages WHERE mid = ?")?
                .query_one([id], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()?
                .unwrap_or((0, 0)),
        };
        self.select(
            SELECT_SINCE,
            named_params! {
                ":topic": topic,
                ":scheduled": scheduled == Scheduled::Include,
                ":row": row,
                ":time": time,
            },
        )
    }

    /// Get an event by its identifier.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read.
    pub fn event(&self, id: &str) -> rusqlite::Result<Option<Event>> {
        self.database
            .prepare_cached("SELECT * FROM messages WHERE mid = ?")?
            .query_one([id], read_event)
            .optional()
    }

    /// When the next event that is for later is due, in seconds since the Unix epoch.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read.
    pub fn next_due(&self) -> rusqlite::Result<Option<i64>> {
        self.database
            .prepare_cached("SELECT min(time) FROM messages WHERE published = 0")?
            .query_one([], |row| row.get(0))
    }

    /// Take the events that are due, which from now on count as sent.
    ///
    /// # Arguments
    ///
    /// * `now` - The current time, in seconds since the Unix epoch
    ///
    /// # Returns
    ///
    /// The events, and who gets each of them
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be written.
    pub fn take_due(&self, now: i64) -> rusqlite::Result<Vec<(Event, Reach)>> {
        let events = self
            .database
            .prepare_cached(
                "SELECT * FROM messages WHERE time <= ? AND published = 0 ORDER BY time, id",
            )?
            .query_map([now], |row| {
                let reach = if row.get("for_phones")? {
                    Reach::Everyone
                } else {
                    Reach::Listeners
                };
                Ok((read_event(row)?, reach))
            })?
            .collect::<rusqlite::Result<_>>()?;
        self.database
            .prepare_cached("UPDATE messages SET published = 1 WHERE time <= ? AND published = 0")?
            .execute([now])?;
        Ok(events)
    }

    /// Delete what is too old.
    ///
    /// # Arguments
    ///
    /// * `now` - The current time, in seconds since the Unix epoch
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be written.
    pub fn delete_expired(&self, now: i64) -> rusqlite::Result<usize> {
        self.database
            .prepare_cached("DELETE FROM messages WHERE expires <= ? AND published = 1")?
            .execute([now])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Action;

    fn message(id: &str, time: i64) -> Event {
        Event {
            id: id.to_owned(),
            time,
            expires: Some(time.saturating_add(100)),
            message: "text".to_owned(),
            ..Event::new(Kind::Message, "cron")
        }
    }

    fn ids(store: &Store, since: &Since, scheduled: Scheduled) -> Vec<String> {
        let events = store.events("cron", since, scheduled).unwrap();
        events.into_iter().map(|event| event.id).collect()
    }

    /// Messages "a" to "d", where "b" was scheduled before "c" was sent, and "d" is for later.
    fn filled() -> Store {
        let mut store = Store::in_memory();
        store.add(&message("a", 10), 10).unwrap();
        store.add(&message("b", 20), 11).unwrap();
        store.add(&message("c", 15), 15).unwrap();
        store.take_due(20).unwrap();
        store.add(&message("d", 50), 20).unwrap();
        store
    }

    #[test]
    fn events_come_back_as_they_were() {
        let mut store = Store::in_memory();
        let full = Event {
            sequence_id: Some("s1".to_owned()),
            title: "title \u{1f916}".to_owned(),
            priority: Some(4),
            tags: vec!["a".to_owned(), "b".to_owned()],
            click: "https://example.com".to_owned(),
            icon: "https://example.com/icon.png".to_owned(),
            actions: vec![Action {
                kind: "view".to_owned(),
                ..Action::default()
            }],
            attachment: Some(Attachment {
                name: "file".to_owned(),
                url: "https://example.com/file".to_owned(),
                ..Attachment::default()
            }),
            content_type: "text/markdown".to_owned(),
            ..message("m1", 10)
        };
        let deletion = Event {
            kind: Kind::MessageDelete,
            sequence_id: Some("s1".to_owned()),
            message: String::new(),
            ..message("m2", 11)
        };

        store.add(&full, 11).unwrap();
        store.add(&deletion, 11).unwrap();

        let events = store.events("cron", &Since::All, Scheduled::Exclude);
        assert_eq!(events.unwrap(), [full.clone(), deletion]);
        assert_eq!(store.event("m1").unwrap(), Some(full));
        assert_eq!(store.event("m3").unwrap(), None);
        assert_eq!(
            store
                .events("other", &Since::All, Scheduled::Include)
                .unwrap(),
            []
        );
    }

    #[test]
    fn old_messages_start_where_they_should() {
        let store = filled();
        let after = |id: &str| ids(&store, &Since::Message(id.to_owned()), Scheduled::Exclude);

        assert_eq!(
            ids(&store, &Since::All, Scheduled::Exclude),
            ["a", "c", "b"]
        );
        assert_eq!(
            ids(&store, &Since::All, Scheduled::Include),
            ["a", "c", "b", "d"]
        );
        assert_eq!(
            ids(&store, &Since::Time(15), Scheduled::Exclude),
            ["c", "b"]
        );
        assert_eq!(ids(&store, &Since::Latest, Scheduled::Exclude), ["b"]);
        assert_eq!(after("a"), ["c", "b"]);
        // "b" was stored before "c", but sent after it.
        assert_eq!(after("c"), ["b"]);
        assert_eq!(after("forgotten"), ["a", "c", "b"]);
    }

    #[test]
    fn scheduled_messages_become_due_once() {
        let store = filled();

        assert_eq!(store.next_due().unwrap(), Some(50));
        assert_eq!(store.take_due(49).unwrap(), []);
        assert_eq!(
            store.take_due(50).unwrap(),
            [(message("d", 50), Reach::Everyone)]
        );
        assert_eq!(store.take_due(50).unwrap(), []);
        assert_eq!(store.next_due().unwrap(), None);
    }

    #[test]
    fn what_was_planned_for_a_message_can_be_replaced() {
        let mut store = filled();
        let elsewhere = Event {
            topic: "other".to_owned(),
            ..message("d", 21)
        };
        let update = Event {
            sequence_id: Some("d".to_owned()),
            ..message("e", 60)
        };
        let mut replace = |message: &Event, events: &[&Event]| {
            let result = store.replace(message, events, Reach::Listeners, 21);
            result.unwrap();
            store.next_due().unwrap()
        };

        assert_eq!(replace(&elsewhere, &[]), Some(50));
        // This one was already sent, and stays.
        assert_eq!(replace(&message("a", 10), &[]), Some(50));
        assert_eq!(replace(&update, &[&update]), Some(60));

        assert_eq!(
            ids(&store, &Since::All, Scheduled::Include),
            ["a", "c", "b", "e"]
        );
        assert_eq!(store.take_due(60).unwrap(), [(update, Reach::Listeners)]);
    }

    #[test]
    fn nothing_is_replaced_if_the_new_events_cannot_be_stored() {
        let mut store = filled();
        store
            .database
            .execute_batch(
                "CREATE TRIGGER refuse BEFORE INSERT ON messages WHEN NEW.mid = 'f'
                BEGIN SELECT RAISE(ABORT, 'full'); END",
            )
            .unwrap();
        let (fine, refused) = (message("e", 21), message("f", 22));

        let result = store.replace(&message("d", 50), &[&fine, &refused], Reach::Everyone, 21);

        assert!(result.is_err());
        assert_eq!(store.next_due().unwrap(), Some(50));
        assert_eq!(store.event("e").unwrap(), None);
    }

    #[test]
    fn only_messages_are_shown_before_their_time() {
        let mut store = filled();
        let closing = Event {
            kind: Kind::MessageClear,
            ..message("e", 40)
        };

        store.add(&closing, 21).unwrap();

        assert_eq!(
            ids(&store, &Since::All, Scheduled::Include),
            ["a", "c", "b", "d"]
        );
        assert_eq!(store.next_due().unwrap(), Some(40));
    }

    #[test]
    fn a_database_of_ntfy_gets_the_missing_column() {
        let database = Connection::open_in_memory().unwrap();
        database.execute_batch(SCHEMA).unwrap();

        let mut store = Store::new(database).unwrap();
        store.add(&message("a", 50), 10).unwrap();
        // The second time, the column is there.
        let store = Store::new(store.database).unwrap();

        assert_eq!(
            store.take_due(50).unwrap(),
            [(message("a", 50), Reach::Everyone)]
        );
    }

    #[test]
    fn expired_messages_are_deleted() {
        let store = filled();

        assert_eq!(store.delete_expired(115).unwrap(), 2);

        assert_eq!(ids(&store, &Since::All, Scheduled::Include), ["b", "d"]);
    }
}
