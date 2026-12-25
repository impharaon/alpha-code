//! What the version control of a folder says about it. It is only ever asked: it takes no lock, needs no
//! terminal, and one that does not answer in time is ended.

use std::io::Read;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use crate::process::{ManagedChild, ProcessSpec};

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

impl VersionControl {
    /// What it says in `folder`; `None` when it refuses, is missing or does not answer in time. Never from a
    /// frame.
    pub fn says(self, folder: &Path, arguments: &[&str]) -> Option<String> {
        self.says_within(folder, arguments, ANSWER)
    }

    fn says_within(self, folder: &Path, arguments: &[&str], limit: Duration) -> Option<String> {
        let spec = match self {
            Self::Git => ProcessSpec::new("git", folder).env("GIT_OPTIONAL_LOCKS", "0"),
            Self::Mercurial => ProcessSpec::new("hg", folder).env("HGPLAIN", "1"),
        };
        let spec = spec.inherit_env(&PASSED).env("LC_ALL", "C");
        let spec = arguments.iter().fold(spec, |spec, argument| spec.arg(*argument));
        let mut child = ManagedChild::spawn(&spec).ok()?;
        drop(child.take_stdin());
        // Each of the answers asked for fits the pipe.
        let mut answer = child.take_stdout()?;
        let deadline = Instant::now() + limit;
        let status = loop {
            match child.try_status().ok()? {
                Some(status) => break status,
                None if Instant::now() >= deadline => {
                    child.stop(Duration::ZERO);
                    return None;
                }
                None => thread::sleep(Duration::from_millis(2)),
            }
        };
        let mut said = String::new();
        answer.read_to_string(&mut said).ok()?;
        status.success().then_some(said)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn it_says_what_it_knows_and_nothing_when_it_refuses_or_takes_too_long() {
        let folder = std::env::temp_dir();
        let version = VersionControl::Git.says(&folder, &["--version"]).unwrap();
        assert!(version.starts_with("git version "), "{version}");
        assert_eq!(VersionControl::Git.says(&folder, &["no-such-command"]), None);
        let begun = Instant::now();
        // Waits for an end of its input that a closed input is, unless it is made to wait for a shell.
        let waits = ["-c", "alias.waits=!sleep 30", "waits"];
        assert_eq!(VersionControl::Git.says_within(&folder, &waits, Duration::from_millis(200)), None);
        assert!(begun.elapsed() < Duration::from_secs(10), "{:?}", begun.elapsed());
    }
}
