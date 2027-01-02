//! Sends the HTTP requests behind the buttons of a message.

use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

use ureq::{Agent, http::Request};

use super::{
    config::Server,
    message::{HttpAction, Message},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// A button of a message that sends a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RequestButton {
    /// Answer button at this position.
    Answer(usize),
    /// The trash can.
    Trash,
}

/// Identifies a button: the message identifier and which of its buttons it is.
pub type ActionKey = (String, RequestButton);

/// Progress of a button's request.
#[derive(Debug, Clone, PartialEq)]
pub enum ActionStatus {
    /// The request is on its way.
    Sending,
    /// The server accepted the request.
    Sent,
    /// The request failed, with the reason.
    Failed(String),
}

/// Sends requests in the background and remembers their outcome until the program exits.
pub struct ActionRunner {
    agent: Agent,
    sender: Sender<(ActionKey, ActionStatus)>,
    results: Receiver<(ActionKey, ActionStatus)>,
    statuses: HashMap<ActionKey, ActionStatus>,
}

fn send(agent: &Agent, action: HttpAction) -> Result<(), ureq::Error> {
    let mut request = Request::builder()
        .method(action.method.as_str())
        .uri(&action.url);
    for (name, value) in &action.headers {
        request = request.header(name, value);
    }
    // Methods such as GET must not have a body, not even an empty one.
    if action.body.is_empty() {
        agent.run(request.body(())?)?;
    } else {
        agent.run(request.body(action.body)?)?;
    }
    Ok(())
}

fn describe(error: &ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(401 | 403) => format!("access denied ({error})"),
        other => other.to_string(),
    }
}

impl ActionRunner {
    /// Create a runner with no requests in progress.
    pub fn new() -> Self {
        let (sender, results) = mpsc::channel();
        Self {
            agent: Agent::config_builder()
                .timeout_global(Some(REQUEST_TIMEOUT))
                .build()
                .into(),
            sender,
            results,
            statuses: HashMap::new(),
        }
    }

    /// Send a request on its own thread, so a slow server does not delay other buttons.
    ///
    /// # Arguments
    ///
    /// * `key` - Button that was clicked
    /// * `action` - Request to send
    /// * `wake` - Called when the outcome is known
    pub fn run<F>(&mut self, key: ActionKey, action: HttpAction, wake: F)
    where
        F: FnOnce() + Send + 'static,
    {
        // `Agent` and `Sender` are cheap handles, so cloning them does not copy connections.
        let (agent, sender) = (self.agent.clone(), self.sender.clone());
        let thread_key = key.clone();
        let spawned = thread::Builder::new()
            .name("ntfy-action".to_owned())
            .spawn(move || {
                let status = match send(&agent, action) {
                    Ok(()) => ActionStatus::Sent,
                    Err(error) => ActionStatus::Failed(describe(&error)),
                };
                if sender.send((thread_key, status)).is_ok() {
                    wake();
                }
            });
        let status = match spawned {
            Ok(_) => ActionStatus::Sending,
            Err(error) => ActionStatus::Failed(error.to_string()),
        };
        self.statuses.insert(key, status);
    }

    /// Ask the server to remove a message from all other devices.
    ///
    /// The server only passes the request on: its own copy stays until it expires.
    ///
    /// # Arguments
    ///
    /// * `server` - Server to contact, with the token to use
    /// * `message` - Message to remove
    /// * `wake` - Called when the outcome is known
    pub fn delete<F>(&mut self, server: &Server, message: &Message, wake: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let request = HttpAction {
            label: String::new(),
            url: format!(
                "{}/{}/{}",
                server.address,
                message.topic,
                message.sequence()
            ),
            method: "DELETE".to_owned(),
            headers: server
                .authorization()
                .map(|value| ("Authorization".to_owned(), value))
                .into_iter()
                .collect(),
            body: String::new(),
        };
        self.run((message.id.clone(), RequestButton::Trash), request, wake);
    }

    /// Why a recent deletion did not reach the server, if one failed.
    pub fn failed_deletion(&self) -> Option<&str> {
        self.statuses
            .iter()
            .find_map(|((_, button), status)| match (button, status) {
                (RequestButton::Trash, ActionStatus::Failed(reason)) => Some(reason.as_str()),
                _ => None,
            })
    }

