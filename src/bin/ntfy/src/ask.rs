//! Asks a question, and waits for the answer.
//!
//! The server and the sysntfy apps know about questions. The first answer counts, and closes the
//! question on all devices.

use std::{
    ops::ControlFlow,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use indicatif::{ProgressBar, ProgressStyle};
use serde::Serialize;

use crate::{
    args::{Answers, Notification, Priority},
    client::{Client, Subscription},
    event::{Event, Kind},
};

/// The server refuses answers after the timeout. One from the last moment still has to get here.
const GRACE_PERIOD: Duration = Duration::from_secs(2);
const TICK: Duration = Duration::from_millis(100);

/// How a question ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The first choice, or any answer if there is none that stands for "yes".
    Accepted(Vec<String>),
    /// Another answer.
    Other(Vec<String>),
    /// Nobody answered in time, or the question was deleted.
    Unanswered,
}

/// The JSON of a question.
#[derive(Serialize)]
struct Question<'a> {
    /// `flatten` puts the fields of the notification next to the ones in here.
    #[serde(flatten)]
    notification: &'a Notification,
    actions: [QuestionAction; 1],
}

#[derive(Serialize)]
struct QuestionAction {
    action: &'static str,
    choices: Vec<String>,
    multiple: bool,
    text: bool,
    timeout: u64,
}

/// The text of a button, which starts with a capital letter.
fn label(choice: &str) -> String {
    let mut characters = choice.chars();
    characters
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(characters)
        .collect()
}

/// The answer in an event, which is empty if the question was closed without one. `None` if the
/// question is still open.
fn answer(event: &Event, question: &Event, choices: &[String]) -> Option<Vec<String>> {
    if event.sequence() != question.sequence() {
        return None;
    }
    match event.kind {
        Kind::MessageDelete => return Some(Vec::new()),
        Kind::MessageClear => {}
        Kind::Open | Kind::Keepalive | Kind::Message | Kind::Other => return None,
    }
    if let Some(answer) = event.action("answer") {
        let chosen = answer.choices.iter().map(|chosen| {
            let choice = choices.iter().find(|choice| label(choice) == *chosen);
            choice.unwrap_or(chosen).clone()
        });
        return Some(chosen.chain(answer.value.clone()).collect());
    }
    // Somebody marked the question as read, which does not close it. Or else its time is over.
    let deadline = question.action("question")?.deadline?;
    (event.time >= deadline).then(Vec::new)
}

