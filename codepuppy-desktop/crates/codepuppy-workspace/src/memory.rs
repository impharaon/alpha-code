//! Long-term memory projection (writer `memory-projection`; ADR-025#workspace, engine:ADR-045#injection).
//!
//! Each scope (the user's private memory, or one project) is one user-readable markdown file:
//! one entry per line, confirmed entries checked, candidates unchecked, each line ending with a
//! marker that carries its identity and last edit time. The user may edit that file by hand at
//! any time; a read always rebuilds the entries from whatever is stored, and every write is
//! guarded by the revision of the exact bytes it was based on, so a hand edit is never silently
//! overwritten.
//!
//! The editable projection is the confirmed range only: one line per confirmed entry. Editing a
//! line updates that entry in place (same identity); candidates proposed by the agent are listed
//! separately and enter conversations only after the user confirms them.

use std::sync::{Mutex, PoisonError};

use codepuppy_contracts::entities::{CanonicalDirectory, ProjectId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, RevisionToken, UtcTimestamp};
use codepuppy_contracts::settings::MemorySettings;
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};

use crate::sha256::{revision_of, sha256};

/// Bounds of one projection edit, so a pathological input cannot exhaust the diff.
pub const MAX_MEMORY_ENTRIES: usize = 1_000;
pub const MAX_MEMORY_ENTRY_BYTES: usize = 4 * 1024;
pub const MAX_MEMORY_TEXT_BYTES: usize = 256 * 1024;
/// Largest total of entry text one conversation receives (`MEMORY_CONTEXT_MAX_BYTES`).
pub const MEMORY_INJECTION_MAX_BYTES: usize = 24 * 1024;
const MAX_INJECTED_ITEMS: u32 = 40;
/// How many the engine side takes when nothing tells it (`MEMORY_DEFAULT_MAX_ITEMS`).
pub const MEMORY_CONTEXT_DEFAULT_ITEMS: u32 = 5;
/// The folder of the data root a running engine reads its memories from before every model call, and
/// the file in it that says how many it takes (`packages/ext/host/shared/memory-context.ts`).
pub const MEMORY_CONTEXT_DIR: &str = "memory-context";
pub const MEMORY_CONTEXT_LIMIT_FILE: &str = "limit.json";
const CONTEXT_HEADER: &str = "<!-- codepuppy-memory projectKey:";
const CONTEXT_HEADER_CLOSE: &str = " -->";
const CONTEXT_ITEM: &str = "<!-- codepuppy-memory item -->";
const CONTEXT_USER_PRIVATE: &str = "user-private";
const MAX_ID_BYTES: usize = 128;

const MARKER_OPEN: &str = "<!-- mem:";
const MARKER_TIME: &str = " t:";
const MARKER_CLOSE: &str = " -->";

/// Stable identity of one memory entry, independent of its text.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MemoryEntryId(String);

impl MemoryEntryId {
    /// Letters, digits, `_` and `-`, at most 128 bytes.
    pub fn new(value: impl Into<String>) -> Option<Self> {
        let value = value.into();
        let usable = !value.is_empty()
            && value.len() <= MAX_ID_BYTES
            && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
        usable.then_some(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One remembered fact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryEntry {
    pub id: MemoryEntryId,
    /// One line of user text, never empty.
    pub text: String,
    /// Confirmed entries enter conversations; candidates wait for the user.
    pub confirmed: bool,
    pub updated_at: UtcTimestamp,
}

/// Whose memory a document holds.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MemoryScope {
    /// Carried into every project's conversations.
    UserPrivate,
    Project(ProjectId),
}

/// What a caller asks to do with one memory scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryRequest {
    /// Read the scope as stored now. Never writes.
    Read,
    /// Apply edited text against the revision read by the caller.
    Edit { expected: RevisionToken, text: String },
    /// Confirm one candidate against the revision shown to the caller.
    Confirm { expected: RevisionToken, id: MemoryEntryId },
    /// Dismiss one candidate, deleting it, against the revision shown to the caller.
    Dismiss { expected: RevisionToken, id: MemoryEntryId },
}

impl MemoryRequest {
    /// Text written by an edit, preserved across interruption or refusal so the caller can compare drafts.
    pub fn saved_text(&self) -> Option<String> {
        match self {
            Self::Edit { text, .. } => Some(text.clone()),
            Self::Read | Self::Confirm { .. } | Self::Dismiss { .. } => None,
        }
    }
}

/// One queued memory operation tagged with caller `purpose`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryJobRecord<P> {
    pub purpose: P,
    pub scope: MemoryScope,
    pub request: MemoryRequest,
}

