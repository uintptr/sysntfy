//! Questions, which ntfy does not have. A question is one of the actions of a message.
//!
//! The answer is a [`Kind::MessageClear`] event for that message, with an action that has the answer.
//! So everything that this event does also happens for an answered question, on all devices: it counts
//! as read, and its notification goes away. A question that nobody answers in time is closed by the
//! same event, without an answer.

use std::collections::HashSet;

use serde::Deserialize;

use crate::{
    error::{self, Refusal},
    event::{Action, Event, Kind, random_id},
};

/// Kind of the action that asks something.
pub const QUESTION: &str = "question";
/// Kind of the action that has an answer.
pub const ANSWER: &str = "answer";

const CHOICE_LIMIT: usize = 10;
const CHOICE_LENGTH_LIMIT: usize = 100;
const ID_LENGTH: usize = 10;

/// What someone answers: one or more of the choices, something typed, or both.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Answer {
    /// The choices.
    pub choices: Vec<String>,
    /// What was typed.
    pub text: String,
}

fn check_question(question: &mut Action) -> Result<(), String> {
    if question.choices.is_empty() && !question.text {
        return Err(
            "a question needs 'choices', or 'text' to let the user type the answer".to_owned(),
        );
    }
    if question.choices.len() > CHOICE_LIMIT {
        return Err(format!("only {CHOICE_LIMIT} choices allowed"));
    }
    if question.multiple && question.choices.is_empty() {
        return Err("parameter 'multiple' needs 'choices'".to_owned());
    }
    question.timeout = question.timeout.filter(|timeout| *timeout != 0);
    if question.timeout.is_some_and(i64::is_negative) {
        return Err("parameter 'timeout' cannot be negative".to_owned());
    }
    // Only the server knows this, see `set_deadline`.
    question.deadline = None;
    let mut seen = HashSet::new();
    for choice in &mut question.choices {
        *choice = choice.trim().to_owned();
        if !(1..=CHOICE_LENGTH_LIMIT).contains(&choice.chars().count()) {
            return Err(format!(
                "choices must have 1 to {CHOICE_LENGTH_LIMIT} characters"
            ));
        }
        if !seen.insert(choice.as_str()) {
            return Err(format!("choice '{choice}' is there twice"));
        }
    }
    Ok(())
}

/// Check the questions among the actions of a new message, of which there can be one.
///
/// # Arguments
///
/// * `actions` - The actions, whose choices lose the spaces around them
///
/// # Errors
///
/// Returns what is wrong, for the person who wrote the question.
pub fn check(actions: &mut [Action]) -> Result<(), String> {
    let mut questions = actions.iter_mut().filter(|action| action.kind == QUESTION);
    let Some(question) = questions.next() else {
        return Ok(());
    };
    if questions.next().is_some() {
        return Err("only one question allowed".to_owned());
    }
    check_question(question)
}

/// Calculate until when the question of a new message can be answered, if it has one.
///
/// # Arguments
///
/// * `message` - The message, with the time when the server forgets it
///
/// # Returns
///
/// That time, or `None` if there is no question, or if it has no limit
///
/// # Errors
///
/// Returns a refusal if the server does not keep the message that long.
pub fn set_deadline(message: &mut Event) -> Result<Option<i64>, Refusal> {
    let (time, expires) = (message.time, message.expires);
    let Some(question) = message
        .actions
        .iter_mut()
        .find(|action| action.kind == QUESTION)
    else {
        return Ok(None);
    };
    let Some(expires) = expires else {
        return Err(error::QUESTION_INVALID.because("a message with a question must be cached"));
    };
    question.deadline = question.timeout.map(|timeout| time.saturating_add(timeout));
    if question
        .deadline
        .is_some_and(|deadline| deadline >= expires)
    {
        return Err(error::QUESTION_INVALID
            .because("the timeout is longer than the server keeps the message"));
    }
    Ok(question.deadline)
}

