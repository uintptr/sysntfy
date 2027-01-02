//! The start page for browsers, with what the server is doing.
//!
//! Without the feed, it only has numbers. Since there are no logins, whoever knows the name of a topic
//! can read it, so the names are not there.

use std::time::Duration;

use maud::{Html, html};

use crate::{
    config::Feed,
    publish::MESSAGE_LIMIT,
    store::{Count, RECENT_LIMIT, Statistics},
    times::{self, Period},
    web,
};

/// For how many seconds the chart can show messages with one click, if they are kept for longer.
const PERIODS: [i64; 5] = [3600, 21_600, 86_400, 259_200, 604_800];

/// What the page shows.
pub struct Status {
    /// Numbers about the messages.
    pub messages: Statistics,
    /// The time that the chart shows.
    pub period: Period,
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
    /// The topics that the form suggests.
    pub topics: Vec<String>,
}

/// "1 message", or "2 messages".
fn count_messages(count: i64) -> String {
    format!("{count} message{}", if count == 1 { "" } else { "s" })
}

/// What changes the time of the chart. `chart.js` makes this work without a new page.
fn render_periods(period: Period, keep: i64) -> Html {
    // The last one has all messages.
    let periods = PERIODS.into_iter().filter(|length| *length < keep);
    let periods: Vec<Period> = periods.chain([keep]).map(Period::new).collect();
    let (number, unit) = period.words();
    // An attribute in square brackets is only there for `Some`.
    let current = |is_current: bool| is_current.then_some("true");
    html! {
        fieldset.periods aria-label="Time of the chart" {
            form {
                @for known in &periods {
                    button name="last" value=(known) aria-current=[current(*known == period)] {
                        (known)
                    }
                }
            }
            details {
                summary aria-current=[current(!periods.contains(&period))] { "Other" }
                form {
                    span { "The last" }
                    input name="last" type="number" min="1" max="9999" required value=(number)
                        aria-label="Number";
                    select name="unit" aria-label="Unit" {
                        @for known in ["minute", "hour", "day"] {
                            option selected[known == unit] { (known) "s" }
                        }
                    }
                    button { "Show" }
                    small { "Messages are kept for " (times::describe(keep)) "." }
                }
            }
        }
    }
}

