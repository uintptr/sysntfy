//! The ntfy message format, as sent by the server's JSON stream.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Priority of messages that do not specify one. ntfy uses 1 (min) to 5 (max).
const DEFAULT_PRIORITY: u8 = 3;

/// Lowest priority that is highlighted as urgent.
pub const URGENT_PRIORITY: u8 = 4;

/// One line of the JSON stream. Serde picks the variant from the `event` field.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// The subscription is established.
    Open,
    /// Periodic sign of life from the server.
    Keepalive,
    /// A published message. `Box` keeps it on the heap so that the other variants stay small.
    Message(Box<Message>),
    /// Any event this client does not know about.
    #[serde(other)]
    Other,
}

/// A published ntfy message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Identifier assigned by the server.
    pub id: String,
    /// Identifier shared by all updates of a notification, if the publisher chose one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence_id: Option<String>,
    /// Publication time, in seconds since the Unix epoch.
    pub time: i64,
    /// Topic the message was published to.
    pub topic: String,
    /// Optional title.
    #[serde(default)]
    pub title: Option<String>,
    /// Message text.
    #[serde(default, rename = "message")]
    pub text: String,
    /// Priority from 1 (min) to 5 (max).
    #[serde(default = "default_priority")]
    pub priority: u8,
    /// Tags, some of which are emoji shortcodes.
    #[serde(default)]
    pub tags: Vec<String>,
    /// URL attached to the message.
    #[serde(default)]
    pub click: Option<String>,
    /// URL of the icon to show next to the message.
    #[serde(default)]
    pub icon: Option<String>,
    /// Buttons to show under the message.
    #[serde(default)]
    pub actions: Vec<Action>,
    /// Attached file.
    #[serde(default)]
    pub attachment: Option<Attachment>,
}

/// A button attached to a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Action {
    /// Open a URL.
    View {
        /// Button text.
        label: String,
        /// URL to open.
        url: String,
    },
    /// Send an HTTP request.
    Http(HttpAction),
    /// Copy text to the clipboard.
    Copy {
        /// Button text.
        label: String,
        /// Text to copy.
        value: String,
    },
    /// An action that has no meaning on a desktop, such as an Android broadcast.
    #[serde(other)]
    Unsupported,
}

/// The HTTP request sent by an [`Action::Http`] button.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HttpAction {
    /// Button text.
    pub label: String,
    /// URL to send the request to.
    pub url: String,
    /// HTTP method.
    #[serde(default = "default_method")]
    pub method: String,
    /// Additional request headers.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Request body.
    #[serde(default)]
    pub body: String,
}

/// A file attached to a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attachment {
    /// File name.
    pub name: String,
    /// Download URL.
    pub url: String,
    /// MIME type, when the server knows it.
    #[serde(default, rename = "type")]
    pub mime_type: Option<String>,
}

fn default_priority() -> u8 {
    DEFAULT_PRIORITY
}

fn default_method() -> String {
    "POST".to_owned()
}

impl Attachment {
    /// Whether the attachment can be shown as a picture.
    pub fn is_image(&self) -> bool {
        self.mime_type
            .as_deref()
            .is_some_and(|mime_type| mime_type.starts_with("image/"))
    }
}

impl Message {
    /// Whether the message should stand out from ordinary ones.
    pub fn is_urgent(&self) -> bool {
        self.priority >= URGENT_PRIORITY
    }

    /// Identifier that the server uses to update or delete the notification.
    pub fn sequence(&self) -> &str {
        self.sequence_id.as_deref().unwrap_or(&self.id)
    }

    /// Separate the tags into emoji and plain labels, as the ntfy phone app does.
    ///
    /// # Returns
    ///
    /// The emoji concatenated into one string, and the tags that are not shortcodes.
    pub fn split_tags(&self) -> (String, Vec<&str>) {
        let mut emoji = String::new();
        let mut labels = Vec::new();
        for tag in &self.tags {
            match emojis::get_by_shortcode(tag) {
                // U+FE0F only selects the colored variant, and egui would draw it as a box.
                Some(found) => emoji.extend(found.as_str().chars().filter(|c| *c != '\u{fe0f}')),
                None => labels.push(tag.as_str()),
            }
        }
        (emoji, labels)
    }
}

/// Whether a URL received in a message is safe to hand to the browser.
///
/// Messages can come from anyone who knows the topic, so `file:` and custom schemes that
/// could start local programs are refused.
///
/// # Arguments
///
/// * `url` - URL to check
pub fn is_web_url<S>(url: S) -> bool
where
    S: AsRef<str>,
{
    let url = url.as_ref();
    ["https://", "http://"].iter().any(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Build a minimal message for tests.
    pub fn sample(id: &str, time: i64, priority: u8) -> Message {
        Message {
            id: id.to_owned(),
            sequence_id: None,
            time,
            topic: "cron".to_owned(),
            title: None,
            text: "body".to_owned(),
            priority,
            tags: Vec::new(),
            click: None,
            icon: None,
            actions: Vec::new(),
            attachment: None,
        }
    }

    #[test]
    fn parses_minimal_message_with_defaults() {
        let line = r#"{"id":"a","time":5,"expires":9,"event":"message","topic":"cron"}"#;

        let event: Event = serde_json::from_str(line).unwrap();

        let expected = Message {
            text: String::new(),
            ..sample("a", 5, 3)
        };
        assert_eq!(event, Event::Message(Box::new(expected)));
    }

    #[test]
    fn parses_every_action_kind_and_survives_storage() {
        let line = r#"{"id":"a","time":5,"event":"message","topic":"t","actions":[
            {"id":"1","action":"view","label":"Open","url":"https://x","clear":true},
            {"id":"2","action":"http","label":"Yes","url":"https://y","body":"yes:1"},
            {"id":"3","action":"copy","label":"Copy","value":"42"},
            {"id":"4","action":"broadcast","label":"Snap","extras":{"a":"b"}}]}"#;

        let Event::Message(message) = serde_json::from_str(line).unwrap() else {
            panic!("expected a message");
        };

        let [
            Action::View { .. },
            Action::Http(http),
            Action::Copy { .. },
            Action::Unsupported,
        ] = message.actions.as_slice()
        else {
            panic!("unexpected actions: {:?}", message.actions);
        };
        assert_eq!(
            (http.method.as_str(), http.body.as_str()),
            ("POST", "yes:1")
        );
        let stored = serde_json::to_string(&message).unwrap();
        assert_eq!(serde_json::from_str::<Message>(&stored).unwrap(), *message);
    }

    #[test]
    fn parses_control_events() {
        for (name, expected) in [
            ("open", Event::Open),
            ("keepalive", Event::Keepalive),
            ("message_delete", Event::Other),
        ] {
            let line = format!(r#"{{"id":"a","time":5,"event":"{name}","topic":"t"}}"#);
            assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), expected);
        }
    }

    #[test]
    fn splits_emoji_from_labels() {
        let mut message = sample("a", 1, 3);
        message.tags = ["warning", "backup", "tada"].map(str::to_owned).to_vec();

        let (emoji, labels) = message.split_tags();

        assert_eq!(emoji, "\u{26a0}\u{1f389}");
        assert_eq!(labels, ["backup"]);
    }

    #[test]
    fn only_web_urls_are_allowed() {
        assert!(is_web_url("https://example.com"));
        assert!(is_web_url("HTTP://example.com"));
        for url in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "http:/x",
            "\u{e9}\u{e9}\u{e9}\u{e9}",
        ] {
            assert!(!is_web_url(url), "{url}");
        }
    }
}
