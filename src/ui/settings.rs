//! The settings page: server, topics, and token.

use eframe::egui::{
    Align, Button, Color32, DragValue, Id, Layout, Margin, ScrollArea, TextEdit, Ui, vec2,
};
use jiff::{SignedDuration, civil::Time};

use crate::backend::{Config, QuietHours, TopicLine};

use super::{
    theme::{regular, semibold},
    widgets::{ALERT_COLOR, ICON_BUTTON_SIZE, Icon, SWITCH_SIZE, icon_button, switch},
};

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
    topics: Vec<TopicLine>,
    token: String,
    error: Option<String>,
}

const FIELD_MARGIN: Margin = Margin::symmetric(8, 5);

/// Names of the days, in the order of [`QuietHours::days`].
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// `env!` reads the variable while compiling: Cargo sets it to the version in `Cargo.toml`.
const VERSION: &str = concat!("Version ", env!("CARGO_PKG_VERSION"));

fn show_field(ui: &mut Ui, label: &str, field: TextEdit<'_>) {
    let label = ui.label(semibold(label));
    ui.add(field.margin(FIELD_MARGIN).desired_width(f32::INFINITY))
        .labelled_by(label.id);
    ui.add_space(12.0);
}

fn topic_field_id(index: usize) -> Id {
    Id::unique(("settings-topic", index))
}

fn minutes_after_midnight(time: Time) -> f64 {
    time.duration_since(Time::midnight()).as_secs_f64() / 60.0
}

fn time_after_midnight(minutes: f64) -> Time {
    Time::midnight().saturating_add(SignedDuration::from_secs_f64(minutes * 60.0))
}

/// Draw a field for a time of day, to drag or to type in.
fn show_time(ui: &mut Ui, time: &mut Time) {
    // egui only has a field for numbers, so it edits the minutes after midnight.
    let field = DragValue::from_get_set(|minutes| {
        if let Some(minutes) = minutes {
            *time = time_after_midnight(minutes);
        }
        minutes_after_midnight(*time)
    })
    .range(0.0..=1439.0)
    .speed(5.0)
    .max_decimals(0)
    .custom_formatter(|minutes, _| time_after_midnight(minutes).strftime("%H:%M").to_string())
    .custom_parser(|text| {
        let time = Time::strptime("%H:%M", text.trim()).ok()?;
        Some(minutes_after_midnight(time))
    });
    ui.add(field).on_hover_text("Drag, or click to type");
}

/// Draw the times and the days below a topic that has quiet hours.
fn show_quiet_hours(ui: &mut Ui, hours: &mut QuietHours) {
    // Line up with the name of the topic.
    let indent = SWITCH_SIZE.x;
    ui.horizontal(|ui| {
        ui.add_space(indent);
        ui.label(regular("Quiet from").weak());
        show_time(ui, &mut hours.start);
        ui.label(regular("to").weak());
        show_time(ui, &mut hours.end);
    });
    ui.horizontal(|ui| {
        ui.add_space(indent);
        ui.label(regular("All day on").weak());
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding.x = 0.0;
        for (name, quiet) in DAYS.iter().zip(&mut hours.days) {
            let letter: String = name.chars().take(1).collect();
            let day = Button::new(regular(letter))
                .selected(*quiet)
                .min_size(vec2(26.0, 0.0));
            if ui.add(day).on_hover_text(*name).clicked() {
                *quiet = !*quiet;
            }
        }
    });
}

/// Draw one line per topic, and always at least one.
fn show_topics(ui: &mut Ui, topics: &mut Vec<TopicLine>) {
    ui.label(semibold("Topics"));
    let hint = "Turn a topic off to ignore its new messages for now. The moon sets quiet hours: new \
                messages stay hidden until they end, except for high-priority ones.";
    ui.label(regular(hint).small().weak());
    let mut removed = None;
    for (index, topic) in topics.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            switch(ui, &mut topic.enabled).on_hover_text("Show new messages from this topic");
            let button_width = ICON_BUTTON_SIZE.x + ui.spacing().item_spacing.x;
            let width = ui.available_width() - 2.0 * button_width;
            let ignored_color = (!topic.enabled).then(|| ui.visuals().weak_text_color());
            ui.add(
                TextEdit::singleline(&mut topic.name)
                    .id(topic_field_id(index))
                    .hint_text("Topic name")
                    .text_color_opt(ignored_color)
                    .margin(FIELD_MARGIN)
                    .desired_width(width),
            );
            let quiet = &mut topic.quiet_hours.enabled;
            if icon_button(ui, Icon::Moon { on: *quiet }, "Quiet hours").clicked() {
                *quiet = !*quiet;
            }
            if icon_button(ui, Icon::Trash, "Delete").clicked() {
                removed = Some(index);
            }
        });
        if topic.quiet_hours.enabled {
            show_quiet_hours(ui, &mut topic.quiet_hours);
        }
    }
    if let Some(index) = removed {
        topics.remove(index);
    }
    let added = ui.button(regular("Add topic")).clicked();
    if added {
        ui.memory_mut(|memory| memory.request_focus(topic_field_id(topics.len())));
    }
    if added || topics.is_empty() {
        topics.push(TopicLine {
            name: String::new(),
            enabled: true,
            quiet_hours: QuietHours::default(),
        });
    }
    ui.add_space(12.0);
}

