//! The window, drawn with egui.
//!
//! This is the only module that uses egui. Another user interface can take its place by offering
//! the same [`run`] function.

mod app;
mod file_dialog;
mod history;
mod settings;
mod textures;
mod theme;
mod tile;
mod widgets;

use anyhow::{Result, anyhow};
#[cfg(target_os = "macos")]
use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};

use crate::backend::Paths;

/// Show the user interface until the user quits.
///
/// # Arguments
///
/// * `paths` - Files to use
///
/// # Errors
///
/// Returns an error if the files, the dock tile, or the graphics system are unusable.
pub fn run(paths: Paths) -> Result<()> {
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
            let app =
                app::App::new(&creation.egui_ctx, paths).map_err(|error| format!("{error:#}"))?;
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow!("{error}"))
}
