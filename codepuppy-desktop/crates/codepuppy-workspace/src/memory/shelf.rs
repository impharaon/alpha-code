//! What the page of the memories shows and has asked for: the list every window shares, the memory one window writes at,
//! and the queue of what is done with the files in the background.

use codepuppy_contracts::entities::CanonicalDirectory;

use super::{
    Memory, MemoryAnswer, MemoryContextKey, MemoryInput, MemoryItem, MemoryListing, MemoryRequest, MemoryScope,
};
use super::{MemoryState, SeenMemory};

/// One queued memory operation tagged with caller `purpose`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryJobRecord<P> {
    pub purpose: P,
    pub request: MemoryRequest,
}

impl<P> MemoryJobRecord<P> {
    /// How the operation ended that was number `seq`.
    pub fn ended<E>(self, seq: u64, result: Result<MemoryAnswer, E>) -> MemoryDoneRecord<P, E> {
        MemoryDoneRecord { press: self.request.press(), purpose: self.purpose, seq, result }
    }
}

/// Outcome of one queued memory operation at submission sequence `seq`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryDoneRecord<P, E> {
    pub purpose: P,
    pub press: MemoryPress,
    pub seq: u64,
    pub result: Result<MemoryAnswer, E>,
}

/// Numbered `memory-context/` refresh result so older unread completions never overwrite newer refusals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemorySyncRecord<E> {
    pub seq: u64,
    pub result: Result<(), E>,
}

/// What came back from the queue: the operations in submission order, the list as it was read last and the newest
/// outcome of the refresh of what engines read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryBatchRecord<P, E> {
    pub jobs: Vec<MemoryDoneRecord<P, E>>,
    pub listing: Option<Result<MemoryListing, E>>,
    pub context_sync: Option<MemorySyncRecord<E>>,
}

impl<P, E> MemoryBatchRecord<P, E> {
    pub const fn is_empty(&self) -> bool {
        self.jobs.is_empty() && self.listing.is_none() && self.context_sync.is_none()
    }
}

/// What one job of the queue left: the operation it was, unless it only looked, and what it read and refreshed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettledMemoryItem<P, E> {
    pub done: Option<MemoryDoneRecord<P, E>>,
    pub listing: Option<Result<MemoryListing, E>>,
    pub sync: Option<MemorySyncRecord<E>>,
}

/// Sequencing, retry-backoff, and monotonic sync-merging state of a background memory queue.
#[derive(Debug)]
pub struct MemoryWorkerState<P, E> {
    refresh_in_flight: bool,
    refresh_failed: bool,
    local_jobs: Vec<MemoryDoneRecord<P, E>>,
    local_sync: Option<MemorySyncRecord<E>>,
    seq: u64,
}

impl<P, E> Default for MemoryWorkerState<P, E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P, E> MemoryWorkerState<P, E> {
    pub const fn new() -> Self {
        Self { refresh_in_flight: false, refresh_failed: false, local_jobs: Vec::new(), local_sync: None, seq: 0 }
    }

    pub const fn next_job_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// Whether to look at the files now: only one look is on its way at a time, what is due is not waited with, and
    /// after a refresh that failed there is a rest (`has_rested`) before the next, so that it never spins.
    pub const fn looks(&self, is_due: bool, has_rested: bool) -> bool {
        !self.refresh_in_flight && (has_rested || (is_due && !self.refresh_failed))
    }

    pub const fn note_refresh_queued(&mut self) {
        self.refresh_in_flight = true;
    }

    pub fn note_refresh_refused(&mut self, seq: u64, err: E) {
        self.refresh_failed = true;
        self.local_sync = Some(MemorySyncRecord { seq, result: Err(err) });
    }

    pub fn note_job_refused(&mut self, done: MemoryDoneRecord<P, E>) {
        self.local_jobs.push(done);
    }

    pub const fn local_pending(&self) -> usize {
        self.local_jobs.len() + self.local_sync.is_some() as usize
    }

    /// Merges newly drained worker outcomes, in the order they ran in, with locally recorded refusals, keeping jobs in
    /// submission `seq` order and retaining only the highest-numbered `MemorySyncRecord`.
    pub fn settle(&mut self, ended: impl IntoIterator<Item = SettledMemoryItem<P, E>>) -> MemoryBatchRecord<P, E> {
        let mut jobs = std::mem::take(&mut self.local_jobs);
        let (mut context_sync, mut listing) = (self.local_sync.take(), None);
        for SettledMemoryItem { done, listing: read, sync } in ended {
            // The refresh that goes by itself is the only one that is not an operation.
            self.refresh_in_flight &= done.is_some();
            jobs.extend(done);
            listing = read.or(listing);
            let known = context_sync.as_ref().map(|known| known.seq);
            context_sync = sync.filter(|sync| known.is_none_or(|known| sync.seq >= known)).or(context_sync);
        }
        if let Some(newest) = &context_sync {
            self.refresh_failed = newest.result.is_err();
        }
        jobs.sort_by_key(|done| done.seq);
        MemoryBatchRecord { jobs, listing, context_sync }
    }
}

/// Which memories a window lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MemoryFilter {
    #[default]
    All,
    /// Those a conversation in the project of the window carries.
    Project,
}

impl MemoryItem {
    /// What a press on it is about.
    pub fn seen(&self) -> SeenMemory {
        SeenMemory { file: self.file.clone(), revision: self.revision.clone() }
    }

    /// Whether a conversation in `project` may carry it.
    pub fn is_of(&self, project: &MemoryContextKey) -> bool {
        match &self.scope {
            MemoryScope::UserPrivate => true,
            MemoryScope::Project(key) => key == project,
            MemoryScope::Unassigned => false,
        }
    }
}

