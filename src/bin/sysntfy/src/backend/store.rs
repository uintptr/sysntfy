//! Local message history and image cache, kept in SQLite.

use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;

use super::{
    config::{ServerId, TopicId},
    message::{Message, URGENT_PRIORITY},
    quiet_hours::QuietPeriods,
    topic_icons::{IconUrls, TopicIcon},
};

/// How long another thread's write may delay ours before it is an error.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS messages (
        sequence INTEGER PRIMARY KEY AUTOINCREMENT,
        id       TEXT    NOT NULL UNIQUE,
        time     INTEGER NOT NULL,
        priority INTEGER NOT NULL,
        read     INTEGER NOT NULL DEFAULT 0,
        body     TEXT    NOT NULL,
        server   TEXT    NOT NULL DEFAULT ''
    );
    CREATE INDEX IF NOT EXISTS messages_by_time ON messages (time);
    CREATE INDEX IF NOT EXISTS unread_messages ON messages (priority) WHERE read = 0;
    CREATE TABLE IF NOT EXISTS deletions (
        server   TEXT    NOT NULL,
        topic    TEXT    NOT NULL,
        sequence TEXT    NOT NULL,
        saved    INTEGER NOT NULL,
        failed   INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (server, topic, sequence)
    );
    CREATE TABLE IF NOT EXISTS topic_icons (
        address TEXT PRIMARY KEY,
        icons   TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS images (
        url   TEXT    PRIMARY KEY,
        saved INTEGER NOT NULL,
        data  BLOB    NOT NULL
    );
";

/// Condition for the messages that quiet hours do not hide.
///
/// `?1` is [`URGENT_PRIORITY`], and `?2` comes from [`quiet_starts`]. `CASE` makes sure that SQLite
/// does not look for the topic in the empty body of a deleted message, which would be an error.
const IS_VISIBLE: &str = "
    CASE WHEN priority < ?1 AND body != '' THEN NOT EXISTS (
        SELECT 1 FROM json_each(?2)
        WHERE key = server || '/' || json_extract(body, '$.topic') AND value <= time
    ) ELSE 1 END
";

/// Condition for a message and its other updates, which have the same server, topic, and sequence.
///
/// As in [`IS_VISIBLE`], `CASE` keeps SQLite away from the empty body of deleted messages.
const IS_UPDATE: &str = "
    CASE WHEN body != '' THEN server = ? AND json_extract(body, '$.topic') = ?
        AND ifnull(json_extract(body, '$.sequence_id'), id) = ?
    END
";

/// Reasons a history operation can fail.
#[derive(Debug, Error)]
pub enum StoreError {
    /// SQLite reported an error.
    #[error("history database error: {0}")]
    Database(#[from] rusqlite::Error),
    /// A stored message could not be converted to or from JSON.
    #[error("invalid stored message: {0}")]
    Json(#[from] serde_json::Error),
}

/// A message together with its read state.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredMessage {
    /// The message as received.
    pub message: Message,
    /// The server that it is from, which may not be in the settings anymore.
    pub server: ServerId,
    /// Whether the user has clicked it.
    pub read: bool,
}

impl StoredMessage {
    /// The topic that it is from.
    pub fn topic(&self) -> TopicId {
        TopicId {
            server: self.server.clone(),
            name: self.message.topic.clone(),
        }
    }
}

/// A deletion that its server does not know about yet. It is for a message and its other updates.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Deletion {
    /// The server.
    pub server: ServerId,
    /// Name of the topic.
    pub topic: String,
    /// Identifier that the message shares with its other updates.
    pub sequence: String,
}

impl Deletion {
    /// The deletion of a message.
    ///
    /// # Arguments
    ///
    /// * `server` - The server that the message is from
    /// * `message` - The message
    pub fn new(server: &ServerId, message: &Message) -> Self {
        Self {
            server: server.clone(),
            topic: message.topic.clone(),
            sequence: message.sequence().to_owned(),
        }
    }

    /// Values for the three columns that identify it.
    fn key(&self) -> [&str; 3] {
        [self.server.as_str(), &self.topic, &self.sequence]
    }
}

/// Which deletions to load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waiting {
    /// All that were not sent yet.
    All,
    /// Only those for which this was tried.
    Failed,
}

