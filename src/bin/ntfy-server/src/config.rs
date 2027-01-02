//! The settings, which are in the same file as those of ntfy: `server.yml`.

use std::{
    collections::BTreeMap,
    fs,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs},
    path::{Path, PathBuf},
};

use anyhow::{Context, bail, ensure};
use serde::Deserialize;
use serde_json::Value;

use crate::{apns, times};

/// Settings of ntfy that restrict who can do what. It would be dangerous to ignore them.
const LOGIN_SETTINGS: [&str; 5] = [
    "auth-default-access",
    "auth-users",
    "auth-access",
    "auth-tokens",
    "require-login",
];
/// Settings of ntfy that make no difference here.
const NEEDLESS_SETTINGS: [&str; 1] = ["behind-proxy"];

/// Whether the start page has a feed with all messages, which everyone can read who can open it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Feed {
    /// Nobody can see messages without the name of their topic.
    #[default]
    Off,
    /// Everybody can see all messages and topics.
    On,
}

/// The settings as they are in the file. As in ntfy, their names can have "_" in place of "-".
#[derive(Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct ServerYml {
    #[serde(alias = "base_url")]
    base_url: String,
    #[serde(alias = "listen_http")]
    listen_http: String,
    #[serde(alias = "cache_file")]
    cache_file: PathBuf,
    #[serde(alias = "cache_duration")]
    cache_duration: String,
    #[serde(alias = "auth_file")]
    auth_file: Option<PathBuf>,
    #[serde(alias = "upstream_base_url")]
    upstream_base_url: String,
    #[serde(alias = "apns_key_file")]
    apns_key_file: PathBuf,
    #[serde(alias = "apns_key_id")]
    apns_key_id: String,
    #[serde(alias = "apns_team_id")]
    apns_team_id: String,
    #[serde(alias = "apns_bundle_id")]
    apns_bundle_id: String,
    #[serde(alias = "topic_icon_dir")]
    topic_icon_dir: Option<PathBuf>,
    #[serde(alias = "live_feed")]
    live_feed: bool,
    #[serde(alias = "log_level")]
    log_level: String,
    /// Everything else.
    #[serde(flatten)]
    others: BTreeMap<String, Value>,
}

/// The settings of the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Address of the server, exactly as it is in the apps.
    pub base_url: String,
    /// Where to listen. The first address that works is enough.
    pub listen: Vec<SocketAddr>,
    /// Database with the messages.
    pub messages: PathBuf,
    /// How long to keep them, in seconds.
    pub keep: i64,
    /// Database with the phones.
    pub devices: Option<PathBuf>,
    /// Another ntfy server that the official iPhone app depends on.
    pub upstream: Option<String>,
    /// How to send notifications to our own iPhone app.
    pub apns: Option<apns::Settings>,
    /// Folder with the pictures of topics.
    pub icons: Option<PathBuf>,
    /// Whether the start page shows all messages.
    pub feed: Feed,
    /// How much to log: "error", "warn", "info", "debug" or "trace".
    pub log_level: String,
    /// Settings in the file that this server does not have.
    pub unknown: Vec<String>,
}

impl Default for ServerYml {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            listen_http: ":80".to_owned(),
            cache_file: PathBuf::new(),
            cache_duration: "12h".to_owned(),
            auth_file: None,
            upstream_base_url: String::new(),
            apns_key_file: PathBuf::new(),
            apns_key_id: String::new(),
            apns_team_id: String::new(),
            apns_bundle_id: String::new(),
            topic_icon_dir: None,
            live_feed: false,
            log_level: "info".to_owned(),
            others: BTreeMap::new(),
        }
    }
}

/// Whether the value of a setting for logins restricts anything.
fn is_restriction(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Array(list) => !list.is_empty(),
        Value::String(text) => !["", "read-write", "rw"].contains(&text.as_str()),
        Value::Bool(true) | Value::Number(_) | Value::Object(_) => true,
    }
}

fn apns_settings(file: &ServerYml) -> anyhow::Result<Option<apns::Settings>> {
    let settings = apns::Settings {
        key_file: file.apns_key_file.clone(),
        key_id: file.apns_key_id.clone(),
        team_id: file.apns_team_id.clone(),
        bundle_id: file.apns_bundle_id.clone(),
    };
    let is_missing = [
        settings.key_file.as_os_str().is_empty(),
        settings.key_id.is_empty(),
        settings.team_id.is_empty(),
        settings.bundle_id.is_empty(),
    ];
    if is_missing == [true; 4] {
        return Ok(None);
    }
    ensure!(
        is_missing == [false; 4],
        "if one of apns-key-file, apns-key-id, apns-team-id and apns-bundle-id is set, all of them \
         must be set"
    );
    ensure!(
        file.auth_file.is_some(),
        "the apns- settings need auth-file, which has the phones"
    );
    Ok(Some(settings))
}