impl MemoryListing {
    /// The memories a window lists whose project is `project`: the ones that wait for the user first, then the last
    /// changed first.
    pub fn shown(&self, filter: MemoryFilter, project: Option<&MemoryContextKey>) -> Vec<&MemoryItem> {
        let project = project.filter(|_| filter == MemoryFilter::Project);
        let mut shown: Vec<_> =
            self.items.iter().filter(|item| project.is_none_or(|project| item.is_of(project))).collect();
        shown.sort_by_key(|item| (item.state == MemoryState::Active, std::cmp::Reverse(item.updated_at)));
        shown
    }

    /// How many wait for the user.
    pub fn waiting(&self) -> usize {
        self.items.iter().filter(|item| item.state == MemoryState::Candidate).count()
    }
}

/// The memory a window writes at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryDraft {
    /// What it is stored as; `None` for a new one.
    pub of: Option<MemoryItem>,
    pub title: String,
    pub body: String,
    pub scope: MemoryScope,
    /// The operation that stores it.
    saving: Option<u64>,
}

impl MemoryDraft {
    pub const fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    /// Where it can belong: to the project of the window, everywhere, nowhere for now, and to the project it is of.
    pub fn scopes(&self, project: Option<&MemoryContextKey>) -> Vec<MemoryScope> {
        let own = self.of.as_ref().map(|item| item.scope.clone());
        let projects = project.cloned().map(MemoryScope::Project).into_iter();
        let other = own.filter(|scope| matches!(scope, MemoryScope::Project(key) if Some(key) != project));
        projects.chain(other).chain([MemoryScope::UserPrivate, MemoryScope::Unassigned]).collect()
    }

    pub fn is_titled(&self) -> bool {
        !self.title.trim().is_empty()
    }
}

/// A text of the memory a window writes at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MemoryField {
    Title,
    Body,
}

/// What the user asks for with one press.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MemoryPress {
    Open,
    Save,
    Confirm,
    Delete,
}

/// What the user is told of the end of a press; what else came of it they see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryEnd<E> {
    /// The memory with this title is gone.
    Deleted(String),
    NotDone(MemoryPress, E),
}

/// What one window shows of the memories besides the list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryPage {
    pub filter: MemoryFilter,
    pub draft: Option<MemoryDraft>,
    /// The operation that reads the memory the user wants to change.
    opening: Option<u64>,
}

impl MemoryPage {
    /// The user starts a new memory, which belongs to `project` unless they say otherwise.
    pub fn add(&mut self, project: Option<MemoryContextKey>) {
        let scope = project.map_or(MemoryScope::UserPrivate, MemoryScope::Project);
        self.opening = None;
        self.draft = Some(MemoryDraft { of: None, title: String::new(), body: String::new(), scope, saving: None });
    }

    /// Reads the memory in `file` for the user to change it, in operation `seq`.
    pub fn open(&mut self, file: String, seq: u64) -> MemoryRequest {
        self.opening = Some(seq);
        MemoryRequest::Open(file)
    }

    /// The user leaves the memory as it is stored. What is on its way to the disk still gets there.
    pub fn close(&mut self) {
        (self.draft, self.opening) = (None, None);
    }

    /// The memory of the window, while it can be changed.
    fn open_draft(&mut self) -> Option<&mut MemoryDraft> {
        self.draft.as_mut().filter(|draft| !draft.is_saving())
    }

    pub fn type_in(&mut self, field: MemoryField, text: String) {
        let Some(draft) = self.open_draft() else { return };
        match field {
            MemoryField::Title => draft.title = text,
            MemoryField::Body => draft.body = text,
        }
    }

    pub fn belong_to(&mut self, scope: MemoryScope) {
        if let Some(draft) = self.open_draft() {
            draft.scope = scope;
        }
    }

    /// Stores the memory in operation `seq`; `None` where there is nothing to store.
    pub fn save(&mut self, seq: u64) -> Option<MemoryRequest> {
        let draft = self.open_draft().filter(|draft| draft.is_titled())?;
        draft.saving = Some(seq);
        let of = draft.of.as_ref().map(MemoryItem::seen);
        let input =
            MemoryInput { of, title: draft.title.clone(), body: draft.body.clone(), scope: draft.scope.clone() };
        Some(MemoryRequest::Save(input))
    }

    /// Operation `seq` ended, which `press` asked for. Returns what the user is told of it. A memory nobody waits for any
    /// more, the user having closed it, does not open again.
    pub fn ended<E>(&mut self, seq: u64, press: MemoryPress, result: Result<MemoryAnswer, E>) -> Option<MemoryEnd<E>> {
        let is_awaited = self.opening.take_if(|opening| *opening == seq).is_some();
        let is_saved = self.draft.as_ref().is_some_and(|draft| draft.saving == Some(seq));
        match result {
            Ok(MemoryAnswer::Opened(Memory { item, body, .. })) if is_awaited => {
                let (title, scope) = (item.title.clone(), item.scope.clone());
                self.draft = Some(MemoryDraft { of: Some(item), title, body, scope, saving: None });
            }
            Ok(MemoryAnswer::Saved) if is_saved => self.draft = None,
            Ok(MemoryAnswer::Deleted(item)) => return Some(MemoryEnd::Deleted(item.title)),
            Ok(_) => {}
            Err(error) => {
                if let Some(draft) = self.draft.as_mut().filter(|_| is_saved) {
                    draft.saving = None;
                }
                return Some(MemoryEnd::NotDone(press, error));
            }
        }
        None
    }
}

/// The project a window is in, as memories name it.
pub fn memory_project(directory: Option<&CanonicalDirectory>) -> Option<MemoryContextKey> {
    directory.map(MemoryContextKey::of_directory)
}
