//! The history page: a scrolling list of message cards.

use eframe::egui::{
    Align, Align2, Button, Color32, CornerRadius, FontId, Frame, Image, Label, Layout, Margin,
    Panel, ScrollArea, Sense, Ui, UiBuilder, vec2,
};

use crate::backend::{
    ActionStatus, Config, ConnectionStatus, HISTORY_DAYS, Message, MessageButton, QuietPeriods,
    Session, StoredMessage,
};

use super::{
    textures::Textures,
    theme::{regular, semibold},
    tile::{TILE_RADIUS, TILE_SIZE, topic_tile},
    widgets::{ALERT_COLOR, ICON_BUTTON_SIZE, Icon, icon_button},
};

const MAX_PICTURE_HEIGHT: f32 = 240.0;
const CARD_RADIUS: u8 = 10;
/// What to tell the user while a deletion could not be sent.
const WAITING_DELETIONS: &str =
    "Not deleted on your other devices yet. This is done once the server can be reached.";
/// How far "Delete" reaches into the margin of a card, so that its icon lines up with the title.
const DELETE_OVERHANG: f32 = 5.0;

/// What the user asked for on the history page.
#[derive(Debug, Clone, PartialEq)]
pub enum HistoryRequest {
    /// Mark one message as read.
    MarkRead(String),
    /// Mark every message as read.
    MarkAllRead,
    /// Delete one message, here and on other devices.
    Delete(String),
    /// Open a URL from the message with this identifier.
    OpenUrl {
        /// Message identifier.
        id: String,
        /// URL to open.
        url: String,
    },
    /// Copy text from the message with this identifier.
    Copy {
        /// Message identifier.
        id: String,
        /// Text to copy.
        text: String,
    },
    /// Send the request behind an answer button.
    Send {
        /// Message identifier.
        id: String,
        /// Position given by the button.
        index: usize,
    },
    /// Load more messages.
    ShowOlder,
    /// Switch to the settings page.
    OpenSettings,
}

/// Explain why there may be messages that are not in the list.
fn quiet_text(config: &Config, periods: &QuietPeriods) -> Option<String> {
    let (topic, period) = periods.first_key_value()?;
    let topic = config.label(topic);
    Some(match (periods.len(), &period.end) {
        (1, Some(end)) => format!("{topic} is quiet until {}", end.strftime("%a %H:%M")),
        (1, None) => format!("{topic} is quiet"),
        (count, _) => format!("{count} quiet topics"),
    })
}

fn status_text(session: &Session) -> String {
    match session.status() {
        ConnectionStatus::Online => {
            let unread = match session.unread().count {
                0 => "No unread notifications".to_owned(),
                count => format!("{count} unread"),
            };
            match quiet_text(session.config(), session.quiet_periods()) {
                Some(quiet) => format!("{unread} \u{b7} {quiet}"),
                None => unread,
            }
        }
        ConnectionStatus::NoTopics => "No topics".to_owned(),
        ConnectionStatus::Connecting => "Connecting...".to_owned(),
        ConnectionStatus::Offline(reason) => format!("Offline: {reason}"),
    }
}

fn show_header(ui: &mut Ui, session: &Session) -> Option<HistoryRequest> {
    let mut request = None;
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icon_button(ui, Icon::Gear, "Settings").clicked() {
                request = Some(HistoryRequest::OpenSettings);
            }
            let has_unread = session.unread().count > 0;
            let mark_all = ui.add_enabled_ui(has_unread, |ui| {
                icon_button(ui, Icon::Check, "Mark all as read")
            });
            if mark_all.inner.clicked() {
                request = Some(HistoryRequest::MarkAllRead);
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.heading(semibold("Notifications"));
            });
        });
    });
    let color = if matches!(session.status(), ConnectionStatus::Offline(_)) {
        ALERT_COLOR
    } else {
        ui.visuals().weak_text_color()
    };
    let status = regular(status_text(session)).small().color(color);
    // Always one line, so that the list below it stays where it is. If it is cut short, the whole
    // text shows up under the mouse.
    ui.add(Label::new(status).truncate());
    request
}

/// Draw the icon of the message or of its topic, with a badge while it is unread.
///
/// There is no emoji if the message has an icon, so nothing is lost when the icon replaces the tile.
fn show_picture(ui: &mut Ui, stored: &StoredMessage, emoji: Option<&str>, textures: &mut Textures) {
    let message = &stored.message;
    let picture = match message.icon_url().and_then(|url| textures.get(url)) {
        Some(texture) => ui.add_sized(
            TILE_SIZE,
            Image::new(texture)
                .max_size(TILE_SIZE)
                .corner_radius(TILE_RADIUS),
        ),
        None => topic_tile(ui, &message.topic, emoji),
    };
    if stored.read {
        return;
    }
    let corner = picture.rect.shrink(1.0).right_top();
    if message.is_urgent() {
        ui.painter().circle_filled(corner, 7.0, ALERT_COLOR);
        let font = FontId::proportional(12.0);
        ui.painter()
            .text(corner, Align2::CENTER_CENTER, "!", font, Color32::WHITE);
    } else {
        let accent = ui.visuals().hyperlink_color;
        ui.painter().circle_filled(corner, 5.0, accent);
    }
}