/// Outcome of one queued memory operation at submission sequence `seq`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryDoneRecord<P, E> {
    pub purpose: P,
    pub seq: u64,
    pub scope: MemoryScope,
    pub saved_text: Option<String>,
    pub result: Result<MemoryProjection, E>,
}

impl<P, E> MemoryDoneRecord<P, E> {
    pub fn failed(seq: u64, job: MemoryJobRecord<P>, err: E) -> Self {
        let saved_text = job.request.saved_text();
        Self { purpose: job.purpose, seq, scope: job.scope, saved_text, result: Err(err) }
    }

    pub fn with_error(self, err: E) -> Self {
        Self { result: Err(err), ..self }
    }
}

/// Numbered `memory-context/` refresh result so older unread completions never overwrite newer refusals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemorySyncRecord<E> {
    pub seq: u64,
    pub result: Result<(), E>,
}

/// Drained memory operation results in submission order together with the newest context-sync outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryBatchRecord<P, E> {
    pub jobs: Vec<MemoryDoneRecord<P, E>>,
    pub context_sync: Option<MemorySyncRecord<E>>,
}

impl<P, E> Default for MemoryBatchRecord<P, E> {
    fn default() -> Self {
        Self { jobs: Vec::new(), context_sync: None }
    }
}

/// Whether a background `memory-context/` refresh rewrites unconditionally or only on external file edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryRefreshKind {
    Due,
    IfEdited,
}

/// One worker outcome ready to be merged into [`MemoryWorkerState`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettledMemoryItem<P, E> {
    Job { done: MemoryDoneRecord<P, E>, sync: Option<MemorySyncRecord<E>> },
    Refresh(Option<MemorySyncRecord<E>>),
    RefreshFailed(MemorySyncRecord<E>),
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

    /// Decides whether a background context refresh should be queued now: an in-flight refresh prevents overlap,
    /// and a failed refresh waits until `lane_idle_and_rested` before retrying so it never spins.
    pub const fn decide_refresh(&self, is_due: bool, lane_idle_and_rested: bool) -> Option<MemoryRefreshKind> {
        if self.refresh_in_flight {
            return None;
        }
        let retry_due = is_due && !self.refresh_failed;
        if !retry_due && !lane_idle_and_rested {
            return None;
        }
        Some(if is_due { MemoryRefreshKind::Due } else { MemoryRefreshKind::IfEdited })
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

    /// Merges newly drained worker outcomes with locally recorded refusals, keeping jobs in submission `seq` order
    /// and retaining only the highest-numbered `MemorySyncRecord` (`candidate.seq >= existing.seq`).
    pub fn settle(&mut self, ended: impl IntoIterator<Item = SettledMemoryItem<P, E>>) -> MemoryBatchRecord<P, E> {
        let mut jobs = std::mem::take(&mut self.local_jobs);
        let mut context_sync = self.local_sync.take();
        let mut keep_newest = |candidate: MemorySyncRecord<E>| {
            if context_sync.as_ref().is_none_or(|existing| candidate.seq >= existing.seq) {
                context_sync = Some(candidate);
            }
        };
        for item in ended {
            match item {
                SettledMemoryItem::Job { done, sync } => {
                    jobs.push(done);
                    if let Some(sync) = sync {
                        keep_newest(sync);
                    }
                }
                SettledMemoryItem::Refresh(sync) => {
                    self.refresh_in_flight = false;
                    if let Some(sync) = sync {
                        keep_newest(sync);
                    }
                }
                SettledMemoryItem::RefreshFailed(sync) => {
                    self.refresh_in_flight = false;
                    keep_newest(sync);
                }
            }
        }
        if let Some(newest) = &context_sync {
            self.refresh_failed = newest.result.is_err();
        }
        jobs.sort_by_key(|done| done.seq);
        MemoryBatchRecord { jobs, context_sync }
    }
}

/// The entries of one scope, in stored order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryDocument {
    pub entries: Vec<MemoryEntry>,
}

