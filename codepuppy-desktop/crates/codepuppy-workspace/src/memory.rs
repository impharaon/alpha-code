//! Long-term memory (writer `memory-projection`; ADR-025#workspace, engine:ADR-045#injection).
//!
//! The memories are the user's own files: one markdown file each, in the folder `Memory` of the folder the user works in
//! ([`form`]). They read, change and remove them with whatever they like, so every look takes them from the disk, and
//! what is written goes by the revision of the very bytes it was made of: a change made elsewhere is never written over.
//! A press is about one file as the user saw it ([`SeenMemory`]): what became of that file since is not touched.
//!
//! What the assistant proposes waits in such a file until the user confirms it. What a running engine reads is a copy of
//! the confirmed ones ([`context`]).

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{MutationFailure, RevisionToken, UtcTimestamp};
use codepuppy_contracts::storage::StorageFailure;

use crate::sha256::{revision_of, sha256};

mod context;
mod form;
mod shelf;

pub use context::{
    MEMORY_CONTEXT_DEFAULT_ITEMS, MEMORY_CONTEXT_DIR, MEMORY_CONTEXT_LIMIT_FILE, MEMORY_INJECTION_MAX_BYTES,
    MemoryCarrier, MemoryContextKey, MemoryContextPorts, NumberedRefresh, ReadContext, carried_into,
};
pub use shelf::{
    MemoryBatchRecord, MemoryDoneRecord, MemoryDraft, MemoryEnd, MemoryField, MemoryFilter, MemoryJobRecord,
    MemoryPage, MemoryPress, MemorySyncRecord, MemoryWorkerState, SettledMemoryItem, memory_project,
};

/// Stable identity of one memory, whatever its file is called.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MemoryId(String);

impl MemoryId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Which conversations carry a memory.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MemoryScope {
    /// Those of every project.
    UserPrivate,
    /// Those of one project, by its directory.
    Project(MemoryContextKey),
    /// None, until the user says which.
    Unassigned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MemoryState {
    Active,
    /// Proposed, and waiting for the user.
    Candidate,
}

/// One memory without its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryItem {
    pub id: MemoryId,
    pub title: String,
    pub scope: MemoryScope,
    pub state: MemoryState,
    /// Of the whole file.
    pub revision: RevisionToken,
    pub updated_at: UtcTimestamp,
    /// How many seconds the clock on the wall was ahead of UTC then.
    pub utc_offset: i32,
    /// The name of its file.
    pub file: String,
}

/// One memory as the user saw it when they pressed: its file, and the version of it. Two files may name one identity,
/// and one file may hold another text by now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenMemory {
    pub file: String,
    pub revision: RevisionToken,
}

/// One memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Memory {
    pub item: MemoryItem,
    pub body: String,
    /// The lines in the head of the file that are not this application's. They stay.
    rest: Vec<String>,
}

/// Why nothing is known of what a memory file says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MemoryUnread {
    /// It is no text. Nothing is written into it until the user mends it.
    NoText,
    Failed(StorageFailure),
}

/// All memories, by the names of their files, and the files nobody can read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryListing {
    pub items: Vec<MemoryItem>,
    pub unread: Vec<(String, MemoryUnread)>,
}

/// A memory as the user wants it stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryInput {
    /// The one that is changed, as it was opened; `None` for a new one.
    pub of: Option<SeenMemory>,
    pub title: String,
    pub body: String,
    pub scope: MemoryScope,
}

/// What a caller asks to do with the memories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryRequest {
    /// The one in this file, as it is now.
    Open(String),
    Save(MemoryInput),
    /// Confirm one that waits.
    Confirm(SeenMemory),
    Delete(SeenMemory),
}

impl MemoryRequest {
    /// What the user pressed for.
    pub const fn press(&self) -> MemoryPress {
        match self {
            Self::Open(_) => MemoryPress::Open,
            Self::Save(_) => MemoryPress::Save,
            Self::Confirm(_) => MemoryPress::Confirm,
            Self::Delete(_) => MemoryPress::Delete,
        }
    }
}

