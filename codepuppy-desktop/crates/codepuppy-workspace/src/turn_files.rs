//! The files a turn of a chat left, as they are listed under its answer: what changed between its beginning and its end,
//! as the engine found it, and the documents its calls say that they made. The engine is asked about the last turn
//! alone; what it said of one before stays for as long as a window shows the chat. The rules are those of the released
//! client (`turnDiffsOf` and `localWritesOf`, `packages/ui-mac/src/renderer/codepuppy-ui`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, SessionId};

use crate::produced::{WORK_FOLDER, below};
use crate::review::ReviewFile;
use crate::review_lines::TurnReview;

/// A file a turn left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnFile {
    /// The way to it from the open folder.
    pub path: String,
    /// What it is called: its whole path when another one of the turn has the same name.
    pub name: String,
    pub much: Option<HowMuch>,
    /// Whether it can be opened: it is there, below the open folder.
    pub is_there: bool,
}

/// How much there is of a file, or how much of it changed where it is not there any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HowMuch {
    Bytes(u64),
    Lines { added: u32, removed: u32 },
}

/// What the engine said of the turns of the chats that windows show, by the message that began each.
#[derive(Debug, Default)]
pub struct TurnFiles(BTreeMap<SessionId, ChatTurns>);

#[derive(Debug, Default)]
struct ChatTurns {
    /// What was heard last.
    heard: Option<Arc<[ReviewFile]>>,
    changed: BTreeMap<MessageId, Vec<TurnFile>>,
}

impl TurnFiles {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Forgets the chats no window is in any more.
    pub fn keep(&mut self, chats: &BTreeSet<SessionId>) {
        self.0.retain(|session, _| chats.contains(session));
    }

    /// The engine said of the last turn of `session` what `review` says. Whether that is something else than before.
    pub fn hear(&mut self, session: &SessionId, review: &TurnReview) -> bool {
        let Some(opened) = &review.opened else { return false };
        let known = self.0.entry(session.clone()).or_default();
        if known.heard.as_ref().is_some_and(|heard| Arc::ptr_eq(heard, &review.files)) {
            return false;
        }
        known.heard = Some(Arc::clone(&review.files));
        let files: Vec<TurnFile> = review.files.iter().map(TurnFile::of).collect();
        let before = known.changed.insert(opened.clone(), files.clone());
        before.unwrap_or_default() != files
    }

    /// The files of the turn of `session` that `opened` began, each once: those that changed, and behind them what its
    /// calls say that they `made` below `folder` as far as it `is_document`; sources and settings are reviewed as
    /// changes.
    pub fn listed(
        &self,
        session: &SessionId,
        opened: &MessageId,
        (folder, made): (Option<&CanonicalDirectory>, &[String]),
        is_document: impl Fn(&str) -> bool,
    ) -> Vec<TurnFile> {
        let changed = self.0.get(session).and_then(|chat| chat.changed.get(opened));
        let mut files = changed.cloned().unwrap_or_default();
        let made = made.iter().filter_map(|path| below(folder?, path));
        for path in made.filter(|path| is_document(path) && !path.split('/').any(|part| part == WORK_FOLDER)) {
            if files.iter().all(|file| file.path != path) {
                files.push(TurnFile { name: path.clone(), path, much: None, is_there: true });
            }
        }
        let base = |file: &TurnFile| file.name.rsplit('/').next().unwrap_or_default().to_owned();
        let bases: Vec<String> = files.iter().map(base).collect();
        for (file, base) in files.iter_mut().zip(&bases) {
            if bases.iter().filter(|other| *other == base).count() == 1 {
                file.name.clone_from(base);
            }
        }
        files
    }
}