/// Check the address of a server, and remove what makes no difference. `None` is for no address.
///
/// The apps change what the user typed in the same way, and only recognize their topics if both are
/// the same.
fn server_address(setting: &str, address: &str) -> anyhow::Result<Option<String>> {
    let address = address.trim_end_matches('/').to_lowercase();
    if address.is_empty() {
        return Ok(None);
    }
    let name = address
        .strip_prefix("https://")
        .or_else(|| address.strip_prefix("http://"));
    ensure!(
        name.is_some_and(|name| !name.contains('/')),
        "{setting} has to be like https://ntfy.example.com, with nothing after the name"
    );
    Ok(Some(address))
}

/// Find out where to listen. Without an address, as in ":80", it is all addresses of this computer.
fn listen_addresses(text: &str) -> anyhow::Result<Vec<SocketAddr>> {
    if let Some(port) = text.strip_prefix(':') {
        let port = port.parse()?;
        // IPv6 also gets connections over IPv4, but a computer can have it turned off.
        return Ok(vec![
            (Ipv6Addr::UNSPECIFIED, port).into(),
            (Ipv4Addr::UNSPECIFIED, port).into(),
        ]);
    }
    Ok(text.to_socket_addrs()?.collect())
}

impl Config {
    fn parse(text: &str) -> anyhow::Result<Self> {
        let mut file: ServerYml = if text.lines().all(|line| {
            let line = line.trim();
            line.is_empty() || line.starts_with('#')
        }) {
            ServerYml::default()
        } else {
            serde_saphyr::from_str(text)?
        };
        let is_one_of =
            |names: &[&str], name: &str| names.contains(&name.replace('_', "-").as_str());
        if let Some((name, _)) = file
            .others
            .iter()
            .find(|(name, value)| is_one_of(&LOGIN_SETTINGS, name) && is_restriction(value))
        {
            bail!("{name} is set, but this server has no logins: everyone could read everything");
        }
        // For SQLite, no name would be a database that is gone after a restart.
        file.auth_file = file.auth_file.filter(|file| !file.as_os_str().is_empty());
        ensure!(
            !file.cache_file.as_os_str().is_empty(),
            "cache-file is missing"
        );
        let apns = apns_settings(&file)?;
        let base_url = server_address("base-url", &file.base_url)?;
        let upstream = server_address("upstream-base-url", &file.upstream_base_url)?;
        ensure!(
            base_url.is_some() || (apns.is_none() && upstream.is_none()),
            "base-url is missing, which phones need"
        );
        ensure!(
            upstream.is_none() || upstream != base_url,
            "upstream-base-url is this server, which would send each message to itself forever"
        );
        let icons = file
            .topic_icon_dir
            .filter(|folder| !folder.as_os_str().is_empty());
        ensure!(
            base_url.is_some() || icons.is_none(),
            "base-url is missing, which the pictures in topic-icon-dir need"
        );
        let keep = times::duration(&file.cache_duration)
            .filter(|seconds| *seconds > 0)
            .with_context(|| format!("cache-duration cannot be '{}'", file.cache_duration))?;
        Ok(Self {
            listen: listen_addresses(&file.listen_http)
                .with_context(|| format!("listen-http cannot be '{}'", file.listen_http))?,
            base_url: base_url.unwrap_or_default(),
            messages: file.cache_file,
            keep,
            devices: file.auth_file,
            upstream,
            apns,
            icons,
            feed: if file.live_feed { Feed::On } else { Feed::Off },
            log_level: file.log_level.to_lowercase(),
            unknown: file
                .others
                .into_keys()
                .filter(|name| !is_one_of(&NEEDLESS_SETTINGS, name))
                .collect(),
        })
    }

