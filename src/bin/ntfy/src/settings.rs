//! The settings, for what is the same every time. They are next to the ones of the sysntfy app, whose
//! server is used if there is no other.

use std::{
    env,
    error::Error,
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use directories::ProjectDirs;
use secrecy::SecretString;
use serde::{Deserialize, de::DeserializeOwned};

/// What to use when the command line does not say it. There is no token in here, because people
/// share such files: it can be in the environment variable `NTFY_TOKEN`.
#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Address of the server.
    pub server: Option<String>,
    /// Topic to send to, and to listen to.
    pub topic: Option<String>,
}

/// A server, and how to log in to it.
#[derive(Debug, Deserialize)]
pub struct Server {
    /// Its address.
    pub address: String,
    /// Access token, which no other server may get.
    pub token: Option<SecretString>,
}

/// The part of the app's settings that matters here.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AppConfig {
    servers: Vec<Server>,
    /// Address of the only server, from before there could be several. The app still reads it too.
    server: Option<String>,
    /// Access token of `server`.
    token: Option<SecretString>,
}

/// Read a file, or return the default if it does not exist.
fn read<T, E, F>(path: &Path, parse: F) -> Result<T>
where
    T: Default,
    E: Error + Send + Sync + 'static,
    F: FnOnce(&str) -> Result<T, E>,
{
    match fs::read_to_string(path) {
        Ok(text) => parse(&text).map_err(anyhow::Error::new),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(anyhow::Error::new(error)),
    }
    .with_context(|| path.display().to_string())
}

/// Parse TOML. Its errors would also show the line with the mistake, which can have a token in it.
fn parse_toml<T>(text: &str) -> Result<T, toml::de::Error>
where
    T: DeserializeOwned,
{
    toml::from_str(text).map_err(|mut error| {
        error.set_input(None);
        error
    })
}

/// The directory of the settings, which the sysntfy app has too: `~/.config/sysntfy`, or
/// `~/Library/Application Support/sysntfy` on macOS.
///
/// # Errors
///
/// Returns an error if the home directory is not known.
pub fn directory() -> Result<PathBuf> {
    let directories =
        ProjectDirs::from("", "", "sysntfy").context("the home directory is not known")?;
    Ok(directories.config_dir().to_owned())
}

/// Where `cli.toml` was before version 1.0.21, on macOS too.
///
/// # Returns
///
/// `None` if the home directory is not known
pub fn old_path() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|directory| !directory.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(env::home_dir()?.join(".config")))
        .map(|directory| directory.join("ntfy/cli.toml"))
}

/// Check that no settings were left behind at the old place. They can have another server than the
/// app, which would otherwise get the messages, and the token in `NTFY_TOKEN`.
///
/// # Arguments
///
/// * `old` - Where `cli.toml` was
/// * `new` - Where it is now
///
/// # Errors
///
/// Returns an error if only the old file exists.
pub fn ensure_moved<P>(old: P, new: P) -> Result<()>
where
    P: AsRef<Path>,
{
    let (old, new) = (old.as_ref(), new.as_ref());
    ensure!(
        new.exists() || !old.exists(),
        "{} is not used anymore: move it to {}",
        old.display(),
        new.display()
    );
    Ok(())
}

impl Settings {
    /// Read the settings. Without a file, there are none.
    ///
    /// # Arguments
    ///
    /// * `path` - The file
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read, or has something unexpected in it.
    pub fn load<P>(path: P) -> Result<Self>
    where
        P: AsRef<Path>,
    {
        read(path.as_ref(), parse_toml)
    }
}

