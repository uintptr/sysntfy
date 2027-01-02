//! Talks to the server.

use std::{
    collections::VecDeque,
    io::{self, BufRead, BufReader},
    ops::ControlFlow,
    thread,
    time::{Duration, Instant},
};

use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;
use ureq::{
    Agent, AsSendBody, Body,
    http::{Request, Response, request::Builder},
};

use crate::event::{Event, Kind};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Servers send a keepalive every 45 seconds by default, so two missed ones mean a dead link.
const READ_TIMEOUT: Duration = Duration::from_secs(100);
/// The server refuses larger pictures. It may close the connection before it says so, which is why this
/// program also checks it.
pub const MAX_ICON_BYTES: u64 = 1024 * 1024;
/// How ntfy says that it does not know an address.
const UNKNOWN_PAGE: &str = "page not found";
/// Tests do not wait.
const FIRST_RETRY: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 1000 });
const LAST_RETRY: Duration = Duration::from_secs(10);
/// How many events to remember. The server can send one from the last second twice: as an old one,
/// and as a new one.
const REMEMBERED_EVENTS: usize = 100;

/// Why something did not work.
#[derive(Debug, Error)]
pub enum ClientError {
    /// The address has no protocol.
    #[error("the address of the server must start with https:// or http://")]
    InvalidServer,
    /// The server cannot be reached.
    #[error("cannot reach the server")]
    Http(#[from] ureq::Error),
    /// The connection broke.
    #[error("connection lost")]
    Io(#[from] io::Error),
    /// The server does not want to do it.
    #[error("the server refused: {reason}")]
    Refused {
        /// Status of the response.
        status: u16,
        /// What the server says about it.
        reason: String,
    },
    /// Either it is ntfy itself, or an older version of our server, or the setting is missing.
    #[error(
        "the server has no pictures of topics: it must be our own, with topic-icon-dir in its settings"
    )]
    NoTopicIcons,
    /// Whatever answered is not an ntfy server.
    #[error("unexpected response, so this may not be an ntfy server")]
    Unexpected,
}

impl ClientError {
    /// Whether it makes sense to try again. The server may just be restarting, or there were too
    /// many requests.
    fn is_temporary(&self) -> bool {
        match self {
            // This kind is a problem with the certificate of the server.
            Self::Http(ureq::Error::Io(error)) => error.kind() != io::ErrorKind::InvalidData,
            Self::Io(_) => true,
            Self::Http(error) => matches!(
                error,
                ureq::Error::Timeout(_)
                    | ureq::Error::HostNotFound
                    | ureq::Error::ConnectionFailed
                    | ureq::Error::Protocol(_)
            ),
            Self::Refused { status, .. } => matches!(status, 408 | 429 | 500..),
            Self::InvalidServer | Self::NoTopicIcons | Self::Unexpected => false,
        }
    }
}

/// The body of a refusal.
#[derive(Deserialize)]
struct Refusal {
    error: String,
}

/// The picture of a topic.
#[derive(Debug, PartialEq, Eq, Deserialize)]
pub struct TopicIcon {
    /// Name of the topic.
    pub topic: String,
    /// Address of the picture.
    pub url: String,
}

/// The body of a response that has nothing else to say.
#[derive(Deserialize)]
struct Success {
    success: bool,
}

/// What to listen to.
#[derive(Debug, Clone)]
pub struct Subscription {
    /// Names of the topics.
    pub topics: Vec<String>,
    /// Where to start, in any way that the server understands. `None` starts now.
    pub since: Option<String>,
    /// When to stop, if ever.
    pub until: Option<Instant>,
}

/// How to get events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The ones that the server has, and then new ones as they come.
    Stream,
    /// Only the ones that the server has.
    Poll,
}

/// An ntfy server.
pub struct Client {
    agent: Agent,
    server: String,
    authorization: Option<SecretString>,
}

/// The time that is left, or `None` if it is over.
fn time_left(until: Instant) -> Option<Duration> {
    until
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
}

