//! Tells another ntfy server, such as ntfy.sh, that there is a message.
//!
//! The official iPhone app only gets notifications from that server, and then asks this one for the
//! message. The other server gets its identifier and a hash of the topic.

use std::{
    io,
    sync::{Arc, mpsc::Receiver},
    thread::{self, JoinHandle},
    time::Duration,
};

use reqwest::blocking::Client;

use crate::{apns::hash, event::Event};

const TIMEOUT: Duration = Duration::from_secs(10);

/// The address for the messages of a topic.
fn address(upstream: &str, base_url: &str, topic: &str) -> String {
    format!("{upstream}/{}", hash(format!("{base_url}/{topic}")))
}

/// Start the thread that does this.
///
/// # Arguments
///
/// * `upstream` - Address of the other server
/// * `base_url` - Address of this server, as it is in the app
/// * `messages` - The messages. The thread ends when this ends
///
/// # Errors
///
/// Returns an error if there cannot be another thread.
pub fn start(
    upstream: String,
    base_url: String,
    messages: Receiver<Arc<Event>>,
) -> anyhow::Result<JoinHandle<()>> {
    let client = Client::builder().timeout(TIMEOUT).build()?;
    let work = move || {
        for message in messages {
            let result = client
                .post(address(&upstream, &base_url, &message.topic))
                .header("X-Poll-ID", &message.id)
                // Without an empty body, there would be no length, which some servers insist on.
                .body("")
                .send()
                .and_then(reqwest::blocking::Response::error_for_status);
            if let Err(error) = result {
                let error = error.without_url();
                tracing::warn!(%error, "cannot tell the other server about a message");
            }
        }
    };
    thread::Builder::new()
        .name("upstream".to_owned())
        .spawn(work)
        .map_err(io::Error::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Kind;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc::sync_channel,
    };

    #[test]
    fn the_other_server_gets_a_hash_and_the_identifier() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let upstream = format!("http://{}", listener.local_addr().unwrap());
        let (queue, messages) = sync_channel(1);
        let event = Event::new(Kind::Message, "backups");
        queue.send(Arc::new(event.clone())).unwrap();
        drop(queue);

        let thread = start(upstream, "https://ntfy.example.com".to_owned(), messages).unwrap();

        let (mut connection, _) = listener.accept().unwrap();
        let mut request = vec![0; 4096];
        let length = connection.read(&mut request).unwrap();
        connection
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
        thread.join().unwrap();
        let request = String::from_utf8_lossy(request.get(..length).unwrap());
        // From `printf https://ntfy.example.com/backups | sha256sum`.
        assert!(request.starts_with(
            "POST /c93d5f284b3587de894a288a3a2b35ce398764d157f0015057256276ff092f1a HTTP/1.1"
        ));
        assert!(
            request
                .to_lowercase()
                .contains(&format!("x-poll-id: {}", event.id.to_lowercase()))
        );
    }
}