/// Messages in each piece of a period as bars, and as a table for those who cannot see them.
///
/// Only the browser knows the time zone, so `chart.js` writes the times.
fn render_chart(counts: &[Count], period: Period, keep: i64) -> Html {
    let highest = counts.iter().map(|count| count.messages).max();
    // In percent, and at least 1 so that even one message can be seen. `checked_div` returns `None`
    // instead of dividing by 0, which is the case without any messages.
    let height = |messages: i64| {
        let percent = messages
            .saturating_mul(100)
            .checked_div(highest.unwrap_or_default());
        percent.unwrap_or_default().max(messages.min(1))
    };
    let sum = counts.iter().map(|count| count.messages).sum();
    let name = period.to_string();
    html! {
        h2 { (count_messages(sum)) " in the last " (name.strip_prefix("1 ").unwrap_or(&name)) }
        (render_periods(period, keep))
        div.bars aria-hidden="true" {
            // The oldest one is on the left.
            @for Count { start, end, messages } in counts.iter().rev() {
                div {
                    i style={ "height:" (height(*messages)) "%" } {}
                    span {
                        strong { (count_messages(*messages)) }
                        time data-start=(start) data-end=(end) {}
                    }
                }
            }
        }
        p.scale aria-hidden="true" { span { (name) " ago" } span { "now" } }
        details {
            summary { "As a table" }
            table {
                @for Count { start, end, messages } in counts.iter().rev() {
                    @if *messages > 0 {
                        tr {
                            th scope="row" { time data-start=(start) data-end=(end) {} }
                            td { (messages) }
                        }
                    }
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

/// The form that sends a message, which `send.js` opens.
///
/// The browser shows `topics` below the field for the topic, where any other one can be typed as well.
fn render_form(topics: &[String]) -> Html {
    let priorities = [
        (5, "Urgent"),
        (4, "High"),
        (3, "Normal"),
        (2, "Low"),
        (1, "Lowest"),
    ];
    html! {
        dialog #send aria-labelledby="send-title" {
            form {
                h2 #send-title { "Send a message" }
                // `send.js` turns this off while it sends.
                fieldset {
                    label {
                        "Topic"
                        // These are the rules of `is_name`.
                        input name="topic" list="topics" required maxlength="64"
                            pattern="[A-Za-z0-9_\\-]+" autocapitalize="none" spellcheck="false"
                            title="Letters without accents, digits, - and _";
                    }
                    datalist #topics {
                        @for topic in topics { option value=(topic) {} }
                    }
                    label { "Title, if you want one" input name="title" autocomplete="off"; }
                    label {
                        "Message"
                        textarea name="message" required rows="4" data-limit=(MESSAGE_LIMIT) {}
                    }
                    label {
                        "Priority"
                        select name="priority" {
                            @for (number, name) in priorities {
                                option value=(number) selected[number == 3] { (name) }
                            }
                        }
                    }
                }
                p role="alert" {}
                div {
                    button type="submit" { "Send" }
                    button #close-send type="button" { "Cancel" }
                }
            }
        }
        script src="/web/send.js" {}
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
                p.buttons {
                    button.button #open-send type="button" { "Send a message" }
                    a.button href="/documentation" { "Documentation" }
                    span #sent role="status" {}
                }
            }
            div.bubble { (render_chart(&messages.counts, status.period, *keep)) }
            script src="/web/chart.js" {}
        }
        (render_form(&status.topics))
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

    const DAY: i64 = 86_400;

    /// The numbers of a period that ends at the time 1,000,000, of which the first one is the newest.
    fn counts(period: Period, messages: &[i64]) -> Vec<Count> {
        let messages = messages.iter().copied().chain(std::iter::repeat(0));
        let pieces = period.pieces(1_000_000).zip(messages);
        pieces
            .map(|((start, end), messages)| Count {
                start,
                end,
                messages,
            })
            .collect()
    }

    fn status() -> Status {
        let period = Period::new(DAY);
        Status {
            messages: Statistics {
                sent: 42,
                scheduled: 3,
                topics: 7,
                size: 1_234_567,
                counts: counts(period, &[4, 1]),
            },
            period,
            listeners: 5,
            phones: Some(2),
            uptime: Duration::from_secs(277_199),
            keep: 604_800,
            feed: Feed::Off,
            topics: Vec::new(),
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
        let period = Period::new(DAY);

        let html = render_chart(&counts(period, &[4, 1]), period, DAY).into_string();

        assert_eq!(html.matches("height:0%").count(), 22);
        // The newest one is at the end.
        let bars = "height:25%\"></i><span><strong>1 message</strong>\
            <time data-start=\"992800\" data-end=\"996400\"></time></span></div>\
            <div><i style=\"height:100%\"></i><span><strong>4 messages</strong>\
            <time data-start=\"996400\" data-end=\"1000000\"></time></span></div></div>";
        assert!(html.contains(bars), "{html}");
        // Times without messages are not in the table.
        assert_eq!(html.matches("<tr>").count(), 2);
    }

    #[test]
    fn one_message_has_a_bar_next_to_many() {
        let period = Period::new(DAY);

        let html = render_chart(&counts(period, &[5000, 1]), period, DAY).into_string();

        assert!(html.contains("height:1%\"></i><span><strong>1 message<"));
    }

    #[test]
    fn the_chart_offers_times_whose_messages_are_kept() {
        for (length, keep, title, names, current) in [
            (
                DAY,
                7 * DAY,
                "24 hours",
                &["1 hour", "6 hours", "24 hours", "3 days", "7 days"][..],
                "value=\"24 hours\" aria-current=\"true\">",
            ),
            (
                43_200,
                43_200,
                "12 hours",
                &["1 hour", "6 hours", "12 hours"],
                "value=\"12 hours\" aria-current=\"true\">",
            ),
            (
                3600,
                3600,
                "hour",
                &["1 hour"],
                "value=\"1 hour\" aria-current=\"true\">",
            ),
            (
                129_600,
                2 * DAY,
                "36 hours",
                &["1 hour", "6 hours", "24 hours", "48 hours"],
                "<summary aria-current=\"true\">Other",
            ),
        ] {
            let period = Period::new(length);

            let html = render_chart(&counts(period, &[]), period, keep).into_string();

            let heading = format!("<h2>0 messages in the last {title}</h2>");
            assert!(html.contains(&heading), "{html}");
            let buttons = html.split("<button name=\"last\" value=\"").skip(1);
            let offered: Vec<&str> = buttons.filter_map(|rest| rest.split('"').next()).collect();
            assert_eq!(offered, names);
            assert!(html.contains(current), "{html}");
            assert_eq!(html.matches("aria-current").count(), 1);
        }
    }

    #[test]
    fn the_form_for_other_times_has_the_current_one() {
        let html = render_periods(Period::new(129_600), 7 * DAY).into_string();

        for text in [
            "value=\"36\"",
            "<option selected>hours</option>",
            "Messages are kept for 7 days.",
        ] {
            assert!(html.contains(text), "{text}: {html}");
        }
    }

    #[test]
    fn the_form_has_what_its_script_needs() {
        let form = render_form(&["backups".to_owned()]).into_string();

        for text in [
            "<dialog id=\"send\"",
            "<datalist id=\"topics\"><option value=\"backups\"></option></datalist>",
            "name=\"topic\" list=\"topics\" required maxlength=\"64\" pattern=\"[A-Za-z0-9_\\-]+\"",
            "name=\"title\"",
            "<fieldset>",
            "name=\"message\" required rows=\"4\" data-limit=\"4096\"",
            "<option value=\"3\" selected>Normal</option>",
            "id=\"close-send\"",
        ] {
            assert!(form.contains(text), "{text}: {form}");
        }
        assert_eq!(form.matches("selected").count(), 1);
    }

    #[test]
    fn a_new_server_has_a_page_too() {
        let page = render(&Status {
            messages: Statistics {
                sent: 0,
                scheduled: 0,
                topics: 0,
                size: 0,
                counts: counts(Period::new(DAY), &[]),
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
