//! The start of a connector on this computer, as the user is told of it: how far it is, what it stopped at and what
//! helps then. A service that runs somewhere else is not started.
//!
//! The engine tells each step of it. What it wrote down of one that stopped ([`Diagnosis`]) is there for the user to read,
//! and goes with the question when they have the assistant look into it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use codepuppy_contracts::session::NetLayer;
use serde_json::{Map, Value, json};

use crate::connector_failure::ConnectorFailure;
use crate::standing::Works;

/// One attempt to start one connector in one folder.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StartId {
    pub folder: String,
    pub connector: String,
    pub attempt: String,
}

/// How much is here of what has to come first, and of how much, where anybody knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fetched {
    Bytes(u64, Option<u64>),
    Packages(u64, Option<u64>),
}

/// What a start stopped at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Obstacle {
    /// What it is started from did not come.
    NotDownloaded(String),
    /// Its way out leads to a place nobody has let it go to.
    NotLetOut {
        host: String,
        port: u16,
    },
    KeysMissing(Vec<String>),
    /// Somebody has to sign in to its service, which is called so.
    SignIn(String),
    FolderMissing,
    FolderNoRepository,
    ProgramMissing(String),
    DockerMissing,
    DockerStopped,
    /// Anything else, in the words of the engine.
    Unknown(String),
}

/// What the user can have done about an obstacle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WayOn {
    /// It starts again. Where it is not let out the user is asked once more by that.
    Again,
    OtherFolder,
    Assistant,
}

impl Obstacle {
    /// `None` for those no start of today comes to: the engine names neither a key nor a sign-in for one.
    pub const fn way_on(&self) -> Option<WayOn> {
        Some(match self {
            Self::NotDownloaded(_) | Self::NotLetOut { .. } => WayOn::Again,
            Self::FolderMissing | Self::FolderNoRepository => WayOn::OtherFolder,
            Self::ProgramMissing(_) | Self::DockerMissing | Self::DockerStopped | Self::Unknown(_) => WayOn::Assistant,
            Self::KeysMissing(_) | Self::SignIn(_) => return None,
        })
    }

    /// Whether the user has to know of it wherever they are. A connector that has nothing to do in a folder without a
    /// repository is as it should be there.
    pub const fn is_a_problem(&self) -> bool {
        !matches!(self, Self::FolderNoRepository)
    }

    /// What there is to say of it beside what it is.
    pub fn detail(&self) -> Option<String> {
        let detail = match self {
            Self::NotDownloaded(detail) | Self::SignIn(detail) | Self::Unknown(detail) => detail.trim().to_owned(),
            Self::NotLetOut { host, port } => format!("{host}:{port}"),
            Self::KeysMissing(fields) => fields.join(", "),
            Self::ProgramMissing(_)
            | Self::FolderMissing
            | Self::FolderNoRepository
            | Self::DockerMissing
            | Self::DockerStopped => return None,
        };
        Some(detail).filter(|detail| !detail.is_empty())
    }

    /// The same where there is one line for all of it: what the engine says in its own words takes more.
    pub fn detail_in_a_line(&self) -> Option<String> {
        if matches!(self, Self::NotDownloaded(_) | Self::Unknown(_)) { None } else { self.detail() }
    }

    const fn failure(&self) -> Option<ConnectorFailure> {
        Some(match self {
            Self::NotDownloaded(_) => ConnectorFailure::NotDownloaded,
            Self::NotLetOut { .. } => ConnectorFailure::Net(NetLayer::Policy),
            Self::SignIn(_) => ConnectorFailure::SignIn,
            Self::FolderMissing => ConnectorFailure::FolderMissing,
            Self::FolderNoRepository => ConnectorFailure::FolderNoRepository,
            Self::ProgramMissing(_) => ConnectorFailure::ProgramMissing,
            Self::DockerMissing => ConnectorFailure::DockerMissing,
            Self::DockerStopped => ConnectorFailure::DockerStopped,
            Self::Unknown(_) => ConnectorFailure::NotStarted,
            Self::KeysMissing(_) => return None,
        })
    }
}

