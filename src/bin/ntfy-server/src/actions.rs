//! Parses the buttons of a message, in the two formats that ntfy has for them:
//! <https://docs.ntfy.sh/publish/#action-buttons>.

use crate::{
    event::{Action, random_id},
    question,
};

const LIMIT: usize = 3;
const ID_LENGTH: usize = 10;

/// The start of a section of the simple format, and what comes after it.
struct Section<'a> {
    /// Empty if the section only has a value.
    key: &'a str,
    value: String,
    /// Whether this is the last section of its button.
    is_last: bool,
    rest: &'a str,
}

/// Split "key = rest", if the text starts like that.
fn split_key(text: &str) -> Option<(&str, &str)> {
    let end = text.find(|character: char| {
        !(character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_'))
    })?;
    let (key, rest) = text.split_at_checked(end)?;
    let rest = rest.trim_start().strip_prefix('=')?;
    (!key.is_empty()).then(|| (key, rest.trim_start()))
}

/// Split a value in quotes from what comes after it. `text` starts after the first quote.
fn split_quoted(text: &str, quote: char) -> Result<(String, &str), String> {
    let mut previous = quote;
    for (position, character) in text.char_indices() {
        if character == quote && previous != '\\' {
            let (value, rest) = text.split_at_checked(position).unwrap_or((text, ""));
            let value = value.replace(&format!("\\{quote}"), &quote.to_string());
            return Ok((value, rest.strip_prefix(quote).unwrap_or(rest).trim_start()));
        }
        previous = character;
    }
    Err("unexpected end of input, a quote is not closed".to_owned())
}

/// Parse the next section, which ends with "," or ";" or the text.
fn parse_section(text: &str) -> Result<Section<'_>, String> {
    let text = text.trim_start();
    let (key, text) = split_key(text).unwrap_or(("", text));
    let (value, rest) = if let Some(quote @ ('"' | '\'')) = text.chars().next() {
        split_quoted(text.strip_prefix(quote).unwrap_or(text), quote)?
    } else {
        let end = text.find([',', ';']).unwrap_or(text.len());
        let (value, rest) = text.split_at_checked(end).unwrap_or((text, ""));
        (value.trim().to_owned(), rest)
    };
    let mut characters = rest.chars();
    let is_last = match characters.next() {
        Some(',') => false,
        Some(';') | None => true,
        Some(other) => return Err(format!("unexpected character '{other}'")),
    };
    Ok(Section {
        key,
        value,
        is_last,
        rest: characters.as_str(),
    })
}

/// Set the field of an action that a section is about.
fn set_field(action: &mut Action, position: usize, section: Section<'_>) -> Result<(), String> {
    let Section { key, value, .. } = section;
    let key = match (key, position, action.kind.to_ascii_lowercase().as_str()) {
        ("", 0, _) => "action",
        ("", 1, _) => "label",
        ("", 2, "view" | "http") => "url",
        ("", 2, "copy") => "value",
        ("", ..) => return Err(format!("term '{value}' unknown")),
        (key, ..) => key,
    };
    if let Some(name) = key.strip_prefix("headers.") {
        action.headers.insert(name.to_owned(), value);
        return Ok(());
    }
    if let Some(name) = key.strip_prefix("extras.") {
        action.extras.insert(name.to_owned(), value);
        return Ok(());
    }
    match key.to_ascii_lowercase().as_str() {
        "action" => action.kind = value,
        "label" => action.label = value,
        "url" => action.url = value,
        "method" => action.method = value,
        "body" => action.body = value,
        "value" => action.value = value,
        "intent" => action.intent = value,
        "clear" => {
            action.clear = match value.to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" => true,
                "false" | "no" | "0" => false,
                _ => {
                    return Err(format!(
                        "parameter 'clear' cannot be '{value}', only boolean values are allowed \
                         (true/yes/1/false/no/0)"
                    ));
                }
            }
        }
        _ => return Err(format!("key '{key}' unknown")),
    }
    Ok(())
}

/// Parse the simple format, such as `view, Open, https://example.com; copy, Copy, 1234`.
fn parse_simple(mut text: &str) -> Result<Vec<Action>, String> {
    let mut actions = Vec::new();
    while !text.is_empty() {
        let mut action = Action::default();
        for position in 0.. {
            let section = parse_section(text)?;
            let is_last = section.is_last;
            text = section.rest;
            set_field(&mut action, position, section)?;
            if is_last {
                break;
            }
        }
        actions.push(action);
        text = text.trim_start();
    }
    Ok(actions)
}

