//! Desktop client for ntfy notifications.
//!
//! * `backend` - Messages, settings, and the connection to the server, without any user interface
//! * `dock` - The native menu bar icon or dock tile
//! * `ui` - The window, which shows a `backend` session
//! * `wings` - A test of a native window for Window Maker, instead of `ui`

#[cfg_attr(
    all(target_os = "linux", feature = "wings"),
    expect(
        dead_code,
        unused_imports,
        reason = "the test does not show everything yet"
    )
)]
mod backend;
mod dock;
#[cfg(not(all(target_os = "linux", feature = "wings")))]
mod ui;
#[cfg(all(target_os = "linux", feature = "wings"))]
mod wings;

use std::{fs::DirBuilder, io, os::unix::fs::DirBuilderExt, path::Path};

use anyhow::{Context, Result};
use build_info::VERSION;
use directories::ProjectDirs;

use crate::backend::Paths;
#[cfg(all(target_os = "linux", feature = "wings"))]
use crate::wings as ui;

/// Create a directory that other users of this computer cannot read.
fn create_private_directory(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

fn main() -> Result<()> {
    tracing_subscriber::fmt().with_writer(io::stderr).init();
    tracing::info!("sysntfy {VERSION}");
    let directories = ProjectDirs::from("", "", "sysntfy").context("no home directory")?;
    let data = directories.data_dir();
    create_private_directory(data).with_context(|| format!("creating {}", data.display()))?;
    ui::run(Paths {
        config: directories.config_dir().join("config.json"),
        database: data.join("history.db"),
    })
}