/// Summary of the unread messages, for the dock tile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unread {
    /// Number of unread messages.
    pub count: u32,
    /// Whether at least one of them is urgent.
    pub urgent: bool,
}

/// When the quiet hours of each topic started, as a JSON object of Unix times.
fn quiet_starts(quiet: &QuietPeriods) -> Result<String, StoreError> {
    let starts: BTreeMap<_, _> = quiet
        .iter()
        .map(|(TopicId { server, name }, period)| {
            let key = format!("{}/{name}", server.as_str());
            (key, period.start.as_second())
        })
        .collect();
    Ok(serde_json::to_string(&starts)?)
}

/// Connection to the history database.
#[derive(Debug)]
pub struct Store {
    connection: Connection,
}

impl Store {
    fn initialize(connection: Connection) -> Result<Self, StoreError> {
        connection.busy_timeout(BUSY_TIMEOUT)?;
        // WAL lets the image thread read while the main thread writes.
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.execute_batch(SCHEMA)?;
        // Files from before there could be several servers.
        if !connection.column_exists(None, "messages", "server")? {
            connection
                .execute_batch("ALTER TABLE messages ADD COLUMN server TEXT NOT NULL DEFAULT ''")?;
        }
        Ok(Self { connection })
    }

    /// Open the database, creating it if needed.
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the file cannot be opened.
    pub fn open<P>(path: P) -> Result<Self, StoreError>
    where
        P: AsRef<Path>,
    {
        Self::initialize(Connection::open(path)?)
    }

    /// Add a row, unless the message already has one. Without a body, it counts as read and
    /// deleted. Returns whether the row is new.
    fn add(&self, server: &ServerId, message: &Message, body: &str) -> Result<bool, StoreError> {
        let added = self
            .connection
            .prepare_cached(
                "INSERT OR IGNORE INTO messages (id, time, priority, server, body, read)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5 = '')",
            )?
            .execute(params![
                message.id,
                message.time,
                message.priority,
                server.as_str(),
                body
            ])?;
        Ok(added > 0)
    }

    /// Add a message as unread. A message that is already stored is left untouched.
    ///
    /// If a deletion of an older update is still waiting, it is forgotten: the server would now
    /// also delete this one, which the user has not seen.
    ///
    /// # Errors
    ///
    /// Returns `StoreError` if the message cannot be written.
    pub fn insert(&self, server: &ServerId, message: &Message) -> Result<(), StoreError> {
        if self.add(server, message, &serde_json::to_string(message)?)? {
            self.forget(&Deletion::new(server, message))?;
        }
        Ok(())
    }

    /// Remember a message without keeping it, as if it had been stored and deleted.
    ///
    /// This way, a message from an ignored topic does not arrive again once the topic is enabled.
    /// It also ends a waiting deletion, as in [`Store::insert`], because other devices may show it.
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the row cannot be written.
    pub fn discard(&self, server: &ServerId, message: &Message) -> Result<(), StoreError> {
        if self.add(server, message, "")? {
            self.forget(&Deletion::new(server, message))?;
        }
        Ok(())
    }

    /// Mark one message as read.
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the update fails.
    pub fn mark_read<S>(&self, id: S) -> Result<(), StoreError>
    where
        S: AsRef<str>,
    {
        self.connection
            .execute("UPDATE messages SET read = 1 WHERE id = ?", [id.as_ref()])?;
        Ok(())
    }

    /// Mark every message as read, except the ones that quiet hours hide.
    ///
    /// # Errors
    ///
    /// Returns `StoreError` if the update fails.
    pub fn mark_all_read(&self, quiet: &QuietPeriods) -> Result<(), StoreError> {
        self.connection.execute(
            &format!("UPDATE messages SET read = 1 WHERE read = 0 AND {IS_VISIBLE}"),
            params![URGENT_PRIORITY, quiet_starts(quiet)?],
        )?;
        Ok(())
    }