    /// Read the settings.
    ///
    /// # Arguments
    ///
    /// * `file` - The file with them
    ///
    /// # Errors
    ///
    /// Returns an error if it cannot be read, or if something in it is not right.
    pub fn load<P>(file: P) -> anyhow::Result<Self>
    where
        P: AsRef<Path>,
    {
        let name = file.as_ref().display();
        let text = fs::read_to_string(&file).with_context(|| format!("cannot read {name}"))?;
        Self::parse(&text).with_context(|| format!("cannot use {name}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APNS: &str = "
        apns-key-file: /data/key.p8
        apns-key-id: KEY
        apns-team-id: TEAM
        apns-bundle-id: com.example.app
    ";

    /// Remove the spaces in front of lines, which mean something in YAML.
    fn parse(text: &str) -> anyhow::Result<Config> {
        let lines: Vec<&str> = text.lines().map(str::trim_start).collect();
        Config::parse(&lines.join("\n"))
    }

    fn error(text: &str) -> String {
        format!("{:#}", parse(text).unwrap_err())
    }

    #[test]
    fn a_file_of_ntfy_works() {
        let config = parse(&format!(
            "# Settings
            base-url: \"https://ntfy.example.com\"
            listen-http: \":8005\"
            behind-proxy: true
            cache-file: '/data/cache.db'
            cache-duration: \"168h\"
            auth-file: /data/user.db
            upstream-base-url: https://ntfy.sh
            visitor-request-limit-burst: 60
            web-root: disable
            topic-icon-dir: /data/icons
            live-feed: true
            {APNS}"
        ))
        .unwrap();

        assert_eq!(
            config,
            Config {
                base_url: "https://ntfy.example.com".to_owned(),
                listen: vec![
                    "[::]:8005".parse().unwrap(),
                    "0.0.0.0:8005".parse().unwrap()
                ],
                messages: "/data/cache.db".into(),
                keep: 604_800,
                devices: Some("/data/user.db".into()),
                upstream: Some("https://ntfy.sh".to_owned()),
                apns: Some(apns::Settings {
                    key_file: "/data/key.p8".into(),
                    key_id: "KEY".to_owned(),
                    team_id: "TEAM".to_owned(),
                    bundle_id: "com.example.app".to_owned(),
                }),
                icons: Some("/data/icons".into()),
                feed: Feed::On,
                log_level: "info".to_owned(),
                unknown: vec![
                    "visitor-request-limit-burst".to_owned(),
                    "web-root".to_owned()
                ],
            }
        );
    }

    #[test]
    fn most_settings_have_a_default() {
        let config = parse("cache-file: a.db\nlisten-http: 127.0.0.1:1").unwrap();

        assert_eq!(config.listen, ["127.0.0.1:1".parse().unwrap()]);
        assert_eq!(config.keep, 43_200);
        assert_eq!(
            (config.upstream, config.apns, config.devices, config.icons),
            (None, None, None, None)
        );
        // Messages are only for everyone to see if somebody asks for it.
        assert_eq!(config.feed, Feed::Off);
    }

    #[test]
    fn settings_for_logins_are_fine_if_everyone_may_do_everything() {
        let config = parse(
            "cache-file: a.db
            auth-default-access: read-write
            auth-users: []
            require-login: false",
        );

        assert!(config.is_ok());
    }

    #[test]
    fn names_can_have_underscores() {
        let config = parse(
            "cache_file: a.db
            auth_file: b.db
            base_url: https://ntfy.example.com
            behind_proxy: true
            apns_key_file: /data/key.p8
            apns_key_id: 1234567890
            apns_team_id: TEAM
            apns_bundle_id: com.example.app
            topic_icon_dir: icons",
        )
        .unwrap();

        assert_eq!(config.messages, Path::new("a.db"));
        assert_eq!(config.devices, Some("b.db".into()));
        assert_eq!(config.icons, Some("icons".into()));
        assert_eq!(config.apns.unwrap().key_id, "1234567890");
        assert_eq!(config.unknown, Vec::<String>::new());
    }

    #[test]
    fn addresses_are_written_as_in_the_apps() {
        let config = parse(
            "cache-file: a.db
            base-url: https://Ntfy.example.com/
            upstream-base-url: https://ntfy.sh/",
        )
        .unwrap();

        assert_eq!(config.base_url, "https://ntfy.example.com");
        assert_eq!(config.upstream.as_deref(), Some("https://ntfy.sh"));
    }

    #[test]
    fn mistakes_are_explained() {
        for (text, expected) in [
            ("# nothing", "cache-file is missing"),
            (
                "cache-file: a.db\nauth-default-access: deny-all",
                "no logins",
            ),
            (
                "cache-file: a.db\nauth_default_access: deny-all",
                "no logins",
            ),
            (
                "cache-file: a.db\nbase-url: ntfy.example.com",
                "base-url has to be like https://",
            ),
            (
                "cache-file: a.db\nbase-url: https://example.com/ntfy",
                "nothing after the name",
            ),
            (
                "cache-file: a.db\nbase-url: https://a.com\nupstream-base-url: https://A.com/",
                "upstream-base-url is this server",
            ),
            ("cache-file: a.db\ncache-duration: long", "cannot be 'long'"),
            ("cache-file: a.db\ncache-duration: 0h", "cannot be '0h'"),
            (
                "cache-file: a.db\nlisten-http: \":x\"",
                "listen-http cannot be ':x'",
            ),
            (
                "cache-file: a.db\napns-key-id: KEY",
                "all of them must be set",
            ),
            (&format!("cache-file: a.db\n{APNS}"), "need auth-file"),
            (
                &format!("cache-file: a.db\nauth-file: \"\"\n{APNS}"),
                "need auth-file",
            ),
            (
                &format!("cache-file: a.db\nauth-file: b.db\n{APNS}"),
                "base-url is missing",
            ),
            (
                "cache-file: a.db\nupstream-base-url: https://ntfy.sh",
                "base-url is missing",
            ),
            (
                "cache-file: a.db\ntopic-icon-dir: icons",
                "base-url is missing",
            ),
        ] {
            let error = error(text);
            assert!(error.contains(expected), "{text}: {error}");
        }
    }
}
