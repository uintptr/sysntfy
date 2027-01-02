//! What the server responds to each request. Most of it is the same as in ntfy:
//! <https://docs.ntfy.sh/publish/> and <https://docs.ntfy.sh/subscribe/api/>.

use std::{sync::Arc, time::Instant};

use build_info::VERSION;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;

use crate::{
    config::Feed,
    devices::{Devices, Registration},
    documentation::Documentation,
    error::{self, Refusal, RequestError},
    event::{ID_LENGTH, Kind, is_name, now, to_line},
    hub::{Filter, Hub, Interest, Subscription, Topics},
    icons::{self, Icons},
    publish::{self, MESSAGE_LIMIT, parse_priority},
    question::Answer,
    request::Request,
    store::{Scheduled, Since},
    times::{self, Period},
    web,
    welcome::{self, Status},
};

/// Most topics in one connection.
const TOPIC_LIMIT: usize = 150;
/// Longest registration of a phone.
const REGISTRATION_LIMIT: usize = 32 * 1024;
/// Longest body of other requests. Each one has a lower limit of its own.
const BODY_LIMIT: usize = 64 * 1024;
/// Topics with this name could not be reached.
const RESERVED_TOPIC: &str = "v1";

const HTML: &str = "text/html; charset=utf-8";

/// A response.
pub enum Reply {
    /// JSON with an HTTP status.
    Json(u16, String),
    /// One line of JSON for each event.
    Lines(String),
    /// Text for a person.
    Text(String),
    /// A file, after its media type.
    File(&'static str, Vec<u8>),
    /// Events as they happen.
    Stream(Stream),
}

/// Events for a client that listens.
pub struct Stream {
    /// The events.
    pub subscription: Subscription,
    /// Names of the topics, with commas. It is empty for all.
    pub topics: String,
    /// Whether the client asked for old events, even if there are none.
    pub has_old: bool,
}

/// Everything that requests need.
pub struct Api {
    hub: Arc<Hub>,
    /// The phones, if this server can send to them.
    devices: Option<Arc<Devices>>,
    /// The pictures of topics, if there is a folder for them.
    icons: Option<Icons>,
    documentation: Documentation,
    feed: Feed,
    started: Instant,
}

impl From<Refusal> for Reply {
    fn from(refusal: Refusal) -> Self {
        // There is nothing in a refusal that cannot be JSON.
        let body = serde_json::to_string(&refusal).unwrap_or_default();
        Self::Json(refusal.status, body + "\n")
    }
}

impl From<RequestError> for Reply {
    fn from(error: RequestError) -> Self {
        match error {
            RequestError::Refused(refusal) => {
                tracing::debug!(%refusal, "refused a request");
                refusal.into()
            }
            error => {
                tracing::error!(%error, "a request failed");
                if matches!(error, RequestError::Icons(_)) {
                    error::ICONS_FAILED.into()
                } else {
                    error::INTERNAL.into()
                }
            }
        }
    }
}

fn json<T>(value: &T) -> Result<Reply, RequestError>
where
    T: Serialize,
{
    Ok(Reply::Json(200, to_line(value)?))
}

/// How much of the body of a request to keep, which is more than the request may have.
///
/// # Arguments
///
/// * `request` - The request, without its body
pub fn body_limit(request: &Request) -> usize {
    if request.method == "PUT" && request.path.starts_with("/v1/icons/") {
        icons::SIZE_LIMIT + 1
    } else {
        BODY_LIMIT
    }
}

fn parse_body<T>(request: &Request, limit: usize) -> Result<T, Refusal>
where
    T: DeserializeOwned,
{
    if request.body.len() > limit {
        return Err(error::JSON_TOO_LARGE);
    }
    serde_json::from_slice(&request.body).map_err(|_| error::JSON_INVALID)
}

/// Check the name of a topic from an address.
fn topic(name: &str) -> Result<&str, Refusal> {
    match name {
        RESERVED_TOPIC => Err(error::TOPIC_DISALLOWED),
        name if is_name(name) => Ok(name),
        _ => Err(error::NOT_FOUND),
    }
}

/// Check a sequence ID from an address.
fn sequence(name: &str) -> Result<&str, Refusal> {
    is_name(name).then_some(name).ok_or(error::NOT_FOUND)
}

fn topics(names: &str) -> Result<Vec<String>, Refusal> {
    let mut topics: Vec<String> = Vec::new();
    for name in names.split(',') {
        let name = topic(name)?;
        // Otherwise, the old events of a topic that is there twice would also come twice.
        if !topics.iter().any(|known| known == name) {
            topics.push(name.to_owned());
        }
    }
    if topics.len() > TOPIC_LIMIT {
        return Err(error::TOO_MANY_TOPICS);
    }
    Ok(topics)
}

fn since(request: &Request, is_poll: bool) -> Result<Option<Since>, Refusal> {
    let Some(since) = request.parameter(&["x-since", "since", "si"]) else {
        return Ok(is_poll.then_some(Since::All));
    };
    let is_id = since.len() == ID_LENGTH && since.bytes().all(|byte| byte.is_ascii_alphanumeric());
    match since.as_str() {
        "all" => Ok(Some(Since::All)),
        "latest" => Ok(Some(Since::Latest)),
        "none" => Ok(None),
        _ if is_id => Ok(Some(Since::Message(since))),
        _ => since
            .parse()
            .ok()
            .or_else(|| now().checked_sub(times::duration(&since)?))
            .map(|time| Some(Since::Time(time)))
            .ok_or(error::SINCE_INVALID),
    }
}

fn filter(request: &Request) -> Result<Filter, Refusal> {
    Ok(Filter {
        id: request.parameter(&["x-id", "id"]),
        message: request.parameter(&["x-message", "message", "m"]),
        title: request.parameter(&["x-title", "title", "t"]),
        priorities: request
            .list(&["x-priority", "priority", "prio", "p"])
            .iter()
            .map(parse_priority)
            .collect::<Result<_, _>>()?,
        tags: request.list(&["x-tags", "tags", "tag", "ta"]),
    })
}

/// Get the time that the chart of the start page shows, such as "36h" or "7 days".
///
/// Older messages than `keep` are not there anymore, which would look as if there had been none.
fn period(request: &Request, keep: i64) -> Period {
    // The unit can be on its own, since the form has a field for it.
    let [last, unit] = ["last", "unit"].map(|name| request.parameter(&[name]).unwrap_or_default());
    let length = times::duration(format!("{last} {unit}")).filter(|seconds| *seconds > 0);
    Period::new(length.unwrap_or(86_400).min(keep))
}

impl Api {
    /// Prepare to respond to requests.
    ///
    /// # Arguments
    ///
    /// * `hub` - Where everything happens
    /// * `devices` - The phones, if this server can send to them
    /// * `icons` - The pictures of topics, if there is a folder for them
    /// * `documentation` - What this describes to people and programs
    /// * `feed` - Whether everyone can see all messages
    pub fn new<H>(
        hub: H,
        devices: Option<Arc<Devices>>,
        icons: Option<Icons>,
        documentation: Documentation,
        feed: Feed,
    ) -> Self
    where
        H: Into<Arc<Hub>>,
    {
        Self {
            hub: hub.into(),
            devices,
            icons,
            documentation,
            feed,
            started: Instant::now(),
        }
    }

