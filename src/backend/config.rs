//! User configuration: loading, validating, and saving `config.toml`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

use jiff::{Timestamp, ZonedDateTime};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize, Serializer};
use thiserror::Error;
use toml::Table;

use super::quiet_hours::{QuietHours, QuietPeriods};

/// Longest topic name an ntfy server accepts.
const MAX_TOPIC_LENGTH: usize = 64;

/// Reasons the configuration could not be loaded, validated, or saved.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// The file could not be read or written.
    #[error("cannot access the config file: {0}")]
    Io(#[from] io::Error),
    /// The file is not valid TOML, or has unexpected values.
    #[error("cannot parse the config file: {0}")]
    Parse(#[from] toml::de::Error),
    /// The configuration could not be converted to TOML.
    #[error("cannot serialize the config: {0}")]
    Serialize(#[from] toml::ser::Error),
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
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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

/// A line of the topic list in the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopicLine {
    /// Name typed by the user.
    pub name: String,
    /// Whether to show messages from this topic, rather than ignore them.
    pub enabled: bool,
    /// When to hide new messages from this topic until later.
    pub quiet_hours: QuietHours,
}

/// An ntfy server, and what to get from it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    /// Stays the same when the address changes. The history has it for each message.
    pub id: ServerId,
    /// Base URL of the server, without a trailing slash.
    // Before there could be several servers, this had another name.
    #[serde(alias = "server")]
    pub address: String,
    /// Topics to subscribe to.
    pub topics: Vec<String>,
    /// Topics among `topics` whose messages are discarded for now.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ignored: Vec<String>,
    /// Access token for protected topics.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<Token>,
    /// Quiet hours by topic, for the topics where they are not the default ones.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub quiet_hours: BTreeMap<String, QuietHours>,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            id: ServerId::default(),
            address: "https://ntfy.sh".to_owned(),
            topics: Vec::new(),
            ignored: Vec::new(),
            token: None,
            quiet_hours: BTreeMap::new(),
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
        topics: &[TopicLine],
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

        let mut unique_topics: Vec<String> = Vec::with_capacity(topics.len());
        let mut ignored = Vec::new();
        let mut quiet_hours = BTreeMap::new();
        for line in topics {
            for topic in line
                .name
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|topic| !topic.is_empty())
            {
                if !is_valid_topic(topic) {
                    return Err(ConfigError::InvalidTopic(topic.to_owned()));
                }
                if unique_topics.iter().any(|known| known == topic) {
                    continue;
                }
                unique_topics.push(topic.to_owned());
                if !line.enabled {
                    ignored.push(topic.to_owned());
                }
                if line.quiet_hours != QuietHours::default() {
                    quiet_hours.insert(topic.to_owned(), line.quiet_hours.clone());
                }
            }
        }

        let token = token.as_ref().trim();
        Ok(Self {
            id,
            address: address.to_owned(),
            topics: unique_topics,
            ignored,
            token: (!token.is_empty()).then(|| Token(SecretString::from(token))),
            quiet_hours,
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
        self.ignored.iter().any(|ignored| ignored == topic)
    }

    /// The topics as lines to edit in the settings.
    pub fn topic_lines(&self) -> Vec<TopicLine> {
        self.topics
            .iter()
            .map(|topic| TopicLine {
                name: topic.clone(),
                enabled: !self.ignores(topic),
                quiet_hours: self.quiet_hours.get(topic).cloned().unwrap_or_default(),
            })
            .collect()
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

    /// The quiet hours in progress at a time, by topic.
    pub fn quiet_periods(&self, now: &ZonedDateTime) -> QuietPeriods {
        let topics = self.servers.iter().flat_map(|server| {
            let topics = server.quiet_hours.iter();
            topics.map(|(name, hours)| (&server.id, name, hours))
        });
        topics
            .filter_map(|(server, name, hours)| {
                let topic = TopicId {
                    server: server.clone(),
                    name: name.clone(),
                };
                Some((topic, hours.period(now)?))
            })
            .collect()
    }

    /// What to call a topic: its name, and the one of its server if others have such a topic too.
    pub fn label(&self, topic: &TopicId) -> String {
        let is_elsewhere = self
            .servers
            .iter()
            .any(|server| server.id != topic.server && server.topics.contains(&topic.name));
        match self.server(&topic.server) {
            Some(server) if is_elsewhere => format!("{} ({})", topic.name, server.name()),
            Some(_) | None => topic.name.clone(),
        }
    }

    /// Read the text of a file, which can be from before there could be several servers.
    fn parse(text: &str) -> Result<Self, ConfigError> {
        let table: Table = text.parse()?;
        Ok(if table.contains_key("servers") {
            table.try_into()?
        } else {
            Self {
                servers: vec![table.try_into()?],
            }
        })
    }

    /// Load the configuration, or return the default if the file does not exist.
    ///
    /// # Errors
    ///
    /// Returns `ConfigError::Io` or `ConfigError::Parse` if the file exists but is unusable.
    pub fn load<P>(path: P) -> Result<Self, ConfigError>
    where
        P: AsRef<Path>,
    {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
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
        let text = toml::to_string_pretty(self)?;
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        let temporary = path.with_extension("toml.tmp");
        // A leftover file would keep its old permissions, so always start from a new one.
        match fs::remove_file(&temporary) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            Ok(()) | Err(_) => {}
        }
        let mut file = private_file_options().open(&temporary)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        Ok(())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::backend::quiet_hours::tests::nights;

    /// Build an enabled topic line for tests.
    pub fn line(name: &str) -> TopicLine {
        TopicLine {
            name: name.to_owned(),
            enabled: true,
            quiet_hours: QuietHours::default(),
        }
    }

    /// Build the first server for tests.
    pub fn server(address: &str, topics: &[TopicLine], token: &str) -> Server {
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
        assert_eq!(server.topics, ["cron", "builds"]);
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

    #[test]
    fn toml_round_trip_keeps_every_field() {
        let topics = [
            line("a"),
            TopicLine {
                enabled: false,
                quiet_hours: nights(),
                ..line("b")
            },
        ];
        let first = server("https://ntfy.sh", &topics, "tk_secret");
        let other = Server {
            id: ServerId::unique(),
            ..server("https://ntfy.example", &topics, "")
        };
        let config = Config::new(vec![first, other]).unwrap();

        let restored = Config::parse(&toml::to_string_pretty(&config).unwrap()).unwrap();

        for (restored, server) in restored.servers.iter().zip(&config.servers) {
            assert_eq!(restored.id, server.id);
            assert_eq!(restored.address, server.address);
            assert_eq!(restored.topics, ["a", "b"]);
            assert_eq!(restored.topic_lines(), topics);
            assert!(!restored.ignores("a"));
            assert!(restored.ignores("b"));
            assert_eq!(restored.authorization(), server.authorization());
        }
        assert_eq!(restored.servers.len(), 2);
    }

    #[test]
    fn files_from_before_there_were_several_servers_still_load() {
        let old = "
            server = \"https://ntfy.example\"
            topics = [\"cron\", \"builds\"]
            ignored = [\"builds\"]
            token = \"tk_secret\"
            [quiet_hours.cron]
            enabled = true
        ";

        let config = Config::parse(old).unwrap();

        let [server] = config.servers.as_slice() else {
            panic!("expected one server");
        };
        // The messages in the history belong to it.
        assert_eq!(server.id, ServerId::default());
        assert_eq!(server.address, "https://ntfy.example");
        assert_eq!(server.topics, ["cron", "builds"]);
        assert!(server.ignores("builds") && !server.ignores("cron"));
        assert!(server.quiet_hours.get("cron").unwrap().enabled);
        assert_eq!(server.authorization().unwrap(), "Bearer tk_secret");
    }

    #[test]
    fn files_from_before_ignored_topics_and_quiet_hours_still_load() {
        let config = Config::parse("topics = [\"cron\"]").unwrap();

        let server = config.servers.first().unwrap();
        assert_eq!(server.address, "https://ntfy.sh");
        assert_eq!(server.topic_lines(), [line("cron")]);
    }

    #[test]
    fn topics_are_told_apart_by_their_server_only_if_needed() {
        let mut config = config(&["https://a.example:8080/x", "https://b.example"]);
        let first = config.servers.first_mut().unwrap();
        first.topics.push("mail".to_owned());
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
    fn saved_file_is_private_and_missing_file_gives_defaults() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("sysntfy-config-{}", std::process::id()));
        let path = directory.join("config.toml");

        let default = Config::load(&path).unwrap();
        let topics: Vec<_> = default.servers.iter().map(|it| it.topics.len()).collect();
        assert_eq!(topics, [0]);
        let config = config(&["https://ntfy.sh"]);
        config.save(&path).unwrap();
        config.save(&path).unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let restored = Config::load(&path).unwrap();
        assert_eq!(restored.servers.first().unwrap().topics, ["cron"]);
        fs::remove_dir_all(directory).unwrap();
    }
}
