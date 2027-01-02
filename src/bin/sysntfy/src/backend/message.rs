//! The ntfy message format, as sent by the server's JSON stream.

use std::collections::BTreeMap;

use jiff::{Timestamp, tz::TimeZone};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use super::clock;

/// Priority of messages that do not specify one. ntfy uses 1 (min) to 5 (max).
const DEFAULT_PRIORITY: u8 = 3;

/// Lowest priority that is highlighted as urgent.
pub const URGENT_PRIORITY: u8 = 4;

/// Selects the colored variant of the character before it.
const COLOR_VARIANT: char = '\u{fe0f}';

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
    /// A message was deleted on another device, or on this one. This has an identifier and a time
    /// of its own, but the topic and the sequence of that message.
    MessageDelete(Box<Message>),
    /// A message was marked as read on another device. This has the same fields as a deletion.
    MessageClear(Box<Message>),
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

/// A button to show under a message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MessageButton<'a> {
    /// Opens a web page.
    Open {
        /// Button text.
        label: &'a str,
        /// Address of the page.
        url: &'a str,
    },
    /// Copies text to the clipboard.
    Copy {
        /// Button text.
        label: &'a str,
        /// Text to copy.
        text: &'a str,
    },
    /// Sends the request of the action at a position.
    Send {
        /// Button text.
        label: &'a str,
        /// Position in [`Message::actions`].
        index: usize,
    },
}

/// How to present a message: a picture, and the text next to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    /// The emoji to show as a picture, unless the message has an icon.
    pub emoji: Option<String>,
    /// The title without that emoji, or the name of the topic if nothing is left.
    pub title: String,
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

/// Remove U+FE0F, which some fonts draw as a box.
fn without_variant(text: &str) -> String {
    text.replace(COLOR_VARIANT, "")
}

/// Whether a text is an emoji that has color by itself.
///
/// Digits and signs such as "\u{a9}" also have a variant that is an emoji, but are normal text
/// unless U+FE0F follows them. `emojis` finds that variant for them too, so compare the result.
fn is_colored(text: &str) -> bool {
    emojis::get(text).is_some_and(|emoji| emoji.as_str() == text)
}

/// Separate an emoji at the start of a text from the rest, if there is one.
///
/// One emoji can be several characters, for example a person, a skin tone, and a job. A "grapheme"
/// is all that the user sees as one character, so an emoji is never cut in the middle.
fn split_emoji(text: &str) -> Option<(&str, &str)> {
    let first = text.graphemes(true).next()?;
    // `emojis` only knows the usual way to write an emoji. For others, look at each character.
    let is_emoji = first.contains(COLOR_VARIANT)
        || is_colored(first)
        || first
            .chars()
            .any(|part| is_colored(part.encode_utf8(&mut [0; 4])));
    is_emoji.then(|| text.split_at(first.len()))
}