    /// Delete a message and its other updates.
    ///
    /// Their content is erased, but empty rows stay until [`Store::prune`] removes them. The rows
    /// stop the server from delivering the messages again, and keep [`Store::latest_id`] right.
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the update fails.
    pub fn delete(&self, server: &ServerId, message: &Message) -> Result<(), StoreError> {
        self.connection
            .prepare_cached(&format!(
                "UPDATE messages SET read = 1, body = '' WHERE {IS_UPDATE}"
            ))?
            .execute([server.as_str(), message.topic.as_str(), message.sequence()])?;
        Ok(())
    }

    /// Remember that a server has to be told about a deletion, until [`Store::forget`].
    ///
    /// # Arguments
    ///
    /// * `deletion` - The deletion
    /// * `now` - Current Unix time in seconds, used to give up after a while
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the row cannot be written.
    pub fn remember(&self, deletion: &Deletion, now: i64) -> Result<(), StoreError> {
        let [server, topic, sequence] = deletion.key();
        self.connection.execute(
            "INSERT OR REPLACE INTO deletions (saved, server, topic, sequence) VALUES (?, ?, ?, ?)",
            params![now, server, topic, sequence],
        )?;
        Ok(())
    }

    /// Forget a deletion, because its server knows about it, or does not have to anymore.
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the row cannot be deleted.
    pub fn forget(&self, deletion: &Deletion) -> Result<(), StoreError> {
        self.connection
            .prepare_cached(
                "DELETE FROM deletions WHERE server = ? AND topic = ? AND sequence = ?",
            )?
            .execute(deletion.key())?;
        Ok(())
    }