impl MemoryDocument {
    fn confirmed(&self) -> impl Iterator<Item = &MemoryEntry> {
        self.entries.iter().filter(|entry| entry.confirmed)
    }

    fn candidates(&self) -> impl Iterator<Item = &MemoryEntry> {
        self.entries.iter().filter(|entry| !entry.confirmed)
    }
}

/// One line of text: line breaks become spaces, surrounding white space goes.
fn one_line(text: &str) -> String {
    text.split(['\r', '\n']).map(str::trim).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

fn derived_id(text: &str, ordinal: usize) -> MemoryEntryId {
    let hex = sha256(format!("{ordinal}\u{0}{text}").as_bytes()).to_hex();
    // A 24-hex prefix of a SHA-256 digest is always a valid id.
    MemoryEntryId(format!("mem_{}", hex.get(..24).unwrap_or(&hex)))
}

/// Splits ` <!-- mem:<id> t:<millis> -->` off the end of a stored line.
fn split_marker(line: &str) -> (&str, Option<(MemoryEntryId, UtcTimestamp)>) {
    let Some(open) = line.rfind(MARKER_OPEN) else { return (line, None) };
    let parsed = line
        .get(open + MARKER_OPEN.len()..)
        .and_then(|rest| rest.strip_suffix(MARKER_CLOSE))
        .and_then(|inner| inner.split_once(MARKER_TIME))
        .and_then(|(id, millis)| {
            Some((MemoryEntryId::new(id)?, UtcTimestamp::from_epoch_millis(millis.parse().ok()?)))
        });
    match parsed {
        Some(marker) => (line.get(..open).unwrap_or_default(), Some(marker)),
        None => (line, None),
    }
}

fn strip_bullet(line: &str) -> &str {
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(bullet) {
            return rest;
        }
    }
    if matches!(line, "-" | "*" | "+") { "" } else { line }
}

/// Decoded entries and the revision of the exact stored bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodedMemory {
    Usable {
        document: MemoryDocument,
        revision: RevisionToken,
    },
    /// The stored bytes are not UTF-8; nothing is rewritten until the user repairs them.
    Unreadable {
        revision: RevisionToken,
    },
}

/// Rebuilds the entries from stored bytes; any hand-edited markdown is accepted. A line without
/// a marker becomes a confirmed entry with an identity derived from its text.
pub fn decode_memory(raw: &RawReadOutcome) -> DecodedMemory {
    let bytes = match raw {
        RawReadOutcome::Missing => {
            return DecodedMemory::Usable { document: MemoryDocument::default(), revision: revision_of(b"") };
        }
        RawReadOutcome::Bytes(bytes) => bytes,
    };
    let revision = revision_of(bytes);
    let Ok(text) = std::str::from_utf8(bytes) else { return DecodedMemory::Unreadable { revision } };
    let mut entries: Vec<MemoryEntry> = Vec::new();
    for line in text.lines() {
        let (body, marker) = split_marker(line.trim());
        let body = strip_bullet(body.trim());
        let (confirmed, body) = match body.get(..4) {
            Some("[ ] ") => (false, body.get(4..).unwrap_or_default()),
            Some("[x] " | "[X] ") => (true, body.get(4..).unwrap_or_default()),
            _ if matches!(body, "[ ]" | "[x]" | "[X]") => (true, ""),
            _ => (true, body),
        };
        let text = one_line(body);
        if text.is_empty() {
            continue;
        }
        let (mut id, updated_at) = marker.unwrap_or_else(|| (derived_id(&text, 0), UtcTimestamp::UNIX_EPOCH));
        let mut ordinal = 0;
        while entries.iter().any(|entry| entry.id == id) {
            ordinal += 1;
            id = derived_id(&text, ordinal);
        }
        entries.push(MemoryEntry { id, text, confirmed, updated_at });
    }
    DecodedMemory::Usable { document: MemoryDocument { entries }, revision }
}

/// The stored form; an empty document is an empty file.
pub fn encode_memory(document: &MemoryDocument) -> Vec<u8> {
    let mut out = String::new();
    for entry in &document.entries {
        let check = if entry.confirmed { "x" } else { " " };
        out.push_str(&format!(
            "- [{check}] {} {MARKER_OPEN}{}{MARKER_TIME}{}{MARKER_CLOSE}\n",
            entry.text,
            entry.id.as_str(),
            entry.updated_at.epoch_millis()
        ));
    }
    out.into_bytes()
}