/// What came of a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryAnswer {
    Opened(Memory),
    Saved,
    Confirmed,
    Deleted(MemoryItem),
}

/// Why a memory operation was refused. No variant carries memory text.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MemoryError {
    #[error("a memory needs a title")]
    InvalidInput,
    #[error("the memories could not be read: {0}")]
    ReadFailed(StorageFailure),
    #[error("the memory changed since it was read")]
    Changed,
    #[error("no memory in that file")]
    NotFound,
    #[error("the memory is not waiting for confirmation")]
    NotACandidate,
    /// With what the disk said; `None` when it said nothing and holds something else.
    #[error("the memory could not be written: {0:?}")]
    WriteFailed(Option<MutationFailure<StorageFailure>>),
}

/// Why a memory commit did not replace the stored bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MemoryCommitError {
    /// What is stored now is no longer the revision the commit was based on: something else
    /// (the user's editor) changed the file. Nothing was written.
    #[error("the memory file changed since it was read")]
    RevisionConflict,
    #[error("the memory file could not be written: {0:?}")]
    Storage(StorageFailure),
}

/// One memory file as it is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryFile {
    pub name: String,
    pub updated_at: UtcTimestamp,
    /// What it holds, or why nobody can look into it.
    pub bytes: Result<Vec<u8>, StorageFailure>,
}

/// What changes about a memory file whenever it is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryMark {
    pub name: String,
    pub written: Option<std::time::SystemTime>,
    pub len: u64,
}

/// The folder of the memory files. It holds what the user put there too: only the markdown files that lie in it
/// themselves and are not hidden are memories.
pub trait MemoryPorts: Send + Sync {
    /// Every memory file, by its name. A folder that is not there has none.
    fn files(&self) -> Result<Vec<MemoryFile>, StorageFailure>;
    /// The same without looking into them.
    fn marks(&self) -> Result<Vec<MemoryMark>, StorageFailure>;
    /// Replaces the file `name`, but only while it is still at `expected`, or not there for `None`. What was really
    /// replaced is looked at, so a change another program made at any moment is reported and stays.
    fn commit(
        &self,
        name: &str,
        expected: Option<&RevisionToken>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<MemoryCommitError>>;
    /// Removes the file `name`, but only while it is still at `expected`, which goes by what was really taken away.
    fn remove(&self, name: &str, expected: &RevisionToken) -> Result<(), MutationFailure<MemoryCommitError>>;
    /// The folder itself, which is there from now on.
    fn folder(&self) -> Result<PathBuf, StorageFailure>;
}

impl<P: MemoryPorts + ?Sized> MemoryPorts for Box<P> {
    fn files(&self) -> Result<Vec<MemoryFile>, StorageFailure> {
        (**self).files()
    }

    fn marks(&self) -> Result<Vec<MemoryMark>, StorageFailure> {
        (**self).marks()
    }

    fn commit(
        &self,
        name: &str,
        expected: Option<&RevisionToken>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<MemoryCommitError>> {
        (**self).commit(name, expected, bytes)
    }

    fn remove(&self, name: &str, expected: &RevisionToken) -> Result<(), MutationFailure<MemoryCommitError>> {
        (**self).remove(name, expected)
    }

    fn folder(&self) -> Result<PathBuf, StorageFailure> {
        (**self).folder()
    }
}

impl From<MemoryCommitError> for MemoryError {
    fn from(refused: MemoryCommitError) -> Self {
        match refused {
            MemoryCommitError::RevisionConflict => Self::Changed,
            MemoryCommitError::Storage(failure) => Self::WriteFailed(Some(MutationFailure::definite(failure))),
        }
    }
}

/// The memories as they are stored, and the files nobody can look into.
struct Scan {
    memories: Vec<Memory>,
    closed: Vec<(String, MemoryUnread)>,
}

/// Serial writer of the memory files.
pub struct MemoryService<P, C> {
    ports: P,
    clock: C,
    queue: Mutex<()>,
    /// The files the list was last told of ([`Self::news`]).
    told: Mutex<Option<Vec<MemoryMark>>>,
}

impl<P, C> std::fmt::Debug for MemoryService<P, C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryService").finish_non_exhaustive()
    }
}