    /// Forget the outcome of earlier deletions, once the user has seen it.
    pub fn forget_deletions(&mut self) {
        self.statuses
            .retain(|(_, button), _| *button != RequestButton::Trash);
    }

    /// Collect finished requests. Call once per frame.
    pub fn poll(&mut self) {
        self.statuses.extend(self.results.try_iter());
    }

    /// Status of a button, or `None` if it was not clicked.
    pub fn status(&self, key: &ActionKey) -> Option<&ActionStatus> {
        self.statuses.get(key)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    use super::*;
    use crate::backend::{
        config::tests::{line, server},
        message::tests::sample,
    };

    /// Accept one request, reply with `status_line`, and return the server's URL and the request.
    fn serve(body: &str, status_line: &'static str) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let expected_end = format!("\r\n\r\n{body}");
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.ends_with(expected_end.as_bytes()) {
                let count = socket.read(&mut buffer).unwrap();
                request.extend(buffer.iter().take(count));
            }
            write!(
                socket,
                "HTTP/1.1 {status_line}\r\nContent-Length: 0\r\n\r\n"
            )
            .unwrap();
            String::from_utf8(request).unwrap()
        });
        (url, server)
    }

    /// Run one action against a local server that replies with `status_line`.
    fn exchange(method: &str, body: &str, status_line: &'static str) -> (String, ActionStatus) {
        let (url, server) = serve(body, status_line);
        let action = HttpAction {
            label: "Yes".to_owned(),
            url: format!("{url}/cron_answer"),
            method: method.to_owned(),
            headers: [("X-Test".to_owned(), "1".to_owned())].into(),
            body: body.to_owned(),
        };
        let key = ("m1".to_owned(), RequestButton::Answer(0));
        let (done, finished) = mpsc::channel();
        let mut runner = ActionRunner::new();

        runner.run(key.clone(), action, move || done.send(()).unwrap());
        assert_eq!(runner.status(&key), Some(&ActionStatus::Sending));
        finished.recv().unwrap();
        runner.poll();

        (server.join().unwrap(), runner.status(&key).unwrap().clone())
    }

    /// Delete a message on a local server that replies with `status_line`.
    fn delete(message: &Message, status_line: &'static str) -> (String, ActionRunner) {
        let (url, request) = serve("", status_line);
        let server = server(&url, &[line("cron")], "tk_test");
        let (done, finished) = mpsc::channel();
        let mut runner = ActionRunner::new();

        runner.delete(&server, message, move || done.send(()).unwrap());
        finished.recv().unwrap();
        runner.poll();

        (request.join().unwrap(), runner)
    }

    #[test]
    fn deletes_a_message_with_the_token() {
        let (request, runner) = delete(&sample("m1", 1, 3), "200 OK");

        assert!(request.starts_with("DELETE /cron/m1 "));
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer tk_test")
        );
        assert_eq!(runner.failed_deletion(), None);
    }

    #[test]
    fn deletes_all_updates_of_a_message() {
        let update = Message {
            sequence_id: Some("backup".to_owned()),
            ..sample("m2", 1, 3)
        };

        assert!(
            delete(&update, "200 OK")
                .0
                .starts_with("DELETE /cron/backup ")
        );
    }

    #[test]
    fn reports_a_refused_deletion_until_it_is_forgotten() {
        let (_, mut runner) = delete(&sample("m1", 1, 3), "403 Forbidden");
        assert!(runner.failed_deletion().unwrap().contains("access denied"));

        runner.forget_deletions();

        assert_eq!(runner.failed_deletion(), None);
    }

    #[test]
    fn posts_the_answer_with_its_headers() {
        let (request, status) = exchange("POST", "yes:abcd", "200 OK");

        assert_eq!(status, ActionStatus::Sent);
        assert!(request.starts_with("POST /cron_answer "));
        assert!(request.to_lowercase().contains("x-test: 1"));
        assert!(request.ends_with("yes:abcd"));
    }

    #[test]
    fn supports_requests_without_a_body() {
        let (request, status) = exchange("GET", "", "200 OK");

        assert_eq!(status, ActionStatus::Sent);
        assert!(request.starts_with("GET /cron_answer "));
    }

    #[test]
    fn reports_server_errors() {
        let (_, status) = exchange("POST", "yes", "403 Forbidden");

        assert!(matches!(status, ActionStatus::Failed(reason) if reason.contains("403")));
    }
}