impl SettingsForm {
    /// Fill the form from a configuration.
    pub fn new(config: &Config) -> Self {
        Self {
            server: config.server.clone(),
            topics: config.topic_lines(),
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

    fn show_buttons(&mut self, ui: &mut Ui) -> Option<SettingsRequest> {
        let mut request = None;
        ui.horizontal(|ui| {
            let save = Button::new(semibold("Save").color(Color32::WHITE))
                .fill(ui.visuals().selection.bg_fill);
            if ui.add(save).clicked() {
                match Config::from_input(&self.server, &self.topics, &self.token) {
                    Ok(config) => request = Some(SettingsRequest::Save(config)),
                    Err(error) => self.error = Some(error.to_string()),
                }
            }
            if ui.button(regular("Cancel")).clicked() {
                request = Some(SettingsRequest::Cancel);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(regular("Quit sysntfy")).clicked() {
                    request = Some(SettingsRequest::Quit);
                }
            });
        });
        request
    }

    /// Draw the page.
    ///
    /// # Returns
    ///
    /// What the user clicked in this frame, if anything.
    pub fn show(&mut self, ui: &mut Ui) -> Option<SettingsRequest> {
        ScrollArea::vertical()
            .show(ui, |ui| {
                ui.heading(semibold("Settings"));
                ui.add_space(12.0);
                let server = TextEdit::singleline(&mut self.server).hint_text("https://ntfy.sh");
                show_field(ui, "Server", server);
                show_topics(ui, &mut self.topics);
                let token = TextEdit::singleline(&mut self.token)
                    .hint_text("tk_...")
                    .password(true);
                show_field(ui, "Access token (optional)", token);
                if let Some(error) = &self.error {
                    ui.colored_label(ALERT_COLOR, regular(error));
                }
                let request = self.show_buttons(ui);
                ui.add_space(12.0);
                ui.label(regular(VERSION).small().weak());
                request
            })
            .inner
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Context, Event, Key, Modifiers, RawInput, Shape};

    use super::*;
    use crate::backend::line;

    /// Press keys one after another on a form with two topics, and return the resulting lines.
    fn press(keys: &[Key]) -> Vec<TopicLine> {
        let config = Config::from_input("https://ntfy.sh", &[line("cron, builds")], "").unwrap();
        let mut form = SettingsForm::new(&config);
        let ctx = Context::default();
        let mut frame = |events| {
            let input = RawInput {
                events,
                ..RawInput::default()
            };
            ctx.run_ui(input, |ui| {
                form.show(ui);
            })
            .drop_without_applying_deltas();
        };
        frame(Vec::new());
        for key in keys {
            for pressed in [true, false] {
                frame(vec![Event::Key {
                    key: *key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }]);
            }
        }
        form.topics
    }

    #[test]
    fn page_shows_the_running_version() {
        let config = Config::from_input("https://ntfy.sh", &[line("cron")], "").unwrap();
        let mut form = SettingsForm::new(&config);

        let output = Context::default().run_ui(RawInput::default(), |ui| {
            form.show(ui);
        });

        let shown = output.shapes.iter().any(
            |clipped| matches!(&clipped.shape, Shape::Text(text) if text.galley.text() == VERSION),
        );
        output.drop_without_applying_deltas();
        assert!(shown);
    }

    #[test]
    fn switch_ignores_only_its_own_topic() {
        // The focus moves from the server to the switch of the first topic.
        let topics = press(&[Key::Tab, Key::Tab, Key::Space]);

        let ignored = TopicLine {
            enabled: false,
            ..line("cron")
        };
        assert_eq!(topics, [ignored, line("builds")]);
    }

    #[test]
    fn moon_turns_on_quiet_hours_of_only_its_own_topic() {
        // After the switch come the name and the moon of the first topic.
        let topics = press(&[Key::Tab, Key::Tab, Key::Tab, Key::Tab, Key::Space]);

        let quiet = TopicLine {
            quiet_hours: QuietHours {
                enabled: true,
                ..QuietHours::default()
            },
            ..line("cron")
        };
        assert_eq!(topics, [quiet, line("builds")]);
    }

    #[test]
    fn trash_can_removes_only_its_own_topic() {
        // It is after the moon.
        let topics = press(&[Key::Tab, Key::Tab, Key::Tab, Key::Tab, Key::Tab, Key::Space]);

        assert_eq!(topics, [line("builds")]);
    }

    /// Type into the field of a time that was 18:00, and return the resulting time.
    fn type_time(text: &str) -> Time {
        let mut time = Time::constant(18, 0, 0, 0);
        let ctx = Context::default();
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        // The focus selects the whole text, which typing then replaces.
        for events in [
            vec![],
            vec![key(Key::Tab)],
            vec![],
            vec![Event::Text(text.to_owned())],
            vec![key(Key::Enter)],
        ] {
            let input = RawInput {
                events,
                ..RawInput::default()
            };
            ctx.run_ui(input, |ui| show_time(ui, &mut time))
                .drop_without_applying_deltas();
        }
        time
    }

    #[test]
    fn typed_times_are_used_if_they_exist() {
        assert_eq!(type_time("7:30"), Time::constant(7, 30, 0, 0));
        assert_eq!(type_time("00:00"), Time::midnight());
        for wrong in ["24:00", "12:60", "soon", ""] {
            assert_eq!(type_time(wrong), Time::constant(18, 0, 0, 0), "{wrong}");
        }
    }

    #[test]
    fn times_survive_the_field_that_edits_them() {
        for time in [
            Time::midnight(),
            Time::constant(9, 5, 0, 0),
            Time::constant(23, 59, 0, 0),
        ] {
            assert_eq!(time_after_midnight(minutes_after_midnight(time)), time);
        }
    }
}
