//! The files a chat made: the documents its tools wrote below the open folder, with the check a document
//! tool made of them. Only what the record of a call says counts, never what the model says.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{CanonicalDirectory, SessionId};
use codepuppy_contracts::primitives::Sha256Digest;

use crate::chat_reads::ChatFound;
use crate::files::FolderDisk;
use crate::project_output::{OwedRun, ProjectFound, SavedRun};

/// The folder document tools work in. What lies there is not finished.
const WORK_FOLDER: &str = ".document-output";

/// Whether the file at `path` lies where the assistant looks its documents over: it is no result of its work.
pub fn is_work_file(path: &str) -> bool {
    path.split(['/', '\\']).any(|part| part == WORK_FOLDER)
}

/// A file a tool call wrote, as the record of the call has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolWrite {
    /// Absolute, or from the folder of the chat.
    pub path: String,
    /// When the call ended, in milliseconds since 1970.
    pub at: i64,
    pub kind: WriteKind,
}

impl ToolWrite {
    fn told_whole(mut self) -> ToolWrite {
        if self.kind == WriteKind::Changed {
            self.kind = WriteKind::Whole;
        }
        self
    }
}

/// What a chat wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatWrites {
    pub writes: Vec<ToolWrite>,
    /// The chat, the subagents it sent out, and theirs.
    pub sessions: BTreeSet<SessionId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteKind {
    /// Lines of a file that was there.
    Changed,
    /// The file as a whole.
    Whole,
    /// A document, made by the tool for it. `passed` is the file that passed its check.
    Document { passed: Option<Sha256Digest> },
}

/// A document the chat made, as the records have it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ProducedFile {
    path: String,
    at: i64,
    /// The file as it passed the check of its tool, if no tool wrote it since.
    passed: Option<Sha256Digest>,
}

/// A document the chat made, as it lies in its folder now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinishedFile {
    /// Below the open folder.
    pub path: String,
    /// It is still the file that passed the check of its tool.
    pub is_checked: bool,
}

/// What a chat made, as it lies in its folder now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatOutput {
    /// The documents, the latest first.
    pub files: Vec<FinishedFile>,
    /// Who ordered the tasks that are of this chat: itself, the subagents it sent out, and theirs.
    pub sessions: BTreeSet<SessionId>,
}

impl ChatOutput {
    /// The documents but for those of `runs`, which are listed with their task.
    pub fn beside<'a>(&'a self, runs: &'a [SavedRun]) -> impl Iterator<Item = &'a FinishedFile> {
        let is_of_task = |path: &str| runs.iter().flat_map(|run| &run.files).any(|saved| saved.path == path);
        self.files.iter().filter(move |file| !is_of_task(&file.path))
    }
}

/// What there is to list of what was made in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    /// The documents of the chat, but for those that are listed with their task.
    pub documents: ChatFound<Vec<FinishedFile>>,
    /// The tasks; none while the folder was not read.
    pub runs: Vec<SavedRun>,
}

impl Made {
    /// The documents that `wrote` says the chat `session` made, and the tasks in `project` with those that are `owed`: all
    /// of them, or those that the chat ordered when `is_of_chat`.
    pub fn of(
        session: Option<&SessionId>,
        wrote: Option<&ChatFound<ChatOutput>>,
        (project, owed): (&ProjectFound, &[OwedRun]),
        is_of_chat: bool,
    ) -> Self {
        // Without a turn nothing was written.
        let nothing = ChatFound::Is(ChatOutput::default());
        let wrote = wrote.unwrap_or(if session.is_some() { &ChatFound::Reading } else { &nothing });
        let output = if let ChatFound::Is(output) = wrote { Some(output) } else { None };
        // Whom the chat sent out is not known without its engine; what it ordered itself is.
        let itself: BTreeSet<SessionId> = session.cloned().into_iter().collect();
        let ordered_by = is_of_chat.then(|| output.map_or(&itself, |output| &output.sessions));
        let runs = match project {
            ProjectFound::Is(project) => project.runs(owed, ordered_by),
            ProjectFound::Reading | ProjectFound::Failed => Vec::new(),
        };
        let documents = match wrote {
            ChatFound::Is(output) => ChatFound::Is(output.beside(&runs).cloned().collect()),
            ChatFound::Failed => ChatFound::Failed,
            ChatFound::Reading => ChatFound::Reading,
        };
        Self { documents, runs }
    }
}

