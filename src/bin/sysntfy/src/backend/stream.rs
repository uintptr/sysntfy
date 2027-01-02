//! Background subscription to the ntfy JSON stream.

use std::{
    io::{self, BufRead, BufReader},
    sync::mpsc::{self, Receiver, SendError, Sender},
    thread,
    time::Duration,
};

use thiserror::Error;
use ureq::Agent;

use super::{
    config::Server,
    message::{Event, Message},
};

/// Servers send a keepalive every 45 seconds by default, so two missed ones mean a dead link.
const READ_TIMEOUT: Duration = Duration::from_secs(100);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const FIRST_RETRY: Duration = Duration::from_secs(2);
const LAST_RETRY: Duration = Duration::from_secs(60);

/// What the subscription reports to the session.
#[derive(Debug, PartialEq)]
pub enum StreamEvent {
    /// The server is reachable.
    Online,
    /// It still is, and everything from before this moment has arrived. Repeated every minute or so.
    CaughtUp,
    /// The connection failed; it is retried automatically.
    Offline(String),
    /// A message arrived.
    Message(Box<Message>),
    /// A message was deleted, as described by [`Event::MessageDelete`].
    Deletion(Box<Message>),
    /// A message was read, as described by [`Event::MessageClear`].
    Reading(Box<Message>),
}