    fn devices(&self) -> Result<&Devices, Refusal> {
        self.devices.as_deref().ok_or(error::NOT_FOUND)
    }

    fn icons(&self) -> Result<&Icons, Refusal> {
        self.icons.as_ref().ok_or(error::NOT_FOUND)
    }

    /// The start page for browsers. Other programs only get the version.
    fn start_page(&self, request: &Request) -> Result<Reply, RequestError> {
        if !request
            .header("Accept")
            .is_some_and(|types| types.contains("text/html"))
        {
            return Ok(Reply::Text(format!("sysntfy {VERSION}\n")));
        }
        let period = period(request, self.hub.keep());
        let (messages, listeners) = self.hub.statistics(period)?;
        let page = welcome::render(&Status {
            messages,
            period,
            listeners,
            phones: self
                .devices
                .as_ref()
                .map(|devices| devices.count())
                .transpose()?,
            uptime: self.started.elapsed(),
            keep: self.hub.keep(),
            feed: self.feed,
            // Without the feed, nobody can find out which topics there are.
            topics: match self.feed {
                Feed::On => self.hub.topics()?,
                Feed::Off => Vec::new(),
            },
        });
        Ok(Reply::File(HTML, page.into()))
    }

    fn publish(
        &self,
        request: &Request,
        name: &str,
        sequence: Option<&str>,
    ) -> Result<Reply, RequestError> {
        let mut draft = publish::draft(request, topic(name)?, sequence, self.hub.keep())?;
        if let Some(icons) = self
            .icons
            .as_ref()
            .filter(|_| draft.message.icon.is_empty())
        {
            draft.message.icon = icons.url(name).unwrap_or_default();
        }
        json(&*self.hub.publish(draft)?)
    }

