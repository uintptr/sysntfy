//! Tells servers about deletions, with threads for what takes time.

use std::{
    collections::HashMap,
    io,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

use ureq::Agent;

use super::{
    actions::{REQUEST_TIMEOUT, describe},
    config::Server,
    store::Deletion,
};

/// How long to wait before each new attempt, for example while the computer changes to another
/// network. After the last one, the deletion waits for the connection.
pub const PAUSES: &[Duration] = &[
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
];
/// How many seconds after the user deleted a message these attempts can start. The computer may sleep
/// during a pause, and then does not have the newer updates from that time yet.
pub const RETRY_TIME: i64 = 60;

/// What happened with a deletion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The server has it.
    Sent,
    /// The server cannot be reached, so this has to be tried again.
    Unreachable,
    /// The server does not want it, for this reason.
    Refused(String),
    /// The pause before the next attempt is over.
    Due,
}

/// Why a deletion is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occasion {
    /// The user has just deleted the message.
    New {
        /// Unix time of that, in seconds.
        at: i64,
        /// The pauses before more attempts.
        pauses: &'static [Duration],
    },
    /// It was waiting, and everything from the server has arrived.
    CaughtUp,
}

/// Something that the session has to know.
#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    /// The deletion.
    pub deletion: Deletion,
    /// Why it was sent.
    pub occasion: Occasion,
    /// What happened.
    pub outcome: Outcome,
}

/// Sends deletions in the background.
pub struct DeletionSender {
    agent: Agent,
    sender: Sender<Report>,
    reports: Receiver<Report>,
    /// The ones that are on their way right now, and whether they have to be sent again after that.
    sending: HashMap<Deletion, bool>,
}

/// The server only passes the request on: its own copy of the message stays until it expires.
fn send(agent: &Agent, server: &Server, deletion: &Deletion) -> Outcome {
    let Deletion {
        topic, sequence, ..
    } = deletion;
    let mut request = agent.delete(format!("{}/{topic}/{sequence}", server.address));
    if let Some(authorization) = server.authorization() {
        request = request.header("Authorization", authorization);
    }
    match request.call() {
        Ok(_) => Outcome::Sent,
        // These are not about what the request asks for.
        Err(ureq::Error::StatusCode(408 | 429 | 500..)) => Outcome::Unreachable,
        // A redirect only works for other requests. So the server can be reached, but not this way.
        Err(
            error @ (ureq::Error::StatusCode(_)
            | ureq::Error::RedirectFailed
            | ureq::Error::TooManyRedirects),
        ) => Outcome::Refused(describe(&error)),
        Err(error) => {
            tracing::warn!("cannot send a deletion: {error}");
            Outcome::Unreachable
        }
    }
}

impl DeletionSender {
    /// Create a sender that does nothing yet.
    pub fn new() -> Self {
        let (sender, reports) = mpsc::channel();
        Self {
            agent: Agent::config_builder()
                .timeout_global(Some(REQUEST_TIMEOUT))
                .build()
                .into(),
            sender,
            reports,
            sending: HashMap::new(),
        }
    }

    /// Do something on a thread of its own, and then report what happened.
    fn start<W, F>(&self, work: W, deletion: Deletion, occasion: Occasion, wake: F)
    where
        W: FnOnce(&Deletion) -> Outcome + Send + 'static,
        F: FnOnce() + Send + 'static,
    {
        let sender = self.sender.clone();
        let failure = Report {
            deletion: deletion.clone(),
            occasion,
            outcome: Outcome::Unreachable,
        };
        let spawned: io::Result<_> = thread::Builder::new()
            .name("ntfy-deletion".to_owned())
            .spawn(move || {
                let outcome = work(&deletion);
                let report = Report {
                    deletion,
                    occasion,
                    outcome,
                };
                if sender.send(report).is_ok() {
                    wake();
                }
            });
        if let Err(error) = spawned {
            tracing::error!("cannot send a deletion: {error}");
            // Without a report, it would count as on its way forever. This cannot fail, because the
            // receiver is here too.
            let _ = self.sender.send(failure);
        }
    }

