//! The command line, and the one of the Python script `ntfy_send` that this program replaces.

use std::{
    ffi::OsString,
    iter,
    path::{Path, PathBuf},
    time::Duration,
};

use build_info::VERSION;
use clap::{
    Args, CommandFactory, Parser, Subcommand, ValueEnum,
    builder::{PathBufValueParser, StringValueParser, TypedValueParser},
    error::ErrorKind,
};
use secrecy::SecretString;
use serde::Serialize;

/// With a link of this name to the program, it has the options of the script.
const SCRIPT_NAME: &str = "ntfy_send";

/// Longest name of a topic or a notification that a server accepts.
const MAX_NAME_LENGTH: usize = 64;

/// Arguments never have this character, because it is the end of them for the operating system.
const TEXT_MARK: &str = "\0";

const EXAMPLES: &str = "Examples:
  ntfy send builds \"tests are green\" -t CI
  ntfy ask builds \"Deploy to production?\" --timeout 120 && ./deploy.sh
  ntfy ask builds \"Which disks?\" --choices sda,sdb,sdc --multiple
  name=$(ntfy ask builds \"Name of the release?\" --text)
  ntfy listen builds --since 1h
  ntfy icon set builds hammer.png

Exit status of a question:
  0  the first choice, or with --multiple or only --text: any answer
  1  another answer
  2  nobody answered in time, or the question was deleted
  3  error

The server and a topic to use when none is given are in ~/.config/sysntfy/cli.toml, or on a Mac in
~/Library/Application Support/sysntfy/cli.toml:
  server = \"https://ntfy.example.com\"
  topic = \"builds\"
Without a server in there, it is the first one of the sysntfy app, with its access token.";

/// Send notifications, ask questions, and listen to topics of an ntfy server.
#[derive(Debug, Parser)]
#[command(name = "ntfy", version = VERSION, after_help = EXAMPLES)]
pub struct Cli {
    /// Options of all commands.
    #[command(flatten)]
    pub common: Common,
    /// What to do.
    #[command(subcommand)]
    pub command: Command,
}

/// Options of all commands.
#[derive(Debug, Args)]
pub struct Common {
    /// Address of the server
    #[arg(short, long, global = true, env = "NTFY_SERVER")]
    pub server: Option<String>,
    /// Access token, if the topic needs one
    #[arg(long, global = true, env = "NTFY_TOKEN", hide_env_values = true)]
    pub token: Option<SecretString>,
    /// Print nothing but answers, messages, and errors
    #[arg(short, long, global = true)]
    pub quiet: bool,
}

/// What to do.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Send a notification, and print its ID
    Send(Notification),
    /// Ask a question, wait for the answer, and print it
    Ask {
        /// The question, which is also a notification.
        #[command(flatten)]
        notification: Notification,
        /// How it can be answered.
        #[command(flatten)]
        answers: Answers,
    },
    /// Delete notifications on all devices
    Delete {
        /// Topic that they were sent to
        #[arg(value_parser = name)]
        topic: String,
        /// IDs, as printed by `ntfy send` and `ntfy listen`
        #[arg(required = true, value_parser = name)]
        ids: Vec<String>,
    },
    /// Show notifications as they arrive
    Listen {
        /// Topics to listen to
        #[arg(value_parser = name)]
        topics: Vec<String>,
        /// Start with older ones: a duration such as 10m, a Unix time, an ID, or "all"
        #[arg(long, value_parser = name)]
        since: Option<String>,
        /// Print events as JSON, also when a notification was read, answered, or deleted
        #[arg(long)]
        json: bool,
    },
    /// List, set, and delete the pictures of topics
    Icon {
        /// What to do with them.
        #[command(subcommand)]
        command: IconCommand,
    },
}

/// What to do with the pictures of topics. The server adds them to messages without an icon.
#[derive(Debug, Subcommand)]
pub enum IconCommand {
    /// List the topics that have a picture, and its address
    List,
    /// Give a topic a picture, or replace it, and print its address
    Set {
        /// The topic
        #[arg(value_parser = name)]
        topic: String,
        /// PNG or JPEG file with at most 1024 by 1024 pixels and 1 MB, best a square one
        #[arg(value_parser = PathBufValueParser::new().map(unmarked_path))]
        file: PathBuf,
    },
    /// Delete the picture of a topic
    Delete {
        /// The topic
        #[arg(value_parser = name)]
        topic: String,
    },
}

/// A comma-separated list. Empty entries do not count, because scripts can have such a list in a
/// variable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct List(pub Vec<String>);

