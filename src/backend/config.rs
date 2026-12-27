//! User configuration: loading, validating, and saving `config.toml`.

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

use jiff::ZonedDateTime;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize, Serializer};
use thiserror::Error;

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

/// Connection settings for one ntfy server.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Base URL of the server, without a trailing slash.
    pub server: String,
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

impl Default for Config {
    fn default() -> Self {
        Self {
            server: "https://ntfy.sh".to_owned(),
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

impl Config {
    /// Build a validated configuration from text typed by the user.
    ///
    /// # Arguments
    ///
    /// * `server` - Server URL; surrounding spaces and trailing slashes are removed
    /// * `topics` - Topic names; blank lines and duplicates are dropped, and a line may hold
    ///   several names separated by commas or whitespace
    /// * `token` - Access token; blank means no token
    ///
    /// # Errors
    ///
    /// Returns `ConfigError::InvalidServer` or `ConfigError::InvalidTopic` on bad input.
    pub fn from_input<S>(server: S, topics: &[TopicLine], token: S) -> Result<Self, ConfigError>
    where
        S: AsRef<str>,
    {
        let server = server.as_ref().trim().trim_end_matches('/');
        let host = server
            .strip_prefix("https://")
            .or_else(|| server.strip_prefix("http://"))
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
            server: server.to_owned(),
            topics: unique_topics,
            ignored,
            token: (!token.is_empty()).then(|| Token(SecretString::from(token))),
            quiet_hours,
        })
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

    /// The quiet hours in progress at a time, by topic.
    pub fn quiet_periods(&self, now: &ZonedDateTime) -> QuietPeriods {
        self.quiet_hours
            .iter()
            .filter_map(|(topic, hours)| Some((topic.clone(), hours.period(now)?)))
            .collect()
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
            Ok(text) => Ok(toml::from_str(&text)?),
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

    #[test]
    fn normalizes_user_input() {
        let config = Config::from_input(
            " https://ntfy.example/ ",
            &[line("cron, builds cron"), line(" "), line("cron")],
            " ",
        )
        .unwrap();

        assert_eq!(config.server, "https://ntfy.example");
        assert_eq!(config.topics, ["cron", "builds"]);
        assert!(config.token.is_none());
    }

    #[test]
    fn rejects_bad_servers_and_topics() {
        for server in ["", "ntfy.sh", "ftp://ntfy.sh", "https://", "https://a b"] {
            let result = Config::from_input(server, &[line("cron")], "");
            assert!(
                matches!(result, Err(ConfigError::InvalidServer)),
                "{server}"
            );
        }
        for topic in ["a/b", "caf\u{e9}", &"x".repeat(65)] {
            let result = Config::from_input("https://ntfy.sh", &[line(topic)], "");
            assert!(
                matches!(result, Err(ConfigError::InvalidTopic(_))),
                "{topic}"
            );
        }
    }

    #[test]
    fn debug_output_hides_the_token() {
        let config = Config::from_input("https://ntfy.sh", &[line("cron")], "tk_secret").unwrap();

        assert!(!format!("{config:?}").contains("tk_secret"));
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
        let config = Config::from_input("https://ntfy.sh", &topics, "tk_secret").unwrap();

        let restored: Config = toml::from_str(&toml::to_string_pretty(&config).unwrap()).unwrap();

        assert_eq!(restored.server, config.server);
        assert_eq!(restored.topics, ["a", "b"]);
        assert_eq!(restored.topic_lines(), topics);
        assert!(!restored.ignores("a"));
        assert!(restored.ignores("b"));
        assert_eq!(restored.token.unwrap().expose(), "tk_secret");
    }

    #[test]
    fn files_from_before_ignored_topics_and_quiet_hours_still_load() {
        let config: Config = toml::from_str("topics = [\"cron\"]").unwrap();

        assert_eq!(config.topic_lines(), [line("cron")]);
    }

    #[cfg(unix)]
    #[test]
    fn saved_file_is_private_and_missing_file_gives_defaults() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("sysntfy-config-{}", std::process::id()));
        let path = directory.join("config.toml");

        assert_eq!(Config::load(&path).unwrap().topics, Vec::<String>::new());
        let config = Config::from_input("https://ntfy.sh", &[line("cron")], "tk_secret").unwrap();
        config.save(&path).unwrap();
        config.save(&path).unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(Config::load(&path).unwrap().topics, ["cron"]);
        fs::remove_dir_all(directory).unwrap();
    }
}
