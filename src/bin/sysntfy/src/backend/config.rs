//! User configuration: loading, validating, and saving `config.json`.

use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

use jiff::{Timestamp, ZonedDateTime};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;
use thiserror::Error;

use super::{
    old_config,
    quiet_hours::{QuietHours, QuietPeriods, file_format},
};

/// Longest topic name an ntfy server accepts.
const MAX_TOPIC_LENGTH: usize = 64;

/// Reasons the configuration could not be loaded, validated, or saved.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// The file could not be read or written.
    #[error("cannot access the config file: {0}")]
    Io(#[from] io::Error),
    /// The file is not valid JSON, or has unexpected values.
    #[error("cannot parse the config file: {0}")]
    Json(#[from] serde_json::Error),
    /// The old file is not valid TOML, or has unexpected values.
    #[error("cannot parse the old config file: {0}")]
    Toml(#[from] toml::de::Error),
    /// The server address is not an HTTP(S) URL.
    #[error("the server must start with http:// or https://")]
    InvalidServer,
    /// The same address is there twice.
    #[error("the server {0} is there twice")]
    DuplicateServer(String),
    /// A topic name contains characters ntfy does not allow.
    #[error("invalid topic \"{0}\": use up to 64 letters, digits, '-' or '_'")]
    InvalidTopic(String),
}

/// An ntfy access token. `SecretString` keeps it out of `Debug` output and logs.
#[derive(Debug, Clone, Deserialize)]
pub struct Token(SecretString);

impl Token {
    /// The token in clear text.
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

// `secrecy` does not derive `Serialize`, so that writing out a secret is always deliberate.
impl Serialize for Token {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.expose())
    }
}

/// Identifies a server, also after its address has changed.
///
/// It is empty for the server from before there could be several. The messages in the history that
/// do not say where they are from belong to it.
// "transparent" saves it like the text in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Hash)]
#[serde(transparent)]
pub struct ServerId(String);

impl ServerId {
    /// Identify a new server. Nobody can add two of them in the same nanosecond.
    pub fn unique() -> Self {
        Self(Timestamp::now().as_nanosecond().to_string())
    }

    /// The identifier as it is saved.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for ServerId {
    fn from(id: String) -> Self {
        Self(id)
    }
}

/// A topic on one of the servers.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TopicId {
    /// The server.
    pub server: ServerId,
    /// Name on the server.
    pub name: String,
}

/// A topic to subscribe to, and a line of the topic list in the settings.
// In alphabetical order, as the Mac app writes them. This is also true for the other structs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topic {
    /// Whether to show messages from this topic, rather than ignore them.
    #[serde(rename = "isEnabled")]
    pub enabled: bool,
    /// Name on the server.
    pub name: String,
    /// When to hide new messages from this topic until later.
    #[serde(rename = "quietHours", default, with = "file_format")]
    pub quiet_hours: QuietHours,
}

/// An ntfy server, and what to get from it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Server {
    /// Base URL of the server, without a trailing slash.
    pub address: String,
    /// Stays the same when the address changes. The history has it for each message.
    pub id: ServerId,
    /// Access token for protected topics.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<Token>,
    /// Topics to subscribe to.
    pub topics: Vec<Topic>,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            address: "https://ntfy.sh".to_owned(),
            id: ServerId::default(),
            token: None,
            topics: Vec::new(),
        }
    }
}