/// What a window shows and edits for one scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryProjection {
    pub scope: MemoryScope,
    pub revision: RevisionToken,
    /// The editable confirmed range: `- <text>` per confirmed entry; empty with none.
    pub text: String,
    pub confirmed: Vec<MemoryEntry>,
    /// Entries waiting for the user's confirmation; never part of `text`.
    pub candidates: Vec<MemoryEntry>,
}

fn projection_of(scope: &MemoryScope, document: &MemoryDocument, revision: RevisionToken) -> MemoryProjection {
    let confirmed: Vec<MemoryEntry> = document.confirmed().cloned().collect();
    let text = confirmed.iter().map(|entry| format!("- {}\n", entry.text)).collect();
    MemoryProjection {
        scope: scope.clone(),
        revision,
        text,
        confirmed,
        candidates: document.candidates().cloned().collect(),
    }
}

/// Why a memory operation was refused. No variant carries memory text.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MemoryError {
    #[error("the memory edit is invalid or too large")]
    InvalidInput,
    #[error("the memory file could not be read: {0}")]
    ReadFailed(StorageFailure),
    #[error("the memory file is not UTF-8 and needs repair")]
    Unreadable { revision: RevisionToken },
    #[error("the memory file changed since it was read")]
    RevisionConflict { current: Box<MemoryProjection> },
    #[error("no memory with that identity")]
    NotFound,
    #[error("the memory is not waiting for confirmation")]
    NotACandidate,
    /// With what the disk said; `None` when it said nothing and holds something else.
    #[error("the memory file could not be written: {0:?}")]
    WriteFailed(Option<MutationFailure<StorageFailure>>),
}

/// Parses the editable projection into entry texts, in order.
fn projection_lines(text: &str) -> Result<Vec<String>, MemoryError> {
    if text.len() > MAX_MEMORY_TEXT_BYTES {
        return Err(MemoryError::InvalidInput);
    }
    let lines: Vec<String> =
        text.lines().map(|line| one_line(strip_bullet(line.trim()))).filter(|line| !line.is_empty()).collect();
    if lines.len() > MAX_MEMORY_ENTRIES || lines.iter().any(|line| line.len() > MAX_MEMORY_ENTRY_BYTES) {
        return Err(MemoryError::InvalidInput);
    }
    Ok(lines)
}

/// One step of a line alignment between the old and new confirmed texts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Keep(usize, usize),
    Delete(usize),
    Insert(usize),
}

