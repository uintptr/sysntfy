//! Decides which phone gets which notification, and when.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use super::{
    client::{Notification, SendError, Sender},
    payload::{Removals, alert, notification_id, removal},
};
use crate::{
    devices::{Device, Devices},
    event::{Event, now},
};

/// How long Apple keeps a notification about removals for a phone that is off, in seconds.
const EXPIRATION: i64 = 12 * 3600;
/// How long a removal waits for others to join it.
const REMOVAL_DELAY: Duration = Duration::from_secs(2);
/// Most removals in one notification. Each takes 78 bytes, and Apple allows 4096. The app finds out
/// about older ones when it asks the server for news.
const REMOVAL_LIMIT: usize = 40;
/// Name of all notifications about removals, so that a newer one replaces an older one.
const REMOVAL_ID: &str = "removals";
/// The waits before each new try, if something failed that may pass.
const RETRY_DELAYS: [Duration; 4] = [
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_mins(2),
    Duration::from_mins(10),
];

/// A message on its way to one phone.
struct Alert {
    /// Identifier of the phone. Its token can change while this waits, so it is looked up each time.
    phone: String,
    message: Arc<Event>,
    /// How many tries failed.
    failures: usize,
    /// When to try again.
    due: Instant,
}

/// What is remembered about a phone between messages.
#[derive(Default)]
struct Phone {
    /// Notifications to remove that no alert has taken along yet.
    removals: Removals,
    /// When to send them without an alert, unless that is done.
    due: Option<Instant>,
}

/// One thread does all the work, so each phone gets everything in order.
///
/// This is only in memory. After a restart, phones find out what they missed when the app asks for
/// news.
struct Service<S> {
    sender: S,
    devices: Arc<Devices>,
    base_url: String,
    /// By the identifier of the phone.
    phones: HashMap<String, Phone>,
    /// What failed, and is tried again.
    waiting: Vec<Alert>,
}

