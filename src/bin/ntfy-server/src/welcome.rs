//! The start page for browsers, with what the server is doing.
//!
//! Without the feed, it only has numbers. Since there are no logins, whoever knows the name of a topic
//! can read it, so the names are not there.

use std::time::Duration;

use maud::{Html, html};

use crate::{
    config::Feed,
    store::{RECENT_LIMIT, Statistics},
    times, web,
};

/// What the page shows.
pub struct Status {
    /// Numbers about the messages.
    pub messages: Statistics,
    /// How many connections wait for new messages.
    pub listeners: usize,
    /// How many phones get notifications, if this server can send to them.
    pub phones: Option<i64>,
    /// How long the server has been running.
    pub uptime: Duration,
    /// How long messages are kept, in seconds.
    pub keep: i64,
    /// Whether to show all messages.
    pub feed: Feed,
}

/// "1 message", or "2 messages".
fn count_messages(count: i64) -> String {
    format!("{count} message{}", if count == 1 { "" } else { "s" })
}

/// "1 hour", or "2 hours".
fn count_hours(count: usize) -> String {
    format!("{count} hour{}", if count == 1 { "" } else { "s" })
}

/// Messages of the last hours as bars, and as a table for those who cannot see them.
fn render_hours(hours: &[i64]) -> Html {
    let highest = hours.iter().copied().max().unwrap_or_default();
    // In percent, and at least 1 so that even one message can be seen. `checked_div` returns `None`
    // instead of dividing by 0, which is the case without any messages.
    let height = |count: i64| {
        let percent = count.saturating_mul(100).checked_div(highest);
        percent.unwrap_or_default().max(count.min(1))
    };
    let bars = || {
        // The first one is the oldest.
        (1..=hours.len()).rev().zip(hours).map(|(age, count)| {
            let time = match age {
                1 => "in the last hour".to_owned(),
                _ => format!("{} to {age} hours ago", age.saturating_sub(1)),
            };
            (time, *count)
        })
    };
    html! {
        h2 { (count_messages(hours.iter().sum())) " in the last " (count_hours(hours.len())) }
        div.bars aria-hidden="true" {
            @for (time, count) in bars() {
                div {
                    i style={ "height:" (height(count)) "%" } {}
                    span { strong { (count_messages(count)) } (time) }
                }
            }
        }
        p.scale aria-hidden="true" { span { (count_hours(hours.len())) " ago" } span { "now" } }
        details {
            summary { "As a table" }
            table {
                @for (time, count) in bars().filter(|(_, count)| *count > 0) {
                    tr { th scope="row" { (time) } td { (count) } }
                }
            }
        }
    }
}

/// The place for the messages, which `feed.js` adds.
fn render_feed() -> Html {
    html! {
        section.feed {
            h2 { "Live feed" }
            p #feed-state role="status" { "Connecting" }
            ol #feed data-limit=(RECENT_LIMIT) {}
            p.empty { "No messages yet. New ones appear here by themselves." }
            script src="/web/feed.js" {}
        }
    }
}

