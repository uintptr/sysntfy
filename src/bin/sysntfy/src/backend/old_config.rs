//! Reads `config.toml`, which had the settings before version 1.0.9.

use std::collections::BTreeMap;

use serde::Deserialize;
use toml::{Table, de::Error};

use super::{
    config::{Server, ServerId, Token, Topic},
    quiet_hours::QuietHours,
};

#[derive(Deserialize)]
struct OldServer {
    #[serde(default)]
    id: ServerId,
    // Before there could be several servers, this had another name.
    #[serde(alias = "server")]
    address: Option<String>,
    #[serde(default)]
    topics: Vec<String>,
    /// Topics among `topics` that are turned off.
    #[serde(default)]
    ignored: Vec<String>,
    token: Option<Token>,
    /// By topic, if they are not the default ones.
    #[serde(default)]
    quiet_hours: BTreeMap<String, QuietHours>,
}

#[derive(Deserialize)]
struct OldConfig {
    servers: Vec<OldServer>,
}

impl From<OldServer> for Server {
    fn from(mut old: OldServer) -> Self {
        let topics = old.topics.into_iter().map(|name| Topic {
            enabled: !old.ignored.contains(&name),
            quiet_hours: old.quiet_hours.remove(&name).unwrap_or_default(),
            name,
        });
        Self {
            topics: topics.collect(),
            address: old.address.unwrap_or_else(|| Self::default().address),
            id: old.id,
            token: old.token,
        }
    }
}

/// Read the servers from the text of a file.
///
/// # Errors
///
/// Returns an error if the text is not TOML, or has unexpected values.
pub fn servers(text: &str) -> Result<Vec<Server>, Error> {
    let table: Table = text.parse()?;
    let servers = if table.contains_key("servers") {
        table.try_into::<OldConfig>()?.servers
    } else {
        vec![table.try_into()?]
    };
    Ok(servers.into_iter().map(Server::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{config::tests::line, quiet_hours::tests::nights};

    #[test]
    fn file_with_several_servers_is_read() {
        let old = "
            [[servers]]
            id = \"\"
            address = \"https://ntfy.sh\"
            topics = [\"cron\"]
            [[servers]]
            id = \"1\"
            address = \"https://ntfy.example\"
            topics = [\"cron\", \"builds\"]
            ignored = [\"builds\"]
            token = \"tk_secret\"
            [servers.quiet_hours.cron]
            enabled = true
            start = \"18:00:00\"
            end = \"09:00:00\"
            days = [false, false, false, false, false, false, false]
        ";

        let servers = servers(old).unwrap();

        let [first, second] = servers.as_slice() else {
            panic!("expected two servers");
        };
        assert_eq!(first.id, ServerId::default());
        assert_eq!(first.topics, [line("cron")]);
        assert_eq!(second.id.as_str(), "1");
        assert_eq!(second.address, "https://ntfy.example");
        let cron = Topic {
            quiet_hours: nights(),
            ..line("cron")
        };
        let builds = Topic {
            enabled: false,
            ..line("builds")
        };
        assert_eq!(second.topics, [cron, builds]);
        assert_eq!(second.authorization().unwrap(), "Bearer tk_secret");
    }

    #[test]
    fn file_from_before_there_were_several_servers_is_read() {
        let servers = servers("server = \"https://a.example\"\ntopics = [\"cron\"]").unwrap();

        let [server] = servers.as_slice() else {
            panic!("expected one server");
        };
        // The messages in the history belong to it.
        assert_eq!(server.id, ServerId::default());
        assert_eq!(server.address, "https://a.example");
        assert_eq!(server.topics, [line("cron")]);
    }
}