/// How far a start is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartState {
    /// What it is started from is on its way.
    Preparing(Option<Fetched>),
    Connecting,
    Connected,
    /// It was ended, or taken back before it was there.
    Over,
    Stopped(Obstacle),
}

impl From<&StartState> for Works {
    fn from(state: &StartState) -> Self {
        match state {
            StartState::Preparing(_) | StartState::Connecting => Self::Loading,
            StartState::Connected => Self::Yes,
            StartState::Over => Self::Unseen,
            StartState::Stopped(Obstacle::SignIn(_)) => Self::NeedsSignIn,
            StartState::Stopped(obstacle) => Self::Failed(obstacle.failure()),
        }
    }
}

/// A start and how far it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub of: StartId,
    pub state: StartState,
    /// Of one that stopped, what the engine wrote down of it, or until that was read what it told.
    diagnosis: Option<Arc<Diagnosis>>,
}

impl Start {
    pub fn new(of: StartId, state: StartState) -> Self {
        let mut start = Self { of, state, diagnosis: None };
        start.diagnosis = start.obstacle().map(|obstacle| Arc::new(Diagnosis::of(&start.of, obstacle)));
        start
    }

    /// What it stopped at.
    pub const fn obstacle(&self) -> Option<&Obstacle> {
        if let StartState::Stopped(obstacle) = &self.state { Some(obstacle) } else { None }
    }

    /// What it stopped at, and what is known of that.
    pub fn stopped(&self) -> Option<(&Obstacle, &Diagnosis)> {
        self.obstacle().zip(self.diagnosis.as_deref())
    }
}

#[derive(Clone, Debug)]
struct Last {
    start: Start,
    /// The number of what was said of it last.
    said: u64,
    /// The attempts it took the place of.
    before: BTreeSet<String>,
}

/// The last start of each connector in each folder, as one engine tells them.
#[derive(Clone, Debug, Default)]
pub struct Starts {
    last: BTreeMap<(String, String), Last>,
    news: u64,
}

impl Starts {
    /// Notes what the engine said of a start, `said` being the number of that: it counts up for each. Returns whether it
    /// is news. What arrives late is none, nor is anything of a start another one took the place of.
    pub fn hear(&mut self, start: Start, said: u64) -> bool {
        let of = (start.of.folder.clone(), start.of.connector.clone());
        match self.last.get_mut(&of) {
            None => drop(self.last.insert(of, Last { start, said, before: BTreeSet::new() })),
            Some(last) => {
                let is_the_last = last.start.of.attempt == start.of.attempt;
                if last.before.contains(&start.of.attempt) || is_the_last && last.said >= said {
                    return false;
                }
                let before = std::mem::replace(&mut last.start, start);
                last.said = said;
                if !is_the_last {
                    last.before.insert(before.of.attempt);
                }
            }
        }
        self.news += 1;
        true
    }

    /// Notes what is written down of the start `of`, as long as that one stands where it stopped.
    pub fn learn(&mut self, of: &StartId, diagnosis: Diagnosis) {
        let last = self.last.get_mut(&(of.folder.clone(), of.connector.clone())).map(|last| &mut last.start);
        if let Some(start) = last.filter(|last| last.of == *of && last.obstacle().is_some()) {
            start.diagnosis = Some(Arc::new(diagnosis));
            self.news += 1;
        }
    }

    /// How often something was news. As long as that is the same everything is.
    pub const fn news(&self) -> u64 {
        self.news
    }

    /// Whether no other start of the same connector took the place of `of`.
    pub fn is_last(&self, of: &StartId) -> bool {
        self.of(&of.connector).any(|last| last.of == *of)
    }

    /// The last start of `connector` in each folder.
    pub fn of<'a>(&'a self, connector: &'a str) -> impl Iterator<Item = &'a Start> {
        self.last.values().map(|last| &last.start).filter(move |start| start.of.connector == connector)
    }
}