    /// Remember that a deletion could not be sent, although this was tried.
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the update fails.
    pub fn mark_failed(&self, deletion: &Deletion) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE deletions SET failed = 1 WHERE server = ? AND topic = ? AND sequence = ?",
            deletion.key(),
        )?;
        Ok(())
    }

    /// Load the deletions that servers do not know about yet, oldest first.
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the query fails.
    pub fn deletions(&self, waiting: Waiting) -> Result<Vec<Deletion>, StoreError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT server, topic, sequence FROM deletions WHERE failed >= ? ORDER BY rowid",
        )?;
        let rows = statement.query_map([waiting == Waiting::Failed], |row| {
            Ok(Deletion {
                server: row.get::<_, String>(0)?.into(),
                topic: row.get(1)?,
                sequence: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Do what the server says about a message, unless that is already done.
    ///
    /// After a reconnection, the server can repeat itself. By then, there may be a new message with
    /// the same sequence, which has to stay as it is. So the event is remembered like a discarded
    /// message.
    fn once<F>(&self, server: &ServerId, event: &Message, change: F) -> Result<(), StoreError>
    where
        F: FnOnce() -> Result<(), StoreError>,
    {
        let is_done = self
            .connection
            .prepare_cached("SELECT 1 FROM messages WHERE id = ?")?
            .exists([&event.id])?;
        if is_done {
            return Ok(());
        }
        change()?;
        self.add(server, event, "")?;
        Ok(())
    }

    /// Delete a message, and its other updates, because the server says so.
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the history cannot be read or written.
    pub fn apply_deletion(&self, server: &ServerId, deletion: &Message) -> Result<(), StoreError> {
        self.once(server, deletion, || {
            self.delete(server, deletion)?;
            // It may be the one from here, if the reply to it got lost.
            self.forget(&Deletion::new(server, deletion))
        })
    }

    /// Mark a message, and its other updates, as read because the server says so.
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the history cannot be read or written.
    pub fn apply_reading(&self, server: &ServerId, reading: &Message) -> Result<(), StoreError> {
        self.once(server, reading, || {
            self.connection
                .prepare_cached(&format!("UPDATE messages SET read = 1 WHERE {IS_UPDATE}"))?
                .execute([server.as_str(), reading.topic.as_str(), reading.sequence()])?;
            Ok(())
        })
    }

    /// Count the unread messages, except the ones that quiet hours hide.
    ///
    /// # Errors
    ///
    /// Returns `StoreError` if the query fails.
    pub fn unread(&self, quiet: &QuietPeriods) -> Result<Unread, StoreError> {
        Ok(self.connection.query_row(
            &format!(
                "SELECT COUNT(*), COALESCE(MAX(priority) >= ?1, 0) FROM messages
                 WHERE read = 0 AND {IS_VISIBLE}"
            ),
            params![URGENT_PRIORITY, quiet_starts(quiet)?],
            |row| {
                Ok(Unread {
                    count: row.get(0)?,
                    urgent: row.get(1)?,
                })
            },
        )?)
    }

    /// Load the newest messages, newest first, except the ones that quiet hours hide.
    ///
    /// # Arguments
    ///
    /// * `limit` - Maximum number of messages to return
    /// * `quiet` - Quiet hours in progress
    ///
    /// # Errors
    ///
    /// Returns `StoreError` if the query fails or a stored message is corrupt.
    pub fn recent(
        &self,
        limit: u32,
        quiet: &QuietPeriods,
    ) -> Result<Vec<StoredMessage>, StoreError> {
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT body, server, read FROM messages WHERE body != '' AND {IS_VISIBLE}
             ORDER BY time DESC, sequence DESC LIMIT ?3"
        ))?;
        let rows = statement.query_map(
            params![URGENT_PRIORITY, quiet_starts(quiet)?, limit],
            |row| {
                let server: String = row.get(1)?;
                Ok((row.get::<_, String>(0)?, server, row.get::<_, bool>(2)?))
            },
        )?;
        rows.map(|row| {
            let (body, server, read) = row?;
            Ok(StoredMessage {
                message: serde_json::from_str(&body)?,
                server: server.into(),
                read,
            })
        })
        .collect()
    }

    /// Identifier of the last message received from a server, used to resume the stream.
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the query fails.
    pub fn latest_id(&self, server: &ServerId) -> Result<Option<String>, StoreError> {
        Ok(self
            .connection
            .query_row(
                "SELECT id FROM messages WHERE server = ? ORDER BY sequence DESC LIMIT 1",
                [server.as_str()],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Delete messages and cached images older than a point in time.
    ///
    /// # Arguments
    ///
    /// * `cutoff` - Unix time in seconds; anything older is deleted
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the deletion fails.
    pub fn prune(&self, cutoff: i64) -> Result<(), StoreError> {
        self.connection
            .execute("DELETE FROM messages WHERE time < ?", [cutoff])?;
        self.connection
            .execute("DELETE FROM deletions WHERE saved < ?", [cutoff])?;
        self.connection
            .execute("DELETE FROM images WHERE saved < ?", [cutoff])?;
        Ok(())
    }

    /// Keep the list of the pictures of topics.
    ///
    /// # Arguments
    ///
    /// * `address` - Address of the server. With another address, it may be another server, whose
    ///   topics have other pictures
    /// * `icons` - The list, or `None` if the server has no pictures of topics
    ///
    /// # Errors
    ///
    /// Returns `StoreError` if the list cannot be written.
    pub fn save_topic_icons<S>(
        &self,
        address: S,
        icons: Option<&IconUrls>,
    ) -> Result<(), StoreError>
    where
        S: AsRef<str>,
    {
        let address = address.as_ref();
        let Some(icons) = icons else {
            self.connection
                .execute("DELETE FROM topic_icons WHERE address = ?", [address])?;
            return Ok(());
        };
        // In the format of the server, as in the macOS app.
        let icons: Vec<_> = icons
            .iter()
            .map(|(topic, url)| TopicIcon {
                topic: topic.clone(),
                url: url.clone(),
            })
            .collect();
        self.connection.execute(
            "INSERT OR REPLACE INTO topic_icons (address, icons) VALUES (?, ?)",
            [address, &serde_json::to_string(&icons)?],
        )?;
        Ok(())
    }

    /// Load the lists of the pictures of topics, by the address of their server.
    ///
    /// # Errors
    ///
    /// Returns `StoreError` if the query fails or a list is corrupt.
    pub fn topic_icons(&self) -> Result<HashMap<String, IconUrls>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT address, icons FROM topic_icons")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?;
        rows.map(|row| {
            let (address, icons) = row?;
            let icons: Vec<TopicIcon> = serde_json::from_str(&icons)?;
            let urls = icons.into_iter().map(|icon| (icon.topic, icon.url));
            Ok((address, urls.collect()))
        })
        .collect()
    }

    /// Look up the encoded bytes of a cached image.
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the query fails.
    pub fn image<S>(&self, url: S) -> Result<Option<Vec<u8>>, StoreError>
    where
        S: AsRef<str>,
    {
        Ok(self
            .connection
            .query_row(
                "SELECT data FROM images WHERE url = ?",
                [url.as_ref()],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Cache the encoded bytes of an image.
    ///
    /// # Arguments
    ///
    /// * `url` - Where the image came from
    /// * `data` - Encoded image file
    /// * `now` - Current Unix time in seconds, used to expire the entry
    ///
    /// # Errors
    ///
    /// Returns `StoreError::Database` if the image cannot be written.
    pub fn save_image<S>(&self, url: S, data: &[u8], now: i64) -> Result<(), StoreError>
    where
        S: AsRef<str>,
    {
        self.connection.execute(
            "INSERT OR REPLACE INTO images (url, saved, data) VALUES (?, ?, ?)",
            params![url.as_ref(), now, data],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;

    use super::*;
    use crate::backend::{message::tests::sample, quiet_hours::QuietPeriod};

    /// No quiet hours.
    const LOUD: QuietPeriods = QuietPeriods::new();

    /// The server of most tests.
    fn first() -> ServerId {
        ServerId::default()
    }

    fn store_with(messages: &[Message]) -> Store {
        let store = Store::initialize(Connection::open_in_memory().unwrap()).unwrap();
        for message in messages {
            store.insert(&first(), message).unwrap();
        }
        store
    }

    fn ids(store: &Store, quiet: &QuietPeriods) -> Vec<String> {
        let recent = store.recent(10, quiet).unwrap().into_iter();
        recent.map(|stored| stored.message.id).collect()
    }

    #[test]
    fn counts_unread_and_reports_urgency() {
        let store = store_with(&[sample("a", 1, 3), sample("b", 2, 5)]);
        assert_eq!(
            store.unread(&LOUD).unwrap(),
            Unread {
                count: 2,
                urgent: true
            }
        );

        store.mark_read("b").unwrap();
        assert_eq!(
            store.unread(&LOUD).unwrap(),
            Unread {
                count: 1,
                urgent: false
            }
        );

        store.mark_all_read(&LOUD).unwrap();
        assert_eq!(store.unread(&LOUD).unwrap(), Unread::default());
    }

    #[test]
    fn quiet_hours_hide_new_messages_of_their_topic() {
        let work = |id, time, priority| Message {
            topic: "work".to_owned(),
            ..sample(id, time, priority)
        };
        // The quiet hours of the other topic, "cron", started later.
        let quiet = [("work", 10), ("cron", 14)].map(|(topic, start)| {
            let start = Timestamp::from_second(start).unwrap();
            let topic = TopicId {
                server: first(),
                name: topic.to_owned(),
            };
            (topic, QuietPeriod { start, end: None })
        });
        let quiet = QuietPeriods::from(quiet);
        let store = store_with(&[
            work("before", 9, 3),
            work("hidden", 10, 3),
            work("urgent", 11, 4),
            work("deleted", 12, 3),
            sample("other", 13, 3),
            sample("other-hidden", 14, 3),
        ]);
        store.delete(&first(), &work("deleted", 12, 3)).unwrap();

        assert_eq!(ids(&store, &quiet), ["other", "urgent", "before"]);
        let unread = Unread {
            count: 3,
            urgent: true,
        };
        assert_eq!(store.unread(&quiet).unwrap(), unread);

        store.mark_all_read(&quiet).unwrap();
        assert_eq!(store.unread(&quiet).unwrap(), Unread::default());
        let unread = Unread {
            count: 2,
            urgent: false,
        };
        assert_eq!(store.unread(&LOUD).unwrap(), unread);
        assert_eq!(
            ids(&store, &LOUD),
            ["other-hidden", "other", "urgent", "hidden", "before"]
        );
    }

    #[test]
    fn redelivered_message_stays_read() {
        let store = store_with(&[sample("a", 1, 3)]);
        store.mark_read("a").unwrap();

        store.insert(&first(), &sample("a", 1, 3)).unwrap();

        assert_eq!(store.unread(&LOUD).unwrap().count, 0);
        assert_eq!(store.recent(10, &LOUD).unwrap().len(), 1);
    }

    #[test]
    fn deleted_message_does_not_come_back() {
        let store = store_with(&[sample("a", 1, 3), sample("b", 2, 5)]);

        store.delete(&first(), &sample("b", 2, 5)).unwrap();
        store.insert(&first(), &sample("b", 2, 5)).unwrap();

        assert_eq!(ids(&store, &LOUD), ["a"]);
        assert_eq!(
            store.unread(&LOUD).unwrap(),
            Unread {
                count: 1,
                urgent: false
            }
        );
        assert_eq!(store.latest_id(&first()).unwrap().as_deref(), Some("b"));
    }

    #[test]
    fn deletion_from_the_server_removes_all_updates_but_only_once() {
        let backup = |id, topic: &str| Message {
            topic: topic.to_owned(),
            sequence_id: Some("backup".to_owned()),
            ..sample(id, 1, 3)
        };
        let store = store_with(&[
            sample("a", 1, 3),
            backup("start", "cron"),
            backup("other", "work"),
            backup("end", "cron"),
        ]);

        store
            .apply_deletion(&first(), &backup("deletion", "cron"))
            .unwrap();
        assert_eq!(ids(&store, &LOUD), ["other", "a"]);
        assert_eq!(store.unread(&LOUD).unwrap().count, 2);
        assert_eq!(
            store.latest_id(&first()).unwrap().as_deref(),
            Some("deletion")
        );

        store.insert(&first(), &backup("next", "cron")).unwrap();
        store
            .apply_deletion(&first(), &backup("deletion", "cron"))
            .unwrap();
        assert_eq!(ids(&store, &LOUD), ["next", "other", "a"]);
    }

    #[test]
    fn reading_from_the_server_covers_all_updates_but_only_once() {
        let backup = |id| Message {
            sequence_id: Some("backup".to_owned()),
            ..sample(id, 1, 3)
        };
        let store = store_with(&[sample("a", 1, 3), backup("start"), backup("end")]);

        store.apply_reading(&first(), &backup("reading")).unwrap();
        assert_eq!(ids(&store, &LOUD), ["end", "start", "a"]);
        assert_eq!(store.unread(&LOUD).unwrap().count, 1);
        assert_eq!(
            store.latest_id(&first()).unwrap().as_deref(),
            Some("reading")
        );

        store.insert(&first(), &backup("next")).unwrap();
        store.apply_reading(&first(), &backup("reading")).unwrap();
        assert_eq!(store.unread(&LOUD).unwrap().count, 2);
    }

    #[test]
    fn discarded_message_never_shows_up_but_moves_the_resume_point() {
        let store = store_with(&[sample("a", 1, 3)]);

        store.discard(&first(), &sample("b", 2, 5)).unwrap();
        store.insert(&first(), &sample("b", 2, 5)).unwrap();
        store.discard(&first(), &sample("a", 1, 3)).unwrap();

        assert_eq!(store.recent(10, &LOUD).unwrap().len(), 1);
        assert_eq!(store.unread(&LOUD).unwrap().count, 1);
        assert_eq!(store.latest_id(&first()).unwrap().as_deref(), Some("b"));
    }

    #[test]
    fn recent_is_newest_first_and_limited() {
        let store = store_with(&[sample("b", 2, 3), sample("a", 1, 3), sample("c", 2, 3)]);

        let recent = store.recent(2, &LOUD).unwrap();

        let ids: Vec<_> = recent.iter().map(|m| m.message.id.as_str()).collect();
        assert_eq!(ids, ["c", "b"]);
    }

    #[test]
    fn latest_id_follows_arrival_order() {
        assert_eq!(store_with(&[]).latest_id(&first()).unwrap(), None);
        let store = store_with(&[sample("new", 9, 3), sample("late", 1, 3)]);
        assert_eq!(store.latest_id(&first()).unwrap().as_deref(), Some("late"));
    }

    #[test]
    fn prune_removes_old_messages_and_images() {
        let store = store_with(&[sample("old", 10, 3), sample("new", 20, 3)]);
        store.save_image("https://old", b"1", 10).unwrap();
        store.save_image("https://new", b"2", 20).unwrap();

        store.prune(20).unwrap();

        assert_eq!(store.recent(10, &LOUD).unwrap().len(), 1);
        assert_eq!(store.image("https://old").unwrap(), None);
        assert_eq!(store.image("https://new").unwrap().unwrap(), b"2");
    }

    /// Two servers can have the same topics, and the same identifiers chosen by a publisher.
    #[test]
    fn servers_do_not_affect_the_messages_of_each_other() {
        let [a, b] = ["a", "b"].map(|id| ServerId::from(id.to_owned()));
        let backup = |id, time| Message {
            sequence_id: Some("backup".to_owned()),
            ..sample(id, time, 3)
        };
        let store = store_with(&[]);
        for (id, time, server) in [("a1", 1, &a), ("b1", 2, &b), ("a2", 3, &a), ("b2", 4, &b)] {
            store.insert(server, &backup(id, time)).unwrap();
        }
        let newest = store.recent(1, &LOUD).unwrap().remove(0);
        assert_eq!(newest.server, b);

        assert_eq!(store.latest_id(&a).unwrap().as_deref(), Some("a2"));
        assert_eq!(store.latest_id(&b).unwrap().as_deref(), Some("b2"));
        assert_eq!(store.latest_id(&first()).unwrap(), None);

        let topic = TopicId {
            server: a.clone(),
            name: "cron".to_owned(),
        };
        let period = QuietPeriod {
            start: Timestamp::MIN,
            end: None,
        };
        let quiet = QuietPeriods::from([(topic, period)]);
        assert_eq!(ids(&store, &quiet), ["b2", "b1"]);
        assert_eq!(store.unread(&quiet).unwrap().count, 2);

        store.apply_reading(&a, &backup("a3", 5)).unwrap();
        let read = store.recent(10, &LOUD).unwrap().into_iter();
        let read: Vec<_> = read
            .filter(|stored| stored.read)
            .map(|stored| stored.message.id)
            .collect();
        assert_eq!(read, ["a2", "a1"]);
        store.apply_deletion(&b, &backup("b3", 6)).unwrap();
        assert_eq!(ids(&store, &LOUD), ["a2", "a1"]);
        assert_eq!(store.latest_id(&a).unwrap().as_deref(), Some("a3"));
    }

    #[test]
    fn history_from_before_there_were_several_servers_belongs_to_the_first_one() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                r#"CREATE TABLE messages (sequence INTEGER PRIMARY KEY AUTOINCREMENT,
                    id TEXT NOT NULL UNIQUE, time INTEGER NOT NULL, priority INTEGER NOT NULL,
                    read INTEGER NOT NULL DEFAULT 0, body TEXT NOT NULL);
                INSERT INTO messages (id, time, priority, body)
                VALUES ('a', 1, 3, '{"id":"a","time":1,"topic":"cron"}');"#,
            )
            .unwrap();

        // The second time, there is nothing left to do.
        let store = Store::initialize(connection).unwrap();
        let store = Store::initialize(store.connection).unwrap();

        assert_eq!(store.latest_id(&first()).unwrap().as_deref(), Some("a"));
        let newest = store.recent(1, &LOUD).unwrap().remove(0);
        assert_eq!(newest.server, first());
    }
}
