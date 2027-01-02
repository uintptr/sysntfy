//! Command line program for an ntfy server.

mod args;
mod ask;
mod client;
mod event;
mod settings;

use std::{
    env,
    fs::File,
    io::{self, IsTerminal, Read, Write},
    ops::ControlFlow,
    path::Path,
    process::ExitCode,
};

use anyhow::{Context, Result, ensure};
use indicatif::ProgressBar;
use jiff::{Timestamp, tz::TimeZone};
use tracing::Level;

use crate::{
    args::{Cli, Command, IconCommand, Notification},
    ask::Outcome,
    client::{Client, MAX_ICON_BYTES, Subscription, TopicIcon},
    event::{Event, Kind, printable},
    settings::{Server, Settings},
};

/// The exit status after an error. 1 and 2 are results of a question.
const FAILURE: u8 = 3;

/// The line for a message: when, where, its identifier, and what it says.
fn describe(event: &Event, zone: &TimeZone) -> String {
    let time = Timestamp::from_second(event.time)
        .unwrap_or_default()
        .to_zoned_datetime(zone.clone())
        .strftime("%F %T");
    let title = event
        .title
        .as_ref()
        .map_or_else(String::new, |title| format!("{title}: "));
    let tags = if event.tags.is_empty() {
        String::new()
    } else {
        format!(" [{}]", event.tags.join(", "))
    };
    let text = format!("{title}{}{tags}", event.message);
    let line = format!("{time} {} {} {text}", event.topic, event.sequence());
    // Otherwise, a message with several lines could pretend to be several messages.
    printable(&line).replace('\n', " ")
}

/// Print events until that fails, such as when the output goes to a program that ended.
fn listen(client: &Client, topics: Vec<String>, since: Option<String>, json: bool) -> Result<()> {
    let subscription = Subscription {
        topics,
        since,
        until: None,
    };
    let zone = TimeZone::system();
    let failure = client.listen(subscription, |line, event| {
        let text = match event.kind {
            Kind::Open | Kind::Keepalive => return ControlFlow::Continue(()),
            _ if json => line.to_owned(),
            Kind::Message => describe(event, &zone),
            Kind::MessageDelete | Kind::MessageClear | Kind::Other => {
                return ControlFlow::Continue(());
            }
        };
        match writeln!(io::stdout(), "{text}") {
            Ok(()) => ControlFlow::Continue(()),
            Err(error) => ControlFlow::Break(error),
        }
    })?;
    failure.map_or(Ok(()), |error| Err(error).context("cannot print"))
}

/// Read a file that is small enough for the picture of a topic.
fn read_picture(path: &Path) -> Result<Vec<u8>> {
    let mut picture = Vec::new();
    // One byte more shows that the file is too large, without reading all of it.
    File::open(path)
        .and_then(|file| file.take(MAX_ICON_BYTES + 1).read_to_end(&mut picture))
        .with_context(|| path.display().to_string())?;
    let is_small = u64::try_from(picture.len()).is_ok_and(|size| size <= MAX_ICON_BYTES);
    ensure!(is_small, "{} is larger than 1 MB", path.display());
    Ok(picture)
}

/// List or change the pictures of topics.
fn icon(client: &Client, command: IconCommand, quiet: bool) -> Result<()> {
    let show = |text: &str| writeln!(io::stdout(), "{}", printable(text)).context("cannot print");
    match command {
        IconCommand::List => {
            for TopicIcon { topic, url } in client.topic_icons()? {
                show(&format!("{topic} {url}"))?;
            }
        }
        IconCommand::Set { topic, file } => {
            let icon = client.set_topic_icon(topic, &read_picture(&file)?)?;
            if !quiet {
                show(&icon.url)?;
            }
        }
        IconCommand::Delete { topic } => client.delete_topic_icon(topic)?,
    }
    Ok(())
}