impl FolderDisk {
    /// The documents `writes` left in `root`, the latest first. A file that cannot be read is listed all
    /// the same: opening it says why.
    pub fn finished(
        &self,
        root: &CanonicalDirectory,
        wrote: ChatWrites,
        is_document: impl Fn(&str) -> bool,
    ) -> ChatOutput {
        ChatOutput { files: self.left(root, wrote.writes, is_document), sessions: wrote.sessions }
    }

    fn left(
        &self,
        root: &CanonicalDirectory,
        writes: Vec<ToolWrite>,
        is_document: impl Fn(&str) -> bool,
    ) -> Vec<FinishedFile> {
        let look = |file: ProducedFile| {
            let holds =
                |passed| self.files.read(root, &file.path).is_ok_and(|now| Sha256Digest::hash_bytes(&now) == passed);
            FinishedFile { is_checked: file.passed.is_some_and(holds), path: file.path }
        };
        produced_files(root, writes, is_document).into_iter().map(look).collect()
    }

    /// Every file `writes` made or changed in `root`, sources and settings as well, the latest first: of one run it is
    /// told what it did to the folder.
    pub fn written(&self, root: &CanonicalDirectory, writes: Vec<ToolWrite>) -> Vec<FinishedFile> {
        self.left(root, writes.into_iter().map(ToolWrite::told_whole).collect(), |_| true)
    }
}

/// The documents `writes` left in `folder`, the latest first and each of them once. `is_document` tells
/// them from sources and settings, which are reviewed as changes.
fn produced_files(
    folder: &CanonicalDirectory,
    writes: Vec<ToolWrite>,
    is_document: impl Fn(&str) -> bool,
) -> Vec<ProducedFile> {
    let mut found: BTreeMap<String, ProducedFile> = BTreeMap::new();
    let mut written: BTreeMap<String, i64> = BTreeMap::new();
    for ToolWrite { path, at, kind } in writes {
        let Some(path) = below(folder, &path) else { continue };
        let passed = match kind {
            WriteKind::Document { passed } => passed,
            WriteKind::Changed | WriteKind::Whole => {
                let last = written.entry(path.clone()).or_insert(at);
                *last = at.max(*last);
                if kind == WriteKind::Changed || !is_document(&path) {
                    continue;
                }
                None
            }
        };
        let is_latest = found.get(&path).is_none_or(|known| known.at < at);
        if is_latest && !is_work_file(&path) {
            found.insert(path.clone(), ProducedFile { path, at, passed });
        }
    }
    let mut files: Vec<ProducedFile> = found.into_values().collect();
    for file in &mut files {
        if written.get(&file.path).is_some_and(|last| *last > file.at) {
            file.passed = None;
        }
    }
    files.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.path.cmp(&b.path)));
    files
}