impl TurnFile {
    fn of(file: &ReviewFile) -> Self {
        let lines = HowMuch::Lines { added: file.additions, removed: file.deletions };
        Self {
            path: file.path.clone(),
            name: file.name.clone(),
            much: Some(file.size.map_or(lines, HowMuch::Bytes)),
            is_there: file.size.is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::files::GitChangeKind;
    use crate::review::TurnPatch;

    fn session() -> SessionId {
        SessionId::new("ses_1").unwrap()
    }

    fn message(id: &str) -> MessageId {
        MessageId::new(id).unwrap()
    }

    /// What the engine says of the turn `opened`: its files, each with its size where it is still there.
    fn review(opened: &str, files: &[(&str, Option<u64>)]) -> TurnReview {
        let file = |(path, size): &(&str, Option<u64>)| {
            let (path, kind) = ((*path).to_owned(), GitChangeKind::Modified);
            let patch = TurnPatch { path, kind, additions: 3, deletions: 1, patch: String::new() };
            ReviewFile { size: *size, ..ReviewFile::new(patch, "") }
        };
        TurnReview { opened: Some(message(opened)), files: files.iter().map(file).collect() }
    }

    fn listed(turns: &TurnFiles, opened: &str, made: &[&str]) -> Vec<(String, String, Option<HowMuch>, bool)> {
        let folder = CanonicalDirectory::new("/Users/a/plan").unwrap();
        let made: Vec<String> = made.iter().map(|path| (*path).to_owned()).collect();
        let is_document = |path: &str| path.ends_with(".md") || path.ends_with(".docx");
        let files = turns.listed(&session(), &message(opened), (Some(&folder), &made), is_document);
        files.into_iter().map(|file| (file.path, file.name, file.much, file.is_there)).collect()
    }

    fn row(path: &str, name: &str, much: Option<HowMuch>, is_there: bool) -> (String, String, Option<HowMuch>, bool) {
        (path.to_owned(), name.to_owned(), much, is_there)
    }

    #[test]
    fn a_turn_lists_what_changed_and_the_documents_it_made_each_of_them_once() {
        let mut turns = TurnFiles::default();
        let changed = [("src/main.rs", Some(2_048)), ("docs/plan.md", Some(10)), ("old/plan.md", None)];
        assert!(turns.hear(&session(), &review("msg_1", &changed)));
        let lines = Some(HowMuch::Lines { added: 3, removed: 1 });
        let made = ["/Users/a/plan/docs/plan.md", "out/report.docx", "./out/report.docx", "src/lib.rs"];
        let made = [&made[..], &["/Users/a/other/x.md", "../y.md", ".document-output/z.md"]].concat();
        let all = [
            row("src/main.rs", "main.rs", Some(HowMuch::Bytes(2_048)), true),
            row("docs/plan.md", "docs/plan.md", Some(HowMuch::Bytes(10)), true),
            row("old/plan.md", "old/plan.md", lines, false),
            row("out/report.docx", "report.docx", None, true),
        ];
        assert_eq!(listed(&turns, "msg_1", &made), all);
        assert_eq!(listed(&turns, "msg_0", &["notes.md"]), [row("notes.md", "notes.md", None, true)]);
    }

    #[test]
    fn a_turn_before_keeps_what_was_said_of_it() {
        let mut turns = TurnFiles::default();
        let first = review("msg_1", &[("a.rs", Some(1))]);
        assert!(turns.hear(&session(), &first) && !turns.hear(&session(), &first), "it says nothing new");
        assert!(!turns.hear(&session(), &review("msg_1", &[("a.rs", Some(1))])), "nor when it is asked again");
        assert!(turns.hear(&session(), &review("msg_2", &[("b.rs", Some(2))])));
        let names = |opened| listed(&turns, opened, &[]).into_iter().map(|file| file.1).collect::<Vec<_>>();
        assert_eq!((names("msg_1"), names("msg_2")), (vec![String::from("a.rs")], vec![String::from("b.rs")]));
        assert!(turns.hear(&session(), &review("msg_2", &[])), "it was taken back");
        turns.keep(&BTreeSet::new());
        assert_eq!(listed(&turns, "msg_1", &[]), []);
    }
}
