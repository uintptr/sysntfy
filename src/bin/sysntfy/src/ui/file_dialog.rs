//! Lets the user choose a picture, with a program of the desktop. egui has no such window.

use std::{
    ffi::OsString,
    io,
    os::unix::ffi::OsStringExt as _,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

use thiserror::Error;

use crate::backend::TopicId;

/// Programs that show such a window, with their arguments. They print the path of the file.
const PROGRAMS: [(&str, &[&str]); 2] = [
    (
        "zenity",
        &[
            "--file-selection",
            "--title=Choose a picture",
            "--file-filter=Pictures | *.png *.jpg *.jpeg *.gif *.webp *.PNG *.JPG *.JPEG",
            "--file-filter=All files | *",
        ],
    ),
    (
        "kdialog",
        &["--title", "Choose a picture", "--getopenfilename"],
    ),
];

/// Why there is no window.
#[derive(Debug, Error)]
pub enum DialogError {
    /// None of the programs is there.
    #[error("To choose a picture, install zenity or kdialog, or use `ntfy icon set`.")]
    NoProgram,
    /// The program is there, but does not start.
    #[error("Cannot choose a picture: {0}")]
    Io(#[from] io::Error),
}

/// What the user chose, or `None` if the window was only closed.
type Choice = Result<Option<PathBuf>, DialogError>;

/// The window, of which there is only one at a time.
pub struct PictureDialog {
    sender: Sender<(TopicId, Choice)>,
    choices: Receiver<(TopicId, Choice)>,
    is_open: bool,
}

/// Run the first program that is installed, and wait until the user has chosen.
fn choose(programs: &[(&str, &[&str])]) -> Choice {
    for (program, arguments) in programs {
        let output = Command::new(program)
            .args(*arguments)
            // What goes wrong is for the log.
            .stderr(Stdio::inherit())
            .output();
        let mut output = match output {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            output => output?,
        };
        if !output.status.success() {
            return Ok(None);
        }
        if output.stdout.ends_with(b"\n") {
            output.stdout.pop();
        }
        // Names of files do not have to be valid text.
        let path = PathBuf::from(OsString::from_vec(output.stdout));
        return Ok(Some(path).filter(|path| !path.as_os_str().is_empty()));
    }
    Err(DialogError::NoProgram)
}

impl PictureDialog {
    /// Prepare the window, without showing it.
    pub fn new() -> Self {
        let (sender, choices) = mpsc::channel();
        Self {
            sender,
            choices,
            is_open: false,
        }
    }

    /// Show the window, unless it is already there.
    ///
    /// # Arguments
    ///
    /// * `topic` - What the picture is for
    /// * `wake` - Called when the window is closed
    ///
    /// # Errors
    ///
    /// Returns `DialogError::Io` if the thread that waits for the user cannot be started.
    pub fn open<F>(&mut self, topic: TopicId, wake: F) -> Result<(), DialogError>
    where
        F: FnOnce() + Send + 'static,
    {
        if !self.is_open {
            let sender = self.sender.clone();
            thread::Builder::new()
                .name("picture-dialog".to_owned())
                .spawn(move || {
                    if sender.send((topic, choose(&PROGRAMS))).is_ok() {
                        wake();
                    }
                })?;
            self.is_open = true;
        }
        Ok(())
    }

    /// Whether the window is there.
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// What the user chose, and for which topic, once the window is closed.
    pub fn closed(&mut self) -> Option<(TopicId, Choice)> {
        let choice = self.choices.try_recv().ok()?;
        self.is_open = false;
        Some(choice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_program_is_used_if_one_is_missing() {
        let missing: (&str, &[&str]) = ("sysntfy-no-such-program", &[]);

        let choice = choose(&[missing, ("printf", &["%s\\n", "/tmp/a picture.png"])]);

        assert_eq!(
            choice.unwrap().unwrap().to_str(),
            Some("/tmp/a picture.png")
        );
        assert!(matches!(choose(&[missing]), Err(DialogError::NoProgram)));
    }

    #[test]
    fn closed_window_is_not_a_choice() {
        assert!(choose(&[("false", &[])]).unwrap().is_none());
        assert!(choose(&[("true", &[])]).unwrap().is_none());
    }
}