fn check(action: &Action) -> Result<(), String> {
    let kind = action.kind.as_str();
    let missing = match kind {
        question::QUESTION => return Ok(()),
        "view" | "http" | "broadcast" | "copy" if action.label.is_empty() => {
            return Err("parameter 'label' is required".to_owned());
        }
        "view" | "http" if action.url.is_empty() => "url",
        "copy" if action.value.is_empty() => "value",
        "http" if matches!(action.method.as_str(), "GET" | "HEAD") && !action.body.is_empty() => {
            return Err(format!(
                "parameter 'body' cannot be set if method is {}",
                action.method
            ));
        }
        "view" | "http" | "broadcast" | "copy" => return Ok(()),
        _ => {
            return Err(format!(
                "parameter 'action' cannot be '{kind}', valid values are 'view', 'broadcast', \
                 'http' and 'copy'"
            ));
        }
    };
    Err(format!(
        "parameter '{missing}' is required for action '{kind}'"
    ))
}

/// Parse the buttons and the question of a message.
///
/// # Arguments
///
/// * `text` - A list in JSON, or the simple format
///
/// # Errors
///
/// Returns what is wrong with them, for the person who wrote them.
///
/// # Examples
///
/// ```
/// let actions = parse("view, Open portal, https://example.com, clear=true")?;
/// assert_eq!(actions[0].label, "Open portal");
/// ```
pub fn parse<S>(text: S) -> Result<Vec<Action>, String>
where
    S: AsRef<str>,
{
    let text = text.as_ref().trim();
    let mut actions: Vec<Action> = if text.starts_with('[') {
        serde_json::from_str(text).map_err(|error| format!("JSON error: {error}"))?
    } else {
        parse_simple(text)?
    };
    if actions.len() > LIMIT {
        return Err(format!("only {LIMIT} actions allowed"));
    }
    for action in &mut actions {
        action.id = random_id(ID_LENGTH);
        action.kind = action.kind.to_ascii_lowercase();
        action.method = action.method.to_ascii_uppercase();
    }
    question::check(&mut actions)?;
    actions.iter().try_for_each(check)?;
    Ok(actions)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parse buttons, without their random identifiers.
    fn parsed(text: &str) -> Result<Vec<Action>, String> {
        let mut actions = parse(text)?;
        for action in &mut actions {
            assert_eq!(std::mem::take(&mut action.id).len(), ID_LENGTH);
        }
        Ok(actions)
    }

    fn view() -> Action {
        Action {
            kind: "view".to_owned(),
            label: "Open".to_owned(),
            url: "https://example.com".to_owned(),
            ..Action::default()
        }
    }

    #[test]
    fn simple_format() {
        let actions = parsed(
            "VIEW, Open, https://example.com ;\
             http, label='Turn \"down\", now', url=https://example.com/?a=b, method=put, \
             headers.X-Key=1, body=\"{\\\"a\\\": 1}\", clear=Yes; copy, Copy, \u{1f916};",
        );

        let http = Action {
            kind: "http".to_owned(),
            label: "Turn \"down\", now".to_owned(),
            url: "https://example.com/?a=b".to_owned(),
            method: "PUT".to_owned(),
            headers: [("X-Key".to_owned(), "1".to_owned())].into(),
            body: "{\"a\": 1}".to_owned(),
            clear: true,
            ..Action::default()
        };
        let copy = Action {
            kind: "copy".to_owned(),
            label: "Copy".to_owned(),
            value: "\u{1f916}".to_owned(),
            ..Action::default()
        };
        assert_eq!(actions.unwrap(), [view(), http, copy]);
    }

    #[test]
    fn json_format() {
        let actions = parsed(
            r#" [{"id": "mine", "action": "View", "label": "Open", "url": "https://example.com"}]"#,
        );

        assert_eq!(actions.unwrap(), [view()]);
    }

    #[test]
    fn mistakes_are_explained() {
        for (text, expected) in [
            ("view", "'label' is required"),
            ("view, Open", "'url' is required for action 'view'"),
            ("copy, Copy", "'value' is required for action 'copy'"),
            ("explode, Open", "cannot be 'explode'"),
            ("view, Open, https://a, more", "term 'more' unknown"),
            ("view, Open, https://a, color=red", "key 'color' unknown"),
            (
                "view, Open, https://a, clear=maybe",
                "'clear' cannot be 'maybe'",
            ),
            ("view, \"Open", "not closed"),
            ("view, \"Open\" it", "unexpected character 'i'"),
            (
                "http, Go, https://a, method=get, body=x",
                "if method is GET",
            ),
            ("[{]", "JSON error"),
            (&"view, A, https://a;".repeat(4), "only 3 actions"),
        ] {
            let error = parse(text).unwrap_err();
            assert!(error.contains(expected), "{text}: {error}");
        }
    }
}
