//! The center of the server: everything that happens goes through here, one after the other.
//!
//! What happens is stored first, and then goes to everyone who listens. Since one lock covers both,
//! a client that connects gets each event once, either as an old or as a new one.

use std::{
    collections::HashMap,
    mem,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
};

use crate::{
    error::{self, RequestError},
    event::{Event, Kind, now, to_line},
    publish::{Draft, Reach},
    question::{self, Answer},
    store::{Scheduled, Since, Statistics, Store},
    times::Period,
};

/// How many events can wait for a slow client. After that it is disconnected, and gets the rest when
/// it connects again.
const QUEUE_LIMIT: usize = 1000;

/// Which events a client wants. Everything that is set has to match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// Identifier of the event.
    pub id: Option<String>,
    /// The whole text.
    pub message: Option<String>,
    /// The whole title.
    pub title: Option<String>,
    /// One of these priorities.
    pub priorities: Vec<u8>,
    /// All of these tags.
    pub tags: Vec<String>,
}

/// The topics that a client listens to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Topics {
    /// These.
    Named(Vec<String>),
    /// All, for the feed of the start page. It only gets the last ones of the old messages.
    All,
}

/// What a client listens to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interest {
    /// The topics.
    pub topics: Topics,
    /// Where to start with old messages. `None` is for only new ones.
    pub since: Option<Since>,
    /// Whether old messages include those for later.
    pub scheduled: Scheduled,
    /// Which events.
    pub filter: Filter,
}

/// Other ways that events take, each with a thread at the end.
#[derive(Debug, Default)]
pub struct Outlets {
    /// To phones, through Apple.
    pub phones: Option<SyncSender<Arc<Event>>>,
    /// To another ntfy server, for its iPhone app.
    pub upstream: Option<SyncSender<Arc<Event>>>,
}

struct Listener {
    interest: Interest,
    queue: SyncSender<Arc<str>>,
}

struct State {
    store: Store,
    /// When something is due that is for later.
    next_due: Option<i64>,
    listeners: HashMap<u64, Listener>,
    next_listener: u64,
    outlets: Outlets,
}

/// The center of the server.
pub struct Hub {
    state: Mutex<State>,
    keep: i64,
}

/// A client that listens, until this is dropped.
pub struct Subscription {
    hub: Arc<Hub>,
    listener: u64,
    /// The old events, with one line of JSON for each.
    pub old: String,
    /// The new events, as lines of JSON. It ends if the client is too slow.
    pub new: Receiver<Arc<str>>,
}

fn offer(outlet: Option<&SyncSender<Arc<Event>>>, event: &Arc<Event>) {
    if let Some(Err(TrySendError::Full(_))) = outlet.map(|queue| queue.try_send(Arc::clone(event)))
    {
        tracing::warn!(
            id = event.id,
            "too much is waiting, leaving out an event for phones"
        );
    }
}

impl Filter {
    fn passes(&self, event: &Event) -> bool {
        let is_equal = |wanted: &Option<String>, value: &str| {
            wanted.as_ref().is_none_or(|wanted| wanted == value)
        };
        is_equal(&self.id, &event.id)
            && is_equal(&self.message, &event.message)
            && is_equal(&self.title, &event.title)
            && (self.priorities.is_empty()
                || self.priorities.contains(&event.priority.unwrap_or(3)))
            && self.tags.iter().all(|tag| event.tags.contains(tag))
    }
}

impl Topics {
    fn contains(&self, topic: &str) -> bool {
        match self {
            Self::Named(names) => names.iter().any(|name| name == topic),
            Self::All => true,
        }
    }
}

impl State {
    /// Send an event to everyone.
    fn send(&mut self, event: &Arc<Event>, reach: Reach) -> serde_json::Result<()> {
        let line: Arc<str> = to_line(event.as_ref())?.into();
        self.listeners.retain(|_, listener| {
            let interest = &listener.interest;
            !interest.topics.contains(&event.topic)
                || !interest.filter.passes(event)
                || listener.queue.try_send(Arc::clone(&line)).is_ok()
        });
        if reach == Reach::Everyone {
            offer(self.outlets.phones.as_ref(), event);
        }
        // As in ntfy, this is not restricted by `reach`.
        if event.kind == Kind::Message {
            offer(self.outlets.upstream.as_ref(), event);
        }
        Ok(())
    }