/// Check whether a question can still be answered.
///
/// # Arguments
///
/// * `message` - The message with the question
/// * `events` - What happened in its topic since the second in which it was sent
/// * `now` - The current time, in seconds since the Unix epoch
///
/// # Returns
///
/// The question
///
/// # Errors
///
/// Returns a refusal if it is not a question, or not an open one.
pub fn open<'a>(message: &'a Event, events: &[Event], now: i64) -> Result<&'a Action, Refusal> {
    let question = message.action(QUESTION).ok_or(error::QUESTION_NOT_FOUND)?;
    // What came before the question in the same second does not count. A message for later is not
    // there at all.
    let position = events
        .iter()
        .position(|event| event.id == message.id)
        .ok_or(error::QUESTION_NOT_FOUND)?;
    for event in events
        .iter()
        .skip(position.saturating_add(1))
        .filter(|event| event.sequence() == message.sequence())
    {
        if event.kind != Kind::MessageClear {
            // It was deleted, or there is an update.
            return Err(error::QUESTION_CLOSED);
        }
        if event.action(ANSWER).is_some() {
            return Err(error::QUESTION_ANSWERED);
        }
    }
    if question.deadline.is_some_and(|deadline| now >= deadline) {
        return Err(error::QUESTION_CLOSED);
    }
    Ok(question)
}