/// Ask a question, and wait for the answer.
///
/// # Arguments
///
/// * `client` - Server to use
/// * `notification` - The question, which needs a topic
/// * `answers` - How it can be answered
/// * `progress` - Shows that this is waiting
///
/// # Errors
///
/// Returns an error if the server cannot be reached, or refuses the question.
pub fn ask(
    client: &Client,
    mut notification: Notification,
    answers: Answers,
    progress: &ProgressBar,
) -> Result<Outcome> {
    // With only a text, there is nothing to choose.
    let choices = match answers.choices {
        Some(choices) => choices.0,
        None if answers.text => Vec::new(),
        None => ["yes", "no"].map(str::to_owned).into(),
    };
    // Something waits for this, so it is louder than other notifications.
    notification.priority.get_or_insert(Priority::High);
    let question = client.publish(&Question {
        notification: &notification,
        actions: [QuestionAction {
            action: "question",
            choices: choices.iter().map(|choice| label(choice)).collect(),
            multiple: answers.multiple,
            text: answers.text,
            timeout: answers.timeout,
        }],
    })?;

    let timeout = Duration::from_secs(answers.timeout);
    let until = Instant::now()
        .checked_add(timeout.saturating_add(GRACE_PERIOD))
        .context("the timeout is too long")?;
    progress.set_style(ProgressStyle::with_template(
        "{spinner} Waiting for an answer, {elapsed} of {msg}",
    )?);
    progress.set_message(format!("{}s", answers.timeout));
    progress.enable_steady_tick(TICK);
    // Starting after the question also finds an answer that comes before the connection.
    let subscription = Subscription {
        topics: vec![question.topic.clone()],
        since: Some(question.id.clone()),
        until: Some(until),
    };
    let given = client.listen(subscription, |_, event| {
        answer(event, &question, &choices).map_or(ControlFlow::Continue(()), ControlFlow::Break)
    });
    progress.finish_and_clear();

    let given = match given {
        Ok(given) => given.unwrap_or_default(),
        Err(error) => {
            // Nobody waits for the answer anymore, so nobody should give one.
            if let Err(error) = client.delete(&question.topic, &question.id) {
                tracing::warn!("the question is still open: {error}");
            }
            return Err(error.into());
        }
    };
    Ok(if given.is_empty() {
        Outcome::Unanswered
    } else if answers.multiple
        || choices.is_empty()
        || given.as_slice() == choices.get(..1).unwrap_or_default()
    {
        Outcome::Accepted(given)
    } else {
        Outcome::Other(given)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::List;
    use crate::client::tests::{line, response, serve};

    /// Events of the topic, of which each one is for the question `q1`.
    fn event(kind: &str, time: i64, actions: &str) -> String {
        format!(
            "{{\"id\":\"e{time}\",\"sequence_id\":\"q1\",\"time\":{time},\"event\":\"{kind}\",\
             \"topic\":\"cron\",\"actions\":[{actions}]}}\n"
        )
    }

    fn notification() -> Notification {
        Notification {
            topic: Some("cron".to_owned()),
            message: Some("Proceed?".to_owned()),
            title: None,
            priority: None,
            tags: None,
            click: None,
            icon: None,
        }
    }

    fn answers(choices: &[&str], (multiple, text): (bool, bool)) -> Answers {
        Answers {
            choices: (!choices.is_empty()).then(|| List(list(choices))),
            multiple,
            text,
            timeout: 10,
        }
    }

    /// Ask a question with a deadline of 100, and return its JSON and the outcome.
    fn exchange(choices: &[&str], options: (bool, bool), events: &str) -> (String, Outcome) {
        let question =
            event("message", 90, r#"{"action":"question","deadline":100}"#).replace("e90", "q1");
        let (client, requests) = serve(vec![
            response("200 OK", &question),
            response("200 OK", &format!("{}{events}", line("open", "o1"))),
        ]);
        let outcome = ask(
            &client,
            notification(),
            answers(choices, options),
            &ProgressBar::hidden(),
        );
        let outcome = outcome.unwrap();

        let mut requests = requests.join().unwrap();
        assert!(requests.remove(1).starts_with("GET /cron/json?since=q1& "));
        (requests.remove(0), outcome)
    }

    fn list(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|&text| text.to_owned()).collect()
    }

    #[test]
    fn asks_for_yes_or_no_by_default() {
        let events = event(
            "message_clear",
            95,
            r#"{"action":"answer","choices":["Yes"]}"#,
        );

        let (request, outcome) = exchange(&[], (false, false), &events);

        assert_eq!(outcome, Outcome::Accepted(list(&["yes"])));
        let question = concat!(
            r#""priority":4,"actions":[{"action":"question","choices":["Yes","No"],"#,
            r#""multiple":false,"text":false,"timeout":10}]}"#
        );
        assert!(request.ends_with(question), "{request}");
    }

    #[test]
    fn only_the_first_choice_is_accepted() {
        let choices = ["rebase", "iOS"];
        let events = event(
            "message_clear",
            95,
            r#"{"action":"answer","choices":["IOS"]}"#,
        );

        let outcome = exchange(&choices, (false, false), &events).1;

        assert_eq!(outcome, Outcome::Other(list(&["iOS"])));
    }

    #[test]
    fn several_choices_and_a_typed_one_are_accepted() {
        let action = r#"{"action":"answer","choices":["B"],"value":"C, or so"}"#;
        let events = event("message_clear", 95, action);

        let outcome = exchange(&["a", "b"], (true, true), &events).1;

        assert_eq!(outcome, Outcome::Accepted(list(&["b", "C, or so"])));
    }

    #[test]
    fn any_text_is_accepted_without_choices() {
        let events = event("message_clear", 95, r#"{"action":"answer","value":"1.0"}"#);

        let outcome = exchange(&[], (false, true), &events).1;

        assert_eq!(outcome, Outcome::Accepted(list(&["1.0"])));
    }

    #[test]
    fn reading_the_question_does_not_close_it_but_the_deadline_and_a_deletion_do() {
        let read = event("message_clear", 95, "");
        let answer = event(
            "message_clear",
            96,
            r#"{"action":"answer","choices":["No"]}"#,
        );

        for (end, expected) in [
            (answer, Outcome::Other(list(&["no"]))),
            (event("message_clear", 100, ""), Outcome::Unanswered),
            (event("message_delete", 96, ""), Outcome::Unanswered),
        ] {
            let events = format!("{}{read}{end}", line("message_delete", "other"));

            assert_eq!(exchange(&[], (false, false), &events).1, expected);
        }
    }

    #[test]
    fn question_is_taken_back_if_the_answer_cannot_arrive() {
        let (client, requests) = serve(vec![
            response("200 OK", &line("message", "q1")),
            response("403 Forbidden", ""),
            response("200 OK", &line("message_delete", "d1")),
        ]);

        let result = ask(
            &client,
            notification(),
            answers(&[], (false, false)),
            &ProgressBar::hidden(),
        );

        assert!(result.is_err());
        let requests = requests.join().unwrap();
        assert!(requests.last().unwrap().starts_with("DELETE /cron/q1 "));
    }
}