/// How many characters of what a connector said while it started stand in a question to the assistant. More than that goes
/// with it as a file.
const SAID_IN_TEXT: usize = 4096;

/// What is known of a start that stopped: facts by their names, and what the connector said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnosis {
    facts: Map<String, Value>,
    said: String,
    /// Where all of it is written down.
    file: Option<PathBuf>,
    text: Arc<str>,
}

/// What the assistant is asked about a start that stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub text: String,
    /// The file that goes with it.
    pub file: Option<PathBuf>,
}

/// What the connector said has this name among the facts the engine writes down.
const SAID: &str = "stderr";

impl Diagnosis {
    /// What `written`, which is in `file`, says of the start `of`; `None` where it is about another one, or about none.
    pub fn read(written: &[u8], file: PathBuf, of: &StartId) -> Option<Self> {
        let Ok(Value::Object(mut facts)) = serde_json::from_slice(written) else { return None };
        let is_of_it = facts.get("identity").is_some_and(|identity| {
            let is = |key: &str, own: &str| identity.get(key).and_then(Value::as_str) == Some(own);
            is("directory", &of.folder) && is("server", &of.connector) && is("attempt", &of.attempt)
        });
        facts.remove("transcriptFile");
        let said = facts.remove(SAID).and_then(|said| said.as_str().map(str::to_owned)).unwrap_or_default();
        is_of_it.then(|| Self::new(facts, said, Some(file)))
    }

    fn of(start: &StartId, obstacle: &Obstacle) -> Self {
        let StartId { folder, connector, attempt } = start;
        let detail = match obstacle {
            Obstacle::ProgramMissing(program) => Some(program.clone()),
            obstacle => obstacle.detail(),
        };
        let facts = json!({
            "identity": { "directory": folder, "server": connector, "attempt": attempt },
            "failure": obstacle.failure().map(ConnectorFailure::code),
            "detail": detail,
        });
        Self::new(facts.as_object().cloned().unwrap_or_default(), String::new(), None)
    }

    fn new(facts: Map<String, Value>, said: String, file: Option<PathBuf>) -> Self {
        let text = written(&facts);
        let text = if said.trim().is_empty() { text } else { format!("{text}\n\n{}", said.trim_end()) };
        Self { facts, said, file, text: text.into() }
    }

    /// All of it for the user to read, what the connector said line by line after the facts.
    pub fn text(&self) -> Arc<str> {
        Arc::clone(&self.text)
    }

    /// The question about it, which begins with the words `asks` of the user. `in_file` says where the rest is of what is
    /// too long for it.
    pub fn question(&self, asks: &str, in_file: &str) -> Question {
        let is_long = self.said.encode_utf16().count() > SAID_IN_TEXT;
        let mut facts = self.facts.clone();
        if !self.said.is_empty() {
            facts.insert(String::from(SAID), json!(if is_long { in_file } else { &self.said }));
        }
        Question { text: format!("{asks}\n{}", written(&facts)), file: self.file.clone().filter(|_| is_long) }
    }
}