impl<P: MemoryPorts, C: ClockPort> MemoryService<P, C> {
    pub fn new(ports: P, clock: C) -> Self {
        Self { ports, clock, queue: Mutex::default(), told: Mutex::default() }
    }

    fn scan(&self) -> Result<Scan, MemoryError> {
        let mut files = self.ports.files().map_err(MemoryError::ReadFailed)?;
        files.sort_by(|a, b| a.name.cmp(&b.name));
        let mut found = Scan { memories: Vec::new(), closed: Vec::new() };
        for MemoryFile { name, updated_at, bytes } in files {
            let text = bytes.map_err(MemoryUnread::Failed).and_then(|bytes| {
                let revision = revision_of(&bytes);
                String::from_utf8(bytes).map(|text| (text, revision)).map_err(|_| MemoryUnread::NoText)
            });
            match text {
                Ok((text, revision)) => {
                    let is_taken = |id: &MemoryId| found.memories.iter().any(|other| other.item.id == *id);
                    let mut memory = form::read(&name, &text, revision, updated_at, is_taken);
                    memory.item.utc_offset = self.clock.local_offset_seconds(updated_at);
                    found.memories.push(memory);
                }
                Err(unread) => found.closed.push((name, unread)),
            }
        }
        Ok(found)
    }

    /// Every memory as it is stored now.
    pub fn memories(&self) -> Result<Vec<Memory>, MemoryError> {
        self.scan().map(|found| found.memories)
    }

    /// The list of the memories as they are stored now.
    pub fn list(&self) -> Result<MemoryListing, MemoryError> {
        let Scan { memories, closed } = self.scan()?;
        Ok(MemoryListing { items: memories.into_iter().map(|memory| memory.item).collect(), unread: closed })
    }

    /// The list, when something was written, changed or removed since it was last told, by whoever: the user does that in
    /// other programs too, where nobody tells of it.
    pub fn news(&self) -> Option<Result<MemoryListing, MemoryError>> {
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        // Whoever writes after this look is seen by the next one.
        let marks = match self.ports.marks() {
            Ok(marks) => marks,
            Err(failure) => {
                *told = None;
                return Some(Err(MemoryError::ReadFailed(failure)));
            }
        };
        if told.as_ref() == Some(&marks) {
            return None;
        }
        let list = self.list();
        *told = list.is_ok().then_some(marks);
        Some(list)
    }

    fn find(&self, file: &str) -> Result<Memory, MemoryError> {
        let found = self.scan()?.memories.into_iter().find(|memory| memory.item.file == file);
        found.ok_or(MemoryError::NotFound)
    }

    /// The memory `seen`, as long as it is what the user saw.
    fn still(&self, seen: &SeenMemory) -> Result<Memory, MemoryError> {
        let stored = self.find(&seen.file)?;
        if stored.item.revision == seen.revision { Ok(stored) } else { Err(MemoryError::Changed) }
    }

    /// The folder the user finds the files in, which is there from now on.
    pub fn folder(&self) -> Result<PathBuf, MemoryError> {
        self.ports.folder().map_err(MemoryError::ReadFailed)
    }

    /// An identity no file and no memory has.
    fn mint(&self, title: &str, found: &Scan) -> MemoryId {
        let names = || {
            let memories = found.memories.iter().map(|memory| memory.item.file.as_str());
            memories.chain(found.closed.iter().map(|(name, _)| name.as_str()))
        };
        let now = self.clock.now_utc().epoch_millis();
        let mut turn = 0u32;
        loop {
            let seed = names().fold(format!("{now}\0{turn}\0{title}"), |seed, name| seed + "\0" + name);
            let hex = sha256(seed.as_bytes()).to_hex();
            let parts = [0..8, 8..12, 12..16, 16..20, 20..32].map(|part| hex.get(part).unwrap_or_default());
            let id = MemoryId(parts.join("-"));
            let file = form::file_name(title, &id);
            if found.memories.iter().all(|memory| memory.item.id != id) && names().all(|name| name != file) {
                return id;
            }
            turn += 1;
        }
    }

