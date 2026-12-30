//! What the version control of a folder says about it. It is only ever asked: it takes no lock, needs no
//! terminal, and one that does not answer in time is ended.

use std::io::{ErrorKind, Read};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use crate::process::{End, ManagedChild, ProcessSpec};

/// How long it may take to say something about a repository.
const ANSWER: Duration = Duration::from_secs(5);

/// What it finds its settings and itself by.
const PASSED: [&str; 12] = [
    "HOME",
    "PATH",
    "USER",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "SYSTEMROOT",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
];

/// A program that keeps the history of folders.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VersionControl {
    Git,
    Mercurial,
}

/// It could not be asked, or was ended before it had answered: nobody knows what it would have said.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the version control does not answer")]
pub struct Unanswered;

impl VersionControl {
    /// What it says in `folder`; `None` when it refuses or is missing. Never from a frame.
    pub fn says(self, folder: &Path, arguments: &[&str]) -> Result<Option<String>, Unanswered> {
        self.says_within(folder, arguments, ANSWER)
    }

    fn says_within(self, folder: &Path, arguments: &[&str], limit: Duration) -> Result<Option<String>, Unanswered> {
        let spec = match self {
            Self::Git => ProcessSpec::new("git", folder).env("GIT_OPTIONAL_LOCKS", "0"),
            Self::Mercurial => ProcessSpec::new("hg", folder).env("HGPLAIN", "1"),
        };
        let spec = spec.inherit_env(&PASSED).env("LC_ALL", "C");
        let spec = arguments.iter().fold(spec, |spec, argument| spec.arg(*argument));
        let end = End::new().map_err(|_| Unanswered)?;
        let mut child = match ManagedChild::spawn(&spec) {
            Ok(child) => child,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Unanswered),
        };
        drop(child.take_stdin());
        let mut answer = end.of(child.take_stdout().ok_or(Unanswered)?);
        // It is read as it comes: a long one does not fit the pipe, and then it would never end.
        let heard = thread::Builder::new().spawn(move || {
            let mut said = Vec::new();
            answer.read_to_end(&mut said).map(|_| said)
        });
        let deadline = Instant::now() + limit;
        let status = loop {
            match child.try_status() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(2)),
                Ok(None) | Err(_) => {
                    child.stop(Duration::ZERO);
                    return Err(Unanswered);
                }
            }
        };
        end.has_come();
        let said = heard.map_err(|_| Unanswered)?.join().map_err(|_| Unanswered)?.map_err(|_| Unanswered)?;
        // Somebody ended it.
        status.code().ok_or(Unanswered)?;
        Ok(status.success().then_some(said).and_then(|said| String::from_utf8(said).ok()))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn it_says_what_it_knows_and_nothing_when_it_refuses_or_takes_too_long() {
        let folder = std::env::temp_dir();
        let version = VersionControl::Git.says(&folder, &["--version"]).unwrap().unwrap();
        assert!(version.starts_with("git version "), "{version}");
        assert_eq!(VersionControl::Git.says(&folder, &["no-such-command"]), Ok(None));
        let begun = Instant::now();
        // Waits for an end of its input that a closed input is, unless it is made to wait for a shell.
        let waits = ["-c", "alias.waits=!sleep 30", "waits"];
        assert_eq!(VersionControl::Git.says_within(&folder, &waits, Duration::from_millis(200)), Err(Unanswered));
        assert!(begun.elapsed() < Duration::from_secs(10), "{:?}", begun.elapsed());
    }

    /// What a command of the user leaves behind may keep its pipes, and is not waited for.
    #[cfg(unix)]
    #[test]
    fn an_answer_ends_with_whoever_gives_it_though_its_pipe_stays_open() {
        use crate::process::{Left, within};
        let left = Left::new("answer");
        let alias = format!("alias.leaves=!{}; printf said", left.silent(":"));
        let says = move || VersionControl::Git.says(&std::env::temp_dir(), &["-c", &alias, "leaves"]);
        assert_eq!(within(says), Some(Ok(Some(String::from("said")))));
    }

    /// A repository with hundreds of worktrees says more than a pipe holds.
    #[test]
    fn an_answer_of_any_length_is_heard() {
        let says = ["-c", "alias.tells=!head -c 300000 /dev/zero | tr '\\0' x", "tells"];
        let said = VersionControl::Git.says(&std::env::temp_dir(), &says);
        assert_eq!(said.map(|said| said.map(|said| said.len())), Ok(Some(300_000)));
    }
}