/// Make the page.
///
/// # Arguments
///
/// * `status` - What it shows
///
/// # Returns
///
/// The page in HTML
pub fn render(status: &Status) -> String {
    let Status { messages, keep, .. } = status;
    // Older messages are not there anymore, and hours without them would look as if there were none.
    // `rchunks` cuts a list into pieces from its end, so the first piece has the last hours.
    let hours = usize::try_from(keep / 3600).unwrap_or(24).clamp(1, 24);
    let hours = messages.hours.rchunks(hours).next().unwrap_or_default();
    // In tenths, since there are no fractions in an `i64`.
    let megabytes = messages.size.saturating_add(99_999) / 100_000;
    let size = format!("{}.{} MB", megabytes / 10, megabytes % 10);
    let figures = [
        (
            "Messages",
            messages.sent.to_string(),
            format!("kept for {}, {size} in all", times::describe(*keep)),
        ),
        (
            "Topics",
            messages.topics.to_string(),
            "with messages".to_owned(),
        ),
        (
            "Waiting",
            messages.scheduled.to_string(),
            "messages for later".to_owned(),
        ),
        (
            "Listening",
            status.listeners.to_string(),
            "connections of apps and scripts".to_owned(),
        ),
        (
            "iPhones",
            status
                .phones
                .map_or_else(|| "Off".to_owned(), |count| count.to_string()),
            match status.phones {
                Some(_) => "with notifications through Apple",
                None => "no key from Apple in server.yml",
            }
            .to_owned(),
        ),
        (
            "Running",
            times::describe(i64::try_from(status.uptime.as_secs()).unwrap_or(i64::MAX)),
            "since the last start".to_owned(),
        ),
    ];
    let content = html! {
        header {
            div {
                h1 { "sysntfy server" }
                p { "Send a message to a topic, and everyone who listens to it gets a notification." }
                p { a.button href="/documentation" { "Documentation" } }
            }
            div.bubble { (render_hours(hours)) }
        }
        main.with-feed[status.feed == Feed::On] {
            @if status.feed == Feed::On { (render_feed()) }
            dl.figures {
                @for (name, value, note) in &figures {
                    div { dt { (name) } dd { (value) } dd { (note) } }
                }
            }
        }
    };
    web::page("sysntfy server", &content).into_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> Status {
        let mut hours = [0; 24];
        hours[0] = 1;
        hours[23] = 4;
        Status {
            messages: Statistics {
                sent: 42,
                scheduled: 3,
                topics: 7,
                size: 1_234_567,
                hours,
            },
            listeners: 5,
            phones: Some(2),
            uptime: Duration::from_secs(277_199),
            keep: 604_800,
            feed: Feed::Off,
        }
    }

    #[test]
    fn the_page_has_all_numbers() {
        let page = render(&status());

        for text in [
            "<dt>Messages</dt><dd>42</dd><dd>kept for 7 days, 1.3 MB in all</dd>",
            "<dt>Topics</dt><dd>7</dd>",
            "<dt>Waiting</dt><dd>3</dd>",
            "<dt>Listening</dt><dd>5</dd>",
            "<dt>iPhones</dt><dd>2</dd>",
            "<dt>Running</dt><dd>3 days 4 hours</dd>",
            "5 messages in the last 24 hours",
            "href=\"/documentation\"",
        ] {
            assert!(page.contains(text), "{text}: {page}");
        }
    }

    #[test]
    fn the_highest_bar_has_the_whole_height() {
        let html = render_hours(&status().messages.hours).into_string();

        assert_eq!(html.matches("height:0%").count(), 22);
        assert!(
            html.contains("height:25%\"></i><span><strong>1 message</strong>23 to 24 hours ago")
        );
        assert!(
            html.contains("height:100%\"></i><span><strong>4 messages</strong>in the last hour")
        );
        // Hours without messages are not in the table.
        assert_eq!(html.matches("<tr>").count(), 2);
    }

    #[test]
    fn one_message_has_a_bar_next_to_many() {
        let mut hours = [0; 24];
        hours[0] = 1;
        hours[1] = 5000;

        assert!(
            render_hours(&hours)
                .into_string()
                .contains("height:1%\"></i><span><strong>1 message<")
        );
    }

    #[test]
    fn only_hours_whose_messages_are_kept_have_a_bar() {
        for (keep, heading, bars) in [
            (604_800, "5 messages in the last 24 hours", 24),
            (43_200, "1 message in the last 12 hours", 12),
            (600, "1 message in the last 1 hour", 1),
        ] {
            let mut status = Status { keep, ..status() };
            status.messages.hours = [0; 24];
            status.messages.hours[0] = 4;
            status.messages.hours[23] = 1;
            let page = render(&status);

            assert!(page.contains(heading), "{heading}: {page}");
            assert_eq!(page.matches("<i style=").count(), bars);
        }
    }

    #[test]
    fn a_new_server_has_a_page_too() {
        let page = render(&Status {
            messages: Statistics {
                sent: 0,
                scheduled: 0,
                topics: 0,
                size: 0,
                hours: [0; 24],
            },
            phones: None,
            uptime: Duration::ZERO,
            ..status()
        });

        assert!(page.contains("0 messages in the last 24 hours"));
        assert!(page.contains("<dt>iPhones</dt><dd>Off</dd>"));
        assert!(page.contains("<dt>Running</dt><dd>0 minutes</dd>"));
    }
}
