//! A request, and the parameters that ntfy takes from its headers or its address.

use std::borrow::Cow;

use base64::{Engine, prelude::BASE64_STANDARD};
use percent_encoding::percent_decode_str;

/// A request that was received completely.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    /// Method, such as "GET".
    pub method: String,
    /// Path of the address, without percent signs.
    pub path: String,
    /// Names and values in the address, after the question mark.
    query: Vec<(String, String)>,
    /// Names and values of the headers.
    headers: Vec<(String, String)>,
    /// The first part of the body, which is more than any request may have if it was cut off.
    pub body: Vec<u8>,
}

/// Decode the "Q" form of an encoded word, in which "=" starts a byte in hexadecimal digits.
fn decode_q(text: &str) -> Option<Vec<u8>> {
    let text = text.replace('_', " ");
    let mut parts = text.split('=');
    let mut bytes = parts.next()?.as_bytes().to_vec();
    for part in parts {
        bytes.push(u8::from_str_radix(part.get(..2)?, 16).ok()?);
        bytes.extend_from_slice(part.get(2..)?.as_bytes());
    }
    Some(bytes)
}

/// Decode the text after "=?", if it starts with an encoded word. Also returns what follows.
fn decode_word(text: &str) -> Option<(String, &str)> {
    let (charset, text) = text.split_once('?')?;
    let (encoding, text) = text.split_once('?')?;
    let (content, rest) = text.split_once("?=")?;
    let bytes = match encoding {
        "B" | "b" => BASE64_STANDARD.decode(content).ok()?,
        "Q" | "q" => decode_q(content)?,
        _ => return None,
    };
    let word = match charset.to_ascii_lowercase().as_str() {
        "utf-8" | "us-ascii" => String::from_utf8_lossy(&bytes).into_owned(),
        // The first 256 characters of Unicode are those of this character set.
        "iso-8859-1" => bytes.into_iter().map(char::from).collect(),
        _ => return None,
    };
    Some((word, rest))
}

/// Decode a header such as `=?UTF-8?B?8J+klg==?=` (RFC 2047), which is how some programs send
/// characters that headers cannot have.
fn decode_header(value: &str) -> Cow<'_, str> {
    if !value.contains("=?") {
        return Cow::Borrowed(value);
    }
    let mut decoded = String::with_capacity(value.len());
    let mut rest = value;
    let mut is_after_word = false;
    while let Some((before, encoded)) = rest.split_once("=?") {
        // Spaces between two encoded words only separate them.
        if !is_after_word || !before.trim().is_empty() {
            decoded.push_str(before);
        }
        if let Some((word, after)) = decode_word(encoded) {
            decoded.push_str(&word);
            (rest, is_after_word) = (after, true);
        } else {
            decoded.push_str("=?");
            (rest, is_after_word) = (encoded, false);
        }
    }
    decoded.push_str(rest);
    Cow::Owned(decoded)
}

/// Whether this is the header "Priority" of HTTP itself (RFC 9218), which browsers and proxies add.
/// It looks like "u=1, i".
fn is_http_priority(name: &str, value: &str) -> bool {
    name == "priority"
        && value
            .split(',')
            .all(|part| part.trim().starts_with("u=") || part.trim().starts_with('i'))
}

impl Request {
    /// A request without a body.
    ///
    /// # Arguments
    ///
    /// * `method` - Method, such as "GET"
    /// * `target` - Path and query, as they are in the first line of the request
    /// * `headers` - Names and values of the headers
    pub fn new<S>(method: S, target: S, headers: Vec<(String, String)>) -> Self
    where
        S: AsRef<str>,
    {
        let target = target.as_ref();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        Self {
            method: method.as_ref().to_owned(),
            path: percent_decode_str(path).decode_utf8_lossy().into_owned(),
            query: form_urlencoded::parse(query.as_bytes())
                .into_owned()
                .collect(),
            headers,
            body: Vec::new(),
        }
    }

