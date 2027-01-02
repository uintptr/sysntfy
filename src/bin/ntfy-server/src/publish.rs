//! Turns a request to publish a message into the message.

use percent_encoding::percent_decode_str;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    actions,
    error::{self, Refusal},
    event::{Action, Attachment, Event, Kind, is_name, now},
    request::Request,
    times,
};

/// Longest text of a message, in bytes.
pub const MESSAGE_LIMIT: usize = 4096;
/// JSON needs more bytes for the same text.
const JSON_LIMIT: usize = 2 * MESSAGE_LIMIT;
const TITLE_LIMIT: usize = 1024;
/// For all tags together.
const TAGS_LIMIT: usize = 512;
/// How far away a message for later has to be, in seconds.
const SHORTEST_DELAY: i64 = 10;
const LONGEST_DELAY: i64 = 3 * 86_400;
/// Text of a message without one.
const EMPTY_MESSAGE: &str = "triggered";

/// Whether a message also goes to phones with our own app, which takes Apple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// To all.
    Everyone,
    /// Not to these phones.
    Listeners,
}

/// A message that is ready to be published.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    /// The message. Without `expires`, it is not stored.
    pub message: Event,
    /// Who gets it.
    pub reach: Reach,
}

/// A message in JSON. Its fields have the same meaning as the headers, which they replace.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct JsonMessage {
    topic: String,
    sequence_id: String,
    title: String,
    message: String,
    priority: i64,
    tags: Vec<String>,
    click: String,
    icon: String,
    actions: Vec<Action>,
    attach: String,
    markdown: bool,
    filename: String,
    email: String,
    call: String,
    cache: String,
    firebase: String,
    delay: String,
}

/// Remove the fields that are `null`, which count as missing.
fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(fields) => fields
            .into_iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(key, value)| (key, without_nulls(value)))
            .collect(),
        Value::Array(items) => items.into_iter().map(without_nulls).collect(),
        other => other,
    }
}

/// Turn a message in JSON into a request like the others, with headers, and the text as body.
///
/// # Arguments
///
/// * `request` - The request, which is changed
///
/// # Returns
///
/// The topic
///
/// # Errors
///
/// Returns a refusal if the body is not such a message.
pub fn unpack_json(request: &mut Request) -> Result<String, Refusal> {
    if request.body.len() > JSON_LIMIT {
        return Err(error::JSON_TOO_LARGE);
    }
    let message: JsonMessage = serde_json::from_slice(&request.body)
        .and_then(|value| serde_json::from_value(without_nulls(value)))
        .map_err(|_| error::JSON_INVALID)?;
    if !is_name(&message.topic) {
        return Err(error::TOPIC_INVALID);
    }
    let priority = match message.priority {
        0 => String::new(),
        priority => priority.to_string(),
    };
    let actions = if message.actions.is_empty() {
        String::new()
    } else {
        serde_json::to_string(&message.actions).map_err(|_| error::JSON_INVALID)?
    };
    let markdown = if message.markdown { "yes" } else { "" };
    for (name, value) in [
        ("x-sequence-id", message.sequence_id),
        ("x-title", message.title),
        ("x-priority", priority),
        ("x-tags", message.tags.join(",")),
        ("x-click", message.click),
        ("x-icon", message.icon),
        ("x-actions", actions),
        ("x-attach", message.attach),
        ("x-markdown", markdown.to_owned()),
        ("x-filename", message.filename),
        ("x-email", message.email),
        ("x-call", message.call),
        ("x-cache", message.cache),
        ("x-firebase", message.firebase),
        ("x-delay", message.delay),
    ] {
        if !value.is_empty() {
            request.set_header(name, value);
        }
    }
    request.body = if message.message.is_empty() {
        EMPTY_MESSAGE.into()
    } else {
        message.message.into_bytes()
    };
    Ok(message.topic)
}

fn is_web_address(address: &str) -> bool {
    address.starts_with("https://") || address.starts_with("http://")
}

/// The name of the file that an address leads to.
fn file_name(address: &str) -> String {
    address
        .split(['?', '#'])
        .next()
        .and_then(|address| address.splitn(4, '/').nth(3))
        .and_then(|path| path.trim_end_matches('/').rsplit('/').next())
        .map(|name| percent_decode_str(name).decode_utf8_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "attachment".to_owned())
}

