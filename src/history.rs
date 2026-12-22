//! The history page: a scrolling list of message cards.

use eframe::egui::{
    Align, Button, Color32, CornerRadius, Frame, Image, Label, Layout, Margin, Panel, RichText,
    ScrollArea, Sense, Stroke, Ui, UiBuilder, Vec2, vec2,
};

use crate::{
    actions::{ActionRunner, ActionStatus},
    clock,
    images::ImageLoader,
    message::{Action, HttpAction, Message, is_web_url},
    store::StoredMessage,
};

const ICON_SIZE: Vec2 = Vec2::splat(32.0);
const MAX_PICTURE_HEIGHT: f32 = 240.0;
/// Accent colors that match the dock tile and are readable on light and dark backgrounds.
const UNREAD_COLOR: Color32 = Color32::from_rgb(32, 160, 150);
const URGENT_COLOR: Color32 = Color32::from_rgb(224, 82, 60);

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
            ui.weak("No topics yet. Add one in the settings.");
        }
        ConnectionStatus::Connecting => {
            ui.weak("Connecting...");
        }
        ConnectionStatus::Offline(reason) => {
            ui.colored_label(URGENT_COLOR, format!("Offline: {reason}"));
        }
    }
}

fn show_header(ui: &mut Ui, page: &HistoryPage<'_>) -> Option<HistoryRequest> {
    let mut request = None;
    ui.horizontal(|ui| {
        ui.heading("Notifications");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Settings").clicked() {
                request = Some(HistoryRequest::OpenSettings);
            }
            let mark_all = ui.add_enabled(page.unread > 0, Button::new("Mark all read"));
            if mark_all.clicked() {
                request = Some(HistoryRequest::MarkAllRead);
            }
        });
    });
    show_status(ui, page.status);
    request
}

fn show_title(ui: &mut Ui, message: &Message, read: bool, labels: &[&str], emoji: &str) {
    let title = match (&message.title, emoji) {
        (Some(title), "") => title.clone(),
        (Some(title), emoji) => format!("{emoji} {title}"),
        (None, emoji) => emoji.to_owned(),
    };
    if !title.is_empty() {
        let title = RichText::new(title).size(15.0);
        ui.add(Label::new(if read { title } else { title.strong() }).wrap());
    }
    let mut details = vec![
        message.topic.as_str().to_owned(),
        clock::format_age(clock::now().saturating_sub(message.time)),
    ];
    details.extend(labels.iter().map(|label| (*label).to_owned()));
    ui.add(Label::new(RichText::new(details.join("  \u{b7}  ")).small().weak()).wrap());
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
            && ui.button("Open link").on_hover_text(url).clicked()
        {
            request = Some(open(url));
        }
        if let Some(file) = &message.attachment
            && is_web_url(&file.url)
            && ui.button(&file.name).on_hover_text(&file.url).clicked()
        {
            request = Some(open(&file.url));
        }
        for (index, action) in message.actions.iter().enumerate() {
            match action {
                Action::View { label, url } if is_web_url(url) => {
                    if ui.button(label).on_hover_text(url).clicked() {
                        request = Some(open(url));
                    }
                }
                Action::Copy { label, value } => {
                    if ui.button(label).clicked() {
                        request = Some(HistoryRequest::Copy {
                            id: message.id.clone(),
                            text: value.clone(),
                        });
                    }
                }
                Action::Http(http) if is_web_url(&http.url) => {
                    let status = actions.status(&(message.id.clone(), index));
                    let text = match status {
                        Some(ActionStatus::Sending) => format!("{}...", http.label),
                        Some(ActionStatus::Sent) => format!("{} (sent)", http.label),
                        Some(ActionStatus::Failed(_)) | None => http.label.clone(),
                    };
                    let busy = matches!(status, Some(ActionStatus::Sending | ActionStatus::Sent));
                    if ui.add_enabled(!busy, Button::new(text)).clicked() {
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
        ui.colored_label(URGENT_COLOR, failure);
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
    let accent = match (read, message.is_urgent()) {
        (true, _) => ui.visuals().widgets.noninteractive.bg_stroke.color,
        (false, true) => URGENT_COLOR,
        (false, false) => UNREAD_COLOR,
    };
    let mut request = None;
    // The card senses clicks itself; buttons inside it are drawn later and take precedence.
    let card = ui.scope_builder(
        UiBuilder::new().id_salt(&message.id).sense(Sense::click()),
        |ui| {
            Frame::new()
                .fill(ui.visuals().faint_bg_color)
                .stroke(Stroke::new(if *read { 1.0 } else { 2.0 }, accent))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let (emoji, labels) = message.split_tags();
                    ui.horizontal_top(|ui| {
                        if let Some(url) = message.icon.as_deref().filter(|url| is_web_url(url))
                            && let Some(texture) = images.get(url)
                        {
                            ui.add(Image::new(texture).fit_to_exact_size(ICON_SIZE));
                        }
                        ui.vertical(|ui| show_title(ui, message, *read, &labels, &emoji));
                    });
                    if !message.text.is_empty() {
                        ui.add(Label::new(&message.text).wrap());
                    }
                    if let Some(file) = &message.attachment
                        && file.is_image()
                        && is_web_url(&file.url)
                        && let Some(texture) = images.get(&file.url)
                    {
                        let bounds = vec2(ui.available_width(), MAX_PICTURE_HEIGHT);
                        ui.add(Image::new(texture).max_size(bounds).shrink_to_fit());
                    }
                    request = show_buttons(ui, message, actions);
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
            .show(ui, |ui| show_header(ui, &self))
            .inner;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.messages.is_empty() {
                    ui.weak("No messages in the last 30 days.");
                }
                for stored in self.messages {
                    let clicked = show_card(ui, stored, self.images, self.actions);
                    request = request.take().or(clicked);
                }
                if self.has_older && ui.button("Show older messages").clicked() {
                    request = Some(HistoryRequest::ShowOlder);
                }
            });
        request
    }
}
