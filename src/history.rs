//! The history page: a scrolling list of message cards.

use eframe::egui::{
    Align, Align2, Button, CornerRadius, Frame, Image, Label, Layout, Margin, Panel, ScrollArea,
    Sense, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::{
    actions::{ActionRunner, ActionStatus, RequestButton},
    clock,
    images::ImageLoader,
    message::{Action, HttpAction, Message, is_web_url},
    store::StoredMessage,
    theme::{regular, semibold},
    widgets::{ALERT_COLOR, TRASH_SIZE, trash_button},
};

const ICON_SIZE: Vec2 = Vec2::splat(32.0);
const MAX_PICTURE_HEIGHT: f32 = 240.0;
const CARD_RADIUS: u8 = 10;
const UNREAD_DOT_SIZE: Vec2 = Vec2::splat(9.0);

/// State of the connection to the server.
#[derive(Debug, Clone, PartialEq)]
pub enum ConnectionStatus {
    /// Nothing to connect to yet.
    NoTopics,
    /// The first connection attempt is in progress.
    Connecting,
    /// Messages are being received.
    Online,
    /// The connection failed, with the reason.
    Offline(String),
}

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
        /// Position of the button.
        index: usize,
        /// Request to send.
        action: HttpAction,
    },
    /// Load more messages.
    ShowOlder,
    /// Switch to the settings page.
    OpenSettings,
}

/// Data needed to draw the history page.
pub struct HistoryPage<'a> {
    /// Messages, newest first.
    pub messages: &'a [StoredMessage],
    /// Number of unread messages, including ones that are not loaded.
    pub unread: u32,
    /// Whether there are older messages to load.
    pub has_older: bool,
    /// Connection state shown in the header.
    pub status: &'a ConnectionStatus,
    /// Source of icons and pictures.
    pub images: &'a mut ImageLoader,
    /// Outcome of answer buttons.
    pub actions: &'a ActionRunner,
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

fn show_header(ui: &mut Ui, page: &HistoryPage<'_>) -> Option<HistoryRequest> {
    let mut request = None;
    ui.horizontal(|ui| {
        ui.heading(semibold("Notifications"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button(regular("Settings")).clicked() {
                request = Some(HistoryRequest::OpenSettings);
            }
            let mark_all = ui.add_enabled(page.unread > 0, Button::new(regular("Mark all read")));
            if mark_all.clicked() {
                request = Some(HistoryRequest::MarkAllRead);
            }
        });
    });
    show_status(ui, page.status);
    if let Some(reason) = page.actions.failed_deletion() {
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
            let age = clock::now().saturating_sub(message.time);
            ui.label(small(clock::format_age(age)));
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

fn show_buttons(ui: &mut Ui, message: &Message, actions: &ActionRunner) -> Option<HistoryRequest> {
    let mut request = None;
    let open = |url: &str| HistoryRequest::OpenUrl {
        id: message.id.clone(),
        url: url.to_owned(),
    };
    let mut failure = None;
    ui.horizontal_wrapped(|ui| {
        if let Some(url) = message.click.as_deref().filter(|url| is_web_url(url))
            && ui.button(regular("Open link")).on_hover_text(url).clicked()
        {
            request = Some(open(url));
        }
        if let Some(file) = &message.attachment
            && is_web_url(&file.url)
            && ui
                .button(regular(&file.name))
                .on_hover_text(&file.url)
                .clicked()
        {
            request = Some(open(&file.url));
        }
        for (index, action) in message.actions.iter().enumerate() {
            match action {
                Action::View { label, url } if is_web_url(url) => {
                    if ui.button(regular(label)).on_hover_text(url).clicked() {
                        request = Some(open(url));
                    }
                }
                Action::Copy { label, value } => {
                    if ui.button(regular(label)).clicked() {
                        request = Some(HistoryRequest::Copy {
                            id: message.id.clone(),
                            text: value.clone(),
                        });
                    }
                }
                Action::Http(http) if is_web_url(&http.url) => {
                    let status =
                        actions.status(&(message.id.clone(), RequestButton::Answer(index)));
                    let text = match status {
                        Some(ActionStatus::Sending) => format!("{}...", http.label),
                        Some(ActionStatus::Sent) => format!("{} (sent)", http.label),
                        Some(ActionStatus::Failed(_)) | None => http.label.clone(),
                    };
                    let busy = matches!(status, Some(ActionStatus::Sending | ActionStatus::Sent));
                    if ui.add_enabled(!busy, Button::new(regular(text))).clicked() {
                        request = Some(HistoryRequest::Send {
                            id: message.id.clone(),
                            index,
                            action: http.clone(),
                        });
                    }
                    if let Some(ActionStatus::Failed(reason)) = status {
                        failure = Some(format!("{} failed: {reason}", http.label));
                    }
                }
                // Links with an unsafe scheme, and actions that only work on a phone.
                Action::View { .. } | Action::Http(_) | Action::Unsupported => {}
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
    images: &mut ImageLoader,
    actions: &ActionRunner,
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
                        if let Some(url) = message.icon.as_deref().filter(|url| is_web_url(url))
                            && let Some(texture) = images.get(url)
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
                    if let Some(file) = &message.attachment
                        && file.is_image()
                        && is_web_url(&file.url)
                        && let Some(texture) = images.get(&file.url)
                    {
                        let bounds = vec2(ui.available_width(), MAX_PICTURE_HEIGHT);
                        ui.add(Image::new(texture).max_size(bounds).shrink_to_fit());
                    }
                    // Leave room for the trash can, which sits in the bottom-right corner.
                    let corner_x = ui.max_rect().right();
                    let buttons = ui.scope(|ui| {
                        ui.set_max_width(
                            ui.available_width() - TRASH_SIZE.x - ui.spacing().item_spacing.x,
                        );
                        show_buttons(ui, message, actions)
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

impl HistoryPage<'_> {
    /// Draw the page.
    ///
    /// # Returns
    ///
    /// What the user clicked in this frame, if anything.
    pub fn show(self, ui: &mut Ui) -> Option<HistoryRequest> {
        let mut request = Panel::top("history-header")
            .frame(Frame::new().inner_margin(Margin {
                bottom: 10,
                ..Margin::ZERO
            }))
            .show_separator_line(false)
            .show(ui, |ui| show_header(ui, &self))
            .inner;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.messages.is_empty() {
                    ui.label(regular("No messages in the last 30 days.").weak());
                }
                for stored in self.messages {
                    let clicked = show_card(ui, stored, self.images, self.actions);
                    request = request.take().or(clicked);
                }
                if self.has_older && ui.button(regular("Show older messages")).clicked() {
                    request = Some(HistoryRequest::ShowOlder);
                }
            });
        request
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

    use super::*;
    use crate::{message::tests::sample, store::Store};

    /// Draw one unread card and click at an offset from its bottom-right corner.
    fn click_card(offset: Vec2) -> Option<HistoryRequest> {
        let stored = StoredMessage {
            message: sample("a", 1, 3),
            read: false,
        };
        let mut images = ImageLoader::spawn(Store::open(":memory:").unwrap(), || {}).unwrap();
        let actions = ActionRunner::new();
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
                request = show_card(ui, &stored, &mut images, &actions);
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