    fn remove(&self, kind: Kind, name: &str, id: &str) -> Result<Reply, RequestError> {
        json(&*self.hub.remove(kind, topic(name)?, sequence(id)?)?)
    }

    fn listen(&self, request: &Request, names: &str) -> Result<Reply, RequestError> {
        let is_poll = request.switch(&["x-poll", "poll", "po"]) == Some(true);
        let is_scheduled = request.switch(&["x-scheduled", "scheduled", "sched"]) == Some(true);
        let interest = Interest {
            topics: Topics::Named(topics(names)?),
            since: since(request, is_poll)?,
            scheduled: if is_scheduled {
                Scheduled::Include
            } else {
                Scheduled::Exclude
            },
            filter: filter(request)?,
        };
        if is_poll {
            return Ok(Reply::Lines(self.hub.old(&interest)?));
        }
        Ok(Reply::Stream(Stream {
            has_old: interest.since.is_some(),
            subscription: self.hub.listen(interest)?,
            topics: names.to_owned(),
        }))
    }

    /// The last messages of all topics, and then all new ones.
    fn feed(&self) -> Result<Reply, RequestError> {
        if self.feed == Feed::Off {
            return Err(error::NOT_FOUND.into());
        }
        let interest = Interest {
            topics: Topics::All,
            since: Some(Since::All),
            scheduled: Scheduled::Exclude,
            filter: Filter::default(),
        };
        Ok(Reply::Stream(Stream {
            subscription: self.hub.listen(interest)?,
            topics: String::new(),
            has_old: true,
        }))
    }