fn run(cli: Cli) -> Result<ExitCode> {
    let directory = settings::directory()?;
    let path = directory.join("cli.toml");
    let settings = Settings::load(&path)?;
    let server = if let Some(address) = cli.common.server.or(settings.server) {
        // The token of the app's server is not for this one.
        Server {
            address,
            token: None,
        }
    } else {
        if let Some(old) = settings::old_path() {
            settings::ensure_moved(&old, &path)?;
        }
        Server::of_app(directory.join("config.json"))?.with_context(|| {
            format!(
                "which server? Use --server or NTFY_SERVER, add it in the sysntfy app, or write \
                 this to {}: server = \"https://...\"",
                path.display()
            )
        })?
    };
    let client = Client::new(server.address, cli.common.token.or(server.token).as_ref())?;
    let topic = || {
        settings
            .topic
            .clone()
            .with_context(|| format!("which topic? There is none in {}", path.display()))
    };
    let with_topic = |mut notification: Notification| -> Result<Notification> {
        if notification.topic.is_none() {
            notification.topic = Some(topic()?);
        }
        Ok(notification)
    };
    let quiet = cli.common.quiet;
    match cli.command {
        Command::Send(notification) => {
            let event = client.publish(&with_topic(notification)?)?;
            if !quiet {
                writeln!(io::stdout(), "{}", event.id)?;
            }
        }
        Command::Ask {
            notification,
            answers,
        } => {
            // This is only visible in a terminal, and not part of the output.
            let progress = if quiet {
                ProgressBar::hidden()
            } else {
                ProgressBar::new_spinner()
            };
            let (answer, status) =
                match ask::ask(&client, with_topic(notification)?, answers, &progress)? {
                    Outcome::Accepted(answer) => (answer, 0),
                    Outcome::Other(answer) => (answer, 1),
                    Outcome::Unanswered => {
                        tracing::warn!("nobody answered in time, or the question was deleted");
                        (Vec::new(), 2)
                    }
                };
            for part in answer {
                writeln!(io::stdout(), "{}", printable(&part))?;
            }
            return Ok(ExitCode::from(status));
        }
        Command::Delete { topic, ids } => {
            for id in &ids {
                client.delete(&topic, id).with_context(|| id.clone())?;
            }
        }
        Command::Listen {
            topics,
            since,
            json,
        } => {
            let topics = if topics.is_empty() {
                vec![topic()?]
            } else {
                topics
            };
            listen(&client, topics, since, json)?;
        }
        Command::Icon { command } => icon(&client, command, quiet)?,
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let cli = match Cli::read(env::args_os()) {
        Ok(cli) => cli,
        Err(error) => {
            // Nothing can be done if printing it fails. `--help` also gets here.
            let _ = error.print();
            return ExitCode::from(if error.use_stderr() { FAILURE } else { 0 });
        }
    };
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_ansi(io::stderr().is_terminal())
        .without_time()
        .with_target(false)
        .with_max_level(if cli.common.quiet {
            Level::ERROR
        } else {
            Level::WARN
        })
        .init();
    run(cli).unwrap_or_else(|error| {
        tracing::error!("{error:#}");
        ExitCode::from(FAILURE)
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn only_small_files_can_be_pictures() {
        let path = env::temp_dir().join(format!("ntfy-cli-{}-picture", std::process::id()));
        let file = File::create(&path).unwrap();

        for (size, is_accepted) in [(MAX_ICON_BYTES, true), (MAX_ICON_BYTES + 1, false)] {
            file.set_len(size).unwrap();

            assert_eq!(read_picture(&path).is_ok(), is_accepted);
        }

        fs::remove_file(path).unwrap();
        assert!(read_picture(Path::new("/nowhere.png")).is_err());
    }

    #[test]
    fn message_is_described_on_a_line_without_control_characters() {
        let event = Event {
            id: "m2".to_owned(),
            sequence_id: Some("backup".to_owned()),
            topic: "cron".to_owned(),
            title: Some("Backup\u{1b}[31m".to_owned()),
            message: "all\ndone".to_owned(),
            tags: vec!["tada".to_owned()],
            ..Event::default()
        };

        assert_eq!(
            describe(&event, &TimeZone::UTC),
            "1970-01-01 00:00:00 cron backup Backup[31m: all done [tada]"
        );
    }
}
