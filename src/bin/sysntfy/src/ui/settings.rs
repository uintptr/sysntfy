//! The settings page: servers, with their topics and tokens.

use build_info::VERSION;
use eframe::egui::{
    Align, Button, Color32, DragValue, Id, Layout, Margin, ScrollArea, Sense, Spinner, TextEdit,
    Ui, vec2,
};
use jiff::{SignedDuration, civil::Time};

use crate::backend::{Config, ConfigError, QuietHours, Server, ServerId, Session, Topic, TopicId};

use super::{
    textures::Textures,
    theme::{regular, semibold},
    tile::{self, Tile},
    widgets::{ALERT_COLOR, ICON_BUTTON_SIZE, Icon, SWITCH_SIZE, icon_button, switch},
};

/// What the user asked for on the settings page.
#[derive(Debug)]
pub enum SettingsRequest {
    /// Save this validated configuration.
    Save(Config),
    /// Discard the changes.
    Cancel,
    /// Let the user choose another picture for a topic.
    ChoosePicture(TopicId),
    /// Delete the picture of a topic.
    RemovePicture(TopicId),
    /// Exit the program.
    Quit,
}

/// What the pictures of topics need.
pub struct Pictures<'a> {
    /// Knows their addresses.
    pub session: &'a Session,
    /// Downloads them.
    pub textures: &'a mut Textures,
    /// Whether the user is already choosing a picture.
    pub is_choosing: bool,
}

/// Text being edited for one server.
struct ServerForm {
    id: ServerId,
    address: String,
    topics: Vec<Topic>,
    token: String,
}

/// Text being edited. It is kept while the window is hidden.
pub struct SettingsForm {
    servers: Vec<ServerForm>,
    error: Option<String>,
}

/// What a click below a server changes.
enum ServerChange {
    Add,
    Remove(usize),
}

const FIELD_MARGIN: Margin = Margin::symmetric(8, 5);
/// Width and height of the picture of a topic.
const PICTURE_SIZE: f32 = 24.0;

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

fn show_field(ui: &mut Ui, label: &str, field: TextEdit<'_>) {
    let label = ui.label(semibold(label));
    ui.add(field.margin(FIELD_MARGIN).desired_width(f32::INFINITY))
        .labelled_by(label.id);
    ui.add_space(12.0);
}

fn address_field_id(server: &ServerId) -> Id {
    Id::unique(("settings-address", server.as_str()))
}