fn parse_attachment(request: &Request) -> Result<Option<Attachment>, Refusal> {
    let name = request.parameter(&["x-filename", "filename", "file", "f"]);
    match request.parameter(&["x-attach", "attach", "a"]) {
        Some(url) if is_web_address(&url) => Ok(Some(Attachment {
            name: name.unwrap_or_else(|| file_name(&url)),
            url,
            ..Attachment::default()
        })),
        Some(_) => Err(error::ATTACHMENT_URL_INVALID),
        // The body would be the file.
        None if name.is_some() => Err(error::ATTACHMENTS_DISALLOWED),
        None => Ok(None),
    }
}

/// Read a priority, which has a number or a name.
///
/// # Errors
///
/// Returns a refusal if it is something else.
pub fn parse_priority<S>(text: S) -> Result<u8, Refusal>
where
    S: AsRef<str>,
{
    match text.as_ref().trim().to_ascii_lowercase().as_str() {
        "1" | "min" => Ok(1),
        "2" | "low" => Ok(2),
        "3" | "default" => Ok(3),
        "4" | "high" => Ok(4),
        "5" | "max" | "urgent" => Ok(5),
        _ => Err(error::PRIORITY_INVALID),
    }
}

/// When to publish the message.
fn parse_time(request: &Request, is_cached: bool) -> Result<i64, Refusal> {
    let now = now();
    let Some(delay) = request.parameter(&["x-delay", "delay", "x-at", "at", "x-in", "in"]) else {
        return Ok(now);
    };
    if !is_cached {
        return Err(error::DELAY_WITHOUT_CACHE);
    }
    let time = times::future(delay, now).ok_or(error::DELAY_INVALID)?;
    match time.saturating_sub(now) {
        ..SHORTEST_DELAY => Err(error::DELAY_TOO_SMALL),
        SHORTEST_DELAY..=LONGEST_DELAY => Ok(time),
        _ => Err(error::DELAY_TOO_LARGE),
    }
}

fn parse_text(request: &Request, attachment: Option<&Attachment>) -> Result<String, Refusal> {
    // A longer text would be stored as a file.
    if request.body.len() > MESSAGE_LIMIT {
        return Err(error::ATTACHMENTS_DISALLOWED);
    }
    let body = str::from_utf8(&request.body)
        .map_err(|_| {
            if attachment.is_some() {
                error::MESSAGE_NOT_UTF8
            } else {
                error::ATTACHMENTS_DISALLOWED
            }
        })?
        .trim();
    let text = if request.body.is_empty() {
        request
            .parameter(&["x-message", "message", "m"])
            .unwrap_or_default()
            .replace("\\n", "\n")
    } else {
        body.to_owned()
    };
    Ok(match attachment {
        _ if !text.is_empty() => text,
        Some(file) => format!("You received a file: {}", file.name),
        None => EMPTY_MESSAGE.to_owned(),
    })
}

fn is_markdown(request: &Request) -> bool {
    request
        .switch(&["x-markdown", "markdown", "md"])
        .unwrap_or(false)
        || request
            .parameter(&["content-type", "content_type"])
            .and_then(|content_type| {
                let media_type = content_type.split(';').next()?.trim();
                Some(media_type.eq_ignore_ascii_case("text/markdown"))
            })
            .unwrap_or(false)
}

