//! The settings file, for what is the same every time.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::Deserialize;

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

/// Where the settings are, on macOS too: `~/.config/ntfy/cli.toml`.
///
/// # Errors
///
/// Returns an error if the home directory is not known.
pub fn path() -> Result<PathBuf> {
    let directory = match env::var_os("XDG_CONFIG_HOME").filter(|path| !path.is_empty()) {
        Some(directory) => directory.into(),
        None => env::home_dir()
            .context("the home directory is not known")?
            .join(".config"),
    };
    Ok(directory.join("ntfy/cli.toml"))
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
        let path = path.as_ref();
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => return Err(error).with_context(|| path.display().to_string()),
        }
        .with_context(|| path.display().to_string())
    }
}

#[cfg(test)]
mod tests {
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
    fn file_is_optional() {
        let settings = Settings::load("/nowhere/cli.toml").unwrap();

        assert_eq!(settings, Settings::default());
    }
}