impl Server {
    /// The first server of the sysntfy app, or `None` if the app has no settings.
    ///
    /// Like the app, this reads the `config.toml` next to the file if there is only that one, which
    /// older versions had.
    ///
    /// # Arguments
    ///
    /// * `path` - The app's `config.json`
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read, or is not one of the app.
    pub fn of_app<P>(path: P) -> Result<Option<Self>>
    where
        P: AsRef<Path>,
    {
        let path = path.as_ref();
        let config: AppConfig = if path.exists() {
            read(path, |text| serde_json::from_str(text))?
        } else {
            read(&path.with_extension("toml"), parse_toml)?
        };
        let only = config.server.map(|address| Self {
            address,
            token: config.token,
        });
        Ok(config.servers.into_iter().next().or(only))
    }
}

#[cfg(test)]
mod tests {
    use secrecy::ExposeSecret;

    use super::*;

    /// Load a file with this text, which is deleted again.
    fn load(name: &str, text: &str) -> Result<Settings> {
        let path = env::temp_dir().join(format!("ntfy-cli-{}-{name}.toml", std::process::id()));
        fs::write(&path, text).unwrap();
        let settings = Settings::load(&path);
        fs::remove_file(path).unwrap();
        settings
    }

    #[test]
    fn reads_the_file() {
        assert_eq!(
            load("good", "server = \"https://ntfy.example\"").unwrap(),
            Settings {
                server: Some("https://ntfy.example".to_owned()),
                topic: None,
            }
        );
    }

    #[test]
    fn mistake_in_the_file_is_an_error() {
        let error = load("bad", "sever = \"https://ntfy.example\"").unwrap_err();

        assert!(format!("{error:#}").contains("unknown field `sever`"));
    }

    #[test]
    fn errors_do_not_show_tokens() {
        for (name, text, reason) in [
            ("field", "token = \"tk_secret\"", "unknown field `token`"),
            ("quote", "token = \"tk_secret", "invalid basic string"),
        ] {
            let error = format!("{:#}", load(name, text).unwrap_err());

            assert!(error.contains(reason), "{error}");
            assert!(!error.contains("tk_secret"), "{error}");
        }
    }

    #[test]
    fn files_are_optional() {
        let settings = Settings::load("/nowhere/cli.toml").unwrap();

        assert_eq!(settings, Settings::default());
        assert!(Server::of_app("/nowhere/config.json").unwrap().is_none());
    }

    #[test]
    fn first_server_of_the_app_comes_with_its_token() {
        // The tests of both apps check that they write this file.
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../macos/Tests/config.json");

        let server = Server::of_app(path).unwrap().unwrap();

        assert_eq!(server.address, "https://ntfy.example");
        assert_eq!(server.token.unwrap().expose_secret(), "tk_secret");
    }

    #[test]
    fn older_settings_of_the_app_have_a_server_too() {
        let directory = env::temp_dir().join(format!("ntfy-cli-{}-app", std::process::id()));
        for (name, text) in [
            (
                "config.json",
                r#"{"server": "https://ntfy.example", "token": "tk_secret", "topics": []}"#,
            ),
            (
                "config.toml",
                "server = \"https://ntfy.example\"\ntoken = \"tk_secret\"\ntopics = [\"cron\"]",
            ),
            (
                "config.toml",
                "[[servers]]\naddress = \"https://ntfy.example\"\ntoken = \"tk_secret\"",
            ),
        ] {
            fs::create_dir(&directory).unwrap();
            fs::write(directory.join(name), text).unwrap();

            let server = Server::of_app(directory.join("config.json"));

            fs::remove_dir_all(&directory).unwrap();
            let server = server.unwrap().unwrap();
            assert_eq!(server.address, "https://ntfy.example", "{text}");
            assert_eq!(server.token.unwrap().expose_secret(), "tk_secret", "{text}");
        }
    }

    #[test]
    fn settings_at_the_old_place_are_not_ignored() {
        let existing = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let missing = Path::new("/nowhere/cli.toml");

        let error = ensure_moved(existing.as_path(), missing).unwrap_err();

        assert!(error.to_string().ends_with("move it to /nowhere/cli.toml"));
        assert!(ensure_moved(existing.as_path(), existing.as_path()).is_ok());
        assert!(ensure_moved(missing, missing).is_ok());
    }
}