    /// Store events in place of what was planned for later with the same message.
    fn replace(
        &mut self,
        message: &Event,
        events: &[&Event],
        reach: Reach,
        now: i64,
    ) -> rusqlite::Result<()> {
        self.store.replace(message, events, reach, now)?;
        self.next_due = self.store.next_due()?;
        Ok(())
    }

    fn old(&self, interest: &Interest) -> Result<String, RequestError> {
        let Some(since) = &interest.since else {
            return Ok(String::new());
        };
        let mut events = match &interest.topics {
            Topics::Named(names) => {
                let mut events = Vec::new();
                for topic in names {
                    events.extend(self.store.events(topic, since, interest.scheduled)?);
                }
                events
            }
            Topics::All => self.store.recent()?,
        };
        // This keeps the order of events from the same second in the same topic.
        events.sort_by_key(|event| event.time);
        events
            .iter()
            .filter(|event| interest.filter.passes(event))
            .map(|event| to_line(event).map_err(RequestError::from))
            .collect()
    }
}

impl Hub {
    /// Start with what is stored.
    ///
    /// # Arguments
    ///
    /// * `store` - The messages
    /// * `keep` - How long to keep them, in seconds
    /// * `outlets` - Where else events go
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read.
    pub fn new(store: Store, keep: i64, outlets: Outlets) -> rusqlite::Result<Self> {
        Ok(Self {
            state: Mutex::new(State {
                next_due: store.next_due()?,
                store,
                listeners: HashMap::new(),
                next_listener: 0,
                outlets,
            }),
            keep,
        })
    }

    /// How long messages are kept, in seconds.
    pub fn keep(&self) -> i64 {
        self.keep
    }

    /// Only one thread can have the state. If another one failed while it had it, the state is still
    /// fine, since the database undoes what was not finished.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An event about a message that is already there.
    fn about(&self, kind: Kind, topic: &str, sequence: &str) -> Event {
        let event = Event::new(kind, topic);
        Event {
            sequence_id: Some(sequence.to_owned()),
            expires: Some(event.time.saturating_add(self.keep)),
            ..event
        }
    }

    /// Publish a message, or plan that for later.
    ///
    /// # Returns
    ///
    /// The message, as everybody gets it
    ///
    /// # Errors
    ///
    /// Returns an error if its question is not right, or if it cannot be stored.
    pub fn publish(&self, draft: Draft) -> Result<Arc<Event>, RequestError> {
        let Draft { mut message, reach } = draft;
        // The server closes a question by itself when its time is over.
        let closing = question::set_deadline(&mut message)?.map(|deadline| Event {
            time: deadline,
            expires: Some(deadline.saturating_add(self.keep)),
            ..self.about(Kind::MessageClear, &message.topic, message.sequence())
        });
        let message = Arc::new(message);
        let now = now();
        let mut state = self.lock();
        // Without a time when it expires, it is not stored. It can still be an update.
        if message.expires.is_some() || message.sequence_id.is_some() {
            let events: Vec<&Event> = [&*message]
                .into_iter()
                .chain(&closing)
                .filter(|event| event.expires.is_some())
                .collect();
            state.replace(&message, &events, reach, now)?;
        }
        if message.time <= now {
            state.send(&message, reach)?;
        }
        Ok(message)
    }