/// `path` from `folder` on, or nothing when it does not lie below it.
pub(crate) fn below(folder: &CanonicalDirectory, path: &str) -> Option<String> {
    let root = folder.as_str().trim_end_matches('/');
    let path = match path.strip_prefix('/') {
        Some(_) => path.strip_prefix(root)?.strip_prefix('/')?,
        None => path,
    };
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()?),
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::project_output::{ProjectOutput, SavedFile};

    fn write(path: &str, at: i64, kind: WriteKind) -> ToolWrite {
        ToolWrite { path: path.to_owned(), at, kind }
    }

    fn made(writes: Vec<ToolWrite>) -> Vec<(String, bool)> {
        let folder = CanonicalDirectory::new("/Users/a/plan").unwrap();
        let files = produced_files(&folder, writes, |path| path.ends_with(".md"));
        files.into_iter().map(|file| (file.path, file.passed.is_some())).collect()
    }

    #[test]
    fn the_documents_of_a_chat_are_listed_once_and_the_latest_first() {
        let passed = || WriteKind::Document { passed: Some(Sha256Digest::hash_bytes(b"plan")) };
        let files = made(vec![
            write("notes.md", 1, WriteKind::Whole),
            write("/Users/a/plan/out/plan.docx", 2, passed()),
            write("src/main.rs", 3, WriteKind::Whole),
            write("readme.md", 4, WriteKind::Changed),
            write("./notes.md", 5, WriteKind::Whole),
        ]);
        assert_eq!(files, [(String::from("notes.md"), false), (String::from("out/plan.docx"), true)]);
        // Of one run it is told as well what it changed, whatever that is.
        let changed = [("readme.md", 1), ("src/main.rs", 2)].map(|(path, at)| write(path, at, WriteKind::Changed));
        let folder = CanonicalDirectory::new("/Users/a/plan").unwrap();
        let told = produced_files(&folder, changed.map(ToolWrite::told_whole).to_vec(), |_| true);
        assert_eq!(told.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["src/main.rs", "readme.md"]);
    }

    /// Whom a chat sent out only its engine says. Until then it has the tasks it ordered itself, and what it wrote is not
    /// known; one that has not begun has neither.
    #[test]
    fn a_chat_has_its_own_tasks_before_its_engine_says_whom_it_sent_out() {
        let session = |id: &str| SessionId::new(id).unwrap();
        let saved = |run: &str, by: &str| SavedRun {
            run: run.to_owned(),
            updated_at: None,
            session: Some(by.to_owned()),
            files: vec![SavedFile {
                name: String::from("a.md"),
                id: None,
                path: format!("{run}/a.md"),
                bytes: None,
                state: None,
            }],
            is_readable: true,
        };
        let runs =
            [("job_1", "ses_1"), ("job_2", "ses_helper"), ("job_3", "ses_other")].map(|(run, by)| saved(run, by));
        let project = ProjectFound::Is(ProjectOutput::new(runs.to_vec()));
        let listed = |chat: Option<&SessionId>, wrote: Option<&ChatFound<ChatOutput>>, is_of_chat| {
            let Made { documents, runs } = Made::of(chat, wrote, (&project, &[]), is_of_chat);
            (documents, runs.into_iter().map(|run| run.run).collect::<Vec<_>>().join(" "))
        };
        let (chat, own) = (session("ses_1"), String::from("job_1"));
        assert_eq!(listed(Some(&chat), None, true), (ChatFound::Reading, own.clone()));
        assert_eq!(listed(Some(&chat), Some(&ChatFound::Failed), true), (ChatFound::Failed, own));
        let file = |path: &str| FinishedFile { path: path.to_owned(), is_checked: false };
        let said = ChatFound::Is(ChatOutput {
            files: vec![file("job_2/a.md"), file("plan.md")],
            sessions: BTreeSet::from([chat.clone(), session("ses_helper")]),
        });
        // A document of a task is listed with that.
        let documents = || ChatFound::Is(vec![file("plan.md")]);
        assert_eq!(listed(Some(&chat), Some(&said), true), (documents(), String::from("job_1 job_2")));
        assert_eq!(listed(Some(&chat), Some(&said), false), (documents(), String::from("job_1 job_2 job_3")));
        assert_eq!(listed(None, None, true), (ChatFound::Is(Vec::new()), String::new()));
    }

    #[test]
    fn a_check_ends_with_the_next_write_and_a_document_elsewhere_or_unfinished_is_none() {
        let passed = || WriteKind::Document { passed: Some(Sha256Digest::hash_bytes(b"plan")) };
        for (kind, holds) in [(WriteKind::Changed, false), (WriteKind::Document { passed: None }, false)] {
            let files = made(vec![write("plan.docx", 1, passed()), write("plan.docx", 2, kind)]);
            assert_eq!(files, [(String::from("plan.docx"), holds)]);
        }
        let checked_again = vec![write("plan.docx", 1, WriteKind::Whole), write("plan.docx", 2, passed())];
        assert_eq!(made(checked_again), [(String::from("plan.docx"), true)]);
        let elsewhere = ["/Users/a/other/plan.docx", "../plan.docx", "/Users/a/planning/x.docx", ".", ""];
        assert_eq!(made(elsewhere.map(|path| write(path, 1, passed())).to_vec()), []);
        assert_eq!(made(vec![write(".document-output/x/plan.docx", 1, passed())]), []);
    }
}
