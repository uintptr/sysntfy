//! The phones that get notifications, in the same SQLite database as ntfy.

use std::{
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

use rusqlite::{Connection, OptionalExtension, Row, named_params, params};
use serde::Deserialize;

use crate::{
    error::{self, Refusal, RequestError},
    event::{is_name, now, random_id},
};

/// Most topics of one phone.
const TOPIC_LIMIT: usize = 100;
const VERSION_LENGTH_LIMIT: usize = 32;
const TOKEN_LENGTH_LIMIT: usize = 512;
const ID_PREFIX: &str = "d_";
/// With the prefix.
const ID_LENGTH: usize = 26;

/// The tables of ntfy, which calls the device token "fid". Columns that are not used here have the
/// values that ntfy gives them.
const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS device (
        id TEXT PRIMARY KEY,
        fid TEXT NOT NULL,
        platform TEXT NOT NULL,
        version TEXT NOT NULL,
        user_id TEXT NOT NULL DEFAULT '',
        last_ip TEXT NOT NULL,
        requested_delivery TEXT NOT NULL,
        delivery TEXT NOT NULL,
        created_at INT NOT NULL,
        updated_at INT NOT NULL
    );
    CREATE UNIQUE INDEX IF NOT EXISTS idx_device_fid ON device (fid);
    CREATE TABLE IF NOT EXISTS device_topic (
        device_id TEXT NOT NULL,
        topic TEXT NOT NULL,
        PRIMARY KEY (device_id, topic),
        FOREIGN KEY (device_id) REFERENCES device (id) ON DELETE CASCADE
    );
    CREATE INDEX IF NOT EXISTS idx_device_topic_topic ON device_topic (topic);
";

/// Which of Apple's servers knows a phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    /// For apps from the App Store.
    Production,
    /// For apps that Xcode installed.
    Sandbox,
}

/// A phone that gets notifications. There is no `Debug`, since the token must not be in the log.
#[derive(Clone, PartialEq, Eq)]
pub struct Device {
    /// Identifier that the server gave it. Whoever knows it can change the phone.
    pub id: String,
    /// What Apple calls the phone.
    pub token: String,
    /// Which server of Apple knows it.
    pub platform: Platform,
}

/// What a phone sends to get notifications.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Registration {
    /// Identifier from the last time.
    id: Option<String>,
    fid: String,
    platform: String,
    version: String,
    delivery: String,
    topics: Vec<Topic>,
}

#[derive(Deserialize)]
struct Topic {
    topic: String,
}

/// The phones.
pub struct Devices {
    database: Mutex<Connection>,
}

impl Platform {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "apns" => Some(Self::Production),
            "apns-sandbox" => Some(Self::Sandbox),
            _ => None,
        }
    }
}

impl Registration {
    fn check(&self) -> Result<(), Refusal> {
        // ntfy's own apps would rely on this server if it accepted them, and then get nothing.
        if Platform::from_name(&self.platform).is_none() {
            return Err(error::NOT_FOUND);
        }
        if self.topics.len() > TOPIC_LIMIT {
            return Err(error::DEVICE_TOO_MANY_TOPICS);
        }
        let is_valid = self
            .id
            .as_ref()
            .is_none_or(|id| id.starts_with(ID_PREFIX) && is_name(id))
            && (1..=TOKEN_LENGTH_LIMIT).contains(&self.fid.len())
            && self.fid.bytes().all(|byte| byte.is_ascii_alphanumeric())
            && self.version.len() <= VERSION_LENGTH_LIMIT
            && self.delivery == "device"
            && self.topics.iter().all(|topic| is_name(&topic.topic));
        is_valid.then_some(()).ok_or(error::DEVICE_INVALID)
    }
}

/// Read the identifier, the token and the platform. `None` is for a phone of ntfy's own app.
fn read_device(row: &Row<'_>) -> rusqlite::Result<Option<Device>> {
    let Some(platform) = Platform::from_name(row.get_ref(2)?.as_str()?) else {
        return Ok(None);
    };
    Ok(Some(Device {
        id: row.get(0)?,
        token: row.get(1)?,
        platform,
    }))
}

impl Devices {
    fn new(database: Connection) -> rusqlite::Result<Self> {
        database.execute_batch(SCHEMA)?;
        Ok(Self {
            database: Mutex::new(database),
        })
    }

