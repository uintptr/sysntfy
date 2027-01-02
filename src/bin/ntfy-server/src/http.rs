//! Receives requests and sends responses.
//!
//! There is one request per connection, which is all that a proxy such as nginx needs. So nothing that
//! a client sends after its request can be mistaken for another one. TLS is up to the proxy.

use std::{
    io::{self, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{Arc, mpsc::RecvTimeoutError},
    thread,
    time::Duration,
};

use httparse::Status;
use reqwest::StatusCode;

use crate::{
    api::{Api, Reply, Stream, body_limit},
    error::{self, Refusal},
    event::{Event, Kind, to_line},
    request::Request,
};

/// How long a client can take for each part of a request, or to take a part of the response.
const TIMEOUT: Duration = Duration::from_secs(10);
/// How often to tell those who listen that the connection still works, as in ntfy.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(45);
/// Longest start of a request, up to the empty line.
const HEAD_LIMIT: usize = 32 * 1024;
const HEADER_LIMIT: usize = 100;
/// How much of a body that is too long is received and ignored, so that the client gets the refusal.
const IGNORE_LIMIT: u64 = 16 * 1024 * 1024;
const JSON_LINES: &str = "application/x-ndjson; charset=utf-8";

/// The start of a request, without its body.
struct Head {
    request: Request,
    /// HTTP/1.0 does not have chunks.
    has_chunks: bool,
    body_length: usize,
}

/// Why there is no request.
enum ReadError {
    Connection(io::Error),
    Refused(Refusal),
}

impl From<io::Error> for ReadError {
    fn from(error: io::Error) -> Self {
        Self::Connection(error)
    }
}

impl From<Refusal> for ReadError {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

/// How long the body is.
fn body_length(request: &Request, lengths: &[&[u8]]) -> Result<usize, Refusal> {
    if request.header("Transfer-Encoding").is_some() {
        return Err(error::LENGTH_REQUIRED);
    }
    match lengths {
        [] => Ok(0),
        // `parse` would also accept a plus sign.
        [length] if length.iter().all(u8::is_ascii_digit) => str::from_utf8(length)
            .ok()
            .and_then(|length| length.parse().ok())
            .ok_or(error::REQUEST_INVALID),
        _ => Err(error::REQUEST_INVALID),
    }
}

/// Parse the start of a request, if it is complete. Also returns how long it is.
fn parse_head(received: &[u8]) -> Result<Option<(Head, usize)>, Refusal> {
    let mut headers = [httparse::EMPTY_HEADER; HEADER_LIMIT];
    let mut parsed = httparse::Request::new(&mut headers);
    let Status::Complete(length) = parsed.parse(received).map_err(|_| error::REQUEST_INVALID)?
    else {
        return Ok(None);
    };
    let (Some(method), Some(target), Some(version)) = (parsed.method, parsed.path, parsed.version)
    else {
        return Err(error::REQUEST_INVALID);
    };
    let names_and_values = parsed
        .headers
        .iter()
        .map(|header| {
            // Most programs send UTF-8 in headers, although HTTP does not allow that.
            let value = String::from_utf8_lossy(header.value).into_owned();
            (header.name.to_owned(), value)
        })
        .collect();
    let request = Request::new(method, target, names_and_values);
    let lengths: Vec<&[u8]> = parsed
        .headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("Content-Length"))
        .map(|header| header.value)
        .collect();
    Ok(Some((
        Head {
            body_length: body_length(&request, &lengths)?,
            request,
            has_chunks: version > 0,
        },
        length,
    )))
}

/// Receive a request. Of a body that is too long, this only takes the first part.
fn read_request(connection: &mut TcpStream) -> Result<Head, ReadError> {
    let mut received = Vec::new();
    let mut buffer = [0; 4096];
    let (mut head, length) = loop {
        let count = connection.read(&mut buffer)?;
        if count == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        received.extend_from_slice(buffer.get(..count).unwrap_or_default());
        if let Some(head) = parse_head(&received)? {
            break head;
        }
        if received.len() > HEAD_LIMIT {
            return Err(error::REQUEST_INVALID.into());
        }
    };
    if head.request.header("Expect").is_some() {
        connection.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    let mut body = received.split_off(length);
    let wanted = head.body_length.min(body_limit(&head.request));
    let missing = wanted.saturating_sub(body.len());
    let mut rest = connection.take(u64::try_from(missing).unwrap_or(u64::MAX));
    if rest.read_to_end(&mut body)? < missing {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
    }
    body.truncate(wanted);
    head.request.body = body;
    Ok(head)
}

fn response_head(status: u16, content_type: &str, others: &str) -> String {
    let reason = StatusCode::from_u16(status)
        .ok()
        .and_then(|status| status.canonical_reason())
        .unwrap_or_default();
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nConnection: close\r\n\
         {others}\r\n"
    )
}

/// Send a response that is complete.
fn send(
    connection: &mut TcpStream,
    method: &str,
    (status, content_type, body): (u16, &str, &[u8]),
) -> io::Result<()> {
    let length = format!("Content-Length: {}\r\n", body.len());
    let mut response = response_head(status, content_type, &length).into_bytes();
    // The response to a HEAD only says how long the body would be.
    if method != "HEAD" {
        response.extend_from_slice(body);
    }
    connection.write_all(&response)
}

/// Send events until the client leaves, or is too slow.
fn send_stream(connection: &mut TcpStream, stream: &Stream, has_chunks: bool) -> io::Result<()> {
    let subscription = &stream.subscription;
    // nginx would otherwise wait until there is enough to send.
    let mut others = "Cache-Control: no-cache\r\nX-Accel-Buffering: no\r\n".to_owned();
    if has_chunks {
        others.push_str("Transfer-Encoding: chunked\r\n");
    }
    let chunk = |lines: &str| {
        if has_chunks {
            format!("{:x}\r\n{lines}\r\n", lines.len())
        } else {
            lines.to_owned()
        }
    };
    let signal = |kind| {
        let event = Event::new(kind, stream.topics.as_str());
        to_line(&event).map_err(io::Error::from)
    };
    let mut start = signal(Kind::Open)?;
    start.push_str(&subscription.old);
    if stream.has_old {
        // This tells the apps that these were all old events.
        start.push_str(&signal(Kind::Keepalive)?);
    }
    let head = response_head(200, JSON_LINES, &others);
    connection.write_all((head + &chunk(&start)).as_bytes())?;
    loop {
        let lines = match subscription.new.recv_timeout(KEEPALIVE_INTERVAL) {
            Ok(line) => chunk(&line),
            Err(RecvTimeoutError::Timeout) => chunk(&signal(Kind::Keepalive)?),
            // It was too slow. It can connect again, and get the rest.
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        connection.write_all(lines.as_bytes())?;
    }
}

/// Close a connection after the response. Without this, the client may not get the response if it is
/// still sending.
fn close(connection: &mut TcpStream) -> io::Result<()> {
    connection.shutdown(Shutdown::Write)?;
    io::copy(&mut connection.take(IGNORE_LIMIT), &mut io::sink())?;
    Ok(())
}

/// Receive one request, and respond to it.
fn handle(mut connection: TcpStream, api: &Api) -> io::Result<()> {
    connection.set_read_timeout(Some(TIMEOUT))?;
    connection.set_write_timeout(Some(TIMEOUT))?;
    connection.set_nodelay(true)?;
    let head = match read_request(&mut connection) {
        Ok(head) => head,
        Err(ReadError::Connection(error)) => return Err(error),
        Err(ReadError::Refused(refusal)) => {
            let Reply::Json(status, body) = Reply::from(refusal) else {
                return Ok(());
            };
            let response = (status, "application/json", body.as_bytes());
            send(&mut connection, "", response)?;
            return close(&mut connection);
        }
    };
    let method = head.request.method.clone();
    match api.reply(head.request) {
        Reply::Json(status, body) => {
            let response = (status, "application/json", body.as_bytes());
            send(&mut connection, &method, response)?;
        }
        Reply::Lines(body) => {
            send(&mut connection, &method, (200, JSON_LINES, body.as_bytes()))?;
        }
        Reply::Text(body) => {
            let response = (200, "text/plain; charset=utf-8", body.as_bytes());
            send(&mut connection, &method, response)?;
        }
        Reply::File(content_type, content) => {
            send(&mut connection, &method, (200, content_type, &content))?;
        }
        Reply::Stream(stream) => send_stream(&mut connection, &stream, head.has_chunks)?,
    }
    close(&mut connection)
}

/// Accept connections forever, each with a thread of its own.
///
/// # Arguments
///
/// * `listener` - Where they come from
/// * `api` - What responds to the requests
pub fn serve(listener: &TcpListener, api: &Arc<Api>) {
    for connection in listener.incoming() {
        let api = Arc::clone(api);
        let result = connection.and_then(|connection| {
            thread::Builder::new().spawn(move || {
                if let Err(error) = handle(connection, &api) {
                    // Clients leave all the time.
                    tracing::debug!(%error, "a connection ended");
                }
            })
        });
        if let Err(error) = result {
            tracing::warn!(%error, "cannot accept a connection");
            // There are probably too many, and it does not help to try again at once.
            thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::Feed,
        devices::Devices,
        documentation::Documentation,
        hub::{Hub, Outlets},
        icons::{
            Icons, SIZE_LIMIT,
            tests::{Folder, picture},
        },
        store::Store,
    };
    use image::ImageFormat;
    use std::{
        io::{BufRead, BufReader},
        net::SocketAddr,
    };

    /// Start a server on a free port.
    fn start() -> SocketAddr {
        start_with(None)
    }

    fn start_with(icons: Option<Icons>) -> SocketAddr {
        let hub = Hub::new(Store::in_memory(), 1000, Outlets::default()).unwrap();
        let devices = Some(Arc::new(Devices::in_memory()));
        let documentation = Documentation::new("").unwrap();
        let api = Arc::new(Api::new(hub, devices, icons, documentation, Feed::Off));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || serve(&listener, &api));
        address
    }

    /// Send a request, and get the whole response.
    fn exchange(address: SocketAddr, request: &[u8]) -> String {
        String::from_utf8(exchange_bytes(address, request)).unwrap()
    }

    fn exchange_bytes(address: SocketAddr, request: &[u8]) -> Vec<u8> {
        let mut connection = TcpStream::connect(address).unwrap();
        connection.write_all(request).unwrap();
        let mut response = Vec::new();
        connection.read_to_end(&mut response).unwrap();
        response
    }

    #[test]
    fn requests_can_arrive_in_pieces() {
        let address = start();
        let mut connection = TcpStream::connect(address).unwrap();
        connection.set_nodelay(true).unwrap();
        for piece in [
            "POST /cron HT",
            "TP/1.1\r\nTitle: \u{1f916}\r\nContent-Le",
            "ngth: 4\r\n\r",
            "\nte",
            "xt and something that is ignored",
        ] {
            connection.write_all(piece.as_bytes()).unwrap();
            thread::sleep(Duration::from_millis(20));
        }

        let mut response = String::new();
        connection.read_to_string(&mut response).unwrap();

        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        assert!(response.contains("\"title\":\"\u{1f916}\",\"message\":\"text\""));
    }

    #[test]
    fn head_only_gets_the_head() {
        let response = exchange(start(), b"HEAD /v1/health HTTP/1.1\r\n\r\n");

        assert!(response.contains("Content-Length: 17\r\n"), "{response}");
        assert!(response.ends_with("\r\n\r\n"));
    }

    #[test]
    fn requests_that_are_not_clear_are_refused() {
        let address = start();
        for (request, status) in [
            ("nonsense\r\n\r\n", 400),
            (
                "POST /a HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
                411,
            ),
            ("POST /a HTTP/1.1\r\nContent-Length: +1\r\n\r\na", 400),
            (
                "POST /a HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\na",
                400,
            ),
            (
                "POST /a HTTP/1.1\r\nContent-Length: 99999999999999999999999\r\n\r\na",
                400,
            ),
            (&format!("GET /{} HTTP/1.1\r\n", "a".repeat(40_000)), 400),
        ] {
            let response = exchange(address, request.as_bytes());
            assert!(
                response.starts_with(&format!("HTTP/1.1 {status} ")),
                "{request}: {response}"
            );
        }
    }

    #[test]
    fn a_body_that_is_too_long_gets_a_refusal() {
        let mut request = b"POST /cron HTTP/1.1\r\nContent-Length: 1000000\r\n\r\n".to_vec();
        request.resize(request.len().saturating_add(1_000_000), b'x');

        let response = exchange(start(), &request);

        assert!(response.contains("\"code\":40014"), "{response}");
    }

    #[test]
    fn pictures_can_be_larger_than_other_bodies() {
        let folder = Folder::new("http");
        let address = start_with(Some(folder.icons()));
        let upload = |picture: &[u8]| {
            let length = picture.len();
            let head = format!("PUT /v1/icons/cron HTTP/1.1\r\nContent-Length: {length}\r\n\r\n");
            exchange(address, &[head.as_bytes(), picture].concat())
        };
        let mut largest = picture(ImageFormat::Png, 1, 1);
        // What comes after the end of a picture does not matter.
        largest.resize(SIZE_LIMIT, 0);

        let response = upload(&largest);
        let refusal = upload(&[largest.as_slice(), b"x"].concat());

        assert!(response.contains("/icons/cron.png?v="), "{response}");
        assert!(refusal.contains("\"code\":41390"), "{refusal}");
        let response = exchange_bytes(address, b"GET /icons/cron.png HTTP/1.1\r\n\r\n");
        let head = response.strip_suffix(largest.as_slice()).unwrap();
        let head = str::from_utf8(head).unwrap();
        assert!(head.contains("Content-Type: image/png\r\n"), "{head}");
        assert!(head.contains("Content-Length: 1048576\r\n"), "{head}");
    }

    #[test]
    fn clients_can_ask_before_they_send_the_body() {
        let mut connection = TcpStream::connect(start()).unwrap();
        connection
            .write_all(b"POST /a HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: 1\r\n\r\n")
            .unwrap();
        let mut reader = BufReader::new(connection.try_clone().unwrap());
        let mut line = String::new();

        reader.read_line(&mut line).unwrap();
        connection.write_all(b"x").unwrap();

        assert_eq!(line, "HTTP/1.1 100 Continue\r\n");
        let mut rest = String::new();
        reader.read_to_string(&mut rest).unwrap();
        assert!(rest.contains("HTTP/1.1 200 OK"), "{rest}");
    }

    #[test]
    fn events_arrive_as_they_happen() {
        let address = start();
        for (version, has_chunks) in [("1.1", true), ("1.0", false)] {
            let topic = format!("cron{has_chunks}");
            let mut connection = TcpStream::connect(address).unwrap();
            connection
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request = format!("GET /{topic}/json?since=all HTTP/{version}\r\n\r\n");
            connection.write_all(request.as_bytes()).unwrap();
            let mut lines = BufReader::new(connection).lines().map(Result::unwrap);
            let head: Vec<String> = lines.by_ref().take_while(|line| !line.is_empty()).collect();
            let mut next = |event: &str| {
                let line = lines.find(|line| line.starts_with('{')).unwrap();
                assert!(line.contains(&format!("\"event\":\"{event}\"")), "{line}");
            };
            next("open");
            next("keepalive");

            let message = format!("POST /{topic} HTTP/1.1\r\nContent-Length: 1\r\n\r\nx");
            exchange(address, message.as_bytes());

            next("message");
            let chunked = "Transfer-Encoding: chunked".to_owned();
            assert_eq!(head.contains(&chunked), has_chunks);
        }
    }
}
