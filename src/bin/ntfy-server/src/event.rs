//! What happens in a topic: the lines of JSON that clients receive.

use std::collections::BTreeMap;

use jiff::Timestamp;
use rand::distr::{Alphanumeric, SampleString};
use serde::{Deserialize, Serialize};

/// Length of the identifiers of events, as in ntfy.
pub const ID_LENGTH: usize = 12;

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The connection works.
    Open,
    /// The connection still works. The first one comes after all old messages.
    Keepalive,
    /// There is a new message.
    Message,
    /// A message was deleted.
    MessageDelete,
    /// A message was read, or its question was answered or closed.
    MessageClear,
}

/// Something that happened in a topic.
///
/// Fields that are empty are not in the JSON.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    /// Random identifier of the event. For a message, this is also the one of the message.
    pub id: String,
    /// The message that this is about, unless it is a new one. All its updates share this.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sequence_id: Option<String>,
    /// When it happened, in seconds since the Unix epoch. For a scheduled message, when it will.
    pub time: i64,
    /// When the server forgets it, in seconds since the Unix epoch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires: Option<i64>,
    /// What happened.
    #[serde(rename = "event")]
    pub kind: Kind,
    /// Where it happened.
    pub topic: String,
    /// Title of a message.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Text of a message, or an answer as text.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    /// From 1 (min) to 5 (max).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    /// Tags, some of which are names of emojis.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Address that a tap on the notification opens.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub click: String,
    /// Address of a picture to show next to the message.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// Buttons of a message, its question, or the answer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<Action>,
    /// A file that is somewhere else.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment: Option<Attachment>,
    /// "text/markdown", or empty for normal text.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub content_type: String,
}

/// A button, a question, or an answer. Which fields it has depends on its kind.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Action {
    /// Random identifier.
    pub id: String,
    /// "view", "http", "broadcast", "copy", "question" or "answer".
    #[serde(rename = "action")]
    pub kind: String,
    /// Text on a button.
    pub label: String,
    /// Whether the notification goes away after this.
    pub clear: bool,
    /// Address to open, or to send a request to.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// Method of the request.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub method: String,
    /// Headers of the request.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Body of the request.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub body: String,
    /// Android intent.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub intent: String,
    /// Values for the Android intent.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub extras: BTreeMap<String, String>,
    /// What to copy, or the answer that was typed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
    /// The answers that can be chosen, or that were.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// Whether more than one answer can be chosen.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub multiple: bool,
    /// Whether the answer can be typed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub text: bool,
    /// How long a question can be answered, in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<i64>,
    /// When that is over, in seconds since the Unix epoch. The server sets it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline: Option<i64>,
}

/// A file that is somewhere else.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Attachment {
    /// Its name.
    pub name: String,
    /// Its media type.
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    pub media_type: String,
    /// Its size in bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
    /// When it is deleted, in seconds since the Unix epoch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires: Option<i64>,
    /// Where it is.
    pub url: String,
}

/// Write something as JSON in a line of its own.
///
/// # Arguments
///
/// * `value` - What to write
///
/// # Errors
///
/// Returns an error if it cannot be written as JSON.
pub fn to_line<T>(value: &T) -> serde_json::Result<String>
where
    T: Serialize,
{
    let mut line = serde_json::to_string(value)?;
    // These also end a line, but only for some programs, such as our Swift apps.
    for (character, escaped) in [
        ('\u{85}', "\\u0085"),
        ('\u{2028}', "\\u2028"),
        ('\u{2029}', "\\u2029"),
    ] {
        if line.contains(character) {
            line = line.replace(character, escaped);
        }
    }
    line.push('\n');
    Ok(line)
}

/// The current time, in seconds since the Unix epoch.
pub fn now() -> i64 {
    Timestamp::now().as_second()
}

/// A random text of letters and digits, which nobody can guess.
///
/// # Arguments
///
/// * `length` - How many characters it has
pub fn random_id(length: usize) -> String {
    Alphanumeric.sample_string(&mut rand::rng(), length)
}

/// Whether a text can be the name of a topic, or a sequence ID.
pub fn is_name<S>(text: S) -> bool
where
    S: AsRef<str>,
{
    let text = text.as_ref();
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

impl Kind {
    /// What the database and the JSON call it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Keepalive => "keepalive",
            Self::Message => "message",
            Self::MessageDelete => "message_delete",
            Self::MessageClear => "message_clear",
        }
    }
}

impl Event {
    /// Something that happens now.
    ///
    /// # Arguments
    ///
    /// * `kind` - What happens
    /// * `topic` - Where it happens
    pub fn new<S>(kind: Kind, topic: S) -> Self
    where
        S: Into<String>,
    {
        Self {
            id: random_id(ID_LENGTH),
            sequence_id: None,
            time: now(),
            expires: None,
            kind,
            topic: topic.into(),
            title: String::new(),
            message: String::new(),
            priority: None,
            tags: Vec::new(),
            click: String::new(),
            icon: String::new(),
            actions: Vec::new(),
            attachment: None,
            content_type: String::new(),
        }
    }

    /// Identifier of the message that this is about, which all its updates share.
    pub fn sequence(&self) -> &str {
        self.sequence_id.as_deref().unwrap_or(&self.id)
    }

    /// The action of a kind, if there is one.
    pub fn action(&self, kind: &str) -> Option<&Action> {
        self.actions.iter().find(|action| action.kind == kind)
    }

    /// Whether this takes a notification off the screen.
    pub fn is_removal(&self) -> bool {
        matches!(self.kind, Kind::MessageDelete | Kind::MessageClear)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_is_one_line_for_every_program() {
        let text = "a\n\u{85}\u{2028}\u{2029}\u{1f916}";

        let line = to_line(&text).unwrap();

        assert_eq!(line, "\"a\\n\\u0085\\u2028\\u2029\u{1f916}\"\n");
        assert_eq!(serde_json::from_str::<String>(&line).unwrap(), text);
    }

    #[test]
    fn empty_fields_are_left_out() {
        let event = Event {
            id: "e1".to_owned(),
            time: 5,
            ..Event::new(Kind::MessageDelete, "cron")
        };

        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"id":"e1","time":5,"event":"message_delete","topic":"cron"}"#
        );
    }

    #[test]
    fn the_json_and_the_database_call_events_the_same() {
        for kind in [
            Kind::Open,
            Kind::Keepalive,
            Kind::Message,
            Kind::MessageDelete,
            Kind::MessageClear,
        ] {
            assert_eq!(serde_json::to_value(kind).unwrap(), kind.name());
        }
    }

    #[test]
    fn identifiers_are_random_letters_and_digits() {
        let (first, second) = (random_id(ID_LENGTH), random_id(ID_LENGTH));

        assert_ne!(first, second);
        assert_eq!(first.len(), ID_LENGTH);
        assert!(is_name(&first));
    }

    #[test]
    fn names_have_a_length_and_few_characters() {
        assert!(is_name("a-B_9"));
        assert!(is_name("a".repeat(64)));
        for name in ["", "a b", "a/b", "a,b", "\u{e4}", &"a".repeat(65)] {
            assert!(!is_name(name), "{name}");
        }
    }
}