/// Draw the title on the left, and the age and "Delete" on the right.
///
/// "Delete" is at the same place in every card, whatever its height. After a deletion, the next
/// card moves up, so its button is already under the mouse.
///
/// # Returns
///
/// Whether the user clicked "Delete".
fn show_heading(ui: &mut Ui, message: &Message, title: &str) -> bool {
    let area = Align2::RIGHT_TOP
        .align_size_within_rect(ICON_BUTTON_SIZE, ui.max_rect().expand(DELETE_OVERHANG));
    ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
        ui.add_space(ICON_BUTTON_SIZE.x);
        ui.label(regular(message.age()).small().weak())
            .on_hover_ui(|ui| {
                ui.label(message.published());
            });
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ui.add(Label::new(semibold(title)).wrap());
        });
    });
    // A separate `Ui` does not move what comes below the heading.
    let mut corner = ui.new_child(UiBuilder::new().max_rect(area));
    icon_button(&mut corner, Icon::Trash, "Delete").clicked()
}

/// The topic, unless the title already says it, and the labels.
///
/// # Arguments
///
/// * `message` - The message
/// * `topic` - What to call its topic
/// * `title` - The title that is shown
fn details(message: &Message, topic: &str, title: &str) -> String {
    let (_, labels) = message.split_tags();
    let topic = Some(topic).filter(|topic| *topic != title);
    let parts: Vec<_> = topic.into_iter().chain(labels).collect();
    parts.join(" \u{b7} ")
}

fn show_buttons(ui: &mut Ui, message: &Message, session: &Session) -> Option<HistoryRequest> {
    let mut buttons = message.buttons().peekable();
    // Without buttons, leave out the row, which would take room even if it is empty.
    buttons.peek()?;
    let mut request = None;
    let mut failure = None;
    ui.horizontal_wrapped(|ui| {
        for button in buttons {
            let id = || message.id.clone();
            match button {
                MessageButton::Open { label, url } => {
                    if ui.button(regular(label)).on_hover_text(url).clicked() {
                        let url = url.to_owned();
                        request = Some(HistoryRequest::OpenUrl { id: id(), url });
                    }
                }
                MessageButton::Copy { label, text } => {
                    if ui.button(regular(label)).clicked() {
                        let text = text.to_owned();
                        request = Some(HistoryRequest::Copy { id: id(), text });
                    }
                }
                MessageButton::Send { label, index } => {
                    let status = session.answer_status(&message.id, index);
                    let text = match status {
                        Some(ActionStatus::Sending) => format!("{label}..."),
                        Some(ActionStatus::Sent) => format!("{label} (sent)"),
                        Some(ActionStatus::Failed(_)) | None => label.to_owned(),
                    };
                    let busy = matches!(status, Some(ActionStatus::Sending | ActionStatus::Sent));
                    if ui.add_enabled(!busy, Button::new(regular(text))).clicked() {
                        request = Some(HistoryRequest::Send { id: id(), index });
                    }
                    if let Some(ActionStatus::Failed(reason)) = status {
                        failure = Some(format!("{label} failed: {reason}"));
                    }
                }
            }
        }
    });
    if let Some(failure) = failure {
        ui.colored_label(ALERT_COLOR, regular(failure));
    }
    request
}

fn show_card(
    ui: &mut Ui,
    stored: &StoredMessage,
    session: &Session,
    textures: &mut Textures,
) -> Option<HistoryRequest> {
    let message = &stored.message;
    let mut request = None;
    // The card senses clicks itself; buttons inside it are drawn later and take precedence.
    let card = ui.scope_builder(
        UiBuilder::new().id_salt(&message.id).sense(Sense::click()),
        |ui| {
            Frame::new()
                .fill(ui.visuals().faint_bg_color)
                .corner_radius(CornerRadius::same(CARD_RADIUS))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let heading = message.heading();
                    ui.horizontal_top(|ui| {
                        show_picture(ui, stored, heading.emoji.as_deref(), textures);
                        ui.vertical(|ui| {
                            if show_heading(ui, message, &heading.title) {
                                request = Some(HistoryRequest::Delete(message.id.clone()));
                            }
                            if !message.text.is_empty() {
                                ui.add(Label::new(regular(&message.text)).wrap());
                            }
                            let topic = session.config().label(&stored.topic());
                            let details = details(message, &topic, &heading.title);
                            if !details.is_empty() {
                                ui.add(Label::new(regular(details).small().weak()).truncate());
                            }
                            if let Some(texture) =
                                message.picture_url().and_then(|url| textures.get(url))
                            {
                                let bounds = vec2(ui.available_width(), MAX_PICTURE_HEIGHT);
                                ui.add(Image::new(texture).max_size(bounds).shrink_to_fit());
                            }
                            let clicked = show_buttons(ui, message, session);
                            request = request.take().or(clicked);
                        });
                    });
                });
        },
    );
    if request.is_none() && !stored.read && card.response.clicked() {
        request = Some(HistoryRequest::MarkRead(message.id.clone()));
    }
    request
}