impl Client {
    /// Use a server. This does not connect yet.
    ///
    /// # Arguments
    ///
    /// * `server` - Its address
    /// * `token` - Access token, if it needs one
    ///
    /// # Errors
    ///
    /// Returns `ClientError::InvalidServer` if the address is not one.
    pub fn new<S>(server: S, token: Option<&SecretString>) -> Result<Self, ClientError>
    where
        S: AsRef<str>,
    {
        let server = server.as_ref().trim().trim_end_matches('/');
        if !["https://", "http://"]
            .iter()
            .any(|protocol| server.starts_with(protocol))
        {
            return Err(ClientError::InvalidServer);
        }
        Ok(Self {
            agent: Agent::config_builder()
                // The body of a refusal says what is wrong.
                .http_status_as_error(false)
                .timeout_connect(Some(CONNECT_TIMEOUT))
                .timeout_per_read(Some(READ_TIMEOUT))
                .build()
                .into(),
            server: server.to_owned(),
            authorization: token.map(|token| format!("Bearer {}", token.expose_secret()).into()),
        })
    }

    /// Send a request, and wait for the start of the response.
    fn call<B>(
        &self,
        request: Builder,
        body: B,
        timeout: Option<Duration>,
    ) -> Result<Response<Body>, ClientError>
    where
        B: AsSendBody,
    {
        let request = match &self.authorization {
            Some(value) => request.header("Authorization", value.expose_secret()),
            None => request,
        };
        let request = request.body(body).map_err(ureq::Error::from)?;
        let request = self
            .agent
            .configure_request(request)
            .timeout_global(timeout)
            .build();
        let mut response = self.agent.run(request)?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let reason = response
            .body_mut()
            .read_to_string()
            .ok()
            .and_then(|body| serde_json::from_str(&body).ok())
            .map_or_else(|| status.to_string(), |refusal: Refusal| refusal.error);
        Err(ClientError::Refused {
            status: status.as_u16(),
            reason,
        })
    }

    /// Send a request to which the server replies with the event that everybody gets. Something
    /// else that is not an ntfy server can also accept it, but does not do that.
    fn change<B>(&self, request: Builder, body: B, kind: Kind) -> Result<Event, ClientError>
    where
        B: AsSendBody,
    {
        let response = self.call(request, body, Some(REQUEST_TIMEOUT))?;
        serde_json::from_reader(response.into_body().into_reader())
            .ok()
            .filter(|event: &Event| event.kind == kind && !event.id.is_empty())
            .ok_or(ClientError::Unexpected)
    }

    /// Send a message.
    ///
    /// # Arguments
    ///
    /// * `message` - Anything that serde turns into the JSON of a message
    ///
    /// # Returns
    ///
    /// The message as the server published it
    ///
    /// # Errors
    ///
    /// Returns an error if the server cannot be reached, or refuses it.
    pub fn publish<M>(&self, message: &M) -> Result<Event, ClientError>
    where
        M: Serialize,
    {
        // JSON, because the headers that ntfy also understands cannot have emojis.
        let body = serde_json::to_vec(message).map_err(io::Error::from)?;
        self.change(Request::post(&self.server), &body, Kind::Message)
    }

    /// Delete a message on all devices.
    ///
    /// # Arguments
    ///
    /// * `topic` - Topic that it was sent to
    /// * `id` - Its identifier
    ///
    /// # Errors
    ///
    /// Returns an error if the server cannot be reached, or refuses it.
    pub fn delete<S>(&self, topic: S, id: S) -> Result<(), ClientError>
    where
        S: AsRef<str>,
    {
        let url = format!("{}/{}/{}", self.server, topic.as_ref(), id.as_ref());
        self.change(Request::delete(url), (), Kind::MessageDelete)?;
        Ok(())
    }