    /// Delete a message on all devices, or mark it as read.
    ///
    /// # Arguments
    ///
    /// * `kind` - Which of both
    /// * `topic` - Topic of the message
    /// * `sequence` - Identifier that its updates share
    ///
    /// # Returns
    ///
    /// The event that everybody gets
    ///
    /// # Errors
    ///
    /// Returns an error if it cannot be stored.
    pub fn remove(
        &self,
        kind: Kind,
        topic: &str,
        sequence: &str,
    ) -> Result<Arc<Event>, RequestError> {
        let event = Arc::new(self.about(kind, topic, sequence));
        let mut state = self.lock();
        if kind == Kind::MessageDelete {
            state.replace(&event, &[&event], Reach::Everyone, event.time)?;
        } else {
            state.store.add(&event, event.time)?;
        }
        state.send(&event, Reach::Everyone)?;
        Ok(event)
    }

    /// Answer a question, unless someone else was faster.
    ///
    /// # Arguments
    ///
    /// * `topic` - Topic of the question
    /// * `id` - Identifier of its message
    /// * `answer` - The answer
    ///
    /// # Returns
    ///
    /// The event that everybody gets
    ///
    /// # Errors
    ///
    /// Returns an error if the question is not open, or if the answer does not fit.
    pub fn answer(
        &self,
        topic: &str,
        id: &str,
        answer: &Answer,
    ) -> Result<Arc<Event>, RequestError> {
        // Nobody else can answer while this has the lock.
        let mut state = self.lock();
        let message = state
            .store
            .event(id)?
            .filter(|message| message.topic == topic)
            .ok_or(error::QUESTION_NOT_FOUND)?;
        let since = Since::Time(message.time);
        let events = state.store.events(topic, &since, Scheduled::Exclude)?;
        let question = question::open(&message, &events, now())?;
        let (action, text) = answer.check(question)?;
        let event = Arc::new(Event {
            message: text,
            actions: vec![action],
            ..self.about(Kind::MessageClear, topic, message.sequence())
        });
        state.replace(&event, &[&event], Reach::Everyone, event.time)?;
        state.send(&event, Reach::Everyone)?;
        Ok(event)
    }

    /// Count what is stored, and who is listening.
    ///
    /// # Arguments
    ///
    /// * `period` - The time in which to count the messages of each piece
    ///
    /// # Returns
    ///
    /// Numbers about the messages, and the number of connections that wait for new ones. Feeds do not
    /// count, since these are only people who look at the start page
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read.
    pub fn statistics(&self, period: Period) -> Result<(Statistics, usize), RequestError> {
        let state = self.lock();
        let listeners = state.listeners.values();
        let listeners = listeners.filter(|listener| listener.interest.topics != Topics::All);
        Ok((state.store.statistics(period, now())?, listeners.count()))
    }

    /// Get the names of all topics with messages, in alphabetical order.
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read.
    pub fn topics(&self) -> Result<Vec<String>, RequestError> {
        Ok(self.lock().store.topics()?)
    }

    /// Get old events.
    ///
    /// # Arguments
    ///
    /// * `interest` - Which ones
    ///
    /// # Returns
    ///
    /// One line of JSON for each
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read.
    pub fn old(&self, interest: &Interest) -> Result<String, RequestError> {
        self.lock().old(interest)
    }

    /// Get old events, and then all new ones.
    ///
    /// # Arguments
    ///
    /// * `interest` - Which ones
    ///
    /// # Errors
    ///
    /// Returns an error if the database cannot be read.
    pub fn listen(self: &Arc<Self>, interest: Interest) -> Result<Subscription, RequestError> {
        let (queue, new) = sync_channel(QUEUE_LIMIT);
        let mut state = self.lock();
        let old = state.old(&interest)?;
        let listener = state.next_listener;
        state.next_listener = listener.wrapping_add(1);
        state
            .listeners
            .insert(listener, Listener { interest, queue });
        drop(state);
        Ok(Subscription {
            hub: Arc::clone(self),
            listener,
            old,
            new,
        })
    }

    /// Send what is due. This has to be called about once per second.
    ///
    /// # Errors
    ///
    /// Returns an error if the database does not work.
    pub fn send_due(&self) -> Result<(), RequestError> {
        let now = now();
        let mut state = self.lock();
        if state.next_due.is_none_or(|due| due > now) {
            return Ok(());
        }
        let events = state.store.take_due(now)?;
        state.next_due = state.store.next_due()?;
        for (event, reach) in events {
            state.send(&Arc::new(event), reach)?;
        }
        Ok(())
    }