/// Longest-common-subsequence alignment of two line lists.
fn align(old: &[&str], new: &[String]) -> Vec<Step> {
    let (rows, cols) = (old.len(), new.len());
    let mut table = vec![vec![0u32; cols + 1]; rows + 1];
    for i in (0..rows).rev() {
        for j in (0..cols).rev() {
            table[i][j] = if old[i] == new[j] { table[i + 1][j + 1] + 1 } else { table[i + 1][j].max(table[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut steps) = (0, 0, Vec::with_capacity(rows + cols));
    while i < rows || j < cols {
        if i < rows && j < cols && old[i] == new[j] {
            steps.push(Step::Keep(i, j));
            i += 1;
            j += 1;
        } else if j < cols && (i == rows || table[i][j + 1] >= table[i + 1][j]) {
            steps.push(Step::Insert(j));
            j += 1;
        } else {
            steps.push(Step::Delete(i));
            i += 1;
        }
    }
    steps
}

/// Mints a fresh identity for `text`; the predicate says which identities are taken.
type Mint<'a> = dyn FnMut(&str, &dyn Fn(&MemoryEntryId) -> bool) -> MemoryEntryId + 'a;

/// Applies an edited projection: unchanged lines keep their entry, a changed line updates its
/// entry in place, extra lines add confirmed entries and missing lines delete entries.
/// Candidates are carried over untouched.
fn apply_projection(
    document: &MemoryDocument,
    lines: &[String],
    now: UtcTimestamp,
    mint: &mut Mint<'_>,
) -> MemoryDocument {
    let old: Vec<&MemoryEntry> = document.confirmed().collect();
    let old_text: Vec<&str> = old.iter().map(|entry| entry.text.as_str()).collect();
    let mut next: Vec<MemoryEntry> = Vec::with_capacity(lines.len());
    let mut deleted: Vec<usize> = Vec::new();
    let mut inserted: Vec<usize> = Vec::new();
    let mut flush = |deleted: &mut Vec<usize>, inserted: &mut Vec<usize>, next: &mut Vec<MemoryEntry>| {
        // A run of removed lines followed by added lines: pair them up as in-place edits.
        for (position, &line) in inserted.iter().enumerate() {
            let text = lines[line].clone();
            let entry = match deleted.get(position) {
                Some(&was) => MemoryEntry { text, updated_at: now, ..old[was].clone() },
                None => {
                    let taken = |id: &MemoryEntryId| next.iter().chain(&document.entries).any(|entry| entry.id == *id);
                    MemoryEntry { id: mint(&text, &taken), text, confirmed: true, updated_at: now }
                }
            };
            next.push(entry);
        }
        deleted.clear();
        inserted.clear();
    };
    for step in align(&old_text, lines) {
        match step {
            Step::Keep(was, _) => {
                flush(&mut deleted, &mut inserted, &mut next);
                next.push(old[was].clone());
            }
            Step::Delete(was) => deleted.push(was),
            Step::Insert(line) => inserted.push(line),
        }
    }
    flush(&mut deleted, &mut inserted, &mut next);
    next.extend(document.candidates().cloned());
    MemoryDocument { entries: next }
}

/// A memory carried into one conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InjectedMemory {
    pub scope: MemoryScope,
    pub id: MemoryEntryId,
    pub text: String,
}

/// The memories one conversation receives, in the order they are given to the model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryInjection {
    pub items: Vec<InjectedMemory>,
    /// Scopes that could not be read and were skipped. A conversation never waits on memory;
    /// the window says it was not carried instead.
    pub unavailable: Vec<MemoryScope>,
}

impl MemoryInjection {
    /// `- <text>` per item; empty when nothing is carried.
    pub fn render(&self) -> String {
        self.items.iter().map(|item| format!("- {}\n", item.text)).collect()
    }
}

fn newest_first(entries: &[MemoryEntry]) -> Vec<&MemoryEntry> {
    let mut confirmed: Vec<&MemoryEntry> = entries.iter().filter(|entry| entry.confirmed).collect();
    confirmed.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(&b.id)));
    confirmed
}

/// The first `limit` of `ordered`, for as long as their text fits [`MEMORY_INJECTION_MAX_BYTES`].
fn within_budget<'a, T>(
    ordered: impl Iterator<Item = (T, &'a MemoryEntry)>,
    limit: u32,
) -> impl Iterator<Item = (T, &'a MemoryEntry)> {
    let mut bytes = 0usize;
    ordered.take(usize::try_from(limit).unwrap_or(1)).take_while(move |(_, entry)| {
        bytes += entry.text.len();
        bytes <= MEMORY_INJECTION_MAX_BYTES
    })
}

/// Chooses what a conversation carries: nothing when injection is off; otherwise confirmed
/// entries only, this project's first and then the private ones, each newest first, at most
/// `max_items` (bounded to 1..=40) and at most [`MEMORY_INJECTION_MAX_BYTES`] of text.
pub fn build_injection(
    project: Option<(&ProjectId, &MemoryDocument)>,
    private: &MemoryDocument,
    settings: &MemorySettings,
) -> MemoryInjection {
    if !settings.inject {
        return MemoryInjection::default();
    }
    let ordered = project
        .into_iter()
        .flat_map(|(id, document)| {
            newest_first(&document.entries).into_iter().map(move |entry| (MemoryScope::Project(id.clone()), entry))
        })
        .chain(newest_first(&private.entries).into_iter().map(|entry| (MemoryScope::UserPrivate, entry)));
    let items = within_budget(ordered, injected_items(settings))
        .map(|(scope, entry)| InjectedMemory { scope, id: entry.id.clone(), text: entry.text.clone() })
        .collect();
    MemoryInjection { items, unavailable: Vec::new() }
}

fn injected_items(settings: &MemorySettings) -> u32 {
    settings.max_items.clamp(1, MAX_INJECTED_ITEMS)
}

/// Whose memories one context file holds, as the engine side names it: a project by its directory,
/// the user's own ones by a word no directory is called.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MemoryContextKey(String);