    /// Open the database, and create it if it does not exist.
    ///
    /// # Arguments
    ///
    /// * `file` - Its file, the "auth-file" of ntfy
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

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.database.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether ntfy has users or access rules in this database, which this server would ignore.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read.
    pub fn has_logins(&self) -> rusqlite::Result<bool> {
        let database = self.lock();
        for query in [
            "SELECT EXISTS (SELECT 1 FROM user WHERE user <> '*')",
            "SELECT EXISTS (SELECT 1 FROM user_access)",
        ] {
            // Without ntfy, these tables do not exist.
            let table = if query.contains("user_access") {
                "user_access"
            } else {
                "user"
            };
            if database.table_exists(None, table)?
                && database.query_one(query, [], |row| row.get(0))?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Add a phone, or change its token and topics.
    ///
    /// # Arguments
    ///
    /// * `registration` - What the phone sent
    ///
    /// # Returns
    ///
    /// The identifier of the phone, for the next time
    ///
    /// # Errors
    ///
    /// Returns an error if something in the registration is not right, or if it cannot be stored.
    pub fn register(&self, registration: &Registration) -> Result<String, RequestError> {
        registration.check()?;
        let mut database = self.lock();
        let transaction = database.transaction()?;
        // A phone that forgot its identifier still has its token.
        let known: Option<String> = transaction
            .query_row(
                "SELECT id FROM device WHERE id = ?1 OR fid = ?2 ORDER BY id = ?1 DESC LIMIT 1",
                [
                    registration.id.as_deref().unwrap_or_default(),
                    &registration.fid,
                ],
                |row| row.get(0),
            )
            .optional()?;
        let id = known.unwrap_or_else(|| {
            let length = ID_LENGTH.saturating_sub(ID_PREFIX.len());
            format!("{ID_PREFIX}{}", random_id(length))
        });
        // Another entry with the same token can only be an old one of the same phone.
        transaction.execute(
            "DELETE FROM device_topic WHERE device_id = ?1
                OR device_id IN (SELECT id FROM device WHERE fid = ?2)",
            [&id, &registration.fid],
        )?;
        transaction.execute(
            "DELETE FROM device WHERE fid = ?2 AND id <> ?1",
            [&id, &registration.fid],
        )?;
        transaction.execute(
            "INSERT INTO device (
                id, fid, platform, version, last_ip, requested_delivery, delivery, created_at,
                updated_at
            ) VALUES (:id, :token, :platform, :version, '', 'device', 'device', :now, :now)
            ON CONFLICT (id) DO UPDATE SET
                fid = excluded.fid, platform = excluded.platform, version = excluded.version,
                delivery = excluded.delivery, updated_at = excluded.updated_at",
            named_params! {
                ":id": id,
                ":token": registration.fid,
                ":platform": registration.platform,
                ":version": registration.version,
                ":now": now(),
            },
        )?;
        for topic in &registration.topics {
            transaction.execute(
                "INSERT OR IGNORE INTO device_topic (device_id, topic) VALUES (?, ?)",
                [&id, &topic.topic],
            )?;
        }
        transaction.commit()?;
        Ok(id)
    }

    fn delete(&self, condition: &str, id: &str, token: &str) -> rusqlite::Result<()> {
        let mut database = self.lock();
        let transaction = database.transaction()?;
        transaction.execute(
            &format!(
                "DELETE FROM device_topic WHERE device_id IN (SELECT id FROM device WHERE {condition})"
            ),
            params![id, token],
        )?;
        transaction.execute(
            &format!("DELETE FROM device WHERE {condition}"),
            params![id, token],
        )?;
        transaction.commit()
    }

    /// Remove a phone. It is fine if it is not there.
    ///
    /// # Arguments
    ///
    /// * `id` - Its identifier
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be written.
    pub fn remove(&self, id: &str) -> rusqlite::Result<()> {
        self.delete("id = ?1 AND ?2 = ''", id, "")
    }

    /// Remove a phone that Apple does not know anymore, unless it has a new token by now.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be written.
    pub fn forget(&self, device: &Device) -> rusqlite::Result<()> {
        self.delete("id = ?1 AND fid = ?2", &device.id, &device.token)
    }

    /// Get a phone by its identifier, unless it is gone.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read.
    pub fn device(&self, id: &str) -> rusqlite::Result<Option<Device>> {
        let device = self
            .lock()
            .prepare_cached("SELECT id, fid, platform FROM device WHERE id = ?")?
            .query_one([id], read_device)
            .optional()?;
        Ok(device.flatten())
    }

    /// How many phones there are, without those of ntfy's own app.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read.
    pub fn count(&self) -> rusqlite::Result<i64> {
        self.lock()
            .prepare_cached(
                "SELECT count(*) FROM device WHERE platform IN ('apns', 'apns-sandbox')",
            )?
            .query_one([], |row| row.get(0))
    }

    /// The phones that want the messages of a topic.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read.
    pub fn for_topic(&self, topic: &str) -> rusqlite::Result<Vec<Device>> {
        let database = self.lock();
        let mut query = database.prepare_cached(
            "SELECT id, fid, platform FROM device JOIN device_topic ON device_id = id
            WHERE topic = ? AND delivery = 'device'",
        )?;
        query
            .query_map([topic], read_device)?
            .filter_map(Result::transpose)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registration(id: Option<&str>, token: &str, topics: &[&str]) -> Registration {
        Registration {
            id: id.map(str::to_owned),
            fid: token.to_owned(),
            platform: "apns-sandbox".to_owned(),
            version: "1.0".to_owned(),
            delivery: "device".to_owned(),
            topics: topics
                .iter()
                .map(|&topic| Topic {
                    topic: topic.to_owned(),
                })
                .collect(),
        }
    }

    fn tokens(devices: &Devices, topic: &str) -> Vec<String> {
        let devices = devices.for_topic(topic).unwrap();
        devices.into_iter().map(|device| device.token).collect()
    }

    #[test]
    fn phones_can_change_their_token_and_topics() {
        let devices = Devices::in_memory();

        let id = devices
            .register(&registration(None, "t1", &["a", "b", "b"]))
            .unwrap();
        assert_eq!(id.len(), ID_LENGTH);
        assert_eq!(tokens(&devices, "b"), ["t1"]);
        let same = devices
            .register(&registration(Some(&id), "t2", &["a"]))
            .unwrap();

        assert_eq!(same, id);
        assert_eq!(tokens(&devices, "a"), ["t2"]);
        assert_eq!(tokens(&devices, "b"), [""; 0]);
    }

    #[test]
    fn a_token_belongs_to_one_phone() {
        let devices = Devices::in_memory();
        let first = devices.register(&registration(None, "t1", &["a"])).unwrap();
        let second = devices.register(&registration(None, "t2", &["a"])).unwrap();

        // It forgot its identifier.
        assert_eq!(
            devices.register(&registration(None, "t1", &["a"])).unwrap(),
            first
        );
        // It has the token of another entry, which is an old one.
        assert_eq!(
            devices
                .register(&registration(Some(&second), "t1", &["a"]))
                .unwrap(),
            second
        );

        assert_eq!(tokens(&devices, "a"), ["t1"]);
    }

    #[test]
    fn phones_can_be_removed() {
        let devices = Devices::in_memory();
        let id = devices.register(&registration(None, "t1", &["a"])).unwrap();
        let old = devices.for_topic("a").unwrap().remove(0);
        devices
            .register(&registration(Some(&id), "t2", &["a"]))
            .unwrap();

        devices.forget(&old).unwrap();
        assert_eq!(tokens(&devices, "a"), ["t2"]);
        assert_eq!(devices.device(&id).unwrap().unwrap().token, "t2");
        assert_eq!(devices.count().unwrap(), 1);
        devices.remove("d_other").unwrap();
        assert_eq!(tokens(&devices, "a"), ["t2"]);
        devices.remove(&id).unwrap();

        assert_eq!(tokens(&devices, "a"), [""; 0]);
        assert!(devices.device(&id).unwrap().is_none());
        assert_eq!(devices.count().unwrap(), 0);
    }

    #[test]
    fn wrong_registrations_are_refused() {
        let devices = Devices::in_memory();
        let valid = || registration(None, "t1", &["a"]);
        for (wrong, refusal) in [
            (
                Registration {
                    platform: "ios".to_owned(),
                    ..valid()
                },
                error::NOT_FOUND,
            ),
            (
                Registration {
                    delivery: "topic".to_owned(),
                    ..valid()
                },
                error::DEVICE_INVALID,
            ),
            (registration(Some("x"), "t1", &["a"]), error::DEVICE_INVALID),
            (registration(None, "", &["a"]), error::DEVICE_INVALID),
            (registration(None, "../x", &["a"]), error::DEVICE_INVALID),
            (registration(None, "t1", &["a b"]), error::DEVICE_INVALID),
            (
                registration(None, "t1", &["a"; 101]),
                error::DEVICE_TOO_MANY_TOPICS,
            ),
        ] {
            let error = devices.register(&wrong).unwrap_err();
            assert!(matches!(error, RequestError::Refused(given) if given == refusal));
        }
    }

    #[test]
    fn logins_of_ntfy_are_noticed() {
        let devices = Devices::in_memory();
        assert!(!devices.has_logins().unwrap());
        let run = |sql: &str| devices.lock().execute_batch(sql).unwrap();

        run(
            "CREATE TABLE user (user TEXT); CREATE TABLE user_access (topic TEXT);
            INSERT INTO user VALUES ('*')",
        );
        assert!(!devices.has_logins().unwrap());
        run("INSERT INTO user VALUES ('joe')");
        assert!(devices.has_logins().unwrap());
        run("DELETE FROM user; INSERT INTO user_access VALUES ('secret')");

        assert!(devices.has_logins().unwrap());
    }
}