/// A notification to send. Serde turns it into the JSON that the server expects.
#[derive(Debug, Args, Serialize)]
pub struct Notification {
    /// Topic to send it to. Without one, it goes to the topic in the settings
    #[arg(value_parser = StringValueParser::new().map(unmarked))]
    pub topic: Option<String>,
    /// Text, which has to be there
    #[arg(value_parser = StringValueParser::new().map(unmarked))]
    pub message: Option<String>,
    /// Title
    #[arg(short, long, value_parser = StringValueParser::new().map(unmarked))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Priority
    #[arg(short, long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    /// Comma-separated tags. Names of emojis, such as "warning", are shown as emojis
    #[arg(long, value_parser = StringValueParser::new().map(list))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<List>,
    /// Address to open when the notification is clicked
    #[arg(short, long, value_name = "URL")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click: Option<String>,
    /// Address of a JPEG or PNG to show as icon, which the phone has to be able to reach
    #[arg(short, long, value_name = "URL")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// How urgent a notification is. Comments on the names would be in the help, which they do not need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(into = "u8")]
pub enum Priority {
    Min = 1,
    Low,
    Default,
    High,
    Urgent,
}

// The server wants a number.
impl From<Priority> for u8 {
    fn from(priority: Priority) -> Self {
        priority as Self
    }
}

/// How a question can be answered.
#[derive(Debug, Args)]
pub struct Answers {
    /// Comma-separated answers to choose from, at most 10 [default: yes,no]
    #[arg(long, value_parser = StringValueParser::new().try_map(choices))]
    pub choices: Option<List>,
    /// Allow several of the --choices
    #[arg(long, requires = "choices")]
    pub multiple: bool,
    /// Let people type the answer, or with --choices: another answer
    #[arg(long)]
    pub text: bool,
    /// How long to wait for the answer
    #[arg(long, value_name = "SECONDS", default_value = "300", value_parser = seconds)]
    pub timeout: u64,
}

/// Send a notification to an ntfy server, or ask a question. See `ntfy --help` for newer options.
#[derive(Debug, Parser)]
#[command(name = SCRIPT_NAME, version = VERSION)]
// As in the script, the last one counts if an option is there twice.
#[command(args_override_self = true)]
struct Script {
    #[command(flatten)]
    common: Common,
    #[command(flatten)]
    notification: Notification,
    /// Ask a question, wait for the answer, and print it
    #[arg(short, long)]
    ask: bool,
    #[command(flatten)]
    answers: Answers,
    // From before the server knew about questions. Scripts may still have them.
    #[arg(long = "answer-topic", hide = true)]
    _answer_topic: Option<String>,
    #[arg(long = "no-confirm", hide = true)]
    _no_confirm: bool,
}

/// Check the name of a topic, or anything else that becomes a part of an address.
fn name(text: &str) -> Result<String, &'static str> {
    let is_valid = (1..=MAX_NAME_LENGTH).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    is_valid
        .then(|| text.to_owned())
        .ok_or("use up to 64 letters, digits, '-' or '_'")
}

/// Whether an argument is a text that starts with a hyphen, such as "- disk full" or "-5", and not
/// an option. This is the rule of the script, as Python has it.
fn is_text(argument: &str, short_options: &[char]) -> bool {
    let has_space = |text: &str| text.contains(char::is_whitespace);
    match argument
        .strip_prefix('-')
        .and_then(|rest| rest.chars().next())
    {
        None => false,
        // An option can have a text after "=".
        Some('-') => argument.split('=').next().is_some_and(has_space),
        Some(first) => {
            first.is_ascii_digit() || (has_space(argument) && !short_options.contains(&first))
        }
    }
}

/// Mark a text that starts with a hyphen, since clap would take it for an option.
fn marked(argument: OsString, short_options: &[char]) -> OsString {
    if argument
        .to_str()
        .is_some_and(|text| is_text(text, short_options))
    {
        let mut marked = OsString::from(TEXT_MARK);
        marked.push(argument);
        return marked;
    }
    argument
}

/// The text without the mark.
#[expect(clippy::needless_pass_by_value, reason = "clap passes the value")]
fn unmarked(text: String) -> String {
    text.trim_start_matches(TEXT_MARK).to_owned()
}

/// The name of a file without the mark. A name that is not text has none.
fn unmarked_path(path: PathBuf) -> PathBuf {
    match path.to_str() {
        Some(text) => text.trim_start_matches(TEXT_MARK).into(),
        None => path,
    }
}