    /// Send a request about the pictures of topics, and read the JSON of the response.
    fn icon_request<T, B>(&self, request: Builder, body: B) -> Result<T, ClientError>
    where
        T: DeserializeOwned,
        B: AsSendBody,
    {
        let response =
            self.call(request, body, Some(REQUEST_TIMEOUT))
                .map_err(|error| match error {
                    ClientError::Refused { reason, .. } if reason == UNKNOWN_PAGE => {
                        ClientError::NoTopicIcons
                    }
                    error => error,
                })?;
        serde_json::from_reader(response.into_body().into_reader())
            .map_err(|_| ClientError::Unexpected)
    }

    /// Get the topics that have a picture.
    ///
    /// # Returns
    ///
    /// The pictures of all topics that the user can read
    ///
    /// # Errors
    ///
    /// Returns `ClientError::NoTopicIcons` if the server does not support this, or another error if
    /// it cannot be reached, or refuses it.
    pub fn topic_icons(&self) -> Result<Vec<TopicIcon>, ClientError> {
        self.icon_request(Request::get(format!("{}/v1/icons", self.server)), ())
    }

    /// Give a topic a picture, or replace it.
    ///
    /// # Arguments
    ///
    /// * `topic` - Name of the topic
    /// * `picture` - Content of a PNG or JPEG file
    ///
    /// # Errors
    ///
    /// The same as for `topic_icons`.
    pub fn set_topic_icon<S>(&self, topic: S, picture: &[u8]) -> Result<TopicIcon, ClientError>
    where
        S: AsRef<str>,
    {
        let url = format!("{}/v1/icons/{}", self.server, topic.as_ref());
        self.icon_request(Request::put(url), picture)
    }

    /// Delete the picture of a topic.
    ///
    /// # Arguments
    ///
    /// * `topic` - Name of the topic
    ///
    /// # Errors
    ///
    /// The same as for `topic_icons`. It is also an error if the topic has no picture.
    pub fn delete_topic_icon<S>(&self, topic: S) -> Result<(), ClientError>
    where
        S: AsRef<str>,
    {
        let url = format!("{}/v1/icons/{}", self.server, topic.as_ref());
        let response: Success = self.icon_request(Request::delete(url), ())?;
        response
            .success
            .then_some(())
            .ok_or(ClientError::Unexpected)
    }

    /// Handle the events of one connection, until it ends or `handle` has what it wants.
    fn receive<T, F>(
        &self,
        subscription: &mut Subscription,
        mode: Mode,
        seen: &mut VecDeque<String>,
        handle: &mut F,
    ) -> Result<ControlFlow<T>, ClientError>
    where
        F: FnMut(&str, &Event) -> ControlFlow<T>,
    {
        let mut url = format!("{}/{}/json?", self.server, subscription.topics.join(","));
        if let Some(since) = &subscription.since {
            url = format!("{url}since={since}&");
        }
        let timeout = match mode {
            // This is the time for the whole stream, and not only for the start of it.
            Mode::Stream => subscription
                .until
                .map(|until| time_left(until).unwrap_or_default()),
            Mode::Poll => {
                url.push_str("poll=1");
                Some(REQUEST_TIMEOUT)
            }
        };
        let response = self.call(Request::get(url), (), timeout)?;
        for line in BufReader::new(response.into_body().into_reader()).lines() {
            let line = line?;
            let event: Event = match serde_json::from_str(&line) {
                Ok(event) => event,
                Err(error) => {
                    tracing::warn!("ignoring an unreadable event: {error}");
                    continue;
                }
            };
            // Another connection continues at the time of the last event. An ID would be more exact,
            // but for one that the server does not have, it sends all messages. At the start of
            // the connection, the older ones are still to come.
            if event.kind != Kind::Open || subscription.since.is_none() {
                subscription.since = Some(event.time.to_string());
            }
            if !matches!(event.kind, Kind::Open | Kind::Keepalive) {
                if seen.contains(&event.id) {
                    continue;
                }
                seen.truncate(REMEMBERED_EVENTS - 1);
                seen.push_front(event.id.clone());
            }
            if let ControlFlow::Break(result) = handle(&line, &event) {
                return Ok(ControlFlow::Break(result));
            }
        }
        Ok(ControlFlow::Continue(()))
    }