fn is_valid_topic(topic: &str) -> bool {
    (1..=MAX_TOPIC_LENGTH).contains(&topic.len())
        && topic
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Restrict new files to their owner. Only Unix has these permission bits.
fn private_file_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// Read a file, or return `None` if it does not exist.
fn read_if_exists(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Server {
    /// Build a validated server from text typed by the user.
    ///
    /// # Arguments
    ///
    /// * `id` - Identifier of the server
    /// * `address` - Server URL; surrounding spaces and trailing slashes are removed
    /// * `topics` - Topic names; blank lines and duplicates are dropped, and a line may hold
    ///   several names separated by commas or whitespace
    /// * `token` - Access token; blank means no token
    ///
    /// # Errors
    ///
    /// Returns `ConfigError::InvalidServer` or `ConfigError::InvalidTopic` on bad input.
    pub fn from_input<S>(
        id: ServerId,
        address: S,
        topics: &[Topic],
        token: S,
    ) -> Result<Self, ConfigError>
    where
        S: AsRef<str>,
    {
        let address = address.as_ref().trim().trim_end_matches('/');
        let host = address
            .strip_prefix("https://")
            .or_else(|| address.strip_prefix("http://"))
            .unwrap_or_default();
        if host.is_empty() || host.contains(char::is_whitespace) {
            return Err(ConfigError::InvalidServer);
        }

        let mut unique_topics: Vec<Topic> = Vec::with_capacity(topics.len());
        for line in topics {
            for name in line
                .name
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|name| !name.is_empty())
            {
                if !is_valid_topic(name) {
                    return Err(ConfigError::InvalidTopic(name.to_owned()));
                }
                if unique_topics.iter().any(|known| known.name == name) {
                    continue;
                }
                unique_topics.push(Topic {
                    enabled: line.enabled,
                    name: name.to_owned(),
                    quiet_hours: line.quiet_hours.clone(),
                });
            }
        }

        let token = token.as_ref().trim();
        Ok(Self {
            address: address.to_owned(),
            id,
            token: (!token.is_empty()).then(|| Token(SecretString::from(token))),
            topics: unique_topics,
        })
    }

    /// The address without `https://`, to tell the servers apart.
    pub fn name(&self) -> &str {
        self.address
            .split_once("://")
            .map_or(self.address.as_str(), |(_, name)| name)
    }

    /// Value of the `Authorization` header, if there is a token.
    pub fn authorization(&self) -> Option<String> {
        self.token
            .as_ref()
            .map(|token| format!("Bearer {}", token.expose()))
    }

    /// Whether messages from a topic are to be discarded.
    pub fn ignores<S>(&self, topic: S) -> bool
    where
        S: AsRef<str>,
    {
        let topic = topic.as_ref();
        self.topics
            .iter()
            .any(|known| known.name == topic && !known.enabled)
    }
}

/// The settings: the servers, and everything about them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// The servers, in the order in which they were added.
    pub servers: Vec<Server>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            servers: vec![Server::default()],
        }
    }
}

impl Config {
    /// Build a configuration from servers that are already validated.
    ///
    /// # Errors
    ///
    /// Returns `ConfigError::DuplicateServer` if two of them have the same address.
    pub fn new(servers: Vec<Server>) -> Result<Self, ConfigError> {
        let mut known = BTreeSet::new();
        for server in &servers {
            if !known.insert(server.address.as_str()) {
                return Err(ConfigError::DuplicateServer(server.address.clone()));
            }
        }
        Ok(Self { servers })
    }

    /// Find a server.
    pub fn server(&self, id: &ServerId) -> Option<&Server> {
        self.servers.iter().find(|server| server.id == *id)
    }

    /// Whether a topic is in the settings.
    pub fn has_topic(&self, topic: &TopicId) -> bool {
        self.server(&topic.server)
            .is_some_and(|server| server.topics.iter().any(|known| known.name == topic.name))
    }

    /// The quiet hours in progress at a time, by topic.
    pub fn quiet_periods(&self, now: &ZonedDateTime) -> QuietPeriods {
        let topics = self.servers.iter().flat_map(|server| {
            let topics = server.topics.iter();
            topics.map(|topic| (&server.id, topic))
        });
        topics
            .filter_map(|(server, topic)| {
                let period = topic.quiet_hours.period(now)?;
                let topic = TopicId {
                    server: server.clone(),
                    name: topic.name.clone(),
                };
                Some((topic, period))
            })
            .collect()
    }

    /// What to call a topic: its name, and the one of its server if others have such a topic too.
    pub fn label(&self, topic: &TopicId) -> String {
        let is_elsewhere = self.servers.iter().any(|server| {
            server.id != topic.server && server.topics.iter().any(|it| it.name == topic.name)
        });
        match self.server(&topic.server) {
            Some(server) if is_elsewhere => format!("{} ({})", topic.name, server.name()),
            Some(_) | None => topic.name.clone(),
        }
    }

    /// Read the text of a file, which can be from before there could be several servers.
    fn parse(text: &str) -> Result<Self, serde_json::Error> {
        /// What there was instead of [`Server`].
        #[derive(Deserialize)]
        struct Single {
            server: String,
            token: Option<Token>,
            topics: Vec<Topic>,
        }

        let file: Value = serde_json::from_str(text)?;
        if file.get("servers").is_some() {
            return serde_json::from_value(file);
        }
        let single: Single = serde_json::from_value(file)?;
        Ok(Self {
            servers: vec![Server {
                address: single.server,
                id: ServerId::default(),
                token: single.token,
                topics: single.topics,
            }],
        })
    }

