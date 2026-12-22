//! The settings page: server, topics, and token.

use eframe::egui::{Align, Color32, Layout, TextEdit, Ui};

use crate::config::Config;

const ERROR_COLOR: Color32 = Color32::from_rgb(224, 82, 60);

/// What the user asked for on the settings page.
#[derive(Debug)]
pub enum SettingsRequest {
    /// Save this validated configuration.
    Save(Config),
    /// Discard the changes.
    Cancel,
    /// Exit the program.
    Quit,
}

/// Text being edited. It is kept while the window is hidden.
#[derive(Default)]
pub struct SettingsForm {
    server: String,
    topics: String,
    token: String,
    error: Option<String>,
}

impl SettingsForm {
    /// Fill the form from a configuration.
    pub fn new(config: &Config) -> Self {
        Self {
            server: config.server.clone(),
            topics: config.topics.join(", "),
            token: config
                .token
                .as_ref()
                .map(|token| token.expose().to_owned())
                .unwrap_or_default(),
            error: None,
        }
    }

    /// Show a problem below the fields.
    ///
    /// # Arguments
    ///
    /// * `error` - Text to show
    pub fn set_error<S>(&mut self, error: S)
    where
        S: AsRef<str>,
    {
        self.error = Some(error.as_ref().to_owned());
    }

    /// Draw the page.
    ///
    /// # Returns
    ///
    /// What the user clicked in this frame, if anything.
    pub fn show(&mut self, ui: &mut Ui) -> Option<SettingsRequest> {
        ui.heading("Settings");
        ui.add_space(8.0);
        for (label, hint, text, secret) in [
            ("Server", "https://ntfy.sh", &mut self.server, false),
            ("Topics", "cron, builds", &mut self.topics, false),
            ("Access token (optional)", "tk_...", &mut self.token, true),
        ] {
            let label = ui.label(label);
            ui.add(
                TextEdit::singleline(text)
                    .hint_text(hint)
                    .password(secret)
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(label.id);
            ui.add_space(8.0);
        }
        if let Some(error) = &self.error {
            ui.colored_label(ERROR_COLOR, error);
        }

        let mut request = None;
        ui.horizontal(|ui| {
            if ui.button("Save").clicked() {
                match Config::from_input(&self.server, &self.topics, &self.token) {
                    Ok(config) => request = Some(SettingsRequest::Save(config)),
                    Err(error) => self.error = Some(error.to_string()),
                }
            }
            if ui.button("Cancel").clicked() {
                request = Some(SettingsRequest::Cancel);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Quit sysntfy").clicked() {
                    request = Some(SettingsRequest::Quit);
                }
            });
        });
        request
    }
}