impl<S> Service<S>
where
    S: Sender,
{
    /// Look up a phone. If it is gone, what waits for it is dropped.
    fn device(&mut self, id: &str) -> Option<Device> {
        match self.devices.device(id) {
            Ok(None) => {
                self.phones.remove(id);
                self.waiting.retain(|alert| alert.phone != id);
                None
            }
            Ok(device) => device,
            Err(error) => {
                tracing::warn!(%error, "cannot look up a phone");
                None
            }
        }
    }

    /// Forget a phone that Apple does not know anymore.
    ///
    /// Returns whether it is still there, since it got a new token in the meantime. What waits for
    /// it is then sent to that one.
    fn forget(&mut self, device: &Device, reason: &str) -> bool {
        if let Err(error) = self.devices.forget(device) {
            tracing::warn!(%error, "cannot forget a phone");
            return false;
        }
        let is_there = self.device(&device.id).is_some();
        if !is_there {
            tracing::info!(reason, "forgot a phone");
        }
        is_there
    }

    /// Show a message on a phone. Removals that wait for this phone go along.
    fn send_alert(&mut self, mut alert_: Alert) {
        let Some(device) = self.device(&alert_.phone) else {
            return;
        };
        let message = &alert_.message;
        let removals = self
            .phones
            .get(&device.id)
            .map(|phone| phone.removals.clone())
            .unwrap_or_default();
        let notification = Notification {
            id: notification_id(message),
            expires: message
                .expires
                .unwrap_or_else(|| now().saturating_add(EXPIRATION)),
            payload: alert(message, &self.base_url, &removals).to_string(),
        };
        match self.sender.send(&device, &notification) {
            Ok(()) => {
                tracing::debug!(id = message.id, "sent a notification to a phone");
                self.phones.remove(&device.id);
            }
            Err(SendError::Gone(reason)) => {
                if self.forget(&device, &reason) {
                    alert_.due = Instant::now();
                    self.waiting.push(alert_);
                }
            }
            Err(SendError::Temporary(reason)) if alert_.failures < RETRY_DELAYS.len() => {
                let delay = RETRY_DELAYS
                    .get(alert_.failures)
                    .copied()
                    .unwrap_or_default();
                tracing::warn!(reason, ?delay, "cannot send a notification, trying again");
                alert_.failures = alert_.failures.saturating_add(1);
                alert_.due = later(Instant::now(), delay);
                self.waiting.push(alert_);
            }
            Err(error) => tracing::warn!(%error, "cannot send a notification, giving up"),
        }
    }

    /// Remove notifications from a phone.
    ///
    /// Silent notifications would be for this, but iOS often holds them back for many minutes. So
    /// this is a normal one without sound, which the app takes away as soon as it is there.
    ///
    /// The removals also go along with the next notification, in case this one gets lost. Removing a
    /// notification twice does no harm.
    fn send_removals(&mut self, id: &str) {
        // This comes first: what stays due would be tried again without a break.
        if let Some(phone) = self.phones.get_mut(id) {
            phone.due = None;
        }
        let Some(device) = self.device(id) else {
            return;
        };
        let Some(phone) = self.phones.get(id) else {
            return;
        };
        let notification = Notification {
            id: REMOVAL_ID.to_owned(),
            expires: now().saturating_add(EXPIRATION),
            payload: removal(&phone.removals).to_string(),
        };
        match self.sender.send(&device, &notification) {
            Ok(()) => tracing::debug!("asked a phone to remove notifications"),
            Err(SendError::Gone(reason)) => {
                if self.forget(&device, &reason)
                    && let Some(phone) = self.phones.get_mut(id)
                {
                    phone.due = Some(Instant::now());
                }
            }
            Err(error) => {
                tracing::warn!(%error, "cannot remove notifications, leaving it to the next one");
            }
        }
    }

    /// Send what happened to the phones that want to know, or plan that.
    fn handle(&mut self, event: &Arc<Event>, now: Instant) {
        let devices = self
            .devices
            .for_topic(&event.topic)
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "cannot look up the phones for a message");
                Vec::new()
            });
        let id = notification_id(event);
        for device in devices {
            // What still waits for the same notification is out of date now.
            self.waiting
                .retain(|alert| alert.phone != device.id || notification_id(&alert.message) != id);
            if let Some(phone) = self.phones.get_mut(&device.id) {
                phone.removals.remove(&id);
            }
            if event.is_removal() {
                let phone = self.phones.entry(device.id).or_default();
                phone.remove(id.clone(), event.time, now);
            } else {
                self.send_alert(Alert {
                    phone: device.id,
                    message: Arc::clone(event),
                    failures: 0,
                    due: now,
                });
            }
        }
    }

    /// When something is due, if anything is waiting.
    fn next_due(&self) -> Option<Instant> {
        let alerts = self.waiting.iter().map(|alert| alert.due);
        let removals = self.phones.values().filter_map(|phone| phone.due);
        alerts.chain(removals).min()
    }

    /// Send everything that is due.
    fn handle_due(&mut self, now: Instant) {
        let due: Vec<Alert> = self
            .waiting
            .extract_if(.., |alert| alert.due <= now)
            .collect();
        for alert in due {
            self.send_alert(alert);
        }
        let phones: Vec<String> = self
            .phones
            .iter()
            .filter(|(_, phone)| phone.due.is_some_and(|due| due <= now))
            .map(|(id, _)| id.clone())
            .collect();
        for id in phones {
            self.send_removals(&id);
        }
    }

    /// Work until nothing can come anymore.
    fn run(mut self, events: &Receiver<Arc<Event>>) {
        loop {
            let event = match self.next_due() {
                None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(due) => events.recv_timeout(due.saturating_duration_since(Instant::now())),
            };
            match event {
                Ok(event) => self.handle(&event, Instant::now()),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.handle_due(Instant::now());
        }
    }
}

/// A time after another. Without a number for it, which takes ages, there is no delay.
fn later(time: Instant, delay: Duration) -> Instant {
    time.checked_add(delay).unwrap_or(time)
}

impl Phone {
    /// Plan the removal of a notification.
    fn remove(&mut self, id: String, time: i64, now: Instant) {
        self.removals.insert(id, time);
        if self.removals.len() > REMOVAL_LIMIT
            && let Some(oldest) = self
                .removals
                .iter()
                .min_by_key(|(_, time)| **time)
                .map(|(id, _)| id.clone())
        {
            self.removals.remove(&oldest);
        }
        self.due.get_or_insert_with(|| later(now, REMOVAL_DELAY));
    }
}

