//! Dock tile client for ntfy notifications.

mod actions;
mod app;
mod clock;
mod config;
mod dock;
mod history;
mod images;
mod message;
mod settings;
mod store;
mod stream;
mod theme;
mod widgets;

use std::{fs::DirBuilder, io, os::unix::fs::DirBuilderExt, path::Path};

use anyhow::{Context, Result, anyhow};
use directories::ProjectDirs;
#[cfg(target_os = "macos")]
use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};

use crate::app::{App, Paths};

/// Create a directory that other users of this computer cannot read.
fn create_private_directory(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

fn main() -> Result<()> {
    tracing_subscriber::fmt().with_writer(io::stderr).init();
    let directories = ProjectDirs::from("", "", "sysntfy").context("no home directory")?;
    let data = directories.data_dir();
    create_private_directory(data).with_context(|| format!("creating {}", data.display()))?;
    let paths = Paths {
        config: directories.config_dir().join("config.toml"),
        database: data.join("history.db"),
    };
    let options = eframe::NativeOptions {
        viewport: app::viewport(),
        // Programs that live in the menu bar do not also appear in the macOS Dock.
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|builder| {
            builder.with_activation_policy(ActivationPolicy::Accessory);
        })),
        ..Default::default()
    };
    eframe::run_native(
        "sysntfy",
        options,
        Box::new(|creation| {
            // `{:#}` includes the whole chain of causes, like a chained Python traceback.
            let app = App::new(&creation.egui_ctx, paths).map_err(|error| format!("{error:#}"))?;
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow!("{error}"))
}