    /// Listen to topics, and connect again whenever that is necessary.
    ///
    /// # Arguments
    ///
    /// * `subscription` - What to listen to
    /// * `handle` - Gets each event, as JSON and as value. It returns `ControlFlow::Break` with a
    ///   result to stop, like `break` in a loop
    ///
    /// # Returns
    ///
    /// The result of `handle`, or `None` if the time was over before
    ///
    /// # Errors
    ///
    /// Returns an error if the server refuses it.
    pub fn listen<T, F>(
        &self,
        mut subscription: Subscription,
        mut handle: F,
    ) -> Result<Option<T>, ClientError>
    where
        F: FnMut(&str, &Event) -> ControlFlow<T>,
    {
        let (mut retry, mut seen) = (FIRST_RETRY, VecDeque::with_capacity(REMEMBERED_EVENTS));
        loop {
            let left = subscription.until.map(time_left);
            // The connection may have been down in the end, so see what came meanwhile.
            let mode = if left == Some(None) {
                Mode::Poll
            } else {
                Mode::Stream
            };
            let start = Instant::now();
            let problem = match self.receive(&mut subscription, mode, &mut seen, &mut handle) {
                Ok(ControlFlow::Break(result)) => return Ok(Some(result)),
                Ok(ControlFlow::Continue(())) if mode == Mode::Poll => return Ok(None),
                Ok(ControlFlow::Continue(())) => "the server closed the connection".to_owned(),
                // `#` adds the reasons of the error.
                Err(error) if error.is_temporary() && mode == Mode::Stream => {
                    format!("{:#}", anyhow::Error::from(error))
                }
                Err(error) => return Err(error),
            };
            // After a connection that worked for a while, start over with short delays.
            if start.elapsed() > LAST_RETRY {
                retry = FIRST_RETRY;
            }
            let pause = match subscription.until.map(time_left) {
                Some(None) => continue,
                Some(Some(left)) => retry.min(left),
                None => retry,
            };
            tracing::warn!("{problem}, trying again");
            thread::sleep(pause);
            retry = retry.saturating_mul(2).min(LAST_RETRY);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    use super::*;

    /// Start a server that gives one response per connection, and then returns the requests.
    pub fn serve(responses: Vec<String>) -> (Client, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}/", listener.local_addr().unwrap());
        let requests = thread::spawn(move || {
            let mut open = Vec::new();
            responses
                .into_iter()
                .map(|response| {
                    let (mut socket, _) = listener.accept().unwrap();
                    let mut reader = BufReader::new(socket.try_clone().unwrap());
                    let (mut request, mut length) = (String::new(), 0);
                    while !request.ends_with("\r\n\r\n") {
                        let start = request.len();
                        reader.read_line(&mut request).unwrap();
                        let line = request.get(start..).unwrap().to_lowercase();
                        if let Some(value) = line.strip_prefix("content-length:") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                    reader.take(length).read_to_string(&mut request).unwrap();
                    write!(socket, "HTTP/1.1 {response}").unwrap();
                    if !response.contains("Connection: close") {
                        open.push(socket);
                    }
                    request
                })
                .collect()
        });
        let client = Client::new(server, Some(&"tk_test".into())).unwrap();
        (client, requests)
    }

    /// A response with this body, after which the connection is closed.
    pub fn response(status: &str, body: &str) -> String {
        format!("{status}\r\nConnection: close\r\n\r\n{body}")
    }

    /// The line for an event.
    pub fn line(kind: &str, id: &str) -> String {
        format!("{{\"id\":\"{id}\",\"time\":7,\"event\":\"{kind}\",\"topic\":\"cron\"}}\n")
    }

    fn addresses(requests: thread::JoinHandle<Vec<String>>) -> Vec<String> {
        let requests = requests.join().unwrap();
        let address = |request: &String| request.split(' ').nth(1).unwrap().to_owned();
        requests.iter().map(address).collect()
    }

    fn subscription(until: Option<Instant>) -> Subscription {
        Subscription {
            topics: vec!["cron".to_owned(), "builds".to_owned()],
            since: None,
            until,
        }
    }

    #[test]
    fn server_needs_a_protocol() {
        assert!(matches!(
            Client::new("ntfy.example", None),
            Err(ClientError::InvalidServer)
        ));
    }

    #[test]
    fn publishes_json_with_the_token() {
        let (client, requests) = serve(vec![response("200 OK", &line("message", "m1"))]);

        let event = client.publish(&["\u{1f916}"]).unwrap();

        assert_eq!(event.id, "m1");
        let request = requests.join().unwrap().remove(0);
        assert!(request.starts_with("POST / "));
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer tk_test")
        );
        assert!(request.ends_with("\r\n\r\n[\"\u{1f916}\"]"));
    }

    #[test]
    fn refusal_has_the_reason_of_the_server() {
        let (client, _) = serve(vec![
            response("400 Bad Request", "{\"code\":40001,\"error\":\"too long\"}"),
            response("502 Bad Gateway", "<html>"),
        ]);

        let errors = [(); 2].map(|()| client.delete("cron", "m1").unwrap_err().to_string());

        assert_eq!(
            errors,
            [
                "the server refused: too long",
                "the server refused: 502 Bad Gateway"
            ]
        );
    }

    #[test]
    fn deletes_a_message() {
        let (client, requests) = serve(vec![response("200 OK", &line("message_delete", "d1"))]);

        client.delete("cron", "m1").unwrap();

        assert!(
            requests
                .join()
                .unwrap()
                .remove(0)
                .starts_with("DELETE /cron/m1 ")
        );
    }

    #[test]
    fn pictures_are_listed_set_and_deleted() {
        let icon = r#"{"topic":"cron","url":"https://ntfy.example/icons/cron.png?v=1"}"#;
        let (client, requests) = serve(vec![
            response("200 OK", &format!("[{icon}]")),
            response("200 OK", icon),
            response("200 OK", "{\"success\":true}"),
        ]);

        let icons = client.topic_icons().unwrap();
        let new = client.set_topic_icon("cron", b"picture").unwrap();
        client.delete_topic_icon("cron").unwrap();

        assert_eq!(new.url, "https://ntfy.example/icons/cron.png?v=1");
        assert_eq!(icons, [new]);
        let requests = requests.join().unwrap();
        let starts = requests
            .iter()
            .map(|request| request.lines().next().unwrap());
        assert!(starts.eq([
            "GET /v1/icons HTTP/1.1",
            "PUT /v1/icons/cron HTTP/1.1",
            "DELETE /v1/icons/cron HTTP/1.1",
        ]));
        assert!(
            requests
                .iter()
                .any(|request| request.ends_with("\r\n\r\npicture"))
        );
    }

    #[test]
    fn server_without_pictures_is_recognized() {
        let missing = |reason| response("404 Not Found", &format!("{{\"error\":\"{reason}\"}}"));
        let (client, _) = serve(vec![
            missing("page not found"),
            missing("the topic has no picture"),
            response("200 OK", "<html>"),
        ]);

        let errors = [(); 3].map(|()| client.delete_topic_icon("cron").unwrap_err());

        assert!(matches!(
            errors,
            [
                ClientError::NoTopicIcons,
                ClientError::Refused { status: 404, .. },
                ClientError::Unexpected
            ]
        ));
    }

    #[test]
    fn other_services_did_not_publish_the_message() {
        for body in ["{}", "<html>", &line("open", "o1")] {
            let (client, _) = serve(vec![response("200 OK", body)]);

            assert!(matches!(client.publish(&""), Err(ClientError::Unexpected)));
        }
    }

    #[test]
    fn connects_again_and_continues_at_the_last_event() {
        let (client, requests) = serve(vec![
            response("200 OK", &line("open", "o1")),
            response("503 Service Unavailable", ""),
            response("429 Too Many Requests", ""),
            response("200 OK", &format!("not json\n{}", line("message", "m1"))),
            response("200 OK", &line("message", "m2").replace('7', "8")),
        ]);

        let id = client.listen(subscription(None), |_, event| match event.id.as_str() {
            "m2" => ControlFlow::Break(event.id.clone()),
            _ => ControlFlow::Continue(()),
        });

        assert_eq!(id.unwrap().as_deref(), Some("m2"));
        assert_eq!(
            addresses(requests),
            ["", "since=7&", "since=7&", "since=7&", "since=7&"]
                .map(|since| format!("/cron,builds/json?{since}"))
        );
    }

    #[test]
    fn duration_is_from_the_start_of_the_program() {
        // The first connection breaks before the older messages are there.
        let (client, requests) = serve(vec![
            response("200 OK", &line("open", "o1")),
            response("200 OK", &(line("open", "o2") + &line("keepalive", "k1"))),
            response("200 OK", &line("message", "m1")),
        ]);
        let subscription = Subscription {
            since: Some("10m".to_owned()),
            ..subscription(None)
        };

        client
            .listen(subscription, |_, event| match event.kind {
                Kind::Message => ControlFlow::Break(()),
                _ => ControlFlow::Continue(()),
            })
            .unwrap();

        assert_eq!(
            addresses(requests),
            ["10m", "10m", "7"].map(|since| format!("/cron,builds/json?since={since}&"))
        );
    }

    #[test]
    fn event_that_comes_twice_is_handled_once() {
        let lines = ["m1", "m2", "m1", "m2", "m3"].map(|id| line("message", id));
        let (client, _) = serve(vec![response("200 OK", &lines.concat())]);
        let mut ids = Vec::new();

        client
            .listen(subscription(None), |_, event| {
                ids.push(event.id.clone());
                if event.id == "m3" {
                    return ControlFlow::Break(());
                }
                ControlFlow::Continue(())
            })
            .unwrap();

        assert_eq!(ids, ["m1", "m2", "m3"]);
    }

    /// Listen for a moment, while nothing comes. Then the server has these messages.
    fn listen_briefly(messages: &str) -> (Option<String>, Vec<String>) {
        // The first connection stays open.
        let (client, requests) = serve(vec![
            "200 OK\r\nContent-Length: 9\r\n\r\n".to_owned(),
            response("200 OK", messages),
        ]);
        let until = Instant::now().checked_add(Duration::from_millis(300));
        let id = client.listen(subscription(until), |_, event| {
            ControlFlow::Break(event.id.clone())
        });
        (id.unwrap(), addresses(requests))
    }

    #[test]
    fn stops_when_the_time_is_over() {
        let (id, addresses) = listen_briefly("");

        assert_eq!(id, None);
        assert_eq!(
            addresses,
            ["/cron,builds/json?", "/cron,builds/json?poll=1"]
        );
    }

    #[test]
    fn message_from_the_last_moment_is_not_lost() {
        let (id, _) = listen_briefly(&line("message", "m1"));

        assert_eq!(id.as_deref(), Some("m1"));
    }

    #[test]
    fn stops_when_access_is_denied() {
        let (client, _) = serve(vec![response("403 Forbidden", "{\"error\":\"forbidden\"}")]);

        let result = client.listen(subscription(None), |_, _| ControlFlow::Break(()));

        assert!(matches!(
            result,
            Err(ClientError::Refused { status: 403, .. })
        ));
    }

    #[test]
    fn stops_when_the_address_is_wrong() {
        let client = Client::new("https://bad host", None).unwrap();

        let result = client.listen(subscription(None), |_, _| ControlFlow::Break(()));

        assert!(matches!(result, Err(ClientError::Http(_))));
    }
}