    fn route(&self, mut request: Request) -> Result<Reply, RequestError> {
        let path = request.path.clone();
        let parts: Vec<&str> = path.strip_prefix('/').unwrap_or("").split('/').collect();
        // Like `match` in Python, this compares the values and gives names to some of them.
        match (request.method.as_str(), parts.as_slice()) {
            ("GET" | "HEAD", [""]) => self.start_page(&request),
            ("GET" | "HEAD", ["documentation"]) => {
                Ok(Reply::File(HTML, self.documentation.page().into()))
            }
            ("GET" | "HEAD", ["openapi.json"]) => {
                Ok(Reply::Json(200, self.documentation.openapi().to_owned()))
            }
            ("GET" | "HEAD", ["v1", "health"]) => json(&json!({"healthy": true})),
            ("GET", ["v1", "feed"]) => self.feed(),
            ("POST", ["v1", "devices"]) => {
                let devices = self.devices()?;
                let registration: Registration =
                    parse_body(&request, REGISTRATION_LIMIT).map_err(|_| error::DEVICE_INVALID)?;
                let id = devices.register(&registration)?;
                json(&json!({"success": true, "id": id, "rejected": []}))
            }
            ("DELETE", ["v1", "devices", id]) => {
                self.devices()?.remove(id)?;
                json(&json!({"success": true}))
            }
            ("GET", ["v1", "icons"]) => json(&self.icons()?.list()?),
            ("PUT", ["v1", "icons", name]) => {
                json(&self.icons()?.set(topic(name)?, &request.body)?)
            }
            ("DELETE", ["v1", "icons", name]) => {
                self.icons()?.delete(topic(name)?)?;
                json(&json!({"success": true}))
            }
            ("POST" | "PUT", [""]) => {
                let topic = publish::unpack_json(&mut request)?;
                self.publish(&request, &topic, None)
            }
            ("GET", [names, "json"]) => self.listen(&request, names),
            ("POST" | "PUT", [name]) | ("GET", [name, "publish" | "send" | "trigger"]) => {
                self.publish(&request, name, None)
            }
            // After those above, which are about a topic that is called "icons".
            ("GET" | "HEAD", ["icons", name]) => {
                let (media_type, picture) = self.icons()?.read(name)?;
                Ok(Reply::File(media_type, picture))
            }
            ("GET" | "HEAD", ["web", name]) => {
                let (media_type, content) = web::file(name).ok_or(error::NOT_FOUND)?;
                Ok(Reply::File(media_type, content.to_vec()))
            }
            ("POST" | "PUT", [name, id]) => self.publish(&request, name, Some(sequence(id)?)),
            ("DELETE", [name, id]) | ("GET", [name, id, "delete"]) => {
                self.remove(Kind::MessageDelete, name, id)
            }
            ("GET" | "PUT", [name, id, "read" | "clear"]) => {
                self.remove(Kind::MessageClear, name, id)
            }
            ("POST", [name, id, "answer"]) => {
                let answer: Answer = parse_body(&request, MESSAGE_LIMIT)?;
                json(&*self.hub.answer(topic(name)?, sequence(id)?, &answer)?)
            }
            _ => Err(error::NOT_FOUND.into()),
        }
    }