    /// Load the configuration, or return the default if there is none.
    ///
    /// If the file does not exist, this reads the `config.toml` next to it, which older versions
    /// had.
    ///
    /// # Errors
    ///
    /// Returns an error if a file exists but is unusable.
    pub fn load<P>(path: P) -> Result<Self, ConfigError>
    where
        P: AsRef<Path>,
    {
        let path = path.as_ref();
        if let Some(text) = read_if_exists(path)? {
            return Ok(Self::parse(&text)?);
        }
        match read_if_exists(&path.with_extension("toml"))? {
            Some(text) => Ok(Self {
                servers: old_config::servers(&text)?,
            }),
            None => Ok(Self::default()),
        }
    }

    /// The text of the file, which is the same one that the Mac app would write. So saving on
    /// another computer only changes the lines with something new.
    fn to_json(&self) -> Result<String, serde_json::Error> {
        let text = serde_json::to_string_pretty(self)?;
        let lines = text.lines().map(|line| {
            let indentation = line.chars().take_while(|c| *c == ' ').collect::<String>();
            // No key has a quotation mark, so the first match in a line is the end of its key.
            line.replacen("\": ", "\" : ", 1).replacen(
                " : []",
                &format!(" : [\n\n{indentation}]"),
                1,
            )
        });
        Ok(lines.collect::<Vec<_>>().join("\n"))
    }

    /// Save the configuration to a file only the current user can read.
    ///
    /// The text goes to a temporary file that then replaces the old one, so a crash
    /// never leaves a half-written configuration behind.
    ///
    /// # Errors
    ///
    /// Returns `ConfigError::Io` if the file cannot be written.
    pub fn save<P>(&self, path: P) -> Result<(), ConfigError>
    where
        P: AsRef<Path>,
    {
        let path = path.as_ref();
        let text = self.to_json()?;
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        // If it is a link, such as to a repository that several computers share, it has to stay one.
        // This fails if there is no file yet.
        let file = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let temporary = file.with_extension("json.tmp");
        // A leftover file would keep its old permissions, so always start from a new one.
        match fs::remove_file(&temporary) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            Ok(()) | Err(_) => {}
        }
        let mut output = private_file_options().open(&temporary)?;
        output.write_all(text.as_bytes())?;
        output.sync_all()?;
        fs::rename(&temporary, file)?;
        Ok(())
    }
}

#[cfg(test)]
pub mod tests {
    use jiff::civil::Time;

    use super::*;

    /// Build an enabled topic line for tests.
    pub fn line(name: &str) -> Topic {
        Topic {
            name: name.to_owned(),
            enabled: true,
            quiet_hours: QuietHours::default(),
        }
    }

    /// Build the first server for tests.
    pub fn server(address: &str, topics: &[Topic], token: &str) -> Server {
        Server::from_input(ServerId::default(), address, topics, token).unwrap()
    }

    /// Build a configuration with a server for each address, which all have the topic "cron".
    ///
    /// The identifier of the first one is empty, and the others have their address.
    pub fn config(addresses: &[&str]) -> Config {
        let servers = addresses.iter().enumerate().map(|(index, address)| Server {
            id: ServerId(if index == 0 { "" } else { address }.to_owned()),
            ..server(address, &[line("cron")], "")
        });
        Config::new(servers.collect()).unwrap()
    }

    #[test]
    fn normalizes_user_input() {
        let server = server(
            " https://ntfy.example/ ",
            &[line("cron, builds cron"), line(" "), line("cron")],
            " ",
        );

        assert_eq!(server.address, "https://ntfy.example");
        assert_eq!(server.topics, [line("cron"), line("builds")]);
        assert!(server.token.is_none());
    }

    #[test]
    fn rejects_bad_servers_and_topics() {
        let from_input = |address, topic| {
            Server::from_input(ServerId::default(), address, &[line(topic)], "").map(|_| ())
        };
        for address in ["", "ntfy.sh", "ftp://ntfy.sh", "https://", "https://a b"] {
            let result = from_input(address, "cron");
            assert!(
                matches!(result, Err(ConfigError::InvalidServer)),
                "{address}"
            );
        }
        for topic in ["a/b", "caf\u{e9}", &"x".repeat(65)] {
            let result = from_input("https://ntfy.sh", topic);
            assert!(
                matches!(result, Err(ConfigError::InvalidTopic(_))),
                "{topic}"
            );
        }
    }

    #[test]
    fn rejects_the_same_server_twice() {
        let servers = vec![server("https://a.example", &[], ""); 2];

        let result = Config::new(servers);

        assert!(matches!(result, Err(ConfigError::DuplicateServer(_))));
    }

    #[test]
    fn debug_output_hides_the_token() {
        let server = server("https://ntfy.sh", &[line("cron")], "tk_secret");

        assert!(!format!("{server:?}").contains("tk_secret"));
    }