fn topic_field_id(server: &ServerId, index: usize) -> Id {
    Id::unique(("settings-topic", server.as_str(), index))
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
    let indent = SWITCH_SIZE.x + ui.spacing().item_spacing.x + PICTURE_SIZE;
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

/// Draw the picture of a topic. If its server has pictures, a menu on it can change it.
///
/// # Returns
///
/// What the user clicked in the menu, if anything.
fn show_picture(
    ui: &mut Ui,
    server: &ServerId,
    topic: &Topic,
    pictures: &mut Pictures<'_>,
) -> Option<SettingsRequest> {
    let Pictures {
        session,
        textures,
        is_choosing,
    } = pictures;
    let id = TopicId {
        server: server.clone(),
        name: topic.name.trim().to_owned(),
    };
    if session.is_changing_topic_icon(&id) {
        ui.add_sized([PICTURE_SIZE; 2], Spinner::new().size(PICTURE_SIZE * 0.7));
        return None;
    }
    let url = session.topic_icon(&id);
    let tile = Tile {
        topic: &id.name,
        emoji: None,
        size: PICTURE_SIZE,
    };
    let opacity = if topic.enabled { 1.0 } else { 0.4 };
    let picture = ui.scope(|ui| {
        ui.multiply_opacity(opacity);
        tile::show_picture(ui, url, &tile, textures)
    });
    if !session.has_topic_icons(server) {
        return None;
    }
    let mut request = None;
    // Only clicks: the Tab key does not stop here, because it could not open the menu.
    let picture = picture.inner.interact(Sense::CLICK);
    picture.context_menu(|ui| {
        let is_saved = session.config().has_topic(&id);
        let choose = Button::new(regular("Choose picture…"));
        let choose = ui.add_enabled(is_saved && !*is_choosing, choose);
        if !is_saved {
            choose.on_disabled_hover_text("Save the new topic first");
        } else if choose.clicked() {
            request = Some(SettingsRequest::ChoosePicture(id.clone()));
        }
        if url.is_some() && ui.button(regular("Remove picture")).clicked() {
            request = Some(SettingsRequest::RemovePicture(id.clone()));
        }
    });
    request
}

/// Draw one line per topic, and always at least one.
///
/// # Returns
///
/// What the user wants to do with a picture, if anything.
fn show_topics(
    ui: &mut Ui,
    server: &ServerId,
    topics: &mut Vec<Topic>,
    pictures: &mut Pictures<'_>,
) -> Option<SettingsRequest> {
    ui.label(semibold("Topics"));
    let hint = "Turn a topic off to ignore its new messages for now. The moon sets quiet hours: new \
                messages stay hidden until they end, except for high-priority ones.";
    let picture_hint = if pictures.session.has_topic_icons(server) {
        " Right-click a picture to change it for everyone who uses the server."
    } else {
        ""
    };
    let hint = format!("{hint}{picture_hint}");
    ui.label(regular(hint).small().weak());
    let mut removed = None;
    let mut request = None;
    for (index, topic) in topics.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            switch(ui, &mut topic.enabled).on_hover_text("Show new messages from this topic");
            let clicked = show_picture(ui, server, topic, pictures);
            request = request.take().or(clicked);
            let button_width = ICON_BUTTON_SIZE.x + ui.spacing().item_spacing.x;
            let width = ui.available_width() - 2.0 * button_width;
            let ignored_color = (!topic.enabled).then(|| ui.visuals().weak_text_color());
            ui.add(
                TextEdit::singleline(&mut topic.name)
                    .id(topic_field_id(server, index))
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
        ui.memory_mut(|memory| memory.request_focus(topic_field_id(server, topics.len())));
    }
    if added || topics.is_empty() {
        topics.push(Topic {
            name: String::new(),
            enabled: true,
            quiet_hours: QuietHours::default(),
        });
    }
    ui.add_space(12.0);
    request
}

impl ServerForm {
    fn new(server: &Server) -> Self {
        Self {
            id: server.id.clone(),
            address: server.address.clone(),
            topics: server.topics.clone(),
            token: server
                .token
                .as_ref()
                .map(|token| token.expose().to_owned())
                .unwrap_or_default(),
        }
    }

    /// The form for a server that is not saved yet.
    fn empty() -> Self {
        Self {
            id: ServerId::unique(),
            address: String::new(),
            topics: Vec::new(),
            token: String::new(),
        }
    }

    fn is_empty(&self) -> bool {
        let topics = self.topics.iter().map(|topic| &topic.name);
        [&self.address, &self.token]
            .into_iter()
            .chain(topics)
            .all(|text| text.trim().is_empty())
    }

    fn show(&mut self, ui: &mut Ui, pictures: &mut Pictures<'_>) -> Option<SettingsRequest> {
        let address = TextEdit::singleline(&mut self.address)
            .id(address_field_id(&self.id))
            .hint_text("https://ntfy.sh");
        show_field(ui, "Server", address);
        let request = show_topics(ui, &self.id, &mut self.topics, pictures);
        let token = TextEdit::singleline(&mut self.token)
            .hint_text("tk_...")
            .password(true);
        show_field(ui, "Access token (optional)", token);
        request
    }
}

/// Draw the buttons below the fields of a server.
///
/// # Arguments
///
/// * `ui` - Where to draw
/// * `index` - Position of the server
/// * `count` - Number of servers. One always has to stay
fn show_server_buttons(ui: &mut Ui, index: usize, count: usize) -> Option<ServerChange> {
    let mut change = None;
    ui.horizontal(|ui| {
        if count > 1 && ui.button(regular("Remove server")).clicked() {
            change = Some(ServerChange::Remove(index));
        }
        let is_last = index.saturating_add(1) == count;
        if is_last && ui.button(regular("Add server")).clicked() {
            change = Some(ServerChange::Add);
        }
    });
    change
}

impl SettingsForm {
    /// Fill the form from a configuration.
    pub fn new(config: &Config) -> Self {
        Self {
            servers: config.servers.iter().map(ServerForm::new).collect(),
            error: None,
        }
    }

    /// Validate what was typed. Servers without anything typed are left out.
    fn config(&self) -> Result<Config, ConfigError> {
        let servers = self.servers.iter().filter(|server| {
            // If there is no other one, the error explains what is missing.
            self.servers.len() == 1 || !server.is_empty()
        });
        let servers = servers.map(|server| {
            let id = server.id.clone();
            Server::from_input(id, &server.address, &server.topics, &server.token)
        });
        Config::new(servers.collect::<Result<_, _>>()?)
    }

    fn show_servers(
        &mut self,
        ui: &mut Ui,
        pictures: &mut Pictures<'_>,
    ) -> Option<SettingsRequest> {
        let count = self.servers.len();
        let mut change = None;
        let mut request = None;
        for (index, server) in self.servers.iter_mut().enumerate() {
            // Otherwise, removing a server would give the state of its fields to the next one.
            ui.push_id(server.id.as_str().to_owned(), |ui| {
                let clicked = server.show(ui, pictures);
                request = request.take().or(clicked);
                let clicked = show_server_buttons(ui, index, count);
                change = change.take().or(clicked);
            });
            ui.add_space(12.0);
            if count > 1 {
                ui.separator();
                ui.add_space(12.0);
            }
        }
        match change {
            Some(ServerChange::Add) => {
                let server = ServerForm::empty();
                let field = address_field_id(&server.id);
                ui.memory_mut(|memory| memory.request_focus(field));
                self.servers.push(server);
            }
            Some(ServerChange::Remove(index)) => {
                self.servers.remove(index);
            }
            None => {}
        }
        if request.is_some() {
            // It may be about the last picture.
            self.error = None;
        }
        request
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
                match self.config() {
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
    /// # Arguments
    ///
    /// * `ui` - Where to draw
    /// * `pictures` - Where the pictures of topics come from
    ///
    /// # Returns
    ///
    /// What the user clicked in this frame, if anything.
    pub fn show(&mut self, ui: &mut Ui, mut pictures: Pictures<'_>) -> Option<SettingsRequest> {
        ScrollArea::vertical()
            .show(ui, |ui| {
                ui.heading(semibold("Settings"));
                ui.add_space(12.0);
                let request = self.show_servers(ui, &mut pictures);
                if let Some(error) = &self.error {
                    ui.colored_label(ALERT_COLOR, regular(error));
                }
                let request = self.show_buttons(ui).or(request);
                ui.add_space(12.0);
                ui.label(regular(format!("Version {VERSION}")).small().weak());
                request
            })
            .inner
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Shape};

    use super::*;
    use crate::backend::{config, line, server, session_with_icons};

    /// The settings page of a session whose server has pictures of topics.
    struct Page {
        ctx: Context,
        session: Session,
        textures: Textures,
        form: SettingsForm,
        /// What the page shows, and where.
        texts: Vec<(String, Pos2)>,
        request: Option<SettingsRequest>,
    }

    impl Page {
        fn new<const N: usize>(config: Config, icons: [(&str, &str); N]) -> Self {
            let form = SettingsForm::new(&config);
            let session = session_with_icons(config, icons);
            let mut page = Self {
                ctx: Context::default(),
                textures: Textures::new(&session).unwrap(),
                session,
                form,
                texts: Vec::new(),
                request: None,
            };
            page.draw(Vec::new());
            page
        }

        fn draw(&mut self, events: Vec<Event>) {
            let input = RawInput {
                events,
                ..RawInput::default()
            };
            let output = self.ctx.run_ui(input, |ui| {
                let pictures = Pictures {
                    session: &self.session,
                    textures: &mut self.textures,
                    is_choosing: false,
                };
                self.request = self.form.show(ui, pictures);
            });
            let texts = output.shapes.iter().filter_map(|clipped| {
                let Shape::Text(text) = &clipped.shape else {
                    return None;
                };
                let place = text.visual_bounding_rect().center();
                Some((text.galley.text().to_owned(), place))
            });
            self.texts = texts.collect();
            output.drop_without_applying_deltas();
        }

        fn shows(&self, text: &str) -> bool {
            self.texts.iter().any(|(shown, _)| shown == text)
        }

        /// Click on a text, and return what the user then asked for.
        fn click(&mut self, text: &str, button: PointerButton) -> Option<SettingsRequest> {
            let (_, place) = self.texts.iter().find(|(shown, _)| shown == text).unwrap();
            let place = *place;
            self.draw(vec![Event::PointerMoved(place)]);
            let mut request = None;
            for pressed in [true, false] {
                self.draw(vec![Event::PointerButton {
                    pos: place,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
                request = request.or_else(|| self.request.take());
            }
            // A menu only has its final place in the second frame.
            self.draw(Vec::new());
            self.draw(Vec::new());
            request
        }
    }

    /// Press keys one after another on a form with two topics, and return the resulting form.
    fn press_keys(keys: &[Key]) -> SettingsForm {
        let server = server("https://ntfy.sh", &[line("cron, builds")], "");
        let mut page = Page::new(Config::new(vec![server]).unwrap(), []);
        for key in keys {
            for pressed in [true, false] {
                page.draw(vec![Event::Key {
                    key: *key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }]);
            }
        }
        page.form
    }

    fn last_server(form: &mut SettingsForm) -> &mut ServerForm {
        form.servers.last_mut().unwrap()
    }

    /// Like [`press_keys`], but return the topics.
    fn press(keys: &[Key]) -> Vec<Topic> {
        press_keys(keys).servers.remove(0).topics
    }

    /// "Add server" is after the address, two topics with four fields each, "Add topic", and the
    /// token.
    fn keys_that_add_a_server() -> Vec<Key> {
        [vec![Key::Tab; 12], vec![Key::Space]].concat()
    }

    #[test]
    fn added_server_can_be_removed_again() {
        // The focus moves to the new address. "Remove server" is after its only topic, which is
        // empty, "Add topic", and the token.
        let keys = [
            keys_that_add_a_server(),
            vec![Key::Tab; 7],
            vec![Key::Space],
        ];

        let form = press_keys(&keys.concat());

        let ids: Vec<_> = form.servers.iter().map(|server| &server.id).collect();
        assert_eq!(ids, [&ServerId::default()]);
    }

    #[test]
    fn added_server_is_saved_once_something_was_typed() {
        let mut form = press_keys(&keys_that_add_a_server());
        assert_eq!(form.servers.len(), 2);
        assert_eq!(form.config().unwrap().servers.len(), 1);

        last_server(&mut form).topics = vec![line("cron")];
        assert!(matches!(form.config(), Err(ConfigError::InvalidServer)));
        last_server(&mut form).address = "https://ntfy.sh/".to_owned();
        assert!(matches!(
            form.config(),
            Err(ConfigError::DuplicateServer(_))
        ));

        last_server(&mut form).address = "https://ntfy.example".to_owned();
        let config = form.config().unwrap();
        let ids: Vec<_> = config.servers.iter().map(|server| &server.id).collect();
        assert_eq!(ids, [&ServerId::default(), &last_server(&mut form).id]);
        assert_eq!(config.servers.last().unwrap().topics, [line("cron")]);
    }

    #[test]
    fn form_without_any_server_is_refused() {
        let mut form = SettingsForm::new(&config(&["https://ntfy.sh"]));
        form.servers = vec![ServerForm::empty()];

        assert!(matches!(form.config(), Err(ConfigError::InvalidServer)));
    }

    #[test]
    fn page_shows_the_running_version() {
        let page = Page::new(config(&["https://ntfy.sh"]), []);

        assert!(page.shows(&format!("Version {VERSION}")));
    }

    #[test]
    fn menu_changes_the_picture_of_its_topic() {
        // Nothing listens there, so the page shows the first letters of the topics.
        let server = server("http://127.0.0.1:1", &[line("cron, builds")], "");
        let config = Config::new(vec![server]).unwrap();
        let mut page = Page::new(config, [("cron", "http://127.0.0.1:1/cron.png")]);

        assert!(page.click("C", PointerButton::Secondary).is_none());
        let request = page.click("Choose picture…", PointerButton::Primary);
        assert!(
            matches!(request, Some(SettingsRequest::ChoosePicture(topic)) if topic.name == "cron")
        );

        page.click("C", PointerButton::Secondary);
        let request = page.click("Remove picture", PointerButton::Primary);
        assert!(
            matches!(request, Some(SettingsRequest::RemovePicture(topic)) if topic.name == "cron")
        );

        // The other one has no picture to remove.
        page.click("B", PointerButton::Secondary);
        assert!(page.shows("Choose picture…"));
        assert!(!page.shows("Remove picture"));
    }

    #[test]
    fn new_topic_has_to_be_saved_before_it_gets_a_picture() {
        let mut page = Page::new(config(&["https://ntfy.sh"]), []);
        last_server(&mut page.form).topics = vec![line("new")];
        page.draw(Vec::new());

        page.click("N", PointerButton::Secondary);

        assert!(
            page.click("Choose picture…", PointerButton::Primary)
                .is_none()
        );
    }

    #[test]
    fn switch_ignores_only_its_own_topic() {
        // The focus moves from the server to the switch of the first topic.
        let topics = press(&[Key::Tab, Key::Tab, Key::Space]);

        let ignored = Topic {
            enabled: false,
            ..line("cron")
        };
        assert_eq!(topics, [ignored, line("builds")]);
    }

    #[test]
    fn moon_turns_on_quiet_hours_of_only_its_own_topic() {
        // After the switch come the name and the moon of the first topic.
        let topics = press(&[Key::Tab, Key::Tab, Key::Tab, Key::Tab, Key::Space]);

        let quiet = Topic {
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