/// Draw the history page.
///
/// # Arguments
///
/// * `ui` - Where to draw
/// * `session` - Source of the messages and their state
/// * `textures` - Source of icons and pictures
///
/// # Returns
///
/// What the user clicked in this frame, if anything.
pub fn show(ui: &mut Ui, session: &Session, textures: &mut Textures) -> Option<HistoryRequest> {
    let mut request = Panel::top("history-header")
        .frame(Frame::new().inner_margin(Margin {
            bottom: 10,
            ..Margin::ZERO
        }))
        .show_separator_line(false)
        .show(ui, |ui| show_header(ui, session))
        .inner;
    // Below the list, so that the "Delete" buttons stay under the mouse when it appears.
    let notice = if let Some(reason) = session.failed_deletion() {
        let failure = format!("Deleted on this computer only: {reason}");
        Some(regular(failure).color(ALERT_COLOR))
    } else {
        session
            .has_waiting_deletions()
            .then(|| regular(WAITING_DELETIONS).weak())
    };
    if let Some(notice) = notice {
        Panel::bottom("history-footer")
            .frame(Frame::new().inner_margin(Margin {
                top: 10,
                ..Margin::ZERO
            }))
            .show_separator_line(false)
            .show(ui, |ui| ui.label(notice));
    }
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if session.messages().is_empty() {
                let text = if session.status() == ConnectionStatus::NoTopics {
                    "No topics yet. Add one in the settings.".to_owned()
                } else {
                    format!("New messages show up here, and stay for {HISTORY_DAYS} days.")
                };
                ui.label(regular(text).weak());
            }
            for stored in session.messages() {
                let clicked = show_card(ui, stored, session, textures);
                request = request.take().or(clicked);
            }
            if session.has_older() && ui.button(regular("Show older messages")).clicked() {
                request = Some(HistoryRequest::ShowOlder);
            }
        });
    request
}

#[cfg(test)]
mod tests {
    use eframe::egui::{
        Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2, pos2,
    };

    use super::*;
    use crate::backend::{Paths, ServerId, config, quiet_period, sample};

    /// Draw one unread card and click at an offset from its top-right corner.
    fn click_card(offset: Vec2) -> Option<HistoryRequest> {
        let stored = StoredMessage {
            message: sample("a", 1, 3),
            server: ServerId::default(),
            read: false,
        };
        let paths = Paths {
            config: "/nonexistent/config.json".into(),
            database: ":memory:".into(),
        };
        let session = Session::open(paths, || {}).unwrap();
        let mut textures = Textures::new(&session).unwrap();
        let ctx = Context::default();
        let mut corner = Pos2::ZERO;
        let mut frame = |events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 600.0))),
                events,
                ..RawInput::default()
            };
            let mut request = None;
            ctx.run_ui(input, |ui| {
                request = show_card(ui, &stored, &session, &mut textures);
                corner = ui.min_rect().right_top();
            })
            .drop_without_applying_deltas();
            (request, corner)
        };
        // The first frame only measures the card, because egui needs to know what is clickable.
        let (_, corner) = frame(Vec::new());
        let pos = pos2(corner.x + offset.x, corner.y + offset.y);
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(pos), button(true)]);
        frame(vec![button(false)]).0
    }

    #[test]
    fn status_says_which_topic_is_quiet() {
        let quiet = |topics: &[(&str, Option<&str>)]| {
            let periods = topics.iter();
            quiet_text(
                &config(&["https://a.example", "https://b.example"]),
                &periods
                    .map(|(topic, end)| quiet_period(topic, *end))
                    .collect(),
            )
        };

        assert_eq!(quiet(&[]), None);
        assert_eq!(quiet(&[("work", None)]).unwrap(), "work is quiet");
        // December 28, 2026 is a Monday.
        let morning = Some("2026-12-28 09:00");
        assert_eq!(
            quiet(&[("work", morning)]).unwrap(),
            "work is quiet until Mon 09:00"
        );
        assert_eq!(
            quiet(&[("work", morning), ("cron", None)]).unwrap(),
            "2 quiet topics"
        );
        // Both servers have this one.
        assert_eq!(
            quiet(&[("cron", None)]).unwrap(),
            "cron (a.example) is quiet"
        );
    }

    #[test]
    fn details_do_not_repeat_the_title() {
        let mut message = sample("a", 1, 3);
        message.tags = ["tada", "nas"].map(str::to_owned).to_vec();

        assert_eq!(details(&message, "cron", "Backup"), "cron \u{b7} nas");
        assert_eq!(details(&message, "cron", "cron"), "nas");
    }

    #[test]
    fn trash_can_deletes_and_the_rest_of_the_card_marks_as_read() {
        assert_eq!(
            click_card(vec2(-20.0, 20.0)),
            Some(HistoryRequest::Delete("a".to_owned()))
        );
        assert_eq!(
            click_card(vec2(-100.0, 20.0)),
            Some(HistoryRequest::MarkRead("a".to_owned()))
        );
    }
}