    /// The Mac app has the same test with the same file, so that they can share one.
    #[test]
    fn file_is_written_like_the_mac_app_writes_it() {
        let shared = include_str!("../../../../../macos/Tests/config.json");

        let config = Config::parse(shared).unwrap();

        assert_eq!(config.to_json().unwrap(), shared);
        let [first, second] = config.servers.as_slice() else {
            panic!("expected two servers");
        };
        let cron = Topic {
            quiet_hours: QuietHours {
                enabled: true,
                start: Time::constant(22, 30, 0, 0),
                end: Time::constant(7, 5, 0, 0),
                days: [true, false, true, false, true, false, true],
            },
            ..line("cron")
        };
        let builds = Topic {
            enabled: false,
            ..line("builds")
        };
        assert_eq!(first.topics, [cron, builds]);
        assert!(first.ignores("builds") && !first.ignores("cron"));
        assert_eq!(first.authorization().unwrap(), "Bearer tk_secret");
        let days: Vec<_> = second.topics.iter().map(|it| it.quiet_hours.days).collect();
        assert_eq!(days, [[false; 7]]);
        assert!(second.token.is_none());
    }

    #[test]
    fn files_from_before_there_were_several_servers_still_load() {
        let old = r#"{"server": "https://ntfy.example", "token": "tk_secret",
            "topics": [{"name": "cron", "isEnabled": true}]}"#;

        let config = Config::parse(old).unwrap();

        let [server] = config.servers.as_slice() else {
            panic!("expected one server");
        };
        // The messages in the history belong to it.
        assert_eq!(server.id, ServerId::default());
        assert_eq!(server.address, "https://ntfy.example");
        assert_eq!(server.topics, [line("cron")]);
        assert_eq!(server.authorization().unwrap(), "Bearer tk_secret");
    }

    #[test]
    fn broken_files_are_refused() {
        let topic = |start: i64| {
            format!(
                r#"{{"server": "https://a.example", "topics": [{{"name": "a", "isEnabled": true,
                "quietHours": {{"days": [], "end": 0, "isEnabled": true, "start": {start}}}}}]}}"#
            )
        };
        assert!(Config::parse(&topic(1439)).is_ok());
        for text in [
            "{",
            "{}",
            r#"{"servers": [{"id": ""}]}"#,
            &topic(1440),
            &topic(-1),
        ] {
            assert!(Config::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn topics_are_told_apart_by_their_server_only_if_needed() {
        let mut config = config(&["https://a.example:8080/x", "https://b.example"]);
        let first = config.servers.first_mut().unwrap();
        first.topics.push(line("mail"));
        let label = |server: &str, name: &str| {
            config.label(&TopicId {
                server: ServerId(server.to_owned()),
                name: name.to_owned(),
            })
        };

        assert_eq!(label("", "cron"), "cron (a.example:8080/x)");
        assert_eq!(label("https://b.example", "cron"), "cron (b.example)");
        assert_eq!(label("", "mail"), "mail");
        assert_eq!(label("gone", "cron"), "cron");
    }

    #[cfg(unix)]
    #[test]
    fn saved_file_is_private_and_replaces_the_old_one() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("sysntfy-config-{}", std::process::id()));
        let path = directory.join("config.json");
        let topics = || {
            let servers = Config::load(&path).unwrap().servers;
            servers.into_iter().flat_map(|server| server.topics)
        };
        assert_eq!(topics().count(), 0);

        fs::create_dir_all(&directory).unwrap();
        fs::write(path.with_extension("toml"), "topics = [\"old\"]").unwrap();
        assert!(topics().eq([line("old")]));

        let config = config(&["https://ntfy.sh"]);
        config.save(&path).unwrap();
        config.save(&path).unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(topics().eq([line("cron")]));
        fs::remove_dir_all(directory).unwrap();
    }

    /// The file can be in a repository, with a link to it.
    #[cfg(unix)]
    #[test]
    fn link_stays_a_link() {
        let directory = std::env::temp_dir().join(format!("sysntfy-link-{}", std::process::id()));
        let [link, file] = ["app", "repository"].map(|name| {
            fs::create_dir_all(directory.join(name)).unwrap();
            directory.join(name).join("config.json")
        });
        Config::default().save(&file).unwrap();
        std::os::unix::fs::symlink("../repository/config.json", &link).unwrap();

        config(&["https://a.example"]).save(&link).unwrap();

        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        let saved = Config::load(&file).unwrap().servers.remove(0);
        assert_eq!(saved.address, "https://a.example");
        fs::remove_dir_all(directory).unwrap();
    }
}