/// Turn a request into a message.
///
/// # Arguments
///
/// * `request` - The request, whose body is the text
/// * `topic` - Topic from its address
/// * `sequence` - Sequence ID from its address, if there is one
/// * `keep` - How long messages are stored, in seconds
///
/// # Errors
///
/// Returns a refusal if something in the request is not right, or not supported.
pub fn draft(
    request: &Request,
    topic: &str,
    sequence: Option<&str>,
    keep: i64,
) -> Result<Draft, Refusal> {
    let sequence = sequence
        .map(str::to_owned)
        .or_else(|| request.parameter(&["x-sequence-id", "sequence-id", "sid"]));
    if sequence.as_ref().is_some_and(|sequence| !is_name(sequence)) {
        return Err(error::SEQUENCE_ID_INVALID);
    }
    let title = request
        .parameter(&["x-title", "title", "t"])
        .unwrap_or_default();
    if title.len() > TITLE_LIMIT {
        return Err(error::TITLE_TOO_LARGE);
    }
    let attachment = parse_attachment(request)?;
    let icon = request.parameter(&["x-icon", "icon"]).unwrap_or_default();
    if !icon.is_empty() && !is_web_address(&icon) {
        return Err(error::ICON_URL_INVALID);
    }
    // Without these, a message would silently not do what it should.
    for (names, refusal) in [
        (
            ["x-email", "x-e-mail", "email", "e-mail", "mail", "e"].as_slice(),
            error::EMAIL_DISABLED,
        ),
        (&["x-call", "call"], error::CALLS_DISABLED),
        (
            &["x-template", "template", "tpl"],
            error::TEMPLATE_UNSUPPORTED,
        ),
    ] {
        if request.parameter(names).is_some() {
            return Err(refusal);
        }
    }
    let priority = request
        .parameter(&["x-priority", "priority", "prio", "p"])
        .map(parse_priority)
        .transpose()?;
    let tags = request.list(&["x-tags", "tags", "tag", "ta"]);
    if tags.iter().map(String::len).sum::<usize>() > TAGS_LIMIT {
        return Err(error::TAGS_TOO_LARGE);
    }
    let is_cached = request.switch(&["x-cache", "cache"]).unwrap_or(true);
    let time = parse_time(request, is_cached)?;
    let actions = request
        .parameter(&["x-actions", "actions", "action"])
        .map(actions::parse)
        .transpose()
        .map_err(|reason| error::ACTIONS_INVALID.because(reason))?
        .unwrap_or_default();
    let content_type = if is_markdown(request) {
        "text/markdown"
    } else {
        ""
    };
    let new = Event::new(Kind::Message, topic);
    Ok(Draft {
        reach: if request.switch(&["x-firebase", "firebase"]) == Some(false) {
            Reach::Listeners
        } else {
            Reach::Everyone
        },
        message: Event {
            sequence_id: sequence.filter(|sequence| *sequence != new.id),
            time,
            expires: is_cached.then(|| time.saturating_add(keep)),
            // The apps would not show what comes after a zero byte.
            title: title.replace('\0', ""),
            message: parse_text(request, attachment.as_ref())?.replace('\0', ""),
            priority,
            tags,
            click: request.parameter(&["x-click", "click"]).unwrap_or_default(),
            icon,
            actions,
            attachment,
            content_type: content_type.to_owned(),
            ..new
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEEP: i64 = 1000;

    fn request(target: &str, headers: &[(&str, &str)], body: &[u8]) -> Request {
        let headers = headers
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let mut request = Request::new("POST", target, headers);
        request.body = body.to_vec();
        request
    }

    fn published(headers: &[(&str, &str)], body: &[u8]) -> Result<Draft, Refusal> {
        draft(&request("/cron", headers, body), "cron", None, KEEP)
    }

    fn published_json(body: &str) -> Result<Draft, Refusal> {
        let mut request = request("/", &[("Title", "header")], body.as_bytes());
        let topic = unpack_json(&mut request)?;
        draft(&request, &topic, None, KEEP)
    }

    #[test]
    fn headers_and_body_become_a_message() {
        let draft = published(
            &[
                ("Title", "\u{1f916} Backup"),
                ("Priority", "high"),
                ("Tags", "a, b"),
                ("Click", "https://example.com"),
                ("Icon", "https://example.com/icon.png"),
                ("X-Sequence-ID", "s1"),
                ("Actions", "view, Open, https://example.com"),
                ("Content-Type", "text/markdown; charset=utf-8"),
                ("Firebase", "no"),
            ],
            b" done\n",
        )
        .unwrap();

        let message = draft.message;
        assert_eq!(draft.reach, Reach::Listeners);
        assert_eq!(message.title, "\u{1f916} Backup");
        assert_eq!(message.message, "done");
        assert_eq!(message.priority, Some(4));
        assert_eq!(message.tags, ["a", "b"]);
        assert_eq!(message.click, "https://example.com");
        assert_eq!(message.icon, "https://example.com/icon.png");
        assert_eq!(message.sequence(), "s1");
        assert_eq!(message.actions.len(), 1);
        assert_eq!(message.content_type, "text/markdown");
        assert_eq!(message.expires, Some(message.time.saturating_add(KEEP)));
    }

    #[test]
    fn addresses_can_have_a_whole_message() {
        let request = request("/cron/trigger?message=a%5Cnb&prio=1&cache=no", &[], b"");

        let draft = draft(&request, "cron", None, KEEP).unwrap();

        assert_eq!(draft.message.message, "a\nb");
        assert_eq!(draft.message.priority, Some(1));
        assert_eq!(draft.message.expires, None);
        assert_eq!(draft.reach, Reach::Everyone);
    }

    #[test]
    fn json_replaces_headers() {
        let draft = published_json(
            r#"{"topic": "cron", "title": "json", "message": "a\\nb", "priority": 5,
                "tags": ["x", "y"], "click": null, "delay": "1h", "unknown": 1,
                "actions": [{"action": "question", "choices": ["Yes"], "url": null}]}"#,
        )
        .unwrap();

        let message = draft.message;
        assert_eq!(message.topic, "cron");
        assert_eq!(message.title, "json");
        // Only headers and addresses need "\n" for a new line.
        assert_eq!(message.message, "a\\nb");
        assert_eq!(message.priority, Some(5));
        assert_eq!(message.tags, ["x", "y"]);
        assert_eq!(message.actions.first().unwrap().choices, ["Yes"]);
        assert!((3599..=3601).contains(&message.time.saturating_sub(now())));
    }

    #[test]
    fn empty_messages_have_a_text() {
        let text = |draft: Result<Draft, Refusal>| draft.unwrap().message.message;

        assert_eq!(text(published(&[], b"")), "triggered");
        assert_eq!(text(published_json(r#"{"topic": "cron"}"#)), "triggered");
        assert_eq!(
            text(published(
                &[("Attach", "https://example.com/a%20b.png?x=1")],
                b""
            )),
            "You received a file: a b.png"
        );
    }

    #[test]
    fn attachments_have_a_name() {
        for (address, name) in [
            ("https://example.com/dir/file.png#x", "file.png"),
            ("https://example.com/dir/", "dir"),
            ("https://example.com/", "attachment"),
            ("https://example.com", "attachment"),
        ] {
            assert_eq!(file_name(address), name, "{address}");
        }
        let draft = published(
            &[("Attach", "https://example.com/1"), ("Filename", "a.png")],
            b"text",
        );
        let message = draft.unwrap().message;
        assert_eq!(message.attachment.unwrap().name, "a.png");
        assert_eq!(message.message, "text");
    }

    #[test]
    fn mistakes_are_refused() {
        let long = "x".repeat(4097);
        for (headers, body, refusal) in [
            ([("Title", long.as_str())], "", error::TITLE_TOO_LARGE),
            ([("Tags", &long)], "", error::TAGS_TOO_LARGE),
            ([("Priority", "6")], "", error::PRIORITY_INVALID),
            ([("Attach", "file")], "", error::ATTACHMENT_URL_INVALID),
            ([("Filename", "file")], "", error::ATTACHMENTS_DISALLOWED),
            ([("Icon", "file")], "", error::ICON_URL_INVALID),
            ([("Email", "a@example.com")], "", error::EMAIL_DISABLED),
            ([("Call", "yes")], "", error::CALLS_DISABLED),
            ([("Template", "yes")], "", error::TEMPLATE_UNSUPPORTED),
            ([("Sequence-ID", "a b")], "", error::SEQUENCE_ID_INVALID),
            ([("Delay", "soon")], "", error::DELAY_INVALID),
            ([("Delay", "5s")], "", error::DELAY_TOO_SMALL),
            ([("Delay", "4d")], "", error::DELAY_TOO_LARGE),
            ([("X-A", "")], &long, error::ATTACHMENTS_DISALLOWED),
        ] {
            let error = published(&headers, body.as_bytes()).unwrap_err();
            assert_eq!(error, refusal);
        }
        assert_eq!(
            published(&[("Delay", "1h"), ("Cache", "no")], b"").unwrap_err(),
            error::DELAY_WITHOUT_CACHE
        );
        assert_eq!(
            published(&[("Actions", "x")], b"").unwrap_err().code,
            error::ACTIONS_INVALID.code
        );
        assert_eq!(
            published(&[], b"\xff").unwrap_err(),
            error::ATTACHMENTS_DISALLOWED
        );
    }

    #[test]
    fn wrong_json_is_refused() {
        let long = format!(r#"{{"topic": "cron", "message": "{}"}}"#, "x".repeat(8200));
        for (body, refusal) in [
            ("{", error::JSON_INVALID),
            (r#"{"topic": 1}"#, error::JSON_INVALID),
            (r#"{"message": "no topic"}"#, error::TOPIC_INVALID),
            (r#"{"topic": "a/b"}"#, error::TOPIC_INVALID),
            (
                r#"{"topic": "cron", "priority": 9}"#,
                error::PRIORITY_INVALID,
            ),
            (&long, error::JSON_TOO_LARGE),
        ] {
            assert_eq!(published_json(body).unwrap_err(), refusal, "{body}");
        }
    }
}
