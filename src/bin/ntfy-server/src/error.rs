//! Requests that fail, with the codes and texts that ntfy has for them.

use std::{borrow::Cow, io};

use serde::Serialize;
use thiserror::Error;

/// Why a request failed.
#[derive(Debug, Error)]
pub enum RequestError {
    /// There is something wrong with the request.
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// The database does not work.
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    /// Something cannot be written as JSON, or what the database has is not JSON.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// The folder with the pictures of topics does not work.
    #[error("cannot use the files in topic-icon-dir: {0}")]
    Icons(#[source] io::Error),
}

/// What the client is told about a request that the server refuses.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize)]
#[error("{message}")]
pub struct Refusal {
    /// Number of the error in ntfy. The first three digits are the HTTP status.
    pub code: u16,
    /// HTTP status.
    #[serde(rename = "http")]
    pub status: u16,
    /// What is wrong.
    #[serde(rename = "error")]
    pub message: Cow<'static, str>,
}

// A `const fn` can also run in the compiler, so the constants below cost nothing.
const fn refusal(code: u16, message: &'static str) -> Refusal {
    Refusal {
        code,
        status: code / 100,
        message: Cow::Borrowed(message),
    }
}

/// The server cannot send emails.
pub const EMAIL_DISABLED: Refusal = refusal(40001, "e-mail notifications are not enabled");
/// A message for later has to be stored.
pub const DELAY_WITHOUT_CACHE: Refusal = refusal(40002, "cannot disable cache for delayed message");
/// The time of a message for later is not one.
pub const DELAY_INVALID: Refusal = refusal(40004, "invalid delay parameter: unable to parse delay");
/// A message for later is almost for now.
pub const DELAY_TOO_SMALL: Refusal = refusal(40005, "invalid delay parameter: too small");
/// A message for later is for too much later.
pub const DELAY_TOO_LARGE: Refusal = refusal(40006, "invalid delay parameter: too large");
/// The priority is not one.
pub const PRIORITY_INVALID: Refusal = refusal(40007, "invalid priority parameter");
/// The start of old messages is not a time or message.
pub const SINCE_INVALID: Refusal = refusal(40008, "invalid since parameter");
/// The name of a topic has characters that it cannot have.
pub const TOPIC_INVALID: Refusal = refusal(40009, "invalid request: topic invalid");
/// The name of a topic is taken by the server itself.
pub const TOPIC_DISALLOWED: Refusal = refusal(40010, "invalid request: topic name is not allowed");
/// The text of a message is not text.
pub const MESSAGE_NOT_UTF8: Refusal =
    refusal(40011, "invalid request: message must be UTF-8 encoded");
/// The address of a file is not one.
pub const ATTACHMENT_URL_INVALID: Refusal =
    refusal(40013, "invalid request: attachment URL is invalid");
/// The server does not store files, which is also what a text that is too long would become.
pub const ATTACHMENTS_DISALLOWED: Refusal =
    refusal(40014, "invalid request: attachments not allowed");
/// The buttons are not right. [`Refusal::because`] says why.
pub const ACTIONS_INVALID: Refusal = refusal(40018, "invalid request: actions invalid");
/// The address of an icon is not one.
pub const ICON_URL_INVALID: Refusal = refusal(40021, "invalid request: icon URL is invalid");
/// The body of a request is not the JSON that it should be.
pub const JSON_INVALID: Refusal =
    refusal(40024, "invalid request: request body must be valid JSON");
/// The server cannot call phones.
pub const CALLS_DISABLED: Refusal = refusal(40032, "invalid request: calling is disabled");
/// ntfy has templates, but this server does not.
pub const TEMPLATE_UNSUPPORTED: Refusal = refusal(
    40043,
    "invalid request: this server does not support templates",
);
/// A sequence ID has characters that it cannot have.
pub const SEQUENCE_ID_INVALID: Refusal = refusal(40049, "invalid request: sequence ID invalid");
/// The title is too long.
pub const TITLE_TOO_LARGE: Refusal = refusal(40057, "invalid request: title is too large");
/// The tags are too long.
pub const TAGS_TOO_LARGE: Refusal = refusal(40058, "invalid request: tags are too large");
/// Too many topics in one connection.
pub const TOO_MANY_TOPICS: Refusal = refusal(40061, "invalid request: too many topics");
/// Too many topics on one phone.
pub const DEVICE_TOO_MANY_TOPICS: Refusal =
    refusal(40070, "invalid request: too many topics for device");
/// The registration of a phone is not right.
pub const DEVICE_INVALID: Refusal = refusal(40072, "invalid request: device registration invalid");
/// The question is not right. [`Refusal::because`] says why.
pub const QUESTION_INVALID: Refusal = refusal(40090, "invalid request: question invalid");
/// The answer does not fit the question. [`Refusal::because`] says why.
pub const ANSWER_INVALID: Refusal = refusal(40091, "invalid request: answer invalid");
/// The picture for a topic is not one that all apps can show.
pub const ICON_INVALID: Refusal = refusal(
    40092,
    "invalid picture: it must be a PNG or JPEG file with at most 1024 by 1024 pixels",
);
/// There is nothing at this address.
pub const NOT_FOUND: Refusal = refusal(40401, "page not found");
/// There is no such question.
pub const QUESTION_NOT_FOUND: Refusal = refusal(40490, "question not found");
/// The topic has no picture that could be deleted.
pub const ICON_NOT_FOUND: Refusal = refusal(40491, "the topic has no picture");
/// Someone else was faster.
pub const QUESTION_ANSWERED: Refusal = refusal(40990, "conflict: question was already answered");
/// The question was deleted or changed, or its time is over.
pub const QUESTION_CLOSED: Refusal = refusal(41090, "question is closed");
/// The client does not say how long the body of the request is.
pub const LENGTH_REQUIRED: Refusal = refusal(41101, "the request needs a Content-Length");
/// The JSON in the body is too long.
pub const JSON_TOO_LARGE: Refusal = refusal(41303, "JSON body too large");
/// The file with the picture for a topic is too large.
pub const ICON_TOO_LARGE: Refusal = refusal(41390, "the picture is larger than 1 MB");
/// The request is not HTTP.
pub const REQUEST_INVALID: Refusal = refusal(40000, "invalid request");
/// It is the server's fault. The log says what happened.
pub const INTERNAL: Refusal = refusal(50001, "internal server error");
/// The folder for the pictures of topics is probably not writable. The log says more.
pub const ICONS_FAILED: Refusal = refusal(
    50090,
    "the server cannot change the files in topic-icon-dir",
);

impl Refusal {
    /// The same refusal with the reason for it.
    ///
    /// # Arguments
    ///
    /// * `reason` - What exactly is wrong
    pub fn because<S>(self, reason: S) -> Self
    where
        S: AsRef<str>,
    {
        Self {
            message: format!("{}; {}", self.message, reason.as_ref()).into(),
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_look_like_those_of_ntfy() {
        let refusal = ACTIONS_INVALID.because("only 3 actions allowed");

        assert_eq!(
            serde_json::to_string(&refusal).unwrap(),
            "{\"code\":40018,\"http\":400,\
             \"error\":\"invalid request: actions invalid; only 3 actions allowed\"}"
        );
    }
}