    /// Has the file of `memory`, which is at `expected`, say what it does.
    fn commit(&self, memory: &Memory, expected: Option<&RevisionToken>) -> Result<(), MemoryError> {
        let text = form::write(memory);
        match self.ports.commit(&memory.item.file, expected, text.as_bytes()) {
            Ok(()) => Ok(()),
            Err(MutationFailure::Definite { error }) => Err(error.into()),
            // It is there, or it is not: a memory that is there is not written a second time.
            Err(MutationFailure::Ambiguous { correlation_id, cause }) => {
                let revision = revision_of(text.as_bytes());
                let is_there = |file: &MemoryFile| {
                    file.name == memory.item.file
                        && file.bytes.as_ref().is_ok_and(|bytes| revision_of(bytes) == revision)
                };
                match self.ports.files() {
                    Ok(files) if files.iter().any(is_there) => Ok(()),
                    _ => Err(MemoryError::WriteFailed(Some(MutationFailure::Ambiguous { correlation_id, cause }))),
                }
            }
        }
    }

    /// Stores what the user wrote. One that was changed elsewhere since it was opened is not written over.
    pub fn save(&self, input: MemoryInput) -> Result<(), MemoryError> {
        let MemoryInput { of, title, body, scope } = input;
        if title.trim().is_empty() {
            return Err(MemoryError::InvalidInput);
        }
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(seen) = of else {
            let id = self.mint(&title, &self.scan()?);
            let (file, revision) = (form::file_name(&title, &id), revision_of(b""));
            let (state, updated_at) = (MemoryState::Active, self.clock.now_utc());
            let item = MemoryItem { id, title, scope, state, revision, updated_at, utc_offset: 0, file };
            return self.commit(&Memory { item, body, rest: Vec::new() }, None);
        };
        let stored = self.still(&seen)?;
        self.commit(&Memory { item: MemoryItem { title, scope, ..stored.item }, body, ..stored }, Some(&seen.revision))
    }

    /// The user confirms one that waits, as it was shown to them.
    pub fn confirm(&self, seen: &SeenMemory) -> Result<(), MemoryError> {
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let mut stored = self.still(seen)?;
        if stored.item.state != MemoryState::Candidate {
            return Err(MemoryError::NotACandidate);
        }
        stored.item.state = MemoryState::Active;
        self.commit(&stored, Some(&seen.revision))
    }

    /// Removes the one memory the user names, as they saw it. Nothing else ever does (ADR-025#workspace).
    pub fn delete(&self, seen: &SeenMemory) -> Result<MemoryItem, MemoryError> {
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let Memory { item, .. } = self.still(seen)?;
        let is_gone = || self.ports.marks().is_ok_and(|marks| marks.iter().all(|mark| mark.name != item.file));
        match self.ports.remove(&item.file, &item.revision) {
            Ok(()) => Ok(item),
            Err(MutationFailure::Definite { error }) => Err(error.into()),
            Err(MutationFailure::Ambiguous { .. }) if is_gone() => Ok(item),
            Err(MutationFailure::Ambiguous { correlation_id, cause }) => {
                Err(MemoryError::WriteFailed(Some(MutationFailure::Ambiguous { correlation_id, cause })))
            }
        }
    }

    /// Does what `request` asks for. After one that was about another version the list is told again: it showed that one.
    pub fn apply(&self, request: MemoryRequest) -> Result<MemoryAnswer, MemoryError> {
        let answer = match request {
            MemoryRequest::Open(file) => self.find(&file).map(MemoryAnswer::Opened),
            MemoryRequest::Save(input) => self.save(input).map(|()| MemoryAnswer::Saved),
            MemoryRequest::Confirm(seen) => self.confirm(&seen).map(|()| MemoryAnswer::Confirmed),
            MemoryRequest::Delete(seen) => self.delete(&seen).map(MemoryAnswer::Deleted),
        };
        if answer == Err(MemoryError::Changed) {
            *self.told.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
        answer
    }
}

#[cfg(test)]
mod tests;