/// Whether a URL received in a message is safe to open.
///
/// Messages can come from anyone who knows the topic, so `file:` and custom schemes that
/// could start local programs are refused.
pub fn is_web_url(url: &str) -> bool {
    ["https://", "http://"].iter().any(|scheme| {
        url.get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    })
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
                Some(found) => emoji.push_str(&without_variant(found.as_str())),
                None => labels.push(tag.as_str()),
            }
        }
        (emoji, labels)
    }

    /// The emoji to show as a picture, and the title without it.
    ///
    /// The emoji is the first one of the tags, or one at the start of the title. Any others stay
    /// in the title, and so does the first one if the message has an icon, which is the picture.
    pub fn heading(&self) -> Heading {
        let tags = self.tags.iter();
        let emoji: String = tags
            .filter_map(|tag| emojis::get_by_shortcode(tag))
            .map(emojis::Emoji::as_str)
            .collect();
        let text = format!("{emoji} {}", self.title.as_deref().unwrap_or_default());
        let text = text.trim();
        let split = split_emoji(text).filter(|_| self.icon_url().is_none());
        let (emoji, title) = split.map_or((None, text), |(emoji, title)| (Some(emoji), title));
        let title = without_variant(title);
        let title = Some(title.trim()).filter(|title| !title.is_empty());
        Heading {
            emoji: emoji.map(without_variant),
            title: title.unwrap_or(&self.topic).to_owned(),
        }
    }

    /// When the message was published, such as "Friday, December 25, 2026 at 18:00".
    pub fn published(&self) -> String {
        // The server could send a time that is out of range, and then there is nothing to show.
        Timestamp::from_second(self.time).map_or_else(
            |_| String::new(),
            |time| {
                time.to_zoned_datetime(TimeZone::system())
                    .strftime("%A, %B %-d, %Y at %H:%M")
                    .to_string()
            },
        )
    }

    /// How long ago the message was published, such as "5m" or "3h".
    pub fn age(&self) -> String {
        clock::format_age(clock::now().saturating_sub(self.time))
    }

    /// Address of the icon to show next to the message.
    pub fn icon_url(&self) -> Option<&str> {
        self.icon.as_deref().filter(|url| is_web_url(url))
    }

    /// Address of the attachment, if it is a picture to show in the message.
    pub fn picture_url(&self) -> Option<&str> {
        let file = self.attachment.as_ref()?;
        let is_image = file.mime_type.as_deref()?.starts_with("image/");
        (is_image && is_web_url(&file.url)).then_some(&file.url)
    }

    /// The request to send for the action at a position, if it has a usable one.
    pub fn request(&self, index: usize) -> Option<&HttpAction> {
        match self.actions.get(index)? {
            Action::Http(request) if is_web_url(&request.url) => Some(request),
            Action::Http(_) | Action::View { .. } | Action::Copy { .. } | Action::Unsupported => {
                None
            }
        }
    }

    /// The buttons to show, without unsafe links and actions that only work on a phone.
    pub fn buttons(&self) -> impl Iterator<Item = MessageButton<'_>> {
        let link = self.click.as_deref().map(|url| ("Open link", url));
        let file = self.attachment.as_ref();
        let file = file.map(|file| (file.name.as_str(), file.url.as_str()));
        let links = link.into_iter().chain(file);
        let actions = self.actions.iter().enumerate();
        links
            .map(|(label, url)| MessageButton::Open { label, url })
            .chain(actions.filter_map(|(index, action)| {
                match action {
                    Action::View { label, url } => Some(MessageButton::Open { label, url }),
                    Action::Copy { label, value } => {
                        Some(MessageButton::Copy { label, text: value })
                    }
                    Action::Http(HttpAction { label, .. }) => self
                        .request(index)
                        .map(|_| MessageButton::Send { label, index }),
                    Action::Unsupported => None,
                }
            }))
            .filter(|button| !matches!(button, MessageButton::Open { url, .. } if !is_web_url(url)))
    }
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
            ("poll_request", Event::Other),
        ] {
            let line = format!(r#"{{"id":"a","time":5,"event":"{name}","topic":"t"}}"#);
            assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), expected);
        }
    }

    #[test]
    fn parses_deletions_and_readings() {
        let parse = |event| {
            let line =
                format!(r#"{{"id":"d","sequence_id":"a","time":5,"event":"{event}","topic":"t"}}"#);
            serde_json::from_str(&line).unwrap()
        };

        let (Event::MessageDelete(deletion), Event::MessageClear(reading)) =
            (parse("message_delete"), parse("message_clear"))
        else {
            panic!("expected a deletion and a reading");
        };

        assert_eq!(deletion, reading);
        assert_eq!(
            (deletion.id.as_str(), deletion.sequence(), deletion.time),
            ("d", "a", 5)
        );
    }

    #[test]
    fn heading_shows_the_first_emoji_as_picture() {
        let check = |title: Option<&str>, tags: &[&str], emoji: Option<&str>, expected: &str| {
            let message = Message {
                title: title.map(str::to_owned),
                tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
                ..sample("a", 1, 3)
            };
            let heading = Heading {
                emoji: emoji.map(str::to_owned),
                title: expected.to_owned(),
            };
            assert_eq!(message.heading(), heading, "{title:?}");
        };
        let robot = Some("\u{1f916}");
        let party = Some("\u{1f389}");

        check(Some("\u{1f916} Backup"), &[], robot, "Backup");
        check(Some("\u{1f916}Backup"), &[], robot, "Backup");
        check(Some("Backup"), &["tada", "nas"], party, "Backup");
        check(Some("Backup \u{1f389}"), &[], None, "Backup \u{1f389}");
        let warning = Some("\u{26a0}");
        check(
            Some("Both"),
            &["warning", "tada"],
            warning,
            "\u{1f389} Both",
        );
        check(
            Some("3 files, \u{a9} 2026"),
            &[],
            None,
            "3 files, \u{a9} 2026",
        );
        check(Some("\u{a9} 2026"), &[], None, "\u{a9} 2026");
        check(robot, &[], robot, "cron");
        check(None, &["tada"], party, "cron");
        check(None, &[], None, "cron");
        // Several characters that form one emoji: a flag, and a woman with a laptop.
        let flag = "\u{1f1e8}\u{1f1e6}";
        check(Some(&format!("{flag} Mail")), &[], Some(flag), "Mail");
        let coder = "\u{1f469}\u{1f3fd}\u{200d}\u{1f4bb}";
        check(Some(&format!("{coder} Build")), &[], Some(coder), "Build");
        // A shrugging man, without the U+FE0F that should be at the end.
        let shrug = "\u{1f937}\u{200d}\u{2642}";
        check(Some(&format!("{shrug} Host")), &[], Some(shrug), "Host");
        // A lightning bolt has color by itself, so U+FE0F changes nothing.
        let bolt = Some("\u{26a1}");
        check(Some("\u{26a1}\u{fe0f}"), &[], bolt, "cron");
        check(Some("\u{26a1}\u{fe0f} Power"), &[], bolt, "Power");
        // Signs that are only emoji because of U+FE0F, or because of the color of the skin.
        check(Some("\u{a9}\u{fe0f} 2026"), &[], Some("\u{a9}"), "2026");
        let finger = "\u{261d}\u{1f3fd}";
        check(Some(&format!("{finger} Up")), &[], Some(finger), "Up");
    }

    #[test]
    fn heading_keeps_the_emoji_if_an_icon_takes_its_place() {
        let title = |icon: &str, title: Option<&str>, tags: &[&str]| {
            let message = Message {
                title: title.map(str::to_owned),
                tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
                icon: Some(icon.to_owned()),
                ..sample("a", 1, 3)
            };
            let heading = message.heading();
            (heading.emoji.is_some(), heading.title)
        };
        let expected = |title: &str| (false, title.to_owned());
        let icon = "https://a";

        assert_eq!(
            title(icon, Some("Backup"), &["x"]),
            expected("\u{274c} Backup")
        );
        assert_eq!(
            title(icon, Some("\u{1f916} Backup"), &[]),
            expected("\u{1f916} Backup")
        );
        assert_eq!(title(icon, None, &["x"]), expected("\u{274c}"));
        assert_eq!(title(icon, None, &[]), expected("cron"));
        // This icon is never shown.
        assert_eq!(
            title("file:///a", Some("Backup"), &["x"]),
            (true, "Backup".to_owned())
        );
    }

    #[test]
    fn unusable_times_are_not_shown() {
        assert!(sample("a", 5, 3).published().contains(" at "));
        assert_eq!(sample("a", i64::MAX, 3).published(), "");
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
    fn buttons_leave_out_what_is_unsafe_or_unsupported() {
        let view = |url: &str| Action::View {
            label: "View".to_owned(),
            url: url.to_owned(),
        };
        let http = |url: &str| {
            Action::Http(HttpAction {
                label: "Yes".to_owned(),
                url: url.to_owned(),
                method: "POST".to_owned(),
                headers: BTreeMap::new(),
                body: String::new(),
            })
        };
        let message = Message {
            click: Some("https://a".to_owned()),
            attachment: Some(Attachment {
                name: "log.txt".to_owned(),
                url: "file:///etc/passwd".to_owned(),
                mime_type: None,
            }),
            actions: vec![
                view("javascript:alert(1)"),
                view("https://b"),
                Action::Unsupported,
                http("ftp://c"),
                http("https://d"),
                Action::Copy {
                    label: "Code".to_owned(),
                    value: "42".to_owned(),
                },
            ],
            ..sample("a", 1, 3)
        };

        let buttons: Vec<_> = message.buttons().collect();

        let expected = [
            MessageButton::Open {
                label: "Open link",
                url: "https://a",
            },
            MessageButton::Open {
                label: "View",
                url: "https://b",
            },
            MessageButton::Send {
                label: "Yes",
                index: 4,
            },
            MessageButton::Copy {
                label: "Code",
                text: "42",
            },
        ];
        assert_eq!(buttons, expected);
    }

    #[test]
    fn pictures_are_images_from_the_web() {
        let picture = |url: &str, mime_type: Option<&str>| {
            let message = Message {
                attachment: Some(Attachment {
                    name: "file".to_owned(),
                    url: url.to_owned(),
                    mime_type: mime_type.map(str::to_owned),
                }),
                icon: Some(url.to_owned()),
                ..sample("a", 1, 3)
            };
            (
                message.picture_url().is_some(),
                message.icon_url().is_some(),
            )
        };

        assert_eq!(picture("https://a", Some("image/png")), (true, true));
        assert_eq!(picture("https://a", Some("text/plain")), (false, true));
        assert_eq!(picture("https://a", None), (false, true));
        assert_eq!(picture("file:///a", Some("image/png")), (false, false));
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