/// Start the thread that sends notifications to phones.
///
/// # Arguments
///
/// * `sender` - What sends them
/// * `devices` - The phones
/// * `base_url` - Address of this server, as it is in the app
/// * `events` - What happens. The thread ends when this ends
///
/// # Errors
///
/// Returns an error if there cannot be another thread.
pub fn start<S>(
    sender: S,
    devices: Arc<Devices>,
    base_url: String,
    events: Receiver<Arc<Event>>,
) -> std::io::Result<JoinHandle<()>>
where
    S: Sender + Send + 'static,
{
    let service = Service {
        sender,
        devices,
        base_url,
        phones: HashMap::new(),
        waiting: Vec::new(),
    };
    thread::Builder::new()
        .name("phones".to_owned())
        .spawn(move || service.run(&events))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{devices::Registration, event::Kind};
    use serde_json::{Value, json};
    use std::{cell::RefCell, sync::mpsc::sync_channel};

    /// Records what is sent, and fails as planned.
    #[derive(Default)]
    struct Fake {
        sent: RefCell<Vec<(String, Notification)>>,
        failures: RefCell<Vec<SendError>>,
        /// If this is set, the phone gets the token "t2" while the next notification is on its way.
        renewal: RefCell<Option<Arc<Devices>>>,
    }

    impl Sender for Fake {
        fn send(&self, device: &Device, notification: &Notification) -> Result<(), SendError> {
            self.sent
                .borrow_mut()
                .push((device.token.clone(), notification.clone()));
            if let Some(devices) = self.renewal.take() {
                renew(&devices);
            }
            self.failures.borrow_mut().pop().map_or(Ok(()), Err)
        }
    }

    fn register(devices: &Devices, id: Option<&str>, token: &str, topic: &str) {
        let registration: Registration = serde_json::from_value(json!({
            "id": id,
            "fid": token,
            "platform": "apns",
            "delivery": "device",
            "topics": [{"topic": topic}],
        }))
        .unwrap();
        devices.register(&registration).unwrap();
    }

    /// Give the phone that wants "cron" the token "t2".
    fn renew(devices: &Devices) {
        let phone = devices.for_topic("cron").unwrap().remove(0);
        register(devices, Some(&phone.id), "t2", "cron");
    }

    /// A service with one phone that wants "cron".
    fn service() -> Service<Fake> {
        let devices = Devices::in_memory();
        register(&devices, None, "t1", "cron");
        Service {
            sender: Fake::default(),
            devices: Arc::new(devices),
            base_url: "https://ntfy.example.com".to_owned(),
            phones: HashMap::new(),
            waiting: Vec::new(),
        }
    }

    fn event(kind: Kind, sequence: &str) -> Arc<Event> {
        Arc::new(Event {
            sequence_id: Some(sequence.to_owned()),
            time: 5,
            expires: Some(50),
            ..Event::new(kind, "cron")
        })
    }

    fn name(sequence: &str) -> String {
        notification_id(&event(Kind::Message, sequence))
    }

    /// Take what was sent: to which phone, the name, and the removals in it.
    fn sent(service: &Service<Fake>) -> Vec<(String, String, Vec<String>)> {
        service
            .sender
            .sent
            .take()
            .into_iter()
            .map(|(token, notification)| {
                let payload: Value = serde_json::from_str(&notification.payload).unwrap();
                let removals = payload.pointer("/ntfy/remove").and_then(Value::as_object);
                let removals = removals.into_iter().flatten().map(|(id, _)| id.clone());
                (token, notification.id, removals.collect())
            })
            .collect()
    }

    fn after(seconds: u64) -> Instant {
        later(Instant::now(), Duration::from_secs(seconds))
    }

    #[test]
    fn messages_go_to_the_phones_of_their_topic() {
        let mut service = service();
        register(&service.devices, None, "t2", "other");

        service.handle(&event(Kind::Message, "a"), Instant::now());

        let notifications = service.sender.sent.borrow().clone();
        assert_eq!(notifications.first().unwrap().1.expires, 50);
        assert_eq!(sent(&service), [("t1".to_owned(), name("a"), vec![])]);
        assert_eq!(service.next_due(), None);
    }

    #[test]
    fn removals_wait_for_others() {
        let mut service = service();
        service.handle(&event(Kind::MessageDelete, "a"), Instant::now());
        service.handle(&event(Kind::MessageClear, "b"), Instant::now());

        service.handle_due(after(1));
        assert_eq!(sent(&service), []);
        service.handle_due(after(3));

        let mut names = vec![name("a"), name("b")];
        names.sort();
        assert_eq!(
            sent(&service),
            [("t1".to_owned(), REMOVAL_ID.to_owned(), names.clone())]
        );
        assert_eq!(service.next_due(), None);
        // In case that one got lost, the next message takes them along once more.
        service.handle(&event(Kind::Message, "c"), Instant::now());
        service.handle(&event(Kind::Message, "d"), Instant::now());
        assert_eq!(
            sent(&service),
            [
                ("t1".to_owned(), name("c"), names),
                ("t1".to_owned(), name("d"), vec![])
            ]
        );
    }

    #[test]
    fn an_update_cancels_the_removal_of_its_notification() {
        let mut service = service();
        service.handle(&event(Kind::MessageDelete, "a"), Instant::now());

        service.handle(&event(Kind::Message, "a"), Instant::now());
        service.handle_due(after(3));

        assert_eq!(sent(&service), [("t1".to_owned(), name("a"), vec![])]);
    }

    #[test]
    fn only_the_newest_removals_fit() {
        let mut service = service();
        for number in 0..=REMOVAL_LIMIT {
            let removal = Event {
                time: i64::try_from(number).unwrap(),
                ..Event::clone(&event(Kind::MessageDelete, &number.to_string()))
            };
            service.handle(&Arc::new(removal), Instant::now());
        }

        service.handle_due(after(3));

        let (_, _, removals) = sent(&service).remove(0);
        assert_eq!(removals.len(), REMOVAL_LIMIT);
        assert!(!removals.contains(&name("0")));
        let payload = removal(&service.phones.values().next().unwrap().removals);
        assert!(payload.to_string().len() <= 4096);
    }

    #[test]
    fn temporary_failures_are_tried_again() {
        let mut service = service();
        let failure = || SendError::Temporary(String::new());
        *service.sender.failures.borrow_mut() = vec![failure(), failure()];

        service.handle(&event(Kind::Message, "a"), Instant::now());
        service.handle_due(after(4));
        assert_eq!(sent(&service).len(), 1);
        service.handle_due(after(6));
        assert_eq!(sent(&service).len(), 1);
        service.handle_due(after(29));
        assert_eq!(sent(&service).len(), 0);
        service.handle_due(after(31));

        assert_eq!(sent(&service).len(), 1);
        assert_eq!(service.next_due(), None);
    }

    #[test]
    fn messages_that_were_deleted_are_not_tried_again() {
        let mut service = service();
        *service.sender.failures.borrow_mut() = vec![SendError::Temporary(String::new())];
        service.handle(&event(Kind::Message, "a"), Instant::now());
        assert_eq!(sent(&service).len(), 1);

        service.handle(&event(Kind::MessageDelete, "a"), Instant::now());
        service.handle_due(after(6));

        let names: Vec<String> = sent(&service)
            .into_iter()
            .map(|(_, name, _)| name)
            .collect();
        assert_eq!(names, [REMOVAL_ID]);
    }

    #[test]
    fn phones_without_the_app_are_forgotten() {
        let mut service = service();
        *service.sender.failures.borrow_mut() = vec![SendError::Gone(String::new())];

        service.handle(&event(Kind::Message, "a"), Instant::now());
        service.handle(&event(Kind::Message, "b"), Instant::now());

        assert_eq!(sent(&service).len(), 1);
        assert!(service.devices.for_topic("cron").unwrap().is_empty());
    }

    #[test]
    fn what_waits_goes_to_the_new_token_of_a_phone() {
        let mut service = service();
        *service.sender.failures.borrow_mut() = vec![SendError::Temporary(String::new())];
        service.handle(&event(Kind::Message, "a"), Instant::now());
        service.handle(&event(Kind::MessageDelete, "b"), Instant::now());
        assert_eq!(sent(&service).len(), 1);

        renew(&service.devices);
        service.handle_due(after(3));
        service.handle_due(after(6));

        assert_eq!(
            sent(&service),
            [
                ("t2".to_owned(), REMOVAL_ID.to_owned(), vec![name("b")]),
                ("t2".to_owned(), name("a"), vec![name("b")])
            ]
        );
    }

    #[test]
    fn a_phone_with_a_new_token_is_not_forgotten() {
        for kind in [Kind::Message, Kind::MessageDelete] {
            let mut service = service();
            *service.sender.failures.borrow_mut() = vec![SendError::Gone(String::new())];
            *service.sender.renewal.borrow_mut() = Some(Arc::clone(&service.devices));

            service.handle(&event(kind, "a"), Instant::now());
            service.handle_due(after(3));
            service.handle_due(after(3));

            let tokens: Vec<String> = sent(&service)
                .into_iter()
                .map(|(token, ..)| token)
                .collect();
            assert_eq!(tokens, ["t1", "t2"]);
            assert_eq!(service.next_due(), None);
        }
    }

    #[test]
    fn nothing_waits_for_a_phone_that_left() {
        let mut service = service();
        *service.sender.failures.borrow_mut() = vec![SendError::Temporary(String::new())];
        service.handle(&event(Kind::Message, "a"), Instant::now());
        service.handle(&event(Kind::MessageDelete, "b"), Instant::now());
        assert_eq!(sent(&service).len(), 1);
        let phone = service.devices.for_topic("cron").unwrap().remove(0);

        service.devices.remove(&phone.id).unwrap();
        service.handle_due(after(3));

        assert_eq!(sent(&service), []);
        assert_eq!(service.next_due(), None);
    }

    #[test]
    fn what_waits_is_sent_before_the_end() {
        let Service { devices, .. } = service();
        let (queue, events) = sync_channel(10);
        queue.send(event(Kind::Message, "a")).unwrap();
        drop(queue);

        let thread = start(Fake::default(), devices, String::new(), events).unwrap();

        thread.join().unwrap();
    }
}
