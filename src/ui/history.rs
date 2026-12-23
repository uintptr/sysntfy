//! The history page: a scrolling list of message cards.

use eframe::egui::{
    Align, Align2, Button, CornerRadius, Frame, Image, Label, Layout, Margin, Panel, ScrollArea,
    Sense, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::backend::{
    ActionStatus, ConnectionStatus, HISTORY_DAYS, Message, MessageButton, Session, StoredMessage,
};

use super::{
    textures::Textures,
    theme::{regular, semibold},
    widgets::{ALERT_COLOR, TRASH_SIZE, trash_button},
};

const ICON_SIZE: Vec2 = Vec2::splat(32.0);
const MAX_PICTURE_HEIGHT: f32 = 240.0;
const CARD_RADIUS: u8 = 10;
const UNREAD_DOT_SIZE: Vec2 = Vec2::splat(9.0);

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

fn show_status(ui: &mut Ui, status: &ConnectionStatus) {
    match status {
        ConnectionStatus::Online => {}
        ConnectionStatus::NoTopics => {
            ui.label(regular("No topics yet. Add one in the settings.").weak());
        }
        ConnectionStatus::Connecting => {
            ui.label(regular("Connecting...").weak());
        }
        ConnectionStatus::Offline(reason) => {
            ui.colored_label(ALERT_COLOR, regular(format!("Offline: {reason}")));
        }
    }
}

fn show_header(ui: &mut Ui, session: &Session) -> Option<HistoryRequest> {
    let mut request = None;
    ui.horizontal(|ui| {
        ui.heading(semibold("Notifications"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button(regular("Settings")).clicked() {
                request = Some(HistoryRequest::OpenSettings);
            }
            let has_unread = session.unread().count > 0;
            let mark_all = ui.add_enabled(has_unread, Button::new(regular("Mark all read")));
            if mark_all.clicked() {
                request = Some(HistoryRequest::MarkAllRead);
            }
        });
    });
    show_status(ui, session.status());
    if let Some(reason) = session.failed_deletion() {
        let failure = format!("Deleted on this computer only: {reason}");
        ui.colored_label(ALERT_COLOR, regular(failure));
    }
    request
}

/// Draw the unread dot, topic, and labels on the left, and the age on the right.
fn show_origin(ui: &mut Ui, message: &Message, read: bool, labels: &[&str]) {
    let small = |text: String| regular(text).small().weak();
    let accent = ui.visuals().hyperlink_color;
    ui.horizontal(|ui| {
        // The age comes first, so that a long topic is cut short instead of the age.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(small(message.age()));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if !read {
                    let color = if message.is_urgent() {
                        ALERT_COLOR
                    } else {
                        accent
                    };
                    let (dot, _) = ui.allocate_exact_size(UNREAD_DOT_SIZE, Sense::hover());
                    ui.painter()
                        .circle_filled(dot.center(), dot.width() / 2.0, color);
                }
                Frame::new()
                    .fill(accent.gamma_multiply(0.15))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(Margin::symmetric(7, 2))
                    .show(ui, |ui| {
                        let topic = semibold(&message.topic).small().color(accent);
                        ui.add(Label::new(topic).truncate());
                    });
                if !labels.is_empty() {
                    ui.add(Label::new(small(labels.join("  \u{b7}  "))).truncate());
                }
            });
        });
    });
}

fn show_title(ui: &mut Ui, message: &Message, emoji: &str) {
    let title = match (&message.title, emoji) {
        (Some(title), "") => title.clone(),
        (Some(title), emoji) => format!("{emoji} {title}"),
        (None, emoji) => emoji.to_owned(),
    };
    if !title.is_empty() {
        ui.add(Label::new(semibold(title)).wrap());
    }
}

fn show_buttons(ui: &mut Ui, message: &Message, session: &Session) -> Option<HistoryRequest> {
    let mut request = None;
    let mut failure = None;
    ui.horizontal_wrapped(|ui| {
        for button in message.buttons() {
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
    let StoredMessage { message, read } = stored;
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
                    let (emoji, labels) = message.split_tags();
                    show_origin(ui, message, *read, &labels);
                    ui.horizontal_top(|ui| {
                        if let Some(texture) = message.icon_url().and_then(|url| textures.get(url))
                        {
                            ui.add(Image::new(texture).fit_to_exact_size(ICON_SIZE));
                        }
                        ui.vertical(|ui| {
                            show_title(ui, message, &emoji);
                            if !message.text.is_empty() {
                                ui.add(Label::new(regular(&message.text)).wrap());
                            }
                        });
                    });
                    if let Some(texture) = message.picture_url().and_then(|url| textures.get(url)) {
                        let bounds = vec2(ui.available_width(), MAX_PICTURE_HEIGHT);
                        ui.add(Image::new(texture).max_size(bounds).shrink_to_fit());
                    }
                    // Leave room for the trash can, which sits in the bottom-right corner.
                    let corner_x = ui.max_rect().right();
                    let buttons = ui.scope(|ui| {
                        ui.set_max_width(
                            ui.available_width() - TRASH_SIZE.x - ui.spacing().item_spacing.x,
                        );
                        show_buttons(ui, message, session)
                    });
                    request = buttons.inner;
                    let corner = pos2(corner_x, buttons.response.rect.bottom());
                    let area = Align2::RIGHT_BOTTOM.anchor_size(corner, TRASH_SIZE);
                    let delete = ui.scope_builder(UiBuilder::new().max_rect(area), trash_button);
                    if delete.inner.clicked() {
                        request = Some(HistoryRequest::Delete(message.id.clone()));
                    }
                });
        },
    );
    if request.is_none() && !read && card.response.clicked() {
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
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if session.messages().is_empty() {
                let text = format!("No messages in the last {HISTORY_DAYS} days.");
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
    use eframe::egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

    use super::*;
    use crate::backend::{Paths, sample};

    /// Draw one unread card and click at an offset from its bottom-right corner.
    fn click_card(offset: Vec2) -> Option<HistoryRequest> {
        let stored = StoredMessage {
            message: sample("a", 1, 3),
            read: false,
        };
        let paths = Paths {
            config: "/nonexistent/config.toml".into(),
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
                corner = ui.min_rect().right_bottom();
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
    fn trash_can_deletes_and_the_rest_of_the_card_marks_as_read() {
        assert_eq!(
            click_card(vec2(-20.0, -20.0)),
            Some(HistoryRequest::Delete("a".to_owned()))
        );
        assert_eq!(
            click_card(vec2(-100.0, -20.0)),
            Some(HistoryRequest::MarkRead("a".to_owned()))
        );
    }
}