    /// Do what a request wants.
    ///
    /// # Arguments
    ///
    /// * `request` - The request
    ///
    /// # Returns
    ///
    /// The response, also if it did not work
    pub fn reply(&self, request: Request) -> Reply {
        self.route(request).unwrap_or_else(Reply::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hub::Outlets,
        icons::tests::{Folder, picture},
        store::Store,
    };
    use image::ImageFormat;
    use serde_json::Value;

    fn api() -> Api {
        api_with(Feed::Off)
    }

    fn api_with(feed: Feed) -> Api {
        let hub = Hub::new(Store::in_memory(), 1000, Outlets::default()).unwrap();
        let documentation = Documentation::new("").unwrap();
        Api::new(
            hub,
            Some(Arc::new(Devices::in_memory())),
            None,
            documentation,
            feed,
        )
    }

    /// Send a request, and get the HTTP status and the lines of the response.
    fn send<B>(api: &Api, method: &str, target: &str, body: B) -> (u16, Vec<Value>)
    where
        B: Into<Vec<u8>>,
    {
        let mut request = Request::new(method, target, Vec::new());
        request.body = body.into();
        let (status, body) = match api.reply(request) {
            Reply::Json(status, body) => (status, body),
            Reply::Lines(body) => (200, body),
            Reply::Text(_) | Reply::File(..) | Reply::Stream(_) => panic!("unexpected reply"),
        };
        let lines = body.lines().map(|line| serde_json::from_str(line).unwrap());
        (status, lines.collect())
    }

    fn events(api: &Api, target: &str) -> Vec<String> {
        let (status, lines) = send(api, "GET", target, "");
        assert_eq!(status, 200);
        lines
            .iter()
            .map(|event| {
                let text = event.get("message").and_then(Value::as_str);
                let kind = event["event"].as_str().unwrap();
                format!("{kind} {}", text.unwrap_or_default())
            })
            .collect()
    }

    fn code(api: &Api, method: &str, target: &str, body: &str) -> u64 {
        let (status, lines) = send(api, method, target, body);
        let error = lines.first().unwrap();
        assert_eq!(error["http"], status);
        error["code"].as_u64().unwrap()
    }

    #[test]
    fn messages_can_be_published_in_many_ways() {
        let api = api();
        for (method, target, body) in [
            ("POST", "/cron", "1"),
            ("PUT", "/cron", "2"),
            ("POST", "/", r#"{"topic": "cron", "message": "3"}"#),
            ("GET", "/cron/trigger?m=4", ""),
            ("POST", "/cron/s1", "5"),
        ] {
            assert_eq!(send(&api, method, target, body).0, 200, "{target}");
        }

        let (_, lines) = send(&api, "GET", "/cron/json?poll=1", "");

        let texts: Vec<&Value> = lines.iter().map(|event| &event["message"]).collect();
        assert_eq!(texts, ["1", "2", "3", "4", "5"]);
        assert_eq!(lines.last().unwrap()["sequence_id"], "s1");
        assert_eq!(lines.first().unwrap().get("sequence_id"), None);
    }

    #[test]
    fn messages_can_be_deleted_and_read() {
        let api = api();
        for (method, target) in [
            ("DELETE", "/cron/a"),
            ("GET", "/cron/a/delete"),
            ("PUT", "/cron/a/clear"),
            ("GET", "/cron/a/read"),
        ] {
            let (status, lines) = send(&api, method, target, "");
            assert_eq!(status, 200);
            assert_eq!(lines.first().unwrap()["sequence_id"], "a");
        }

        assert_eq!(
            events(&api, "/cron/json?poll=1"),
            [
                "message_delete ",
                "message_delete ",
                "message_clear ",
                "message_clear "
            ]
        );
    }

    #[test]
    fn old_events_can_be_chosen() {
        let api = api();
        let (_, lines) = send(&api, "POST", "/a", "1");
        let id = lines.first().unwrap()["id"].as_str().unwrap().to_owned();
        send(&api, "POST", "/b", "2");
        send(&api, "POST", "/a?delay=1h&prio=5", "3");

        for (target, expected) in [
            ("/a,b,a/json?poll=1", vec!["message 1", "message 2"]),
            (
                "/a%2Cb/json?poll=1&since=10m",
                vec!["message 1", "message 2"],
            ),
            ("/a/json?poll=1&since=none", vec![]),
            (
                "/a,b/json?poll=1&since=latest",
                vec!["message 1", "message 2"],
            ),
            ("/a/json?poll=1&since=9999999999", vec![]),
            ("/a/json?poll=1&sched=1", vec!["message 1", "message 3"]),
            ("/a/json?poll=1&sched=1&prio=max", vec!["message 3"]),
            (&format!("/a/json?poll=1&id={id}"), vec!["message 1"]),
            (&format!("/a/json?poll=1&since={id}"), vec![]),
        ] {
            assert_eq!(events(&api, target), expected, "{target}");
        }
    }

    #[test]
    fn questions_can_be_answered() {
        let api = api();
        let question = r#"{"topic": "cron", "message": "Install?",
            "actions": [{"action": "question", "choices": ["Yes", "No"]}]}"#;
        let (_, lines) = send(&api, "POST", "/", question);
        let id = lines.first().unwrap()["id"].as_str().unwrap();
        let address = format!("/cron/{id}/answer");

        assert_eq!(code(&api, "POST", &address, r#"{"choices": ["?"]}"#), 40091);
        assert_eq!(code(&api, "POST", &address, "Yes"), 40024);
        let (status, lines) = send(&api, "POST", &address, r#"{"choices": ["Yes"]}"#);
        assert_eq!(status, 200);
        assert_eq!(lines.first().unwrap()["message"], "Yes");
        assert_eq!(
            code(&api, "POST", &address, r#"{"choices": ["No"]}"#),
            40990
        );
    }

    #[test]
    fn phones_can_register() {
        let api = api();
        let phone = r#"{"fid": "ab", "platform": "apns", "version": "1", "delivery": "device",
            "topics": [{"topic": "cron"}]}"#;

        let (status, lines) = send(&api, "POST", "/v1/devices", phone);

        let id = lines.first().unwrap()["id"].as_str().unwrap();
        assert_eq!(status, 200);
        let address = format!("/v1/devices/{id}");
        assert_eq!(send(&api, "DELETE", &address, "").0, 200);
        assert_eq!(code(&api, "POST", "/v1/devices", "{}"), 40401);
        assert_eq!(code(&api, "POST", "/v1/devices", "x"), 40072);
        let without_phones = Api {
            devices: None,
            ..api
        };
        assert_eq!(code(&without_phones, "POST", "/v1/devices", phone), 40401);
    }

    #[test]
    fn topics_can_have_a_picture() {
        let folder = Folder::new("api");
        let api = Api {
            icons: Some(folder.icons()),
            ..api()
        };
        let png = picture(ImageFormat::Png, 1, 1);
        let icon = |target: &str, body: &str| {
            let (_, lines) = send(&api, "POST", target, body);
            lines.first().unwrap().get("icon").cloned()
        };
        assert_eq!(icon("/cron", "1"), None);

        let (status, set) = send(&api, "PUT", "/v1/icons/cron", png.as_slice());

        assert_eq!(status, 200);
        let set = set.first().unwrap();
        assert_eq!(set["topic"], "cron");
        assert_eq!(icon("/cron", "2").as_ref(), Some(&set["url"]));
        let json = r#"{"topic": "cron", "message": "3"}"#;
        assert_eq!(icon("/", json).as_ref(), Some(&set["url"]));
        assert_eq!(
            icon("/cron?icon=https://a.com/b.png", "").unwrap(),
            "https://a.com/b.png"
        );
        assert_eq!(icon("/builds", "4"), None);
        let (_, list) = send(&api, "GET", "/v1/icons", "");
        assert_eq!(list.first().unwrap(), &json!([set]));
        let request = Request::new("GET", "/icons/cron.png?v=1", Vec::new());
        let Reply::File(media_type, file) = api.reply(request) else {
            panic!("not a file");
        };
        assert_eq!((media_type, file), ("image/png", png));
        // These are about a topic that is called "icons".
        assert_eq!(send(&api, "GET", "/icons/trigger", "").0, 200);
        assert_eq!(events(&api, "/icons/json?poll=1"), ["message triggered"]);

        assert_eq!(send(&api, "DELETE", "/v1/icons/cron", "").0, 200);

        assert_eq!(icon("/cron", "5"), None);
        for (method, target, expected) in [
            ("DELETE", "/v1/icons/cron", 40491),
            ("PUT", "/v1/icons/cron", 40092),
            ("PUT", "/v1/icons/v1", 40010),
            ("PUT", "/v1/icons/a.b", 40401),
            ("GET", "/icons/cron.png", 40401),
        ] {
            assert_eq!(code(&api, method, target, ""), expected, "{target}");
        }
    }

    #[test]
    fn the_feed_is_only_there_if_it_is_on() {
        for (feed, is_on) in [(Feed::Off, false), (Feed::On, true)] {
            let api = api_with(feed);
            send(&api, "POST", "/backups", "1");
            let reply = api.reply(Request::new("GET", "/v1/feed", Vec::new()));
            assert_eq!(matches!(reply, Reply::Stream(_)), is_on);

            let accept = ("accept".to_owned(), "text/html".to_owned());
            let Reply::File(_, page) = api.reply(Request::new("GET", "/", vec![accept])) else {
                panic!("no page");
            };
            let page = String::from_utf8(page).unwrap();
            assert_eq!(page.contains("/web/feed.js"), is_on);
            assert_eq!(page.contains("backups"), is_on);
        }
    }

    #[test]
    fn the_chart_shows_the_time_that_was_asked_for() {
        for (target, expected) in [
            ("/", "24 hours"),
            ("/?last=7+days", "7 days"),
            ("/?last=90m", "90 minutes"),
            // This is how the form sends it.
            ("/?last=36&unit=hours", "36 hours"),
            ("/?last=1&unit=days", "24 hours"),
            // Older messages are gone.
            ("/?last=30+days", "10 days"),
            // Nobody gets an error for an address that makes no sense.
            ("/?last=36", "24 hours"),
            ("/?last=-5h", "24 hours"),
            ("/?last=0h", "24 hours"),
            ("/?last=soon", "24 hours"),
        ] {
            let request = Request::new("GET", target, Vec::new());

            assert_eq!(period(&request, 864_000).to_string(), expected, "{target}");
        }
    }

    #[test]
    fn browsers_get_a_page_and_others_the_version() {
        let api = api();
        let get = |headers: Vec<(String, String)>| api.reply(Request::new("GET", "/", headers));
        let accept = |types: &str| vec![("accept".to_owned(), types.to_owned())];

        let Reply::File(media_type, page) = get(accept("text/html,*/*;q=0.8")) else {
            panic!("not a page");
        };

        assert_eq!(media_type, HTML);
        let page = String::from_utf8(page).unwrap();
        assert!(page.contains("<dt>iPhones</dt><dd>0</dd>"), "{page}");
        for headers in [Vec::new(), accept("*/*")] {
            let Reply::Text(text) = get(headers) else {
                panic!("not a text");
            };
            assert_eq!(text, format!("sysntfy {VERSION}\n"));
        }
    }

    #[test]
    fn the_pages_do_not_take_a_topic_away() {
        let api = api();
        let media_type = |target: &str| {
            let request = Request::new("GET", target, Vec::new());
            match api.reply(request) {
                Reply::File(media_type, _) => media_type,
                _ => panic!("not a file"),
            }
        };

        assert_eq!(media_type("/documentation"), HTML);
        assert_eq!(media_type("/web/style.css"), "text/css; charset=utf-8");
        assert_eq!(code(&api, "GET", "/web/other.css", ""), 40401);
        assert_eq!(send(&api, "GET", "/openapi.json", "").0, 200);
        assert_eq!(send(&api, "POST", "/documentation", "1").0, 200);
        assert_eq!(events(&api, "/documentation/json?poll=1"), ["message 1"]);
        assert_eq!(send(&api, "GET", "/web/trigger", "").0, 200);
        assert_eq!(events(&api, "/web/json?poll=1"), ["message triggered"]);
    }

    #[test]
    fn a_folder_that_does_not_work_is_explained() {
        let folder = Folder::new("broken");
        let api = Api {
            icons: Some(folder.icons()),
            ..api()
        };
        std::fs::remove_dir(&folder.0).unwrap();

        assert_eq!(code(&api, "GET", "/v1/icons", ""), 50090);
        // A message is more important than its picture.
        assert_eq!(send(&api, "POST", "/cron", "1").0, 200);
        std::fs::create_dir(&folder.0).unwrap();
    }

    #[test]
    fn wrong_addresses_are_refused() {
        let api = api();
        let many: Vec<String> = (0..151).map(|number| number.to_string()).collect();
        for (method, target, expected) in [
            ("GET", "/cron", 40401),
            ("GET", "/v1/icons", 40401),
            ("PUT", "/v1/icons/cron", 40401),
            ("DELETE", "/v1/icons/cron", 40401),
            ("GET", "/icons/cron.png", 40401),
            ("GET", "/cron/ws", 40401),
            ("PATCH", "/cron", 40401),
            ("POST", "/a.b", 40401),
            ("POST", "/a/b.c", 40401),
            ("DELETE", "/a/b.c", 40401),
            ("POST", "/v1", 40010),
            ("GET", "/a,/json", 40401),
            ("GET", "/a/json?since=yesterday", 40008),
            ("GET", "/a/json?prio=9", 40007),
            ("GET", &format!("/{}/json", many.join(",")), 40061),
        ] {
            assert_eq!(code(&api, method, target, ""), expected, "{target}");
        }
    }
}