impl MemoryContextKey {
    pub fn user_private() -> Self {
        Self(CONTEXT_USER_PRIVATE.to_owned())
    }

    /// `memoryProjectKey`: forward slashes only, none at the end.
    pub fn of_directory(directory: &CanonicalDirectory) -> Self {
        let slashed = directory.as_str().replace('\\', "/");
        let key = slashed.trim_end_matches('/');
        Self(if key.is_empty() { String::from("/") } else { key.to_owned() })
    }

    /// The key the first line of a context file names.
    pub fn of_file(text: &str) -> Option<Self> {
        let key = text.lines().next()?.strip_prefix(CONTEXT_HEADER)?.strip_suffix(CONTEXT_HEADER_CLOSE)?.trim();
        (!key.is_empty()).then(|| Self(key.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `memoryContextFileName`: the first 32 digits of the key's SHA-256.
    pub fn file_name(&self) -> String {
        let hex = sha256(self.0.as_bytes()).to_hex();
        format!("{}.md", hex.get(..32).unwrap_or(&hex))
    }

    /// The file with the confirmed ones of `entries`, newest first, as many as one conversation can
    /// take. With none it is the header alone, which carries nothing.
    pub fn render(&self, entries: &[MemoryEntry]) -> String {
        let ordered = newest_first(entries).into_iter().map(|entry| ((), entry));
        let items = within_budget(ordered, MAX_INJECTED_ITEMS);
        let header = format!("{CONTEXT_HEADER}{}{CONTEXT_HEADER_CLOSE}\n", self.0);
        items.fold(header, |file, (_, entry)| file + CONTEXT_ITEM + "\n" + &entry.text + "\n")
    }
}

/// [`MEMORY_CONTEXT_LIMIT_FILE`]: how many memories one conversation takes from both files together.
pub fn memory_context_limit(settings: &MemorySettings) -> String {
    format!("{{\"maxItems\":{}}}\n", injected_items(settings))
}

/// The revision of stored memory bytes, as [`decode_memory`] gives it: a missing file is the
/// revision of an empty one.
pub fn memory_revision(raw: &RawReadOutcome) -> RevisionToken {
    match raw {
        RawReadOutcome::Missing => revision_of(b""),
        RawReadOutcome::Bytes(bytes) => revision_of(bytes),
    }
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

/// Storage of the per-scope memory files: a side-effect-free read and an atomic commit.
pub trait MemoryPorts: Send + Sync {
    fn read_memory(&self, scope: &MemoryScope) -> Result<RawReadOutcome, StorageFailure>;
    /// Replaces the scope's bytes, but only while what is stored is still `expected` (see
    /// [`memory_revision`]); the check and the write are one step, so a change made between the
    /// caller's read and this commit is reported as a conflict instead of being overwritten.
    /// `None` writes whatever is stored.
    fn commit_memory(
        &self,
        scope: &MemoryScope,
        expected: Option<&RevisionToken>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<MemoryCommitError>>;
}

/// Result of an edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryEditOutcome {
    pub projection: MemoryProjection,
    pub changed: bool,
}

/// Serial writer of the memory files.
pub struct MemoryService<P, C> {
    ports: P,
    clock: C,
    queue: Mutex<()>,
}

impl<P, C> std::fmt::Debug for MemoryService<P, C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryService").finish_non_exhaustive()
    }
}

struct Current {
    document: MemoryDocument,
    revision: RevisionToken,
}

impl<P: MemoryPorts, C: ClockPort> MemoryService<P, C> {
    pub fn new(ports: P, clock: C) -> Self {
        Self { ports, clock, queue: Mutex::new(()) }
    }

    fn load(&self, scope: &MemoryScope) -> Result<Current, MemoryError> {
        let raw = self.ports.read_memory(scope).map_err(MemoryError::ReadFailed)?;
        match decode_memory(&raw) {
            DecodedMemory::Usable { document, revision } => Ok(Current { document, revision }),
            DecodedMemory::Unreadable { revision } => Err(MemoryError::Unreadable { revision }),
        }
    }

    /// Loads the scope and refuses when it is no longer the revision the caller edited.
    fn load_expected(&self, scope: &MemoryScope, expected: &RevisionToken) -> Result<Current, MemoryError> {
        let current = self.load(scope)?;
        if current.revision != *expected {
            let projection = projection_of(scope, &current.document, current.revision);
            return Err(MemoryError::RevisionConflict { current: Box::new(projection) });
        }
        Ok(current)
    }

    /// Commits `next` unless it equals `current`, then reads the stored bytes back.
    fn commit(
        &self,
        scope: &MemoryScope,
        current: Current,
        next: MemoryDocument,
    ) -> Result<MemoryEditOutcome, MemoryError> {
        if next == current.document {
            return Ok(MemoryEditOutcome {
                projection: projection_of(scope, &current.document, current.revision),
                changed: false,
            });
        }
        let bytes = encode_memory(&next);
        let refused = match self.ports.commit_memory(scope, Some(&current.revision), &bytes) {
            Ok(()) => None,
            Err(MutationFailure::Definite { error: MemoryCommitError::RevisionConflict }) => {
                // The file changed after it was read; what is there now is what the caller sees.
                let now = self.load(scope)?;
                let projection = projection_of(scope, &now.document, now.revision);
                return Err(MemoryError::RevisionConflict { current: Box::new(projection) });
            }
            Err(MutationFailure::Definite { error: MemoryCommitError::Storage(failure) }) => {
                Some(MutationFailure::definite(failure))
            }
            Err(MutationFailure::Ambiguous { correlation_id, cause }) => {
                Some(MutationFailure::Ambiguous { correlation_id, cause })
            }
        };
        let Ok(stored) = self.ports.read_memory(scope) else {
            // It was written, and nobody can look whether it is there.
            let unseen = || MutationFailure::Ambiguous {
                correlation_id: String::from("memory"),
                cause: AmbiguousCause::DurabilityUnconfirmed,
            };
            return Err(MemoryError::WriteFailed(Some(refused.unwrap_or_else(unseen))));
        };
        if refused.is_some() || stored != RawReadOutcome::Bytes(bytes) {
            return Err(MemoryError::WriteFailed(refused));
        }
        let DecodedMemory::Usable { document, revision } = decode_memory(&stored) else {
            return Err(MemoryError::WriteFailed(None));
        };
        Ok(MemoryEditOutcome { projection: projection_of(scope, &document, revision), changed: true })
    }

    fn mint(now: UtcTimestamp) -> impl FnMut(&str, &dyn Fn(&MemoryEntryId) -> bool) -> MemoryEntryId {
        move |text, taken| {
            let seed = format!("{}\u{0}{text}", now.epoch_millis());
            let mut ordinal = 0usize;
            loop {
                let id = derived_id(&seed, ordinal);
                if !taken(&id) {
                    return id;
                }
                ordinal += 1;
            }
        }
    }

    /// The scope's projection, rebuilt from the stored file. Never writes.
    pub fn read(&self, scope: &MemoryScope) -> Result<MemoryProjection, MemoryError> {
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let current = self.load(scope)?;
        Ok(projection_of(scope, &current.document, current.revision))
    }

    /// The revision the scope is stored at now, readable or not, without decoding it: whoever keeps a
    /// copy of the memory compares it with the one the copy was made of.
    pub fn stored_revision(&self, scope: &MemoryScope) -> Result<RevisionToken, MemoryError> {
        self.ports.read_memory(scope).map(|raw| memory_revision(&raw)).map_err(MemoryError::ReadFailed)
    }

    /// What an engine that runs is to be told of `scope`, with the revision it was made of. A file that is no text tells
    /// nothing. `None` while nobody can look into it: that is no empty memory, so the engine keeps what it was told.
    pub fn carried(&self, scope: &MemoryScope) -> Option<(Vec<MemoryEntry>, RevisionToken)> {
        match self.read(scope) {
            Ok(memory) => Some((memory.confirmed, memory.revision)),
            Err(MemoryError::Unreadable { revision }) => Some((Vec::new(), revision)),
            Err(_) => None,
        }
    }

    /// Applies the user's edited projection text against the revision it was read at.
    pub fn edit(
        &self,
        scope: &MemoryScope,
        expected: &RevisionToken,
        text: &str,
    ) -> Result<MemoryEditOutcome, MemoryError> {
        let lines = projection_lines(text)?;
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let current = self.load_expected(scope, expected)?;
        let now = self.clock.now_utc();
        let next = apply_projection(&current.document, &lines, now, &mut Self::mint(now));
        self.commit(scope, current, next)
    }

    /// Records an agent-proposed candidate. It enters conversations only once confirmed.
    pub fn propose(&self, scope: &MemoryScope, text: &str) -> Result<MemoryEditOutcome, MemoryError> {
        let text = one_line(text);
        if text.is_empty() || text.len() > MAX_MEMORY_ENTRY_BYTES {
            return Err(MemoryError::InvalidInput);
        }
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let current = self.load(scope)?;
        if current.document.entries.len() >= MAX_MEMORY_ENTRIES {
            return Err(MemoryError::InvalidInput);
        }
        let now = self.clock.now_utc();
        let id = Self::mint(now)(&text, &|id| current.document.entries.iter().any(|entry| entry.id == *id));
        let mut next = current.document.clone();
        next.entries.push(MemoryEntry { id, text, confirmed: false, updated_at: now });
        self.commit(scope, current, next)
    }

    /// The user confirms a candidate.
    pub fn confirm(
        &self,
        scope: &MemoryScope,
        expected: &RevisionToken,
        id: &MemoryEntryId,
    ) -> Result<MemoryEditOutcome, MemoryError> {
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let current = self.load_expected(scope, expected)?;
        let mut next = current.document.clone();
        let entry = next.entries.iter_mut().find(|entry| entry.id == *id).ok_or(MemoryError::NotFound)?;
        if entry.confirmed {
            return Err(MemoryError::NotACandidate);
        }
        entry.confirmed = true;
        entry.updated_at = self.clock.now_utc();
        self.commit(scope, current, next)
    }

    /// Deletes the named entries, only on the user's explicit request (ADR-025#workspace). Deleting the
    /// last entry leaves an empty file, not a stale one.
    pub fn delete(
        &self,
        scope: &MemoryScope,
        expected: &RevisionToken,
        ids: &[MemoryEntryId],
    ) -> Result<MemoryEditOutcome, MemoryError> {
        if ids.is_empty() {
            return Err(MemoryError::InvalidInput);
        }
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let current = self.load_expected(scope, expected)?;
        if !ids.iter().all(|id| current.document.entries.iter().any(|entry| entry.id == *id)) {
            return Err(MemoryError::NotFound);
        }
        let next = MemoryDocument {
            entries: current.document.entries.iter().filter(|entry| !ids.contains(&entry.id)).cloned().collect(),
        };
        self.commit(scope, current, next)
    }

    /// What the next conversation in `project` carries, from the files as stored now. An
    /// unreadable scope is skipped and named in `unavailable`; it never blocks the conversation.
    pub fn injection(&self, project: Option<&ProjectId>, settings: &MemorySettings) -> MemoryInjection {
        if !settings.inject {
            return MemoryInjection::default();
        }
        let _queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let mut unavailable = Vec::new();
        let mut document_of = |scope: MemoryScope| match self.load(&scope) {
            Ok(current) => current.document,
            Err(_) => {
                unavailable.push(scope);
                MemoryDocument::default()
            }
        };
        let private = document_of(MemoryScope::UserPrivate);
        let project_document = project.map(|id| (id, document_of(MemoryScope::Project(id.clone()))));
        let mut injection =
            build_injection(project_document.as_ref().map(|(id, document)| (*id, document)), &private, settings);
        injection.unavailable = unavailable;
        injection
    }

    /// Applies `request` to `scope`, returning `(saved_text, projection)`.
    pub fn apply(
        &self,
        scope: &MemoryScope,
        request: MemoryRequest,
    ) -> (Option<String>, Result<MemoryProjection, MemoryError>) {
        match request {
            MemoryRequest::Read => (None, self.read(scope)),
            MemoryRequest::Edit { expected, text } => {
                let result = self.edit(scope, &expected, &text).map(|outcome| outcome.projection);
                (Some(text), result)
            }
            MemoryRequest::Confirm { expected, id } => {
                (None, self.confirm(scope, &expected, &id).map(|outcome| outcome.projection))
            }
            MemoryRequest::Dismiss { expected, id } => {
                (None, self.delete(scope, &expected, &[id]).map(|outcome| outcome.projection))
            }
        }
    }
}

#[cfg(test)]
mod tests;