impl Answer {
    /// Check the answer, and turn it into the action that everybody gets.
    ///
    /// # Arguments
    ///
    /// * `question` - What it answers
    ///
    /// # Returns
    ///
    /// The action, and the answer as text
    ///
    /// # Errors
    ///
    /// Returns a refusal if the answer does not fit the question.
    pub fn check(&self, question: &Action) -> Result<(Action, String), Refusal> {
        let text = self.text.trim();
        let problem = if self.choices.is_empty() && text.is_empty() {
            Some("the answer is empty".to_owned())
        } else if !text.is_empty() && !question.text {
            Some("this question does not allow a typed answer".to_owned())
        } else if !question.multiple
            && self
                .choices
                .len()
                .saturating_add(usize::from(!text.is_empty()))
                > 1
        {
            Some("this question only allows one answer".to_owned())
        } else {
            self.choices
                .iter()
                .find(|choice| !question.choices.contains(choice))
                .map(|choice| format!("'{choice}' is not a choice"))
        };
        if let Some(problem) = problem {
            return Err(error::ANSWER_INVALID.because(problem));
        }
        // In the order of the question, and without duplicates.
        let choices: Vec<String> = question
            .choices
            .iter()
            .filter(|choice| self.choices.contains(choice))
            .cloned()
            .collect();
        let mut parts: Vec<&str> = choices.iter().map(String::as_str).collect();
        if !text.is_empty() {
            parts.push(text);
        }
        let as_text = parts.join(", ");
        let action = Action {
            id: random_id(ID_LENGTH),
            kind: ANSWER.to_owned(),
            value: text.to_owned(),
            choices,
            ..Action::default()
        };
        Ok((action, as_text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(choices: &[&str]) -> Action {
        Action {
            kind: QUESTION.to_owned(),
            choices: choices.iter().map(|&choice| choice.to_owned()).collect(),
            ..Action::default()
        }
    }

    fn asked(timeout: Option<i64>) -> Event {
        Event {
            id: "q1".to_owned(),
            time: 100,
            expires: Some(1000),
            actions: vec![Action {
                timeout,
                ..question(&["Yes", "No"])
            }],
            ..Event::new(Kind::Message, "deploy")
        }
    }

    fn answer(choices: &[&str], text: &str) -> Answer {
        Answer {
            choices: choices.iter().map(|&choice| choice.to_owned()).collect(),
            text: text.to_owned(),
        }
    }

    /// Something that happened to the question after it was asked.
    fn later(kind: Kind, actions: Vec<Action>) -> Event {
        Event {
            sequence_id: Some("q1".to_owned()),
            actions,
            ..Event::new(kind, "deploy")
        }
    }

    #[test]
    fn questions_are_checked() {
        let long = "x".repeat(101);
        for (wrong, expected) in [
            (question(&[]), "needs 'choices'"),
            (question(&["a"; 11]), "only 10 choices"),
            (question(&["a", " a "]), "twice"),
            (question(&[" "]), "1 to 100"),
            (question(&[&long]), "1 to 100"),
            (
                Action {
                    text: true,
                    multiple: true,
                    ..question(&[])
                },
                "'multiple' needs",
            ),
            (
                Action {
                    timeout: Some(-1),
                    ..question(&["a"])
                },
                "negative",
            ),
        ] {
            let error = check(&mut [wrong]).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        let error = check(&mut [question(&["a"]), question(&["a"])]).unwrap_err();
        assert_eq!(error, "only one question allowed");
        check(&mut [Action::default()]).unwrap();
    }

    #[test]
    fn only_the_server_sets_the_deadline() {
        let mut actions = [Action {
            deadline: Some(5),
            timeout: Some(0),
            ..question(&[" a "])
        }];

        check(&mut actions).unwrap();

        assert_eq!(actions, [question(&["a"])]);
        assert_eq!(set_deadline(&mut asked(None)).unwrap(), None);
        let mut message = asked(Some(60));
        assert_eq!(set_deadline(&mut message).unwrap(), Some(160));
        assert_eq!(message.action(QUESTION).unwrap().deadline, Some(160));
    }

    #[test]
    fn questions_must_be_stored_until_their_deadline() {
        assert!(set_deadline(&mut asked(Some(900))).is_err());
        assert!(
            set_deadline(&mut Event {
                expires: None,
                ..asked(None)
            })
            .is_err()
        );
    }

    #[test]
    fn questions_are_open_until_something_happens() {
        let message = asked(Some(60));
        let mut actions = message.clone();
        set_deadline(&mut actions).unwrap();
        let message = actions;
        let answered = Action {
            kind: ANSWER.to_owned(),
            ..Action::default()
        };
        let state = |event: Option<Event>, now| {
            // The first event is from the same second, but before the question.
            let mut events = vec![later(Kind::MessageDelete, Vec::new()), message.clone()];
            events.extend(event);
            open(&message, &events, now).map(|_| ())
        };

        assert_eq!(state(None, 159), Ok(()));
        // Someone saw the question, but did not answer it.
        assert_eq!(
            state(Some(later(Kind::MessageClear, Vec::new())), 159),
            Ok(())
        );
        assert_eq!(state(None, 160), Err(error::QUESTION_CLOSED));
        assert_eq!(
            state(Some(later(Kind::MessageClear, vec![answered])), 101),
            Err(error::QUESTION_ANSWERED)
        );
        for kind in [Kind::MessageDelete, Kind::Message] {
            assert_eq!(
                state(Some(later(kind, Vec::new())), 101),
                Err(error::QUESTION_CLOSED)
            );
        }
        assert_eq!(open(&message, &[], 101), Err(error::QUESTION_NOT_FOUND));
    }

    #[test]
    fn answers_have_the_order_of_the_question() {
        let question = Action {
            multiple: true,
            text: true,
            ..question(&["a", "b", "c"])
        };

        let (action, text) = answer(&["c", "a", "c"], " more ").check(&question).unwrap();

        assert_eq!(action.choices, ["a", "c"]);
        assert_eq!(action.value, "more");
        assert_eq!(text, "a, c, more");
    }

    #[test]
    fn answers_have_to_fit_the_question() {
        let with_text = Action {
            text: true,
            ..question(&["a", "b"])
        };
        for (question, answer, expected) in [
            (question(&["a"]), answer(&[], " "), "empty"),
            (question(&["a"]), answer(&[], "x"), "typed answer"),
            (
                question(&["a", "b"]),
                answer(&["a", "b"], ""),
                "only allows one",
            ),
            (with_text, answer(&["a"], "x"), "only allows one"),
            (question(&["a"]), answer(&["x"], ""), "'x' is not a choice"),
        ] {
            let error = answer.check(&question).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }
}