/// Read a comma-separated list.
fn list(text: String) -> List {
    let text = unmarked(text);
    let entries = text.split(',').map(str::trim);
    List(
        entries
            .filter(|entry| !entry.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

/// Read a list that has to have something in it.
fn choices(text: String) -> Result<List, &'static str> {
    let list = list(text);
    (!list.0.is_empty())
        .then_some(list)
        .ok_or("the list is empty")
}

/// Read a number of seconds. The server wants a whole one, which is at least 1.
fn seconds(text: &str) -> Result<u64, String> {
    let seconds = text.parse().map_err(|_| "this is not a number")?;
    let time = Duration::try_from_secs_f64(seconds).map_err(|error| error.to_string())?;
    let partial = u64::from(time.subsec_nanos() > 0);
    Ok(time.as_secs().saturating_add(partial).max(1))
}

impl Notification {
    /// Make a single argument the text, and not the topic. Clap could also do this, but then no
    /// option can be between the two.
    fn sort(mut self) -> Result<Self, clap::Error> {
        if self.message.is_none() {
            self.message = self.topic.take();
        }
        if self.message.is_none() {
            let error = "the text is missing\n";
            return Err(clap::Error::raw(ErrorKind::MissingRequiredArgument, error));
        }
        if let Some(Err(reason)) = self.topic.as_deref().map(name) {
            let error = format!("the first argument has to be a topic: {reason}\n");
            return Err(clap::Error::raw(ErrorKind::InvalidValue, error));
        }
        Ok(self)
    }
}

impl Cli {
    /// Read the command line.
    ///
    /// # Arguments
    ///
    /// * `arguments` - Name of the program, and everything after it
    ///
    /// # Errors
    ///
    /// Returns what to print if the arguments are wrong, and also for `--help` and `--version`.
    pub fn read<I>(arguments: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = OsString>,
    {
        let mut arguments = arguments.into_iter().peekable();
        let program = arguments.peek().map(Path::new).and_then(Path::file_stem);
        let is_script = program.is_some_and(|program| program == SCRIPT_NAME);
        let command = if is_script {
            Script::command()
        } else {
            Self::command()
        };
        let short_options: Vec<char> = iter::once(&command)
            .chain(command.get_subcommands())
            .flat_map(clap::Command::get_arguments)
            .filter_map(clap::Arg::get_short)
            .collect();
        let arguments = arguments.map(|argument| marked(argument, &short_options));
        let (common, command) = if is_script {
            let script = Script::try_parse_from(arguments)?;
            let (notification, answers) = (script.notification, script.answers);
            let command = if script.ask {
                Command::Ask {
                    notification,
                    answers,
                }
            } else {
                Command::Send(notification)
            };
            (script.common, command)
        } else {
            let cli = Self::try_parse_from(arguments)?;
            (cli.common, cli.command)
        };
        let command = match command {
            Command::Send(notification) => Command::Send(notification.sort()?),
            Command::Ask {
                notification,
                answers,
            } => Command::Ask {
                notification: notification.sort()?,
                answers,
            },
            Command::Delete { .. } | Command::Listen { .. } | Command::Icon { .. } => command,
        };
        Ok(Self { common, command })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(arguments: &[&str]) -> Result<Cli, clap::Error> {
        Cli::read(arguments.iter().map(OsString::from))
    }

    #[test]
    fn definitions_are_valid() {
        Cli::command().debug_assert();
        Script::command().debug_assert();
    }

    #[test]
    fn notification_becomes_the_json_of_the_server() {
        let arguments = [
            "ntfy",
            "send",
            "cron",
            "done",
            "-t",
            "\u{1f916} CI",
            "-p",
            "high",
            "--tags",
            "x, tada,",
        ];

        let Command::Send(notification) = read(&arguments).unwrap().command else {
            panic!("not the command to send");
        };

        assert_eq!(
            serde_json::to_value(notification).unwrap(),
            json!({
                "topic": "cron", "message": "done", "title": "\u{1f916} CI", "priority": 4,
                "tags": ["x", "tada"],
            })
        );
    }

    #[test]
    fn topic_can_be_left_out() {
        for arguments in [
            ["ntfy", "send", "done"].as_slice(),
            &["ntfy", "ask", "done", "--text"],
            &["/usr/bin/ntfy_send", "done"],
            &["ntfy_send.py", "done", "--ask"],
        ] {
            let (Command::Send(notification) | Command::Ask { notification, .. }) =
                read(arguments).unwrap().command
            else {
                panic!("neither sends nor asks");
            };

            assert_eq!(notification.topic, None);
            assert_eq!(notification.message.as_deref(), Some("done"));
        }
    }

    #[test]
    fn script_still_has_its_options() {
        let arguments = [
            "ntfy_send",
            "cron",
            "Proceed?",
            "-t",
            "Ask",
            "--ask",
            "--choices",
            "a,b",
            "--multiple",
            "--timeout",
            "60",
            "--timeout",
            "120",
            "--answer-topic",
            "x",
            "--no-confirm",
            "-q",
            "-s",
            "http://ntfy",
        ];

        let cli = read(&arguments).unwrap();

        assert!(cli.common.quiet);
        assert_eq!(cli.common.server.as_deref(), Some("http://ntfy"));
        let Command::Ask {
            notification,
            answers,
        } = cli.command
        else {
            panic!("not the command to ask");
        };
        assert_eq!(notification.topic.as_deref(), Some("cron"));
        assert_eq!(answers.choices, Some(list("a,b".to_owned())));
        assert!(answers.multiple);
        assert_eq!(answers.timeout, 120);
    }

    #[test]
    fn files_can_start_with_a_hyphen() {
        for name in ["-5.png", "- a.png", "a.png"] {
            let arguments = ["ntfy", "icon", "set", "cron", name];
            let Command::Icon {
                command: IconCommand::Set { file, .. },
            } = read(&arguments).unwrap().command
            else {
                panic!("not the command to set a picture");
            };
            assert_eq!(file, Path::new(name));
        }
    }

    #[test]
    fn texts_can_start_with_a_hyphen() {
        for text in ["- disk full", "-5", "--- a=b ---", "-- a", "-x y", "-"] {
            for arguments in [
                ["ntfy", "send", "cron", text, "-t", "CI", "-q"].as_slice(),
                &["ntfy", "send", "cron", "-tCI", "-q", text],
                &["ntfy", "send", "-q", "-t", "CI", text],
                &["ntfy_send", "cron", text, "--title=CI", "--ask", "-q"],
                &["ntfy_send", text, "-t", "CI", "-aq"],
                &["ntfy", "ask", "-tCI", "-q", "--", text],
            ] {
                let cli = read(arguments).unwrap();

                assert!(cli.common.quiet, "{arguments:?}");
                let (Command::Send(notification) | Command::Ask { notification, .. }) = cli.command
                else {
                    panic!("neither sends nor asks");
                };
                assert_eq!(notification.message.as_deref(), Some(text), "{arguments:?}");
                assert_eq!(notification.title.as_deref(), Some("CI"), "{arguments:?}");
            }
        }
    }

    #[test]
    fn options_can_have_texts_with_spaces_and_hyphens() {
        for title in ["- a b", "a b", "-5"] {
            let option = format!("--title={title}");
            let short = format!("-t{title}");
            for arguments in [
                ["ntfy", "send", "-t", title, "x"].as_slice(),
                &["ntfy", "send", "x", &option],
                &["ntfy_send", "x", &short],
            ] {
                let Command::Send(notification) = read(arguments).unwrap().command else {
                    panic!("not the command to send");
                };

                assert_eq!(notification.title.as_deref(), Some(title), "{arguments:?}");
            }
        }
    }

    #[test]
    fn lists_and_timeouts_are_as_tolerant_as_in_the_script() {
        for (text, expected) in [(" a,, b,", ["a", "b"].as_slice()), ("", &[])] {
            assert_eq!(list(text.to_owned()).0, expected);
        }
        for (text, expected) in [("90.5", 91), ("120.0", 120), ("0", 1), ("300", 300)] {
            assert_eq!(seconds(text), Ok(expected));
        }
        assert!(seconds("-1").is_err());
        assert!(seconds("soon").is_err());
    }

    #[test]
    fn mistakes_are_refused() {
        for arguments in [
            ["ntfy", "send", "a/b", "text"].as_slice(),
            &["ntfy", "ask", "text", "--choices", ","],
            &["ntfy", "ask", "text", "--multiple"],
            &["ntfy", "ask", "text", "--timeout", "soon"],
            &["ntfy", "send", "cron", "text", "--titel", "CI"],
            &["ntfy", "delete", "cron"],
            &["ntfy", "send"],
            &["ntfy", "send", "cron", "two", "texts"],
            &["ntfy", "delete", "cron", "../other"],
            &["ntfy", "listen", "cron", "--since", "1&poll=1"],
            &["ntfy", "icon"],
            &["ntfy", "icon", "set", "cron"],
            &["ntfy", "icon", "delete", "../other"],
        ] {
            assert!(read(arguments).is_err(), "{arguments:?}");
        }
    }
}