    /// Tell a server about a deletion, unless that already happens.
    ///
    /// # Arguments
    ///
    /// * `server` - The server, with the token to use
    /// * `deletion` - What was deleted
    /// * `occasion` - Why, which the report repeats
    /// * `wake` - Called when there is a report
    pub fn send<F>(&mut self, server: &Server, deletion: Deletion, occasion: Occasion, wake: F)
    where
        F: FnOnce() + Send + 'static,
    {
        if !self.is_sending(&deletion) {
            self.sending.insert(deletion.clone(), false);
            let (agent, server) = (self.agent.clone(), server.clone());
            self.start(
                move |deletion| send(&agent, &server, deletion),
                deletion,
                occasion,
                wake,
            );
        }
    }

    /// If a deletion is on its way right now, report [`Outcome::Due`] once the server has it.
    ///
    /// This is for a newer update of the message that the user also deleted. It may have come to the
    /// server after the deletion.
    ///
    /// # Arguments
    ///
    /// * `deletion` - The deletion, which is the same for all updates
    pub fn repeat(&mut self, deletion: &Deletion) {
        if let Some(is_repeated) = self.sending.get_mut(deletion) {
            *is_repeated = true;
        }
    }

    /// Report [`Outcome::Due`] after a pause.
    ///
    /// # Arguments
    ///
    /// * `pause` - How long to wait
    /// * `deletion` - The deletion
    /// * `occasion` - With the pauses after this one
    /// * `wake` - Called when there is a report
    pub fn wait<F>(&self, pause: Duration, deletion: Deletion, occasion: Occasion, wake: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let work = move |_: &Deletion| {
            thread::sleep(pause);
            Outcome::Due
        };
        self.start(work, deletion, occasion, wake);
    }

    /// Whether a deletion is on its way right now.
    pub fn is_sending(&self, deletion: &Deletion) -> bool {
        self.sending.contains_key(deletion)
    }

    /// Collect the next report.
    pub fn next_report(&mut self) -> Option<Report> {
        let mut report = self.reports.try_recv().ok()?;
        if report.outcome != Outcome::Due
            && self.sending.remove(&report.deletion) == Some(true)
            && report.outcome == Outcome::Sent
        {
            report.outcome = Outcome::Due;
        }
        Some(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{
        actions::tests::serve,
        config::tests::{line, server},
        message::{Message, tests::sample},
    };

    /// Send a deletion to a local server that replies with `status_line`.
    fn exchange(message: &Message, status_line: &'static str) -> (String, Outcome) {
        let (url, request) = serve("", status_line);
        let server = server(&url, &[line("cron")], "tk_test");
        let deletion = Deletion::new(&server.id, message);
        let (done, finished) = mpsc::channel();
        let mut sender = DeletionSender::new();

        sender.send(&server, deletion.clone(), Occasion::CaughtUp, move || {
            done.send(()).unwrap();
        });
        assert!(sender.is_sending(&deletion));
        finished.recv().unwrap();

        let report = sender.next_report().unwrap();
        assert!(!sender.is_sending(&deletion));
        assert_eq!(report.deletion, deletion);
        assert_eq!(report.occasion, Occasion::CaughtUp);
        (request.join().unwrap(), report.outcome)
    }

    #[test]
    fn deletes_a_message_with_the_token() {
        let (request, outcome) = exchange(&sample("m1", 1, 3), "200 OK");

        assert!(request.starts_with("DELETE /cron/m1 "));
        assert!(
            request
                .to_lowercase()
                .contains("authorization: bearer tk_test")
        );
        assert_eq!(outcome, Outcome::Sent);
    }

    #[test]
    fn deletes_all_updates_of_a_message() {
        let update = Message {
            sequence_id: Some("backup".to_owned()),
            ..sample("m2", 1, 3)
        };

        let (request, _) = exchange(&update, "200 OK");

        assert!(request.starts_with("DELETE /cron/backup "));
    }

    #[test]
    fn only_some_errors_are_worth_another_attempt() {
        let outcome = |status_line| exchange(&sample("m1", 1, 3), status_line).1;

        assert_eq!(outcome("502 Bad Gateway"), Outcome::Unreachable);
        assert_eq!(outcome("429 Too Many Requests"), Outcome::Unreachable);
        let Outcome::Refused(reason) = outcome("403 Forbidden") else {
            panic!("not refused");
        };
        assert!(reason.contains("access denied"));
        let redirect = "308 Permanent Redirect\r\nLocation: https://ntfy.example.com/cron/m1";
        assert!(matches!(outcome(redirect), Outcome::Refused(_)));
    }
}
