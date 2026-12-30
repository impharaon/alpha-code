//! What a running engine reads of the memories (engine:ADR-045#injection): one file for everything that goes along
//! everywhere, one for each project, and one that says how many a conversation takes. They are only ever a copy of what
//! the memory files say, as far as the user's settings let it into a conversation.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::settings::MemorySettings;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};

use super::{Memory, MemoryMark, MemoryPorts, MemoryScope, MemoryService, MemoryState};
use crate::sha256::sha256;

/// Largest total of text one of the files carries (`MEMORY_CONTEXT_MAX_BYTES`).
pub const MEMORY_INJECTION_MAX_BYTES: usize = 24 * 1024;
/// Most memories one of the files carries (`MEMORY_CONTEXT_MAX_ITEMS`).
const MAX_INJECTED_ITEMS: u32 = 40;
/// How many the engine side takes when nothing tells it (`MEMORY_DEFAULT_MAX_ITEMS`).
pub const MEMORY_CONTEXT_DEFAULT_ITEMS: u32 = 5;
/// The folder of the data root a running engine reads its memories from before every model call, and
/// the file in it that says how many it takes (`packages/ext/host/shared/memory-context.ts`).
pub const MEMORY_CONTEXT_DIR: &str = "memory-context";
pub const MEMORY_CONTEXT_LIMIT_FILE: &str = "limit.json";
const HEADER: &str = "<!-- codepuppy-memory projectKey:";
const HEADER_CLOSE: &str = " -->";
const ITEM: &str = "<!-- codepuppy-memory item -->";
const USER_PRIVATE: &str = "user-private";

/// Whose memories one context file holds, as the engine side names it: a project by its directory,
/// the user's own ones by a word no directory is called.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MemoryContextKey(String);

impl MemoryContextKey {
    pub fn user_private() -> Self {
        Self(USER_PRIVATE.to_owned())
    }

    /// `memoryProjectKey`: forward slashes only, none at the end.
    fn of(directory: &str) -> Self {
        let slashed = directory.replace('\\', "/");
        let key = slashed.trim_end_matches('/');
        Self(if key.is_empty() { String::from("/") } else { key.to_owned() })
    }

    pub fn of_directory(directory: &CanonicalDirectory) -> Self {
        Self::of(directory.as_str())
    }

    /// The project a memory file names; `None` for what is no project.
    pub(super) fn of_project(named: &str) -> Option<Self> {
        let named = named.trim();
        (!named.is_empty() && named != USER_PRIVATE).then(|| Self::of(named))
    }