    /// Delete what is too old. This has to be called about once per minute.
    ///
    /// # Errors
    ///
    /// Returns an error if the database does not work.
    pub fn delete_expired(&self) -> Result<(), RequestError> {
        let count = self.lock().store.delete_expired(now())?;
        tracing::debug!(count, "deleted old events");
        Ok(())
    }

    /// Close the other ways that events take, whose threads then finish what is waiting.
    pub fn close_outlets(&self) {
        drop(mem::take(&mut self.lock().outlets));
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.hub.lock().listeners.remove(&self.listener);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Action;
    use serde_json::Value;

    const KEEP: i64 = 1000;

    struct Fixture {
        hub: Arc<Hub>,
        phones: Receiver<Arc<Event>>,
        upstream: Receiver<Arc<Event>>,
    }

    fn fixture() -> Fixture {
        let (to_phones, phones) = sync_channel(10);
        let (to_upstream, upstream) = sync_channel(10);
        let outlets = Outlets {
            phones: Some(to_phones),
            upstream: Some(to_upstream),
        };
        let hub = Hub::new(Store::in_memory(), KEEP, outlets).unwrap();
        Fixture {
            hub: Arc::new(hub),
            phones,
            upstream,
        }
    }

    fn message(topic: &str, text: &str) -> Draft {
        let event = Event::new(Kind::Message, topic);
        Draft {
            message: Event {
                expires: Some(event.time.saturating_add(KEEP)),
                message: text.to_owned(),
                ..event
            },
            reach: Reach::Everyone,
        }
    }

    fn later(text: &str) -> Draft {
        let mut draft = message("cron", text);
        draft.message.time = draft.message.time.saturating_add(100);
        draft
    }

    fn question(timeout: Option<i64>) -> Draft {
        let draft = message("cron", "Install?");
        let question = Action {
            kind: question::QUESTION.to_owned(),
            choices: vec!["Yes".to_owned(), "No".to_owned()],
            timeout,
            ..Action::default()
        };
        Draft {
            message: Event {
                actions: vec![question],
                ..draft.message
            },
            ..draft
        }
    }

    fn interest(topics: &[&str], since: Option<Since>) -> Interest {
        Interest {
            topics: Topics::Named(topics.iter().map(|&topic| topic.to_owned()).collect()),
            since,
            scheduled: Scheduled::Exclude,
            filter: Filter::default(),
        }
    }

    /// The events and texts of lines of JSON.
    fn summary(lines: &str) -> Vec<String> {
        lines
            .lines()
            .map(|line| {
                let event: Value = serde_json::from_str(line).unwrap();
                let text = event
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                format!(
                    "{} {text}",
                    event.get("event").and_then(Value::as_str).unwrap()
                )
            })
            .collect()
    }

    fn new(subscription: &Subscription) -> Vec<String> {
        let lines: Vec<Arc<str>> = subscription.new.try_iter().collect();
        summary(&lines.concat())
    }

    /// Pretend that the time of everything that is for later has come.
    fn let_time_pass(hub: &Hub) {
        let mut state = hub.lock();
        let events = state.store.take_due(i64::MAX).unwrap();
        for (event, reach) in events {
            state.send(&Arc::new(event), reach).unwrap();
        }
    }

    #[test]
    fn listeners_get_old_and_new_events_of_their_topics() {
        let Fixture { hub, .. } = fixture();
        hub.publish(message("cron", "old")).unwrap();

        let all = hub
            .listen(interest(&["cron", "builds"], Some(Since::All)))
            .unwrap();
        let only_new = hub.listen(interest(&["cron"], None)).unwrap();
        hub.publish(message("cron", "1")).unwrap();
        hub.publish(message("builds", "2")).unwrap();
        hub.publish(message("other", "3")).unwrap();

        let (statistics, listeners) = hub.statistics(Period::new(60)).unwrap();
        assert_eq!((statistics.sent, listeners), (4, 2));
        assert_eq!(summary(&all.old), ["message old"]);
        assert_eq!(new(&all), ["message 1", "message 2"]);
        assert_eq!(only_new.old, "");
        assert_eq!(new(&only_new), ["message 1"]);
    }

    #[test]
    fn listeners_who_leave_or_are_too_slow_are_forgotten() {
        let Fixture { hub, .. } = fixture();
        let slow = hub.listen(interest(&["cron"], None)).unwrap();
        drop(hub.listen(interest(&["cron"], None)).unwrap());
        assert_eq!(hub.lock().listeners.len(), 1);

        let event = Arc::new(message("cron", "x").message);
        for _ in 0..=QUEUE_LIMIT {
            hub.lock().send(&event, Reach::Listeners).unwrap();
        }

        assert_eq!(hub.lock().listeners.len(), 0);
        // It still gets what was waiting, and then the connection ends.
        assert_eq!(slow.new.iter().count(), QUEUE_LIMIT);
    }

    #[test]
    fn a_feed_gets_all_topics_and_does_not_count() {
        let Fixture { hub, .. } = fixture();
        hub.publish(message("a", "1")).unwrap();
        let all = Interest {
            topics: Topics::All,
            ..interest(&[], Some(Since::All))
        };

        let feed = hub.listen(all).unwrap();
        hub.publish(message("b", "2")).unwrap();
        hub.remove(Kind::MessageDelete, "a", "x").unwrap();

        assert_eq!(summary(&feed.old), ["message 1"]);
        assert_eq!(new(&feed), ["message 2", "message_delete "]);
        assert_eq!(hub.statistics(Period::new(60)).unwrap().1, 0);
    }

    #[test]
    fn filters_apply_to_old_and_new_events() {
        let Fixture { hub, .. } = fixture();
        let urgent = |text: &str| {
            let mut draft = message("cron", text);
            draft.message.priority = Some(5);
            draft.message.tags = vec!["a".to_owned(), "b".to_owned()];
            draft
        };
        hub.publish(message("cron", "1")).unwrap();
        let id = hub.publish(urgent("2")).unwrap().id.clone();
        let filtered = |filter: Filter| Interest {
            filter,
            ..interest(&["cron"], Some(Since::All))
        };

        let subscription = hub
            .listen(filtered(Filter {
                priorities: vec![4, 5],
                tags: vec!["b".to_owned()],
                ..Filter::default()
            }))
            .unwrap();
        hub.publish(message("cron", "3")).unwrap();
        hub.publish(urgent("4")).unwrap();

        assert_eq!(summary(&subscription.old), ["message 2"]);
        assert_eq!(new(&subscription), ["message 4"]);
        for (filter, expected) in [
            (
                Filter {
                    id: Some(id),
                    ..Filter::default()
                },
                "message 2",
            ),
            (
                Filter {
                    message: Some("3".to_owned()),
                    title: Some(String::new()),
                    priorities: vec![3],
                    ..Filter::default()
                },
                "message 3",
            ),
        ] {
            assert_eq!(summary(&hub.old(&filtered(filter)).unwrap()), [expected]);
        }
    }

    #[test]
    fn messages_that_are_not_stored_still_arrive() {
        let Fixture { hub, .. } = fixture();
        let mut draft = message("cron", "1");
        draft.message.expires = None;
        let subscription = hub.listen(interest(&["cron"], None)).unwrap();

        hub.publish(draft).unwrap();

        assert_eq!(new(&subscription), ["message 1"]);
        assert_eq!(hub.old(&interest(&["cron"], Some(Since::All))).unwrap(), "");
    }

    #[test]
    fn outlets_get_what_is_for_them() {
        let Fixture {
            hub,
            phones,
            upstream,
        } = fixture();
        let quiet = Draft {
            reach: Reach::Listeners,
            ..message("cron", "1")
        };

        hub.publish(quiet).unwrap();
        let sent = hub.publish(message("cron", "2")).unwrap();
        hub.remove(Kind::MessageClear, "cron", &sent.id).unwrap();

        let kinds = |events: &Receiver<Arc<Event>>| {
            let kinds = events.try_iter().map(|event| event.kind);
            kinds.collect::<Vec<Kind>>()
        };
        assert_eq!(kinds(&phones), [Kind::Message, Kind::MessageClear]);
        assert_eq!(kinds(&upstream), [Kind::Message, Kind::Message]);
        hub.close_outlets();
        assert!(phones.recv().is_err());
    }

    #[test]
    fn messages_for_later_remember_who_gets_them() {
        let Fixture { hub, phones, .. } = fixture();
        let quiet = |draft: Draft| Draft {
            reach: Reach::Listeners,
            ..draft
        };
        let subscription = hub.listen(interest(&["cron"], None)).unwrap();
        hub.publish(quiet(later("1"))).unwrap();
        hub.publish(quiet(question(Some(60)))).unwrap();
        hub.publish(later("2")).unwrap();

        let_time_pass(&hub);

        assert_eq!(new(&subscription).len(), 4);
        let texts: Vec<String> = phones
            .try_iter()
            .map(|event| event.message.clone())
            .collect();
        assert_eq!(texts, ["2"]);
    }

    #[test]
    fn an_update_that_is_not_stored_replaces_what_was_planned() {
        let Fixture { hub, .. } = fixture();
        let subscription = hub.listen(interest(&["cron"], None)).unwrap();
        let planned = hub.publish(later("old")).unwrap();
        let mut update = message("cron", "new");
        update.message.sequence_id = Some(planned.id.clone());
        update.message.expires = None;

        hub.publish(update).unwrap();
        let_time_pass(&hub);

        assert_eq!(new(&subscription), ["message new"]);
        assert_eq!(hub.old(&interest(&["cron"], Some(Since::All))).unwrap(), "");
    }

    #[test]
    fn messages_for_later_wait_and_can_be_deleted() {
        let Fixture { hub, .. } = fixture();
        let subscription = hub.listen(interest(&["cron"], None)).unwrap();
        hub.publish(later("1")).unwrap();
        let deleted = hub.publish(later("2")).unwrap();

        hub.remove(Kind::MessageDelete, "cron", &deleted.id)
            .unwrap();
        hub.send_due().unwrap();
        assert_eq!(new(&subscription), ["message_delete "]);
        let_time_pass(&hub);

        assert_eq!(new(&subscription), ["message 1"]);
    }

    #[test]
    fn the_first_answer_counts() {
        let Fixture { hub, .. } = fixture();
        let subscription = hub.listen(interest(&["cron"], None)).unwrap();
        let id = hub.publish(question(Some(60))).unwrap().id.clone();
        let yes = Answer {
            choices: vec!["Yes".to_owned()],
            ..Answer::default()
        };

        let event = hub.answer("cron", &id, &yes).unwrap();

        assert_eq!(event.sequence(), id);
        assert_eq!(event.action(question::ANSWER).unwrap().choices, ["Yes"]);
        for (topic, id, refusal) in [
            ("cron", id.as_str(), error::QUESTION_ANSWERED),
            ("other", &id, error::QUESTION_NOT_FOUND),
            ("cron", "unknown", error::QUESTION_NOT_FOUND),
        ] {
            let error = hub.answer(topic, id, &yes).unwrap_err();
            assert!(matches!(error, RequestError::Refused(given) if given == refusal));
        }
        // The server does not close it a second time.
        let_time_pass(&hub);
        assert_eq!(
            new(&subscription),
            ["message Install?", "message_clear Yes"]
        );
    }

    #[test]
    fn questions_close_by_themselves() {
        let Fixture { hub, .. } = fixture();
        let subscription = hub.listen(interest(&["cron"], None)).unwrap();
        hub.publish(question(Some(60))).unwrap();
        hub.publish(question(None)).unwrap();

        let_time_pass(&hub);

        assert_eq!(
            new(&subscription),
            ["message Install?", "message Install?", "message_clear "]
        );
    }
}
