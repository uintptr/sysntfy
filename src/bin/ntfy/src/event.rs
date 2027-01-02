//! What the server sends: one event per line, as JSON.

use serde::Deserialize;

/// Something that happened in a topic.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Event {
    /// Identifier of the event. For a message, this is also the one of the message.
    pub id: String,
    /// When it happened, in seconds since the Unix epoch.
    pub time: i64,
    /// What happened.
    #[serde(rename = "event")]
    pub kind: Kind,
    /// Where it happened.
    pub topic: String,
    /// The message that this is about, unless it is a new one.
    pub sequence_id: Option<String>,
    /// Title of a message.
    pub title: Option<String>,
    /// Text of a message.
    pub message: String,
    /// Tags of a message, some of which are names of emojis.
    pub tags: Vec<String>,
    /// Buttons of a message, its question, or the answer.
    pub actions: Vec<Action>,
}

/// What happened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The connection works.
    Open,
    /// The connection still works.
    Keepalive,
    /// There is a new message.
    Message,
    /// A message was deleted.
    MessageDelete,
    /// A message was read, or its question was answered or closed.
    MessageClear,
    /// Something that this program does not know about.
    #[default]
    #[serde(other)]
    Other,
}

/// The parts of an action that questions and answers have.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Action {
    /// What it is, such as "question" or "answer".
    #[serde(rename = "action")]
    pub kind: String,
    /// The answers that were chosen.
    pub choices: Vec<String>,
    /// The answer that was typed.
    pub value: Option<String>,
    /// When the time for a question is over, in seconds since the Unix epoch.
    pub deadline: Option<i64>,
}

impl Event {
    /// Identifier of the message that this is about, which all its updates share.
    pub fn sequence(&self) -> &str {
        self.sequence_id.as_deref().unwrap_or(&self.id)
    }

    /// The action of a kind, if there is one.
    pub fn action(&self, kind: &str) -> Option<&Action> {
        self.actions.iter().find(|action| action.kind == kind)
    }
}

/// Remove control characters, with which a message could take over the terminal.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_events_and_fields_are_accepted() {
        let event: Event =
            serde_json::from_str(r#"{"id":"e1","time":5,"event":"new_kind","new":1}"#).unwrap();

        assert_eq!(event.kind, Kind::Other);
        assert_eq!(event.sequence(), "e1");
    }

    #[test]
    fn control_characters_are_removed() {
        assert_eq!(
            printable("a\u{1b}[2J\u{9b}b\r\n\tc \u{1f916}"),
            "a[2Jb\n\tc \u{1f916}"
        );
    }
}