    /// The key the first line of a context file names.
    pub fn of_file(text: &str) -> Option<Self> {
        let key = text.lines().next()?.strip_prefix(HEADER)?.strip_suffix(HEADER_CLOSE)?.trim();
        (!key.is_empty()).then(|| Self(key.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The last part of the directory, by which the user knows the project.
    pub fn name(&self) -> &str {
        self.0.rsplit('/').find(|part| !part.is_empty()).unwrap_or(&self.0)
    }

    /// `memoryContextFileName`: the first 32 digits of the key's SHA-256.
    pub fn file_name(&self) -> String {
        format!("{}.md", &sha256(self.0.as_bytes()).to_hex()[..32])
    }

    fn holds(&self, scope: &MemoryScope) -> bool {
        match scope {
            MemoryScope::UserPrivate => self.0 == USER_PRIVATE,
            MemoryScope::Project(key) => key == self,
            MemoryScope::Unassigned => false,
        }
    }

    /// The memories of this key as they go along, the last changed first, as many as one file can carry. One that is too
    /// long to go along at all does not keep the others from it.
    fn carried(&self, memories: &[Memory]) -> Vec<String> {
        let mut own: Vec<&Memory> = memories.iter().filter(|memory| self.holds(&memory.item.scope)).collect();
        own.retain(|memory| memory.item.state == MemoryState::Active);
        own.sort_by(|a, b| b.item.updated_at.cmp(&a.item.updated_at).then_with(|| a.item.file.cmp(&b.item.file)));
        let blocks = own
            .iter()
            .map(|Memory { item, body, .. }| format!("## {} [{}]\n{}\n", item.title, item.id.as_str(), body.trim()));
        let mut bytes = 0;
        let fits = blocks.filter(|block| {
            let all = bytes + ITEM.len() + 1 + block.len();
            let fits = all <= MEMORY_INJECTION_MAX_BYTES;
            bytes = if fits { all } else { bytes };
            fits
        });
        fits.take(MAX_INJECTED_ITEMS as usize).collect()
    }

    /// The file. With nothing to carry it is the header alone.
    fn render(&self, memories: &[Memory]) -> String {
        let blocks: Vec<_> = self.carried(memories).iter().map(|block| format!("{ITEM}\n{block}")).collect();
        format!("{HEADER} {}{HEADER_CLOSE}\n{}", self.0, blocks.join("\n"))
    }
}

fn injected_items(settings: &MemorySettings) -> u32 {
    settings.max_items.clamp(1, MAX_INJECTED_ITEMS)
}

/// What a conversation in `directory` carries of `memories`: the ones of the project first, then those that go along
/// everywhere, each the last changed first, as many as the settings say. Empty when none does.
pub fn carried_into(directory: &CanonicalDirectory, memories: &[Memory], settings: &MemorySettings) -> String {
    if !settings.inject {
        return String::new();
    }
    let keys = [MemoryContextKey::of_directory(directory), MemoryContextKey::user_private()];
    let blocks = keys.iter().flat_map(|key| key.carried(memories)).take(injected_items(settings) as usize);
    blocks.map(|block| block.trim().to_owned()).collect::<Vec<_>>().join("\n\n")
}

/// [`MEMORY_CONTEXT_LIMIT_FILE`]: how many memories one conversation takes from both files together.
fn limit(settings: &MemorySettings) -> String {
    format!("{{\"maxItems\":{}}}\n", injected_items(settings))
}

/// One file by its name, with what it holds or why nobody can look into it.
pub type ReadContext = (String, Result<RawReadOutcome, StorageFailure>);

/// The folder of the context files.
pub trait MemoryContextPorts: Send + Sync {
    /// What is in it; `None` while there is no such folder.
    fn written(&self) -> Result<Option<Vec<ReadContext>>, StorageFailure>;
    /// Has the file `name` say `text`. One that says so already is not written again.
    fn put(&self, name: &str, text: &str) -> Result<(), MutationFailure<StorageFailure>>;
}

/// What the files were made of the last time all of them could be.
struct MadeOf {
    settings: MemorySettings,
    /// `None` where nobody could look into the folder.
    marks: Option<Vec<MemoryMark>>,
}

/// Keeps the files a running engine reads up to date with the memories and the settings.
pub struct MemoryCarrier<F> {
    pub(super) files: F,
    /// `None` while the files may not say what is stored. Held only to look or to replace.
    made_of: Mutex<Option<MadeOf>>,
    /// The memories as they could be read last. One nobody can look into for a moment goes on being carried.
    known: Mutex<Vec<Memory>>,
    /// Held for a whole refresh: the last one to run reads everything after every earlier one.
    writing: Mutex<()>,
    /// Counts every refresh and refusal, so an older one never stands for a newer one.
    seq: AtomicU64,
}

/// How a refresh of the given number ended.
pub type NumberedRefresh = (u64, Result<(), MutationFailure<StorageFailure>>);

impl<F: MemoryContextPorts> MemoryCarrier<F> {
    /// Nothing is read or written until [`Self::refresh`].
    pub fn new(files: F) -> Self {
        Self {
            files,
            made_of: Mutex::default(),
            known: Mutex::default(),
            writing: Mutex::default(),
            seq: AtomicU64::new(0),
        }
    }

    /// The number of the next refresh, or of one that was refused.
    pub fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Whether the files were made under other settings than `now`, or not all of them could be. Reads no file.
    pub fn is_due(&self, now: &MemorySettings) -> bool {
        self.made_of.lock().unwrap_or_else(PoisonError::into_inner).as_ref().is_none_or(|made| made.settings != *now)
    }

    /// Whether a memory was written, changed or removed since the files were made, by whoever: the user does that in
    /// other programs too, where nobody tells of it.
    pub fn is_edited<P: MemoryPorts, C: ClockPort>(&self, memory: &MemoryService<P, C>) -> bool {
        // While nobody can look into the folder nothing is known to be different.
        let Ok(marks) = memory.ports.marks() else { return false };
        let made_of = self.made_of.lock().unwrap_or_else(PoisonError::into_inner);
        made_of.as_ref().is_none_or(|made| made.marks.as_ref() != Some(&marks))
    }

    /// Brings the files up to date with what is stored and `now`. A data root with nothing to carry gets none, and one
    /// file that cannot be written keeps no other from being brought up to date.
    pub fn refresh<P: MemoryPorts, C: ClockPort>(
        &self,
        memory: &MemoryService<P, C>,
        now: &MemorySettings,
    ) -> NumberedRefresh {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let seq = self.next_seq();
        (seq, self.refresh_locked(memory, now))
    }

    fn refresh_locked<P: MemoryPorts, C: ClockPort>(
        &self,
        memory: &MemoryService<P, C>,
        now: &MemorySettings,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let lock = |made| *self.made_of.lock().unwrap_or_else(PoisonError::into_inner) = made;
        // Until all of it worked the files are not known to say what is stored.
        lock(None);
        // Whoever writes after this look is seen by the next one.
        let marks = memory.ports.marks().ok();
        let memories = if now.inject { self.memories(memory) } else { Vec::new() };
        let written = self.files.written().map_err(MutationFailure::definite)?;
        let mut keys = BTreeSet::from([MemoryContextKey::user_private()]);
        keys.extend(memories.iter().filter_map(|memory| match &memory.item.scope {
            MemoryScope::Project(key) => Some(key.clone()),
            MemoryScope::UserPrivate | MemoryScope::Unassigned => None,
        }));
        // Whoever's memories were written here before, by this run or an earlier one, may have none any more.
        let mut closed = Vec::new();
        for (name, read) in written.iter().flatten() {
            match read {
                Ok(RawReadOutcome::Bytes(bytes)) => {
                    keys.extend(MemoryContextKey::of_file(&String::from_utf8_lossy(bytes)));
                }
                Ok(RawReadOutcome::Missing) => {}
                Err(failure) => closed.push((name, *failure)),
            }
        }
        let mut files = BTreeMap::from([(MEMORY_CONTEXT_LIMIT_FILE.to_owned(), limit(now))]);
        files.extend(keys.iter().map(|key| (key.file_name(), key.render(&memories))));
        let carries = keys.iter().any(|key| !key.carried(&memories).is_empty());
        if written.is_some() || carries || now.max_items != MEMORY_CONTEXT_DEFAULT_ITEMS {
            let outcomes: Vec<_> = files.iter().map(|(name, text)| self.files.put(name, text)).collect();
            outcomes.into_iter().collect::<Result<(), _>>()?;
        }
        // One nobody can look into, and that is not one of these, may go on telling what it holds.
        if let Some((_, failure)) = closed.into_iter().find(|(name, _)| !files.contains_key(*name)) {
            return Err(MutationFailure::definite(failure));
        }
        lock(Some(MadeOf { settings: now.clone(), marks }));
        Ok(())
    }

    /// The memories as stored, and those nobody can look into now as they were.
    fn memories<P: MemoryPorts, C: ClockPort>(&self, memory: &MemoryService<P, C>) -> Vec<Memory> {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if let Ok(read) = memory.scan() {
            let is_closed = |name: &str| read.closed.iter().any(|(closed, _)| closed == name);
            let mut memories = read.memories;
            memories.extend(known.drain(..).filter(|memory| is_closed(&memory.item.file)));
            *known = memories;
        }
        known.clone()
    }
}