#[derive(Debug, Error)]
enum StreamError {
    #[error("access denied: check the token")]
    Denied,
    #[error("{0}")]
    Http(#[from] ureq::Error),
    #[error("connection lost: {0}")]
    Io(#[from] io::Error),
    #[error("connection closed by the server")]
    Closed,
    /// The session dropped its receiver, so this subscription is obsolete.
    #[error("subscription cancelled")]
    Cancelled,
}

// `?` uses this to turn a failed `send` into `Cancelled`.
impl From<SendError<StreamEvent>> for StreamError {
    fn from(_: SendError<StreamEvent>) -> Self {
        Self::Cancelled
    }
}

/// Everything the background thread owns.
struct Subscriber<F> {
    agent: Agent,
    server: Server,
    since: Option<String>,
    events: Sender<StreamEvent>,
    wake: F,
}

fn stream_url(server: &Server, since: Option<&str>) -> String {
    let topics = server.topics.iter().map(|topic| topic.name.as_str());
    format!(
        "{}/{}/json?since={}",
        server.address,
        topics.collect::<Vec<_>>().join(","),
        since.unwrap_or("all")
    )
}

impl<F> Subscriber<F>
where
    F: Fn(),
{
    fn report(&self, event: StreamEvent) -> Result<(), StreamError> {
        self.events.send(event)?;
        (self.wake)();
        Ok(())
    }

    /// Forward events until the stream ends. It never returns `Ok`.
    fn read_events<R>(&mut self, reader: R) -> Result<(), StreamError>
    where
        R: BufRead,
    {
        for line in reader.lines() {
            match serde_json::from_str(&line?) {
                Ok(Event::Open) => self.report(StreamEvent::Online)?,
                Ok(Event::Keepalive) => self.report(StreamEvent::CaughtUp)?,
                Ok(Event::Message(message)) => {
                    self.since = Some(message.id.clone());
                    self.report(StreamEvent::Message(message))?;
                }
                Ok(Event::MessageDelete(deletion)) => {
                    self.since = Some(deletion.id.clone());
                    self.report(StreamEvent::Deletion(deletion))?;
                }
                Ok(Event::MessageClear(reading)) => {
                    self.since = Some(reading.id.clone());
                    self.report(StreamEvent::Reading(reading))?;
                }
                Ok(Event::Other) => {}
                Err(error) => tracing::warn!("ignoring an unreadable event: {error}"),
            }
        }
        Err(StreamError::Closed)
    }

    fn connect(&mut self) -> Result<(), StreamError> {
        let mut request = self
            .agent
            .get(stream_url(&self.server, self.since.as_deref()));
        if let Some(authorization) = self.server.authorization() {
            request = request.header("Authorization", authorization);
        }
        let response = request.call().map_err(|error| match error {
            ureq::Error::StatusCode(401 | 403) => StreamError::Denied,
            other => StreamError::Http(other),
        })?;
        self.report(StreamEvent::Online)?;
        self.read_events(BufReader::new(response.into_body().into_reader()))
    }

    fn run(mut self) {
        let mut retry = FIRST_RETRY;
        while let Err(error) = self.connect() {
            retry = match error {
                StreamError::Cancelled => return,
                // The connection worked for a while, so start over with short delays.
                StreamError::Io(_) | StreamError::Closed => FIRST_RETRY,
                StreamError::Denied | StreamError::Http(_) => retry,
            };
            tracing::warn!("ntfy stream: {error}");
            if self
                .report(StreamEvent::Offline(error.to_string()))
                .is_err()
            {
                return;
            }
            thread::sleep(retry);
            retry = retry.saturating_mul(2).min(LAST_RETRY);
        }
    }
}

/// Subscribe to the topics of a server on a background thread.
///
/// Dropping the returned receiver cancels the subscription: the thread notices the next time
/// it has something to report, at the latest on the next keepalive.
///
/// # Arguments
///
/// * `server` - Address, topics, and token
/// * `since` - Last message already received; `None` fetches everything the server still has
/// * `wake` - Called after each event so the session can process it
///
/// # Errors
///
/// Returns an error if the thread cannot be started.
pub fn subscribe<F>(
    server: Server,
    since: Option<String>,
    wake: F,
) -> io::Result<Receiver<StreamEvent>>
where
    F: Fn() + Send + 'static,
{
    let (events, receiver) = mpsc::channel();
    let agent = Agent::config_builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_per_read(Some(READ_TIMEOUT))
        .build()
        .into();
    let subscriber = Subscriber {
        agent,
        server,
        since,
        events,
        wake,
    };
    thread::Builder::new()
        .name("ntfy-stream".to_owned())
        .spawn(move || subscriber.run())?;
    Ok(receiver)
}

#[cfg(test)]
mod tests {
    use std::{io::Write, net::TcpListener};

    use super::*;
    use crate::backend::config::tests::{line, server};

    const MESSAGE: &str = r#"{"id":"m1","time":5,"event":"message","topic":"cron"}"#;

    fn two_topics(address: &str) -> Server {
        server(address, &[line("cron,builds")], "tk_test")
    }

    #[test]
    fn url_lists_topics_and_resume_point() {
        let server = two_topics("https://ntfy.example");

        assert_eq!(
            stream_url(&server, None),
            "https://ntfy.example/cron,builds/json?since=all"
        );
        assert!(stream_url(&server, Some("m1")).ends_with("?since=m1"));
    }

    #[test]
    fn skips_bad_lines_and_remembers_the_last_event() {
        let (events, receiver) = mpsc::channel();
        let mut subscriber = Subscriber {
            agent: Agent::new_with_defaults(),
            server: two_topics("https://ntfy.example"),
            since: None,
            events,
            wake: || {},
        };
        let deletion = MESSAGE
            .replace("m1", "d1")
            .replace("message", "message_delete");
        let reading = MESSAGE
            .replace("m1", "r1")
            .replace("message", "message_clear");
        let input =
            format!("not json\n{{\"event\":\"keepalive\"}}\n{MESSAGE}\n{deletion}\n{reading}\n");

        let result = subscriber.read_events(input.as_bytes());

        assert!(matches!(result, Err(StreamError::Closed)));
        assert_eq!(subscriber.since.as_deref(), Some("r1"));
        let reported: Vec<_> = receiver.try_iter().collect();
        assert!(matches!(
            reported.as_slice(),
            [
                StreamEvent::CaughtUp,
                StreamEvent::Message(_),
                StreamEvent::Deletion(_),
                StreamEvent::Reading(_)
            ]
        ));
    }

    #[test]
    fn dropping_the_receiver_cancels() {
        let (events, receiver) = mpsc::channel();
        drop(receiver);
        let mut subscriber = Subscriber {
            agent: Agent::new_with_defaults(),
            server: two_topics("https://ntfy.example"),
            since: None,
            events,
            wake: || {},
        };

        let result = subscriber.read_events(MESSAGE.as_bytes());

        assert!(matches!(result, Err(StreamError::Cancelled)));
    }

    #[test]
    fn authenticates_streams_and_resumes_after_a_disconnect() {
        // A tiny local server stands in for ntfy: each connection gets one message.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests = thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().unwrap();
                let head: Vec<String> = BufReader::new(socket.try_clone().unwrap())
                    .lines()
                    .map(Result::unwrap)
                    .take_while(|line| !line.is_empty())
                    .collect();
                requests.push(head.join("\n"));
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{MESSAGE}\n"
                )
                .unwrap();
            }
            requests
        });

        let events = subscribe(two_topics(&address), None, || {}).unwrap();
        let requests = requests.join().unwrap();

        assert_eq!(events.recv().unwrap(), StreamEvent::Online);
        assert!(matches!(events.recv().unwrap(), StreamEvent::Message(_)));
        assert!(matches!(events.recv().unwrap(), StreamEvent::Offline(_)));
        let [initial, resumed] = requests.as_slice() else {
            panic!("expected two requests");
        };
        assert!(initial.starts_with("GET /cron,builds/json?since=all "));
        assert!(
            initial
                .to_lowercase()
                .contains("authorization: bearer tk_test")
        );
        assert!(resumed.starts_with("GET /cron,builds/json?since=m1 "));
    }
}
