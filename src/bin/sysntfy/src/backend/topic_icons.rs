//! The pictures of topics, which only our own server has.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Instant,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use ureq::{Agent, AsSendBody, http::Request};

use super::{
    actions::{REQUEST_TIMEOUT, describe},
    config::{Server, TopicId},
    images::{self, ImageError},
    message::is_web_url,
};

/// The picture of a topic, as the server describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopicIcon {
    /// Name of the topic.
    pub topic: String,
    /// Address of the picture. It changes whenever the picture does.
    pub url: String,
}

/// Addresses of the pictures on a server, by topic.
pub type IconUrls = BTreeMap<String, String>;

/// Something that a server said about its pictures.
#[derive(Debug, PartialEq, Eq)]
pub enum IconReport {
    /// All pictures, or `None` if the server has no pictures of topics.
    List(Option<IconUrls>),
    /// A topic has another picture now, or none anymore.
    Changed(TopicId, Option<String>),
    /// The picture of a topic could not be changed, for this reason.
    Failed(TopicId, String),
}

#[derive(Debug, Error)]
enum IconError {
    #[error("{}", describe(.0))]
    Http(#[from] ureq::Error),
    #[error("unexpected response: {0}")]
    Unexpected(#[from] serde_json::Error),
    #[error("cannot read the file: {0}")]
    File(#[from] io::Error),
    #[error(transparent)]
    Picture(#[from] ImageError),
}

/// Asks servers for the pictures of their topics, and changes them, with a thread for each request.
pub struct IconClient {
    agent: Agent,
    /// Each report comes with the address of its server, and with the time of the request.
    sender: Sender<(String, Instant, IconReport)>,
    reports: Receiver<(String, Instant, IconReport)>,
    changing: BTreeSet<TopicId>,
    /// When the last change of a picture was done, by the address of the server.
    changed: HashMap<String, Instant>,
}

/// Send a request, and return the body of the response.
fn send<B>(
    agent: &Agent,
    server: &Server,
    method: &str,
    topic: Option<&str>,
    body: B,
) -> Result<Vec<u8>, ureq::Error>
where
    B: AsSendBody,
{
    let mut url = format!("{}/v1/icons", server.address);
    if let Some(topic) = topic {
        url = format!("{url}/{topic}");
    }
    let mut request = Request::builder().method(method).uri(url);
    if let Some(authorization) = server.authorization() {
        request = request.header("Authorization", authorization);
    }
    let mut request = agent.configure_request(request.body(body)?);
    if topic.is_some() {
        // A redirect would turn the change into a GET, whose answer is about something else.
        request = request.max_redirects(0);
    }
    let mut response = agent.run(request.build())?;
    if response.status().is_redirection() {
        return Err(ureq::Error::RedirectFailed);
    }
    response.body_mut().read_to_vec()
}

fn list(agent: &Agent, server: &Server) -> Result<Option<IconUrls>, IconError> {
    let body = match send(agent, server, "GET", None, ()) {
        // This is what other servers say, such as ntfy.sh.
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        result => result?,
    };
    let icons = serde_json::from_slice::<Vec<TopicIcon>>(&body)?;
    let icons = icons.into_iter().filter(|icon| is_web_url(&icon.url));
    Ok(Some(icons.map(|icon| (icon.topic, icon.url)).collect()))
}

/// Set the picture of a topic to a file, or delete it if there is none. Returns its new address.
fn change(
    agent: &Agent,
    server: &Server,
    topic: &str,
    file: Option<&Path>,
) -> Result<Option<String>, IconError> {
    let Some(file) = file else {
        return match send(agent, server, "DELETE", Some(topic), ()) {
            // It may have been deleted in the meantime.
            Ok(_) | Err(ureq::Error::StatusCode(404)) => Ok(None),
            Err(error) => Err(error.into()),
        };
    };
    let picture = images::topic_picture(&fs::read(file)?)?;
    let body = send(agent, server, "PUT", Some(topic), picture.as_slice())?;
    let icon = serde_json::from_slice::<TopicIcon>(&body)?;
    Ok(Some(icon.url).filter(|url| is_web_url(url)))
}

impl IconClient {
    /// Create a client that does nothing yet.
    pub fn new() -> Self {
        let (sender, reports) = mpsc::channel();
        Self {
            agent: Agent::config_builder()
                .timeout_global(Some(REQUEST_TIMEOUT))
                .build()
                .into(),
            sender,
            reports,
            changing: BTreeSet::new(),
            changed: HashMap::new(),
        }
    }

    /// Do something on a thread of its own, and then report what the server said, if anything.
    fn start<W, F>(&self, server: &Server, work: W, wake: F) -> io::Result<()>
    where
        W: FnOnce(&Agent, &Server) -> Option<IconReport> + Send + 'static,
        F: FnOnce() + Send + 'static,
    {
        let (agent, sender, server) = (self.agent.clone(), self.sender.clone(), server.clone());
        let start = Instant::now();
        thread::Builder::new()
            .name("topic-icons".to_owned())
            .spawn(move || {
                if let Some(report) = work(&agent, &server)
                    && sender.send((server.address, start, report)).is_ok()
                {
                    wake();
                }
            })?;
        Ok(())
    }

    /// Ask a server for all its pictures. Without an answer, there is no report.
    ///
    /// # Arguments
    ///
    /// * `server` - The server
    /// * `wake` - Called when there is a report
    pub fn list<F>(&self, server: &Server, wake: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let work = |agent: &Agent, server: &Server| {
            list(agent, server)
                .inspect_err(|error| tracing::info!("no list of topic icons: {error}"))
                .ok()
                .map(IconReport::List)
        };
        if let Err(error) = self.start(server, work, wake) {
            tracing::error!("cannot ask for topic icons: {error}");
        }
    }

    /// Change the picture of a topic for everyone who uses its server.
    ///
    /// # Arguments
    ///
    /// * `server` - The server, with the token to use
    /// * `topic` - The topic
    /// * `file` - Any picture, or `None` to delete the one that the topic has
    /// * `wake` - Called when there is a report
    pub fn change<F>(&mut self, server: &Server, topic: TopicId, file: Option<PathBuf>, wake: F)
    where
        F: FnOnce() + Send + 'static,
    {
        self.changing.insert(topic.clone());
        let changed = topic.clone();
        let work = move |agent: &Agent, server: &Server| {
            Some(
                match change(agent, server, &changed.name, file.as_deref()) {
                    Ok(url) => IconReport::Changed(changed, url),
                    Err(error) => IconReport::Failed(changed, error.to_string()),
                },
            )
        };
        if let Err(error) = self.start(server, work, wake) {
            let report = IconReport::Failed(topic, error.to_string());
            // This cannot fail, because the receiver is here too.
            let _ = self
                .sender
                .send((server.address.clone(), Instant::now(), report));
        }
    }

    /// Whether the picture of a topic is being changed right now.
    pub fn is_changing(&self, topic: &TopicId) -> bool {
        self.changing.contains(topic)
    }

    /// Collect the next report, with the address of its server.
    ///
    /// This leaves out a list that was requested before the last change, which may not be in it.
    pub fn next_report(&mut self) -> Option<(String, IconReport)> {
        loop {
            let (address, start, report) = self.reports.try_recv().ok()?;
            match &report {
                IconReport::Changed(topic, _) => {
                    self.changing.remove(topic);
                    self.changed.insert(address.clone(), Instant::now());
                }
                IconReport::Failed(topic, _) => {
                    self.changing.remove(topic);
                }
                IconReport::List(_) => {
                    if self.changed.get(&address).is_some_and(|it| start < *it) {
                        continue;
                    }
                }
            }
            return Some((address, report));
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::{
        env,
        io::{BufRead, BufReader, Read, Write},
        net::{TcpListener, TcpStream},
        process,
        thread::JoinHandle,
    };

    use super::*;
    use crate::backend::{
        config::tests::{line, server},
        images::tests::png,
    };

    /// The head and the body of a request.
    type Received = (String, Vec<u8>);

    /// Start a server that gives each request the next of these replies: a status and a body.
    ///
    /// Returns its address, and a thread that ends with the requests.
    pub fn serve(
        replies: &'static [(&'static str, &'static str)],
    ) -> (String, JoinHandle<Vec<Received>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let answer = move |(status, reply): &(&str, &str)| {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                reader.read_line(&mut head).unwrap();
            }
            head.make_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .map_or(0, |length| length.parse().unwrap());
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let length = reply.len();
            write!(
                socket,
                "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n{reply}"
            )
            .unwrap();
            (head, body)
        };
        (
            address,
            thread::spawn(move || replies.iter().map(answer).collect()),
        )
    }

    /// Ask a local server that gives this reply for its pictures.
    fn ask(
        replies: &'static [(&'static str, &'static str)],
    ) -> Result<Option<IconUrls>, IconError> {
        let (address, requests) = serve(replies);
        let server = server(&address, &[line("cron")], "tk_test");
        let icons = list(&IconClient::new().agent, &server);
        let (head, _) = requests.join().unwrap().remove(0);
        assert!(head.starts_with("get /v1/icons http"));
        assert!(head.contains("authorization: bearer tk_test"));
        icons
    }

    #[test]
    fn only_web_addresses_are_listed() {
        let icons = ask(&[(
            "200 OK",
            r#"[{"topic":"cron","url":"https://example.com/icons/cron.png?v=1"},
                {"topic":"odd","url":"file:///etc/passwd"}]"#,
        )]);

        let expected = [("cron", "https://example.com/icons/cron.png?v=1")]
            .map(|(topic, url)| (topic.to_owned(), url.to_owned()));
        assert_eq!(icons.unwrap(), Some(expected.into()));
    }

    #[test]
    fn missing_page_means_no_pictures_but_errors_do_not() {
        assert_eq!(ask(&[("404 Not Found", "")]).unwrap(), None);
        assert!(ask(&[("502 Bad Gateway", "")]).is_err());
        assert!(ask(&[("200 OK", "<html>")]).is_err());
    }

    #[test]
    fn picture_is_converted_before_it_is_sent() {
        let file = env::temp_dir().join(format!("sysntfy-topic-icon-{}", process::id()));
        fs::write(&file, png(1000, 600)).unwrap();
        let (address, requests) = serve(&[
            (
                "200 OK",
                r#"{"topic":"cron","url":"https://example.com/cron.png?v=2"}"#,
            ),
            ("200 OK", r#"{"success":true}"#),
            ("404 Not Found", ""),
        ]);
        let server = server(&address, &[line("cron")], "tk_test");
        let agent = IconClient::new().agent;

        let new = change(&agent, &server, "cron", Some(&file)).unwrap();
        fs::remove_file(file).unwrap();
        assert_eq!(new.as_deref(), Some("https://example.com/cron.png?v=2"));
        // The second time, there is nothing to delete anymore.
        for _ in 0..2 {
            assert_eq!(change(&agent, &server, "cron", None).unwrap(), None);
        }

        let requests = requests.join().unwrap();
        let (heads, bodies): (Vec<_>, Vec<_>) = requests.into_iter().unzip();
        let methods = heads.iter().map(|head| head.split(' ').next().unwrap());
        assert_eq!(methods.collect::<Vec<_>>(), ["put", "delete", "delete"]);
        assert!(heads.iter().all(|head| {
            head.contains(" /v1/icons/cron http") && head.contains("authorization: bearer tk_test")
        }));
        let picture = image::load_from_memory(bodies.first().unwrap()).unwrap();
        assert_eq!((picture.width(), picture.height()), (480, 480));
    }

    /// As a GET, which a redirect makes of it, a deletion would find nothing to delete.
    #[test]
    fn redirected_change_is_a_failure() {
        let (address, requests) = serve(&[(
            "301 Moved Permanently\r\nLocation: /elsewhere/v1/icons/cron",
            "",
        )]);
        let server = server(&address, &[line("cron")], "");

        let result = change(&IconClient::new().agent, &server, "cron", None);

        assert!(matches!(
            result,
            Err(IconError::Http(ureq::Error::RedirectFailed))
        ));
        assert_eq!(requests.join().unwrap().len(), 1);
    }

    #[test]
    fn list_from_before_a_change_is_left_out() {
        /// Wait for the next request, which is not answered yet.
        fn accept(listener: &TcpListener) -> TcpStream {
            let (socket, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(&socket).lines();
            assert!(lines.any(|line| line.unwrap().is_empty()));
            socket
        }
        fn answer(mut socket: TcpStream, body: &str) {
            let length = body.len();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n{body}"
            )
            .unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = server(&address, &[line("cron")], "");
        let topic = TopicId {
            server: server.id.clone(),
            name: "cron".to_owned(),
        };
        let (done, finished) = mpsc::channel();
        let wake = || {
            let done = done.clone();
            move || done.send(()).unwrap()
        };
        let list = r#"[{"topic":"cron","url":"https://example.com/cron.png"}]"#;
        let mut client = IconClient::new();

        client.list(&server, wake());
        let early = accept(&listener);
        client.change(&server, topic.clone(), None, wake());
        answer(accept(&listener), "{}");
        finished.recv().unwrap();
        let change = (address, IconReport::Changed(topic, None));
        assert_eq!(client.next_report(), Some(change));
        answer(early, list);
        finished.recv().unwrap();
        assert_eq!(client.next_report(), None);

        client.list(&server, wake());
        answer(accept(&listener), list);
        finished.recv().unwrap();
        assert!(matches!(
            client.next_report(),
            Some((_, IconReport::List(Some(_))))
        ));
    }

    #[test]
    fn failures_are_explained() {
        let file = env::temp_dir().join(format!("sysntfy-no-topic-icon-{}", process::id()));
        fs::write(&file, "text").unwrap();
        // A file that is not a picture is never sent, so there is only one request.
        let (address, requests) = serve(&[("403 Forbidden", "")]);
        let server = server(&address, &[line("cron")], "");
        let topic = TopicId {
            server: server.id.clone(),
            name: "cron".to_owned(),
        };
        let (done, finished) = mpsc::channel();
        let mut client = IconClient::new();
        let mut fail = |file| {
            let done = done.clone();
            client.change(&server, topic.clone(), file, move || done.send(()).unwrap());
            assert!(client.is_changing(&topic));
            finished.recv().unwrap();
            let report = client.next_report().unwrap();
            assert!(!client.is_changing(&topic));
            let (address, IconReport::Failed(failed, reason)) = report else {
                panic!("not refused: {report:?}");
            };
            assert_eq!((&address, &failed), (&server.address, &topic));
            reason
        };

        assert!(fail(Some(file.clone())).contains("cannot decode the image"));
        fs::remove_file(&file).unwrap();
        assert!(fail(Some(file)).contains("cannot read the file"));
        assert!(fail(None).contains("access denied"));
        assert_eq!(requests.join().unwrap().len(), 1);
    }
}