fn written(facts: &Map<String, Value>) -> String {
    serde_json::to_string_pretty(facts).unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn id(attempt: &str) -> StartId {
        let [folder, connector] = ["/work/here", "notes"].map(String::from);
        StartId { folder, connector, attempt: attempt.to_owned() }
    }

    fn at(attempt: &str, state: StartState) -> Start {
        Start::new(id(attempt), state)
    }

    fn all() -> Vec<Obstacle> {
        let words = || String::from("words");
        vec![
            Obstacle::NotDownloaded(words()),
            Obstacle::NotLetOut { host: String::from("notes.example"), port: 443 },
            Obstacle::KeysMissing(vec![String::from("TOKEN"), String::from("TEAM")]),
            Obstacle::SignIn(String::from("Notes")),
            Obstacle::FolderMissing,
            Obstacle::FolderNoRepository,
            Obstacle::ProgramMissing(String::from("uvx")),
            Obstacle::DockerMissing,
            Obstacle::DockerStopped,
            Obstacle::Unknown(words()),
        ]
    }

    #[test]
    fn the_last_start_counts_and_what_comes_late_says_nothing() {
        let mut starts = Starts::default();
        let stopped = || StartState::Stopped(Obstacle::DockerStopped);
        assert!(starts.hear(at("one", StartState::Connecting), 1));
        assert!(starts.hear(at("one", stopped()), 3));
        let told = starts.news();
        assert!(!starts.hear(at("one", StartState::Connecting), 2));
        assert!(!starts.hear(at("one", StartState::Connecting), 3), "each is said once");
        assert_eq!((starts.of("notes").collect::<Vec<_>>(), starts.news()), (vec![&at("one", stopped())], told));
        // The numbers of another one begin anew, and with it the one before is over, whatever is still said of that.
        assert!(starts.hear(at("two", StartState::Preparing(None)), 0));
        assert!(starts.news() > told);
        assert!(!starts.hear(at("one", StartState::Over), 9));
        assert_eq!([starts.is_last(&id("one")), starts.is_last(&id("two"))], [false, true]);
        assert!(starts.hear(at("three", StartState::Connecting), 0));
        assert!(!starts.hear(at("one", StartState::Over), 10) && !starts.hear(at("two", StartState::Over), 10));
        // In another folder it is another one.
        let elsewhere = StartId { folder: String::from("/work/elsewhere"), ..id("four") };
        assert!(starts.hear(Start::new(elsewhere.clone(), StartState::Connected), 0));
        assert!(starts.is_last(&id("three")) && starts.is_last(&elsewhere));
        assert_eq!((starts.of("notes").count(), starts.of("other").count()), (2, 0));
    }

    #[test]
    fn what_is_written_down_belongs_to_the_start_that_still_stands_there() {
        let known = || Diagnosis::new(Map::new(), String::from("it is written down"), None);
        let mut starts = Starts::default();
        let has_it =
            |starts: &Starts| starts.of("notes").filter_map(Start::stopped).any(|(_, diagnosis)| *diagnosis == known());
        starts.hear(at("one", StartState::Connecting), 1);
        starts.learn(&id("one"), known());
        assert!(!has_it(&starts), "it goes on");
        starts.hear(at("one", StartState::Stopped(Obstacle::DockerStopped)), 2);
        starts.learn(&id("two"), known());
        assert!(!has_it(&starts), "that is another one");
        let told = starts.news();
        starts.learn(&id("one"), known());
        assert!(has_it(&starts) && starts.news() > told);
        starts.hear(at("two", StartState::Connecting), 1);
        starts.learn(&id("one"), known());
        assert!(!has_it(&starts), "another one took its place");
    }

    #[test]
    fn each_obstacle_has_its_way_on_and_only_a_folder_without_a_repository_is_no_problem() {
        let ways: Vec<Option<WayOn>> = all().iter().map(Obstacle::way_on).collect();
        let first = [Some(WayOn::Again), Some(WayOn::Again), None, None];
        assert_eq!(ways, [&first[..], &[Some(WayOn::OtherFolder); 2], &[Some(WayOn::Assistant); 4]].concat());
        let harmless: Vec<Obstacle> = all().into_iter().filter(|obstacle| !obstacle.is_a_problem()).collect();
        assert_eq!(harmless, [Obstacle::FolderNoRepository]);
    }

    #[test]
    fn a_detail_is_what_nobody_but_the_engine_can_say_and_its_own_words_are_too_long_for_a_line() {
        let details = |detail: fn(&Obstacle) -> Option<String>| all().iter().map(detail).collect::<Vec<_>>();
        let said = |words: &str| Some(words.to_owned());
        let names = [said("notes.example:443"), said("TOKEN, TEAM"), said("Notes")];
        let none = [None, None, None, None, None];
        assert_eq!(details(Obstacle::detail), [&[said("words")], &names[..], &none, &[said("words")]].concat());
        assert_eq!(details(Obstacle::detail_in_a_line), [&[None], &names[..], &none, &[None]].concat());
        assert_eq!(Obstacle::Unknown(String::from(" \n")).detail(), None, "there is nothing to read");
    }

    #[test]
    fn a_start_says_how_its_connector_is() {
        let works = |state| Works::from(&state);
        assert_eq!(works(StartState::Preparing(Some(Fetched::Bytes(1, None)))), Works::Loading);
        assert_eq!(works(StartState::Connecting), Works::Loading);
        assert_eq!([works(StartState::Connected), works(StartState::Over)], [Works::Yes, Works::Unseen]);
        let stopped: Vec<Works> = all().into_iter().map(|obstacle| works(StartState::Stopped(obstacle))).collect();
        assert_eq!(stopped[3], Works::NeedsSignIn);
        assert_eq!(stopped[2], Works::Failed(None), "the page has no words of its own for a key that is missing");
        assert_eq!(stopped[8], Works::Failed(Some(ConnectorFailure::DockerStopped)));
        assert!(stopped.iter().enumerate().all(|(at, works)| at == 3 || matches!(works, Works::Failed(_))));
    }

    /// As `packages/core/src/mcp/codepuppy-connector-diagnostic.ts` writes it.
    fn on_disk(stderr: &str) -> Vec<u8> {
        let facts = json!({
            "identity": { "directory": "/work/here", "server": "notes", "attempt": "one" },
            "requestedCommand": ["uvx", "notes"],
            "effectiveCommand": ["/runtime/uvx", "notes"],
            "cwd": "/work/here",
            "exitCode": 1,
            "signal": null,
            "stderr": stderr,
            "stage": "handshake",
            "transcriptFile": "/runtime/diagnostics/one/transcript.json",
        });
        serde_json::to_vec(&facts).unwrap()
    }

    #[test]
    fn the_assistant_is_asked_about_that_start_and_reads_long_words_in_a_file() {
        let file = || PathBuf::from("/runtime/one");
        let read = |stderr: &str, attempt: &str| Diagnosis::read(&on_disk(stderr), file(), &id(attempt));
        assert_eq!(read("no such package", "two"), None, "it is about another start");
        assert_eq!(Diagnosis::read(b"cut off {", file(), &id("one")), None);
        let short = read("no such package\nin the index\n", "one").unwrap();
        let text = short.text();
        assert!(text.ends_with("}\n\nno such package\nin the index") && !text.contains("transcript"), "{text}");
        let question = short.question("Please look into it.", "it is in the file");
        assert_eq!(question.file, None);
        assert!(question.text.starts_with("Please look into it.\n{\n"), "{}", question.text);
        assert!(question.text.contains(r#""stderr": "no such package\nin the index\n""#), "{}", question.text);
        let most = "字".repeat(SAID_IN_TEXT);
        assert_eq!(read(&most, "one").unwrap().question("", "").file, None);
        let long = read(&format!("{most}x"), "one").unwrap().question("Look.", "it is in the file");
        assert_eq!(long.file, Some(file()));
        assert!(long.text.contains(r#""stderr": "it is in the file""#) && !long.text.contains('字'), "{}", long.text);
    }

    #[test]
    fn a_start_of_which_nothing_was_written_down_can_be_asked_about_all_the_same() {
        let known = |obstacle| Diagnosis::of(&id("one"), &obstacle);
        assert_eq!(at("one", StartState::Connecting).stopped(), None);
        let missing = || Obstacle::ProgramMissing(String::from("uvx"));
        let start = at("one", StartState::Stopped(missing()));
        assert_eq!(start.stopped(), Some((&missing(), &known(missing()))));
        let program = known(Obstacle::ProgramMissing(String::from("uvx")));
        for words in ["/work/here", "notes", "dependency_missing", "uvx"] {
            assert!(program.text().contains(words), "{}", program.text());
        }
        assert_eq!(
            program.question("Look.", "in the file"),
            Question { text: format!("Look.\n{}", program.text()), file: None }
        );
        assert!(known(Obstacle::Unknown(String::from("exit 3"))).text().contains("exit 3"));
    }
}