    /// The first header with a name, in which upper and lower case are the same.
    pub fn header<S>(&self, name: S) -> Option<&str>
    where
        S: AsRef<str>,
    {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name.as_ref()))
            .map(|(_, value)| value.as_str())
    }

    /// Set a header, in place of the one that the client sent.
    ///
    /// # Arguments
    ///
    /// * `name` - Name of the header
    /// * `value` - Its value
    pub fn set_header(&mut self, name: &'static str, value: String) {
        self.headers
            .retain(|(header, _)| !header.eq_ignore_ascii_case(name));
        self.headers.push((name.to_owned(), value));
    }

    /// A parameter, from the headers or else from the address.
    ///
    /// # Arguments
    ///
    /// * `names` - Its names in lower case. The first one that is there and not empty counts
    pub fn parameter(&self, names: &[&str]) -> Option<String> {
        let header = names.iter().find_map(|name| {
            let value = decode_header(self.header(name)?);
            let value = value.trim();
            (!value.is_empty() && !is_http_priority(name, value)).then(|| value.to_owned())
        });
        header.or_else(|| {
            names.iter().find_map(|name| {
                let (_, value) = self.query.iter().find(|(key, _)| key == name)?;
                let value = value.trim();
                (!value.is_empty()).then(|| value.to_owned())
            })
        })
    }

    /// A parameter that is on or off.
    ///
    /// # Arguments
    ///
    /// * `names` - Its names, as in [`Request::parameter`]
    ///
    /// # Returns
    ///
    /// `None` if it is not there
    pub fn switch(&self, names: &[&str]) -> Option<bool> {
        self.parameter(names)
            .map(|value| matches!(value.to_ascii_lowercase().as_str(), "1" | "yes" | "true"))
    }

    /// A parameter that is a list with commas.
    ///
    /// # Arguments
    ///
    /// * `names` - Its names, as in [`Request::parameter`]
    pub fn list(&self, names: &[&str]) -> Vec<String> {
        self.parameter(names)
            .unwrap_or_default()
            .split(',')
            .filter(|item| !item.is_empty())
            .map(|item| item.trim().to_owned())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_header(name: &str, value: &str) -> Request {
        let headers = vec![(name.to_owned(), value.to_owned())];
        Request::new("GET", "/cron?t=query&prio=4", headers)
    }

    #[test]
    fn addresses_are_decoded() {
        let request = Request::new("GET", "/a%2Cb/json?m=1+%2B+1&x", Vec::new());

        assert_eq!(request.path, "/a,b/json");
        assert_eq!(request.parameter(&["m"]).unwrap(), "1 + 1");
        assert_eq!(request.parameter(&["x"]), None);
    }

    #[test]
    fn headers_come_before_the_address() {
        let names = ["x-title", "title", "t"];

        assert_eq!(with_header("Title", " a ").parameter(&names).unwrap(), "a");
        assert_eq!(
            with_header("Title", " ").parameter(&names).unwrap(),
            "query"
        );
    }

    #[test]
    fn encoded_headers_are_decoded() {
        for (value, expected) in [
            ("=?UTF-8?B?8J+klg==?= ok", "\u{1f916} ok"),
            ("=?utf-8?q?Hello_W=C3=B6rld?=", "Hello W\u{f6}rld"),
            ("=?utf-8?q?a?= =?iso-8859-1?q?=e4?= b", "a\u{e4} b"),
            ("a =? b", "a =? b"),
            ("=?utf-8?q?=C?=", "=?utf-8?q?=C?="),
            ("=?koi8-r?q?a?=", "=?koi8-r?q?a?="),
        ] {
            assert_eq!(decode_header(value), expected, "{value}");
        }
    }

    #[test]
    fn the_priority_of_http_itself_is_ignored() {
        let names = ["x-priority", "priority", "prio", "p"];

        for value in ["u=1", "u=0, i", "i"] {
            let request = with_header("Priority", value);
            assert_eq!(request.parameter(&names).unwrap(), "4", "{value}");
        }
        assert_eq!(
            with_header("Priority", "urgent").parameter(&names).unwrap(),
            "urgent"
        );
    }

    #[test]
    fn switches_and_lists() {
        assert_eq!(with_header("Poll", "Yes").switch(&["poll"]), Some(true));
        assert_eq!(with_header("Poll", "no").switch(&["poll"]), Some(false));
        assert_eq!(with_header("Poll", "").switch(&["poll"]), None);
        assert_eq!(
            with_header("Tags", "a, b,,c").list(&["tags"]),
            ["a", "b", "c"]
        );
    }

    #[test]
    fn set_headers_replace_others() {
        let mut request = with_header("X-TITLE", "old");

        request.set_header("x-title", "new".to_owned());

        assert_eq!(request.headers, [("x-title".to_owned(), "new".to_owned())]);
    }
}
