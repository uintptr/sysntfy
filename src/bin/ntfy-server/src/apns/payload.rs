//! What is in a notification. Apple can read everything in here.

use std::{collections::BTreeMap, fmt::Write};

use aws_lc_rs::digest::{SHA256, digest};
use serde_json::{Value, json};

use crate::event::Event;

const DEFAULT_PRIORITY: u8 = 3;

/// Shown if the app cannot get the message, for example because the phone is not at home.
const FALLBACK_TEXT: &str = "New message";
/// Shown if iOS stops the app before it could take a notification about removals away.
const REMOVAL_TEXT: &str = "Messages were read or deleted";

/// Notifications that have to go away, with the time when that was decided, in seconds since the
/// Unix epoch.
///
/// Apple may deliver this late. So the phone keeps a notification whose message is newer, which has
/// the same name if it is an update.
pub type Removals = BTreeMap<String, i64>;

/// A hash that says nothing about the text to those who do not know it.
///
/// # Returns
///
/// The SHA-256 as 64 hexadecimal digits
pub fn hash<S>(text: S) -> String
where
    S: AsRef<str>,
{
    digest(&SHA256, text.as_ref().as_bytes())
        .as_ref()
        .iter()
        .fold(String::with_capacity(64), |mut hash, byte| {
            // Writing to a `String` cannot fail.
            let _ = write!(hash, "{byte:02x}");
            hash
        })
}

/// The name that the notification of a message has on the phone. An update has the same one, so that
/// it replaces the original, and a deletion can say what to remove.
pub fn notification_id(event: &Event) -> String {
    hash(format!("{}/{}", event.topic, event.sequence()))
}

/// The content that lets the phone get a message and show it. It does not have the message.
///
/// # Arguments
///
/// * `message` - The message
/// * `base_url` - Address of this server, as it is in the app
/// * `removals` - Notifications that go away at the same time
pub fn alert(message: &Event, base_url: &str, removals: &Removals) -> Value {
    let priority = message.priority.unwrap_or(DEFAULT_PRIORITY);
    let level = match priority {
        ..DEFAULT_PRIORITY => "passive",
        DEFAULT_PRIORITY => "active",
        _ => "time-sensitive",
    };
    let topic = hash(format!("{base_url}/{}", message.topic));
    let mut content = json!({
        "aps": {
            "alert": FALLBACK_TEXT,
            "thread-id": topic,
            "interruption-level": level,
            // Sorts notifications in the summary, from 0 to 1.
            "relevance-score": f64::from(priority) / 5.0,
            // Starts our app before iOS shows the notification.
            "mutable-content": 1,
        },
        "ntfy": {"topic": topic, "message_id": message.id, "time": message.time},
    });
    if priority >= DEFAULT_PRIORITY
        && let Some(aps) = content.get_mut("aps").and_then(Value::as_object_mut)
    {
        aps.insert("sound".to_owned(), json!("default"));
    }
    if !removals.is_empty()
        && let Some(ntfy) = content.get_mut("ntfy").and_then(Value::as_object_mut)
    {
        ntfy.insert("remove".to_owned(), json!(removals));
    }
    content
}

/// The content that lets the phone remove notifications, including this one.
///
/// # Arguments
///
/// * `removals` - The notifications
pub fn removal(removals: &Removals) -> Value {
    json!({
        "aps": {"alert": REMOVAL_TEXT, "interruption-level": "passive", "mutable-content": 1},
        "ntfy": {"remove": removals},
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Kind;

    fn message(priority: Option<u8>) -> Event {
        Event {
            id: "m1".to_owned(),
            time: 5,
            title: "secret".to_owned(),
            message: "secret".to_owned(),
            priority,
            ..Event::new(Kind::Message, "backups")
        }
    }

    #[test]
    fn names_are_hashes_that_the_app_knows() {
        // From `printf backups/m1 | sha256sum`.
        assert_eq!(
            notification_id(&message(None)),
            "640cd55eb988aad24fe4d967251dd15780bea45a6e48535dc54c1e70df39370d"
        );
        assert_eq!(
            notification_id(&message(None)),
            notification_id(&Event {
                id: "m2".to_owned(),
                sequence_id: Some("m1".to_owned()),
                ..message(None)
            })
        );
    }

    #[test]
    fn apple_does_not_see_the_message() {
        let removals = Removals::from([("n1".to_owned(), 4)]);

        let content = alert(&message(None), "https://ntfy.example.com", &removals);

        let topic = hash("https://ntfy.example.com/backups");
        assert_eq!(
            content,
            json!({
                "aps": {
                    "alert": "New message",
                    "sound": "default",
                    "thread-id": topic,
                    "interruption-level": "active",
                    "relevance-score": 0.6,
                    "mutable-content": 1,
                },
                "ntfy": {"topic": topic, "message_id": "m1", "time": 5, "remove": {"n1": 4}},
            })
        );
    }

    #[test]
    fn the_priority_decides_how_loud_it_is() {
        for (priority, level, has_sound) in [
            (1, "passive", false),
            (2, "passive", false),
            (3, "active", true),
            (4, "time-sensitive", true),
            (5, "time-sensitive", true),
        ] {
            let content = alert(&message(Some(priority)), "https://a", &Removals::new());

            assert_eq!(content.pointer("/aps/interruption-level").unwrap(), level);
            assert_eq!(content.pointer("/aps/sound").is_some(), has_sound);
            assert_eq!(content.pointer("/ntfy/remove"), None);
        }
    }
}
