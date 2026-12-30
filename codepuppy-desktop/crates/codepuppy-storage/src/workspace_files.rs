//! THE single executor for workspace file commits (plain save, explicit overwrite, Git restore, and removal)
//! and crash recovery (I-45, ADR-060).
//!
//! All decision rules live in `codepuppy_workspace::commit`. Pending commit records live ONLY in
//! `<data root>/state/file-commits.json` (never in the user's folder) and are made durable before
//! any temporary file is created in the project directory. Records that cannot be read are not none: they stay,
//! what is recorded meanwhile lies beside them, and they are followed once they can be read.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, RevisionToken, Sha256Hasher};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure, Unread};
use codepuppy_workspace::{
    COMMIT_ASIDE_PREFIX, COMMIT_PART_PREFIX, COMMIT_STAGE_PREFIX, COMMIT_WINBAK_PREFIX, Closes, CommitJournal,
    CommitKind, CommitOps, CommitOutcome, CommitRecord, CommitSlot, CommitSource, ExchangeResult, ExpectedTarget,
    FileCommitRequest, FileFailure, FileReplacePort, FileVersion, FolderFilesPort, HardLinkResult, KeptAs, KeptBeside,
    KeptVersion, MoveAsideResult, ObjectIdentity, ObjectKind, PlaceholderResult, RecoveryVerdict, TargetMatch,
    TargetState, TreeLimits, TreeRow, UnknownCommit, UnprovenWindow, commit_target, is_protected_path, recover_commit,
    remove_target,
};

use crate::domain_stores::DocumentFile;
use crate::io::{WriteHardening, classify};
use crate::kept::{Numbered, WholeDocument};

/// Durable journal of in-flight workspace file commits, stored beside `unsaved-files.json` in `state/`.
const FILE_COMMITS_FILE: &str = "file-commits.json";
const MAX_SYMLINK_HOPS: usize = 40;
const HASH_CHUNK_BYTES: usize = 256 * 1024;
/// Above 64 MiB Git uses a metadata stamp until [`commit_target`] explicitly requests a streaming digest.
const GIT_FAST_STAMP_THRESHOLD: u64 = 64 * 1024 * 1024;
const UNCERTAIN_EXCHANGE_MARKER: &str = "file-commit-uncertain";

/// Gives the second file the permissions of the first, and refuses when nobody may write that one.
pub type KeepPermissions = fn(&Path, &Path) -> io::Result<()>;

struct RecordBook {
    /// Counted on from the time of the start, so that no record that cannot be read now has the name of a later one.
    next_id: u64,
    in_flight: HashSet<String>,
    active_targets: HashSet<(CanonicalDirectory, String)>,
    /// Where this run records what it does while nobody can say which files the journal has.
    apart: Option<Numbered>,
}

impl Default for RecordBook {
    fn default() -> Self {
        let started = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let next_id = u64::try_from(started).unwrap_or_default();
        Self { next_id, in_flight: HashSet::new(), active_targets: HashSet::new(), apart: None }
    }
}

type SharedRecordBook = (Arc<Mutex<RecordBook>>, Arc<Condvar>);

static RECORD_BOOKS: LazyLock<Mutex<HashMap<PathBuf, SharedRecordBook>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn shared_record_book(record_file: &Path) -> SharedRecordBook {
    let mut map = RECORD_BOOKS.lock().unwrap_or_else(PoisonError::into_inner);
    map.entry(record_file.to_path_buf())
        .or_insert_with(|| (Arc::new(Mutex::new(RecordBook::default())), Arc::new(Condvar::new())))
        .clone()
}

/// Sole executor for [`commit_target`], [`remove_target`] and [`recover_commit`]. Clones share the single data-root
/// journal lock.
#[derive(Clone)]
pub struct WorkspaceFileStore {
    journal: WholeDocument,
    book: Arc<Mutex<RecordBook>>,
    book_ready: Arc<Condvar>,
    hardening: Arc<dyn WriteHardening>,
    keep_permissions: KeepPermissions,
}

impl std::fmt::Debug for WorkspaceFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceFileStore").field("record_file", &self.record_file()).finish_non_exhaustive()
    }
}

struct ActiveTargetGuard {
    book: Arc<Mutex<RecordBook>>,
    book_ready: Arc<Condvar>,
    target: (CanonicalDirectory, String),
    record_id: Option<String>,
}

impl Drop for ActiveTargetGuard {
    fn drop(&mut self) {
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        book.active_targets.remove(&self.target);
        if let Some(id) = self.record_id.take() {
            book.in_flight.remove(&id);
        }
        drop(book);
        self.book_ready.notify_all();
    }
}

/// What the journal says now.
struct Recorded {
    /// The records that can be read, each once and as it was written last.
    records: Vec<CommitRecord>,
    /// What cannot be; `None` when nobody can say which files the journal has. Then the records are those of the file
    /// [apart](RecordBook::apart), and that is written.
    unread: Option<Unread>,
    /// Why something could not be read that another look may read.
    closed: Option<StorageFailure>,
}

enum RecoverAttempt {
    Done(RecoveryVerdict),
    Unreachable,
    Invalid,
}

/// Whether `path` is a separate filesystem mountpoint according to `files.object_facts` (`volume != parent.volume`).
/// Returns `None` when the platform adapter does not supply volume identities.
fn is_mountpoint(path: &Path, files: &dyn FolderFilesPort) -> Option<bool> {
    let parent = path.parent()?;
    let a = files.object_facts(path)?.identity?;
    let b = files.object_facts(parent)?.identity?;
    Some(a.volume != b.volume)
}

impl WorkspaceFileStore {
    /// Production constructor storing commit records at `<data root>/state/file-commits.json`.
    pub fn new(
        layout: &ResolvedDataLayout,
        hardening: Arc<dyn WriteHardening>,
        keep_permissions: KeepPermissions,
    ) -> Self {
        Self::in_record_file(layout.path(LayoutKey::State).join(FILE_COMMITS_FILE), hardening, keep_permissions)
    }

    /// Explicit record-file constructor for isolated tests and integration harnesses.
    pub fn in_record_file(
        record_file: PathBuf,
        hardening: Arc<dyn WriteHardening>,
        keep_permissions: KeepPermissions,
    ) -> Self {
        let (book, book_ready) = shared_record_book(&record_file);
        let journal = DocumentFile::new(&record_file, Arc::clone(&hardening)).with_places();
        Self { journal, book, book_ready, hardening, keep_permissions }
    }

    fn acquire_target(
        &self,
        root: &CanonicalDirectory,
        place: &str,
        record_id: Option<String>,
        wait: bool,
    ) -> Option<ActiveTargetGuard> {
        let key = (root.clone(), place.to_owned());
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let busy =
                book.active_targets.contains(&key) || record_id.as_ref().is_some_and(|id| book.in_flight.contains(id));
            if !busy {
                book.active_targets.insert(key.clone());
                if let Some(id) = &record_id {
                    book.in_flight.insert(id.clone());
                }
                return Some(ActiveTargetGuard {
                    book: Arc::clone(&self.book),
                    book_ready: Arc::clone(&self.book_ready),
                    target: key,
                    record_id,
                });
            }
            if !wait {
                return None;
            }
            book = self.book_ready.wait(book).unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub fn record_file(&self) -> &Path {
        self.journal.path()
    }

    /// Whether a commit was recorded that did not end, as far as anyone can tell.
    pub(crate) fn has_records(&self) -> bool {
        self.journal.is_there()
    }

    fn recorded(&self) -> Recorded {
        self.read_journal(&mut self.book.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn read_journal(&self, book: &mut RecordBook) -> Recorded {
        let open = |bytes: &[u8]| CommitJournal::decode(bytes).ok_or(StorageFailure::Unreadable);
        let mut found = self.journal.look(None, open);
        if found.unread.is_none() {
            found = self.journal.look(None, open);
        }
        let mut journals: Vec<_> = found.documents.into_iter().map(|(_, journal)| journal).collect();
        if let Some(apart) = book.apart.take_if(|_| found.unread.is_none()) {
            let read = self.journal.read_apart(&apart).and_then(|read| match read {
                RawReadOutcome::Missing => Ok(None),
                RawReadOutcome::Bytes(bytes) => open(&bytes).map(Some),
            });
            // One that cannot be read is never written over: the next one gets another name.
            if let Ok(journal) = read {
                journals.extend(journal);
                book.apart = Some(apart);
            }
        }
        let mut known = HashSet::new();
        let records = journals.into_iter().flat_map(|journal| journal.records);
        let records = records.filter(|record| known.insert(record.id.clone())).collect();
        Recorded { records, unread: found.unread, closed: found.closed }
    }

    /// Records `record`, in the place of the one that has its id. `recorded` is what the journal said right before.
    ///
    /// No commit is refused because of what cannot be read or listed: then it is recorded in a file of its own, and
    /// the one that was written last is right.
    fn put_record(&self, book: &mut RecordBook, recorded: Recorded, record: CommitRecord) -> Result<(), FileFailure> {
        let Recorded { mut records, unread, .. } = recorded;
        records.retain(|there| there.id != record.id);
        records.push(record);
        if unread.is_some_and(|unread| self.persist_journal(records.clone(), &unread).is_ok()) {
            return Ok(());
        }
        let bytes = CommitJournal::new(records).encode();
        let written = self.journal.commit_apart(book.apart.take(), &bytes);
        book.apart = Some(written.map_err(failure_of)?);
        Ok(())
    }

    /// Makes `records` all there are beside what is `unread`.
    fn persist_journal(&self, records: Vec<CommitRecord>, unread: &Unread) -> Result<(), FileFailure> {
        let written = if records.is_empty() {
            self.journal.remove_read(unread)
        } else {
            self.journal.commit(unread, &CommitJournal::new(records).encode())
        };
        written.map_err(failure_of)
    }

    /// Allocates unique bare `.codepuppy-stage-*` / `.codepuppy-aside-*` names not present in `parent`,
    /// writes the durable record into the data root FIRST, and registers the id on `guard`.
    #[allow(clippy::too_many_arguments)]
    fn begin_record(
        &self,
        guard: &mut ActiveTargetGuard,
        parent: &Path,
        root: &CanonicalDirectory,
        place: &str,
        kind: CommitKind,
        expected: &ExpectedTarget,
        desired: Option<RevisionToken>,
        files: &dyn FolderFilesPort,
    ) -> Result<CommitRecord, FileFailure> {
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        let recorded = self.read_journal(&mut book);
        let existing_ids: HashSet<String> = recorded.records.iter().map(|r| r.id.clone()).collect();
        let mut chosen = None;
        for _ in 0..64 {
            book.next_id = book.next_id.wrapping_add(1);
            let id = format!("{:x}", book.next_id);
            if existing_ids.contains(&id) || book.in_flight.contains(&id) {
                continue;
            }
            let staged_name = format!("{COMMIT_STAGE_PREFIX}{id}");
            let aside_name = format!("{COMMIT_ASIDE_PREFIX}{id}");
            if fs::symlink_metadata(parent.join(&staged_name)).is_ok()
                || fs::symlink_metadata(parent.join(&aside_name)).is_ok()
            {
                continue;
            }
            chosen = Some((id, staged_name, aside_name));
            break;
        }
        let Some((id, staged_name, aside_name)) = chosen else {
            return Err(FileFailure::Device);
        };
        let record = CommitRecord {
            id: id.clone(),
            root: root.clone(),
            path: place.to_owned(),
            kind,
            staged_name,
            aside_name,
            expected: expected.clone(),
            desired,
            was_mountpoint: is_mountpoint(Path::new(root.as_str()), files) == Some(true),
            over: None,
        };
        self.put_record(&mut book, recorded, record.clone())?;
        book.in_flight.insert(id.clone());
        guard.record_id = Some(id);
        Ok(record)
    }

    /// Makes the record that has the id of `record` this one.
    fn change_record(&self, record: CommitRecord) -> Result<(), FileFailure> {
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        let recorded = self.read_journal(&mut book);
        self.put_record(&mut book, recorded, record)
    }

    /// What was recorded ended as `verdict` says. As long as a copy of it stays, so does what says where it belongs.
    fn end_record(&self, record: CommitRecord, verdict: RecoveryVerdict) {
        let as_what = match verdict {
            RecoveryVerdict::ConflictKept => KeptAs::Conflict,
            RecoveryVerdict::AppliedKept => KeptAs::StillOpen,
            _ => return self.remove_record(&record.id),
        };
        if record.over.is_none() {
            // As long as that is not written, the next look says the same.
            let _ = self.change_record(CommitRecord { over: Some(as_what), ..record });
        }
    }

    fn remove_record(&self, id: &str) {
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        let Recorded { mut records, unread, .. } = self.read_journal(&mut book);
        let before = records.len();
        records.retain(|r| r.id != id);
        if records.len() == before {
            return;
        }
        // One that stays is followed once more, and finds nothing left to do.
        match (unread, &book.apart) {
            (Some(unread), _) => drop(self.persist_journal(records, &unread)),
            (None, Some(apart)) if records.is_empty() => drop(self.journal.remove_apart(apart)),
            (None, apart) => drop(self.journal.commit_apart(apart.clone(), &CommitJournal::new(records).encode())),
        }
    }

    /// Executes one commit through [`commit_target`] and also returns the real path holding the
    /// displaced original (or target) whenever the outcome is [`CommitOutcome::Unknown`].
    pub(crate) fn commit_file_with_location(
        &self,
        request: &mut FileCommitRequest<'_>,
        files: &dyn FolderFilesPort,
    ) -> (CommitOutcome, Option<PathBuf>) {
        let FileCommitRequest { root, place, kind, expected, source } = request;
        self.change_file(root, place, *kind, expected, Some(source), files)
    }

    /// Removes the file `place` of `root` itself, never what a link of that name leads to, through [`remove_target`].
    pub(crate) fn remove_file_with_location(
        &self,
        root: &CanonicalDirectory,
        place: &str,
        expected: &ExpectedTarget,
        files: &dyn FolderFilesPort,
    ) -> (CommitOutcome, Option<PathBuf>) {
        self.change_file(root, place, CommitKind::GitRestore, expected, None, files)
    }

    /// Gives the file what `source` says; without one it is to go.
    fn change_file(
        &self,
        root: &CanonicalDirectory,
        place: &str,
        kind: CommitKind,
        expected: &ExpectedTarget,
        source: Option<&mut CommitSource<'_>>,
        files: &dyn FolderFilesPort,
    ) -> (CommitOutcome, Option<PathBuf>) {
        let (target, resolved_rel) = match resolve_commit_target(root, place, kind) {
            Ok(resolved) => resolved,
            Err(failure) => return (CommitOutcome::Failed(failure), None),
        };
        let Some(parent) = target.parent().map(Path::to_path_buf) else {
            return (CommitOutcome::Failed(FileFailure::NotAFile), None);
        };

        // Serialize per-file commits and recovery: a save to the same file waits for in-flight recovery,
        // while pending records for unrelated or unreachable folders never block this file.
        let Some(mut target_guard) = self.acquire_target(root, &resolved_rel, None, true) else {
            return (
                CommitOutcome::Unknown(UnknownCommit::RollbackUnconfirmed { original_slot: CommitSlot::Target }),
                Some(target),
            );
        };

        let pending_for_file: Vec<CommitRecord> = self
            .recorded()
            .records
            .into_iter()
            .filter(|rec| rec.root == *root && (rec.path == place || rec.path == resolved_rel))
            .collect();
        for rec in pending_for_file {
            match self.recover_one(&rec, files, &|_| false) {
                RecoverAttempt::Unreachable | RecoverAttempt::Done(RecoveryVerdict::LeftUncertain) => {
                    let (slot, location) = existing_record_location(&parent, &target, &rec);
                    return (
                        CommitOutcome::Unknown(UnknownCommit::RollbackUnconfirmed { original_slot: slot }),
                        Some(location),
                    );
                }
                RecoverAttempt::Invalid => self.remove_record(&rec.id),
                RecoverAttempt::Done(verdict) => self.end_record(rec, verdict),
            }
        }

        if !parent.exists() {
            if !matches!(expected, ExpectedTarget::Absent) {
                return (CommitOutcome::Changed { match_kind: TargetMatch::Absent, unproven: Vec::new() }, None);
            }
            if let Err(error) = fs::create_dir_all(&parent) {
                return (CommitOutcome::Failed(FileFailure::from(classify(&error))), None);
            }
        }

        let initial_desired = match &source {
            Some(CommitSource::Bytes { bytes, .. }) => Some(RevisionToken::of_bytes(bytes)),
            Some(CommitSource::WriteToPath(_)) | None => None,
        };
        // Durable record in data root BEFORE any temporary file appears in the user's folder (B).
        let record = match self.begin_record(
            &mut target_guard,
            &parent,
            root,
            &resolved_rel,
            kind,
            expected,
            initial_desired.clone(),
            files,
        ) {
            Ok(started) => started,
            Err(failure) => return (CommitOutcome::Failed(failure), None),
        };

        let paths = CommitPaths::of(&record, &parent, target.clone());
        // What Git brings back replaces what the user no longer wants, often in hundreds of files at once.
        let asks_who_writes = kind == CommitKind::Save;
        let ops = SlotIo { hardening: self.hardening.as_ref(), paths: &paths, kind, files, asks_who_writes };
        let Some(source) = source else {
            return self.ended(remove_target(&ops, expected), &paths, &record);
        };

        // Create and fill the exclusive staged file. It has its name once it is whole.
        let stage_res: Result<RevisionToken, FileFailure> = (|| {
            let mut staged_file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&paths.part)
                .map_err(|err| FileFailure::from(classify(&err)))?;
            let desired = match source {
                CommitSource::Bytes { bytes, .. } => {
                    if kind == CommitKind::Save && fs::symlink_metadata(&paths.target).is_ok() {
                        (self.keep_permissions)(&paths.target, &paths.part)
                            .map_err(|err| FileFailure::from(classify(&err)))?;
                        files.copy_attributes(&paths.target, &paths.part);
                    }
                    staged_file.write_all(bytes).map_err(|err| FileFailure::from(classify(&err)))?;
                    staged_file.sync_all().map_err(|err| FileFailure::from(classify(&err)))?;
                    drop(staged_file);
                    initial_desired.unwrap_or_else(|| RevisionToken::of_bytes(bytes))
                }
                CommitSource::WriteToPath(writer) => {
                    drop(staged_file);
                    writer(&paths.part)?;
                    File::open(&paths.part)
                        .and_then(|f| f.sync_all())
                        .map_err(|err| FileFailure::from(classify(&err)))?;
                    let digest = hash_file_streaming(&paths.part)?;
                    self.change_record(CommitRecord { desired: Some(digest.clone()), ..record.clone() })?;
                    digest
                }
            };
            fs::rename(&paths.part, &paths.staged).map_err(|err| FileFailure::from(classify(&err)))?;
            Ok(desired)
        })();

        let desired = match stage_res {
            Ok(desired) => desired,
            Err(failure) => {
                let _ = fs::remove_file(&paths.part);
                self.remove_record(&record.id);
                return (CommitOutcome::Failed(failure), None);
            }
        };

        let staged_id = files
            .identity_moves_with_object()
            .then(|| files.object_facts(&paths.staged).and_then(|facts| facts.identity))
            .flatten();

        let outcome = commit_target(&ops, expected, &desired, staged_id);
        self.ended(outcome, &paths, &CommitRecord { desired: Some(desired), ..record })
    }

    /// What was recorded ended with `outcome`. While nobody knows how the record stays, and this says where the file is.
    /// It stays with a version beside the file that is not this program's too, and this says where that is.
    fn ended(
        &self,
        outcome: CommitOutcome,
        paths: &CommitPaths,
        record: &CommitRecord,
    ) -> (CommitOutcome, Option<PathBuf>) {
        let copy =
            || [&paths.staged, &paths.aside].into_iter().find(|copy| fs::symlink_metadata(copy).is_ok()).cloned();
        let kept = |is_in| if is_in { RecoveryVerdict::AppliedKept } else { RecoveryVerdict::ConflictKept };
        let place = match &outcome {
            CommitOutcome::Unknown(unknown) => {
                if *unknown == UnknownCommit::DurabilityUnconfirmed && copy().is_some() {
                    // The file is as it was to be. What lies beside it is no reason to take that back later.
                    let is_in = record.desired.is_some() && hash_file_streaming(&paths.target).ok() == record.desired;
                    self.end_record(record.clone(), kept(is_in));
                }
                Some(resolve_unknown_location(paths, &record.staged_name, *unknown))
            }
            CommitOutcome::Changed { unproven, .. } | CommitOutcome::Saved { unproven, .. }
                if unproven.contains(&UnprovenWindow::DisplacedVersionKept) =>
            {
                self.end_record(record.clone(), kept(matches!(outcome, CommitOutcome::Saved { .. })));
                copy()
            }
            _ => {
                self.remove_record(&record.id);
                None
            }
        };
        (outcome, place)
    }

    fn recover_one(&self, record: &CommitRecord, files: &dyn FolderFilesPort, closes: Closes<'_>) -> RecoverAttempt {
        if !record.is_well_formed() || is_protected_path(&record.root, &record.path, closes) {
            return RecoverAttempt::Invalid;
        }
        if record.was_mountpoint && is_mountpoint(Path::new(record.root.as_str()), files) == Some(false) {
            return RecoverAttempt::Unreachable;
        }
        let (target, resolved_rel) = match resolve_commit_target(&record.root, &record.path, record.kind) {
            Ok(resolved) => resolved,
            Err(FileFailure::Outside) => return RecoverAttempt::Invalid,
            Err(_) => return RecoverAttempt::Unreachable,
        };
        if is_protected_path(&record.root, &resolved_rel, closes) {
            return RecoverAttempt::Invalid;
        }
        let Some(parent) = target.parent().map(Path::to_path_buf) else {
            return RecoverAttempt::Invalid;
        };
        match fs::symlink_metadata(&parent) {
            Ok(meta) if meta.is_dir() => {}
            _ => return RecoverAttempt::Unreachable,
        }
        let paths = CommitPaths::of(record, &parent, target);
        for temp in [&paths.staged, &paths.aside] {
            match fs::symlink_metadata(temp) {
                Ok(meta) if meta.file_type().is_symlink() => return RecoverAttempt::Invalid,
                Ok(_) => {}
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(_) => return RecoverAttempt::Unreachable,
            }
        }
        // What Windows moved away is one of the two copies: the one that was staged has its own place, or left it.
        let winbak = parent.join(format!("{COMMIT_WINBAK_PREFIX}{}", record.staged_name));
        if fs::symlink_metadata(&winbak).is_ok_and(|m| m.is_file()) {
            let free = [&paths.staged, &paths.aside].into_iter().find(|copy| fs::symlink_metadata(copy).is_err());
            if free.is_none_or(|free| fs::rename(&winbak, free).is_err()) {
                return RecoverAttempt::Unreachable;
            }
        }
        let (hardening, kind) = (self.hardening.as_ref(), record.kind);
        let ops = SlotIo { hardening, paths: &paths, kind, files, asks_who_writes: true };
        let Some(verdict) = recover_commit(&ops, record) else {
            return RecoverAttempt::Invalid;
        };
        // Half a copy of its own.
        let _ = fs::remove_file(&paths.part);
        RecoverAttempt::Done(verdict)
    }

    fn recover_matching(
        &self,
        only_root: Option<&CanonicalDirectory>,
        files: &dyn FolderFilesPort,
        closes: Closes<'_>,
        wait: bool,
    ) -> Vec<RecoveryVerdict> {
        let Recorded { records: mut candidates, closed, .. } = self.recorded();
        candidates.retain(|rec| only_root.is_none_or(|root| rec.root == *root));
        // What they say of a file is not known, so nothing is certain of any.
        let mut verdicts: Vec<_> = closed.map(|_| RecoveryVerdict::LeftUncertain).into_iter().collect();
        for record in candidates {
            let Some(_guard) = self.acquire_target(&record.root, &record.path, Some(record.id.clone()), wait) else {
                continue;
            };
            // Another thread we waited on may have already completed and removed this record.
            if !self.recorded().records.iter().any(|r| r.id == record.id) {
                continue;
            }
            match self.recover_one(&record, files, closes) {
                RecoverAttempt::Invalid => self.remove_record(&record.id),
                RecoverAttempt::Unreachable | RecoverAttempt::Done(RecoveryVerdict::LeftUncertain) => {
                    verdicts.push(RecoveryVerdict::LeftUncertain);
                }
                RecoverAttempt::Done(verdict) => {
                    self.end_record(record, verdict);
                    verdicts.push(verdict);
                }
            }
        }
        verdicts
    }
}

/// Why a file could not be changed, as the stores say it of their own files.
pub(crate) const fn stored_failure(failure: FileFailure) -> StorageFailure {
    match failure {
        FileFailure::NoPermission => StorageFailure::PermissionDenied,
        FileFailure::NotAFile => StorageFailure::NotAFile,
        FileFailure::Outside => StorageFailure::OutsideDataRoot,
        FileFailure::Full => StorageFailure::StorageFull,
        FileFailure::Missing | FileFailure::Device | FileFailure::Changed => StorageFailure::Other,
    }
}

fn failure_of(failure: MutationFailure<StorageFailure>) -> FileFailure {
    match failure {
        MutationFailure::Definite { error } => FileFailure::from(error),
        MutationFailure::Ambiguous { .. } => FileFailure::Device,
    }
}

/// Maps platform exchange errors that mean "volume/OS does not support atomic swap" (including raw
/// POSIX errnos `EINVAL`, `ENOTSUP`, `EOPNOTSUPP`, `ENOSYS` across macOS and Linux) to fallback.
fn is_exchange_unsupported(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput)
        || matches!(error.raw_os_error(), Some(22 | 38 | 45 | 78 | 95 | 102))
}

fn run_exchange(hardening: &dyn WriteHardening, staged: &Path, target: &Path) -> ExchangeResult {
    match hardening.exchange(staged, target) {
        Ok(()) => ExchangeResult::Swapped,
        Err(error) if error.kind() == ErrorKind::NotFound => ExchangeResult::TargetMissing,
        Err(error) if is_exchange_unsupported(&error) => ExchangeResult::Unsupported,
        Err(error) if error.to_string().contains(UNCERTAIN_EXCHANGE_MARKER) => ExchangeResult::Unknown,
        Err(error) => ExchangeResult::Failed(FileFailure::from(classify(&error))),
    }
}

fn existing_record_location(parent: &Path, target: &Path, rec: &CommitRecord) -> (CommitSlot, PathBuf) {
    let aside = parent.join(&rec.aside_name);
    if fs::symlink_metadata(&aside).is_ok() {
        return (CommitSlot::Aside, aside);
    }
    let winbak = parent.join(format!("{COMMIT_WINBAK_PREFIX}{}", rec.staged_name));
    if fs::symlink_metadata(&winbak).is_ok() {
        return (CommitSlot::Staged, winbak);
    }
    let staged = parent.join(&rec.staged_name);
    if fs::symlink_metadata(&staged).is_ok() {
        return (CommitSlot::Staged, staged);
    }
    (CommitSlot::Target, target.to_path_buf())
}

fn resolve_unknown_location(paths: &CommitPaths, staged_name: &str, unknown: UnknownCommit) -> PathBuf {
    let winbak = paths.parent.join(format!("{COMMIT_WINBAK_PREFIX}{staged_name}"));
    if matches!(unknown, UnknownCommit::ExchangeUncertain { .. }) && fs::symlink_metadata(&winbak).is_ok() {
        return winbak;
    }
    let preferred = paths.slot(unknown.original_slot());
    if fs::symlink_metadata(preferred).is_ok() {
        return preferred.to_path_buf();
    }
    for candidate in [&paths.aside, &winbak, &paths.staged, &paths.target] {
        if fs::symlink_metadata(candidate).is_ok() {
            return candidate.clone();
        }
    }
    preferred.to_path_buf()
}

struct SlotIo<'a> {
    hardening: &'a dyn WriteHardening,
    paths: &'a CommitPaths,
    kind: CommitKind,
    files: &'a dyn FolderFilesPort,
    asks_who_writes: bool,
}

impl CommitOps for SlotIo<'_> {
    fn inspect(&self, slot: CommitSlot, force_digest: bool) -> Result<TargetState, FileFailure> {
        inspect_slot(self.paths.slot(slot), &self.paths.target, self.kind, force_digest, self.files)
    }
    fn exchange(&self) -> ExchangeResult {
        run_exchange(self.hardening, &self.paths.staged, &self.paths.target)
    }
    fn move_target_to_aside(&self) -> MoveAsideResult {
        move_target_to_aside(&self.paths.target, &self.paths.aside)
    }
    fn hard_link_staged(&self) -> HardLinkResult {
        hard_link(&self.paths.staged, &self.paths.target)
    }
    fn hard_link_aside(&self) -> HardLinkResult {
        hard_link(&self.paths.aside, &self.paths.target)
    }
    fn create_empty_placeholder(&self) -> PlaceholderResult {
        create_empty_placeholder(&self.paths.target, self.files)
    }
    fn rename_to_target(&self, from: CommitSlot) -> Result<(), FileFailure> {
        fs::rename(self.paths.slot(from), &self.paths.target).map_err(|err| FileFailure::from(classify(&err)))
    }
    fn remove(&self, slot: CommitSlot) {
        let _ = fs::remove_file(self.paths.slot(slot));
    }
    fn is_open_to_write(&self, slot: CommitSlot) -> bool {
        self.asks_who_writes && self.files.is_open_to_write(self.paths.slot(slot))
    }
    fn sync_directory(&self) -> Result<(), FileFailure> {
        self.hardening.sync_directory(&self.paths.parent).map_err(|err| FileFailure::from(classify(&err)))
    }
}

struct CommitPaths {
    parent: PathBuf,
    target: PathBuf,
    /// The staged copy while it is being written.
    part: PathBuf,
    staged: PathBuf,
    aside: PathBuf,
}

impl CommitPaths {
    fn of(record: &CommitRecord, parent: &Path, target: PathBuf) -> Self {
        Self {
            parent: parent.to_path_buf(),
            target,
            part: parent.join(format!("{COMMIT_PART_PREFIX}{}", record.staged_name)),
            staged: parent.join(&record.staged_name),
            aside: parent.join(&record.aside_name),
        }
    }

    fn slot(&self, slot: CommitSlot) -> &Path {
        match slot {
            CommitSlot::Target => &self.target,
            CommitSlot::Staged => &self.staged,
            CommitSlot::Aside => &self.aside,
        }
    }
}

fn move_target_to_aside(target: &Path, aside: &Path) -> MoveAsideResult {
    if fs::symlink_metadata(aside).is_ok() {
        return MoveAsideResult::Failed(FileFailure::Device);
    }
    #[cfg(test)]
    crate::test_support::around_the_move(target, false);
    let moved = fs::rename(target, aside);
    #[cfg(test)]
    crate::test_support::around_the_move(target, true);
    match moved {
        Ok(()) => MoveAsideResult::Moved,
        Err(error) if error.kind() == ErrorKind::NotFound => MoveAsideResult::TargetMissing,
        Err(error) => MoveAsideResult::Failed(FileFailure::from(classify(&error))),
    }
}

fn hard_link(file: &Path, target: &Path) -> HardLinkResult {
    match fs::hard_link(file, target) {
        Ok(()) => HardLinkResult::Linked,
        Err(err) if err.kind() == ErrorKind::AlreadyExists => HardLinkResult::AlreadyExists,
        Err(err)
            if matches!(err.kind(), ErrorKind::Unsupported | ErrorKind::InvalidInput | ErrorKind::PermissionDenied) =>
        {
            HardLinkResult::Unsupported
        }
        Err(err) => HardLinkResult::Failed(FileFailure::from(classify(&err))),
    }
}

fn create_empty_placeholder(target: &Path, files: &dyn FolderFilesPort) -> PlaceholderResult {
    if let Some(res) = files.create_exclusive(target) {
        return match res {
            Ok(id) => PlaceholderResult::Created(id),
            Err(FileFailure::Changed) => PlaceholderResult::AlreadyExists,
            Err(err) => PlaceholderResult::Failed(err),
        };
    }
    match OpenOptions::new().write(true).create_new(true).open(target) {
        Ok(_) => PlaceholderResult::Created(files.object_facts(target).and_then(|f| f.identity)),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => PlaceholderResult::AlreadyExists,
        Err(err) => PlaceholderResult::Failed(FileFailure::from(classify(&err))),
    }
}

fn inspect_slot(
    path: &Path,
    target_place: &Path,
    kind: CommitKind,
    force_digest: bool,
    files: &dyn FolderFilesPort,
) -> Result<TargetState, FileFailure> {
    let failed = |error: io::Error| FileFailure::from(classify(&error));
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(TargetState::Absent),
        Err(error) => return Err(failed(error)),
    };
    if meta.file_type().is_symlink() {
        let version = if kind == CommitKind::GitRestore {
            let target = fs::read_link(path).map_err(failed)?;
            let says = target.into_os_string().into_encoded_bytes();
            Some(FileVersion::Digest(RevisionToken::of_bytes(&[b"a link to ", &*says].concat())))
        } else {
            None
        };
        return Ok(TargetState::OtherObject { kind: ObjectKind::Symlink, version });
    }
    if meta.is_dir() {
        let version =
            (kind == CommitKind::GitRestore).then(|| FileVersion::Digest(RevisionToken::of_bytes(b"a folder")));
        return Ok(TargetState::OtherObject { kind: ObjectKind::Directory, version });
    }
    if !meta.is_file() {
        return Ok(TargetState::OtherObject { kind: ObjectKind::Other, version: None });
    }
    let identity: Option<ObjectIdentity> = files.object_facts(path).and_then(|facts| facts.identity);
    let stamp = (kind == CommitKind::GitRestore).then(|| files.git_stamp(path, target_place)).flatten();
    if !force_digest && kind == CommitKind::GitRestore && meta.len() > GIT_FAST_STAMP_THRESHOLD && stamp.is_some() {
        return Ok(TargetState::RegularFile { identity, bytes: meta.len(), digest: None, stamp });
    }
    let digest = Some(hash_file_streaming(path)?);
    Ok(TargetState::RegularFile { identity, bytes: meta.len(), digest, stamp })
}

fn hash_file_streaming(path: &Path) -> Result<RevisionToken, FileFailure> {
    let failed = |error: io::Error| FileFailure::from(classify(&error));
    let mut file = File::open(path).map_err(failed)?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = vec![0u8; HASH_CHUNK_BYTES];
    loop {
        match file.read(&mut buf) {
            Ok(0) => return Ok(RevisionToken::from_digest(hasher.finalize())),
            Ok(read) => hasher.update(&buf[..read]),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(failed(error)),
        }
    }
}

/// Resolves `place` inside `root`, returning `(real_target_path, relative_path_inside_root)`.
/// - `CommitKind::Save`: follows interior symlinks (including dangling ones) so symlinks stay symlinks
///   and their target receives the text; refuses escaping symlinks and `.git`.
/// - `CommitKind::GitRestore`: follows directory symlinks inside root only, keeping a leaf symlink as
///   a tracked entry; refuses escaping symlinks and `.git`.
fn resolve_commit_target(
    root: &CanonicalDirectory,
    place: &str,
    kind: CommitKind,
) -> Result<(PathBuf, String), FileFailure> {
    let rel = Path::new(place);
    if place.is_empty() || rel.is_absolute() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(FileFailure::Outside);
    }
    let root_real = fs::canonicalize(Path::new(root.as_str())).map_err(|error| {
        if error.kind() == ErrorKind::NotFound { FileFailure::Missing } else { FileFailure::from(classify(&error)) }
    })?;
    let mut current = root_real.join(rel);
    let mut hops = 0usize;
    'resolve: loop {
        let suffix = current.strip_prefix(&root_real).map_err(|_| FileFailure::Outside)?.to_path_buf();
        if suffix.as_os_str().is_empty() {
            return Err(FileFailure::Outside);
        }
        let parts: Vec<std::ffi::OsString> = suffix
            .components()
            .filter_map(|c| match c {
                Component::Normal(part) => Some(part.to_os_string()),
                _ => None,
            })
            .collect();
        let mut cursor = root_real.clone();
        for (idx, part) in parts.iter().enumerate() {
            if part.to_str().is_some_and(|name| name.eq_ignore_ascii_case(".git")) {
                return Err(FileFailure::Outside);
            }
            cursor.push(part);
            let is_leaf = idx + 1 == parts.len();
            if is_leaf && kind == CommitKind::GitRestore {
                break;
            }
            match fs::symlink_metadata(&cursor) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    hops += 1;
                    if hops > MAX_SYMLINK_HOPS {
                        return Err(FileFailure::Outside);
                    }
                    let target = fs::read_link(&cursor).map_err(|error| FileFailure::from(classify(&error)))?;
                    let base = cursor.parent().unwrap_or(&root_real);
                    let mut next = if target.is_absolute() { target } else { base.join(target) };
                    for tail in &parts[idx + 1..] {
                        next.push(tail);
                    }
                    let normalized = normalize_existing_prefix(&next)?;
                    if !normalized.starts_with(&root_real) || normalized == root_real {
                        return Err(FileFailure::Outside);
                    }
                    current = normalized;
                    continue 'resolve;
                }
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    for tail in &parts[idx + 1..] {
                        if tail.to_str().is_some_and(|name| name.eq_ignore_ascii_case(".git")) {
                            return Err(FileFailure::Outside);
                        }
                    }
                    break;
                }
                Err(error) => return Err(FileFailure::from(classify(&error))),
            }
        }
        let rel_out = current
            .strip_prefix(&root_real)
            .map_err(|_| FileFailure::Outside)?
            .to_str()
            .filter(|s| !s.is_empty())
            .ok_or(FileFailure::Outside)?
            .replace('\\', "/");
        return Ok((current, rel_out));
    }
}

fn normalize_existing_prefix(path: &Path) -> Result<PathBuf, FileFailure> {
    let mut stack: Vec<Component<'_>> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match stack.last() {
                Some(Component::Normal(_)) => {
                    stack.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => return Err(FileFailure::Outside),
            },
            other => stack.push(other),
        }
    }
    let normalized: PathBuf = stack.iter().collect();
    for ancestor in normalized.ancestors() {
        match fs::canonicalize(ancestor) {
            Ok(real) => {
                let tail = normalized.strip_prefix(ancestor).map_err(|_| FileFailure::Outside)?;
                return Ok(if tail.as_os_str().is_empty() { real } else { real.join(tail) });
            }
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(FileFailure::from(classify(&error))),
        }
    }
    Ok(normalized)
}

pub(crate) struct NoPlatformFacts;

impl FolderFilesPort for NoPlatformFacts {
    fn list(&self, _: &CanonicalDirectory, _: &BTreeSet<String>, _: &TreeLimits) -> Result<Vec<TreeRow>, FileFailure> {
        Err(FileFailure::Device)
    }
    fn place(&self, _: &CanonicalDirectory, path: &str) -> Result<String, FileFailure> {
        Ok(path.to_owned())
    }
    fn real(&self, root: &CanonicalDirectory, path: &str) -> Result<PathBuf, FileFailure> {
        Ok(Path::new(root.as_str()).join(path))
    }
    fn read(&self, root: &CanonicalDirectory, path: &str) -> Result<Vec<u8>, FileFailure> {
        fs::read(Path::new(root.as_str()).join(path)).map_err(|error| FileFailure::from(classify(&error)))
    }
}

impl FileReplacePort for WorkspaceFileStore {
    fn replace(
        &self,
        root: &CanonicalDirectory,
        place: &str,
        expected: Option<&[u8]>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<FileFailure>> {
        let expected_target = match expected {
            Some(b) => ExpectedTarget::present_digest(RevisionToken::of_bytes(b), None),
            None => ExpectedTarget::Absent,
        };
        let mut request = FileCommitRequest {
            root,
            place,
            kind: CommitKind::Save,
            expected: expected_target,
            source: CommitSource::Bytes { bytes, expected_bytes: expected },
        };
        let (outcome, location) = self.commit_file_with_location(&mut request, &NoPlatformFacts);
        match outcome {
            CommitOutcome::Saved { .. } => Ok(()),
            CommitOutcome::Changed { .. } => Err(MutationFailure::definite(FileFailure::Changed)),
            CommitOutcome::Failed(failure) => Err(MutationFailure::definite(failure)),
            CommitOutcome::Unknown(_) => Err(MutationFailure::Ambiguous {
                correlation_id: location.map_or_else(|| place.to_owned(), |p| p.display().to_string()),
                cause: AmbiguousCause::DurabilityUnconfirmed,
            }),
        }
    }

    fn commit_file(&self, request: &mut FileCommitRequest<'_>, files: &dyn FolderFilesPort) -> CommitOutcome {
        self.commit_file_with_location(request, files).0
    }

    fn beside(&self, root: &CanonicalDirectory) -> KeptBeside {
        let mut beside = KeptBeside::new();
        for record in self.recorded().records.into_iter().filter(|record| record.root == *root) {
            let Some(as_what) = record.over else { continue };
            for copy in [&record.staged_name, &record.aside_name] {
                let copy = Path::new(&record.path).with_file_name(copy);
                if fs::symlink_metadata(Path::new(root.as_str()).join(&copy)).is_ok() {
                    let copies = beside.entry(record.path.clone()).or_default();
                    copies.push(KeptVersion { place: copy.to_string_lossy().into_owned(), as_what });
                }
            }
        }
        beside
    }

    fn recover_pending(&self, files: &dyn FolderFilesPort, closes: Closes<'_>) -> Vec<RecoveryVerdict> {
        self.recover_matching(None, files, closes, false)
    }

    fn recover_pending_for(
        &self,
        root: &CanonicalDirectory,
        files: &dyn FolderFilesPort,
        closes: Closes<'_>,
    ) -> Vec<RecoveryVerdict> {
        self.recover_matching(Some(root), files, closes, true)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::Ordering;

    use codepuppy_workspace::UnprovenWindow;

    use super::*;
    use crate::test_support::{Counting, Root, at_the_next_move, out_of_reach, root, unlisted};

    fn open_all(_: &CanonicalDirectory) -> bool {
        false
    }

    fn store_in(
        layout: &ResolvedDataLayout,
        hardening: Arc<dyn WriteHardening>,
        keep: KeepPermissions,
    ) -> WorkspaceFileStore {
        WorkspaceFileStore::new(layout, hardening, keep)
    }

    #[test]
    fn a_file_takes_the_permissions_of_the_one_it_replaces_and_a_new_one_has_none_to_take() {
        let (scratch, layout, hardening) = root("workspace-files");
        let work = scratch.0.join("project");
        fs::create_dir_all(&work).unwrap();
        let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
        fs::write(work.join("a.txt"), "one").unwrap();

        let marks: KeepPermissions = |original, copy| {
            assert!(original.ends_with("a.txt"));
            fs::write(copy.with_file_name("asked"), "")
        };
        let store = store_in(&layout, Arc::clone(&hardening) as Arc<dyn WriteHardening>, marks);
        store.replace(&folder, "deep/new.txt", None, b"new").unwrap();
        assert_eq!(fs::read(work.join("deep/new.txt")).unwrap(), b"new");
        assert!(!work.join("deep/asked").exists());
        store.replace(&folder, "a.txt", Some(b"one"), b"two").unwrap();
        assert!(work.join("asked").exists());
        assert_eq!(fs::read(work.join("a.txt")).unwrap(), b"two");
        assert!(!store.record_file().exists(), "record is removed after commit ends");

        let refuses: KeepPermissions = |_, _| Err(io::Error::from(ErrorKind::PermissionDenied));
        let store = store_in(&layout, Arc::new(Counting::default()), refuses);
        assert_eq!(
            store.replace(&folder, "a.txt", Some(b"two"), b"three"),
            Err(MutationFailure::definite(FileFailure::NoPermission))
        );
        assert_eq!(fs::read(work.join("a.txt")).unwrap(), b"two", "it is as it was");
        assert!(!store.record_file().exists());
    }

    #[test]
    fn a_change_that_comes_while_the_new_file_is_prepared_is_not_written_over() {
        let (scratch, layout, hardening) = root("workspace-files-meanwhile");
        let work = scratch.0.join("project");
        fs::create_dir_all(&work).unwrap();
        let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
        let file = work.join("a.txt");
        fs::write(&file, "one").unwrap();
        let writes: KeepPermissions = |original, _| fs::write(original, "theirs");
        let store = store_in(&layout, Arc::clone(&hardening) as Arc<dyn WriteHardening>, writes);
        let changed = Err(MutationFailure::definite(FileFailure::Changed));
        assert_eq!(store.replace(&folder, "a.txt", Some(b"one"), b"two"), changed);
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
        assert_eq!(store.replace(&folder, "a.txt", None, b"two"), changed, "one that was gone is there again");
        assert_eq!(fs::read_dir(&work).unwrap().count(), 1, "nothing is left of what was prepared");
        fs::remove_file(&file).unwrap();
        assert_eq!(store.replace(&folder, "a.txt", Some(b"theirs"), b"two"), changed);
        assert!(!file.exists());
    }

    struct SwapHardening;
    impl WriteHardening for SwapHardening {
        fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn sync_directory(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
            let aside = other.with_extension("swap");
            fs::rename(other, &aside)?;
            fs::rename(one, other)?;
            fs::rename(&aside, one)
        }
    }

    struct ThirdWriterDuringRollback;
    impl WriteHardening for ThirdWriterDuringRollback {
        fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn sync_directory(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
            let first = fs::read(other)?;
            if first == b"one" {
                fs::write(other, "theirs-1")?;
            }
            SwapHardening.exchange(one, other)?;
            if first == b"one" {
                fs::write(other, "theirs-2")?;
            }
            Ok(())
        }
    }

    #[test]
    fn repro_a_third_writer_between_exchange_and_rollback_is_not_overwritten() {
        let (scratch, layout, _) = root("workspace-files-repro-a");
        let work = scratch.0.join("project");
        fs::create_dir_all(&work).unwrap();
        let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
        let file = work.join("a.txt");
        fs::write(&file, "one").unwrap();
        let store = store_in(&layout, Arc::new(ThirdWriterDuringRollback), |_, _| Ok(()));
        let mut req = FileCommitRequest {
            root: &folder,
            place: "a.txt",
            kind: CommitKind::Save,
            expected: ExpectedTarget::present_digest(RevisionToken::of_bytes(b"one"), None),
            source: CommitSource::Bytes { bytes: b"two", expected_bytes: Some(b"one") },
        };
        let outcome = store.commit_file(&mut req, &NoPlatformFacts);
        assert_eq!(
            outcome,
            CommitOutcome::Changed {
                match_kind: TargetMatch::OtherContent,
                unproven: vec![UnprovenWindow::DisplacedVersionKept],
            }
        );
        let kept = String::from("theirs-1");
        assert_eq!(holds(&work), (String::from("theirs-2"), vec![kept]), "neither of the two is lost");
        // Told of the file it belongs to, by every look from now on, and by one after the next start.
        let next_start = store_in(&layout, Arc::new(SwapHardening), |_, _| Ok(()));
        for store in [&store, &next_start] {
            store.recover_pending_for(&folder, &NoPlatformFacts, &open_all);
            let beside = store.beside(&folder);
            let [told] = beside["a.txt"].as_slice() else { panic!("{beside:?}") };
            let text = fs::read_to_string(work.join(&told.place)).unwrap();
            assert_eq!((beside.len(), text.as_str(), told.as_what), (1, "theirs-1", KeptAs::Conflict));
        }
    }

    struct ThirdWriterAtRollbackExchange(std::sync::atomic::AtomicUsize);
    impl WriteHardening for ThirdWriterAtRollbackExchange {
        fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn sync_directory(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
            let call = self.0.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                fs::write(other, "theirs-1")?;
            } else if call == 1 {
                fs::write(other, "theirs-2")?;
            }
            SwapHardening.exchange(one, other)
        }
    }

    #[test]
    fn third_writer_racing_at_rollback_exchange_has_the_file_and_the_older_theirs_lies_beside_it() {
        let (scratch, layout, _) = root("workspace-files-a2");
        let work = scratch.0.join("project");
        fs::create_dir_all(&work).unwrap();
        let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
        let file = work.join("a.txt");
        fs::write(&file, "one").unwrap();
        let store = store_in(
            &layout,
            Arc::new(ThirdWriterAtRollbackExchange(std::sync::atomic::AtomicUsize::new(0))),
            |_, _| Ok(()),
        );
        assert_eq!(
            store.replace(&folder, "a.txt", Some(b"one"), b"two"),
            Err(MutationFailure::definite(FileFailure::Changed))
        );
        assert_eq!(holds(&work), (String::from("theirs-2"), vec![String::from("theirs-1")]));

        // The user writes over it knowingly, and two others write in between once more: all of theirs are there.
        let store = store_in(
            &layout,
            Arc::new(ThirdWriterAtRollbackExchange(std::sync::atomic::AtomicUsize::new(0))),
            |_, _| Ok(()),
        );
        fs::write(&file, "two").unwrap();
        store.replace(&folder, "a.txt", Some(b"two"), b"three").unwrap_err();
        assert_eq!(holds(&work), (String::from("theirs-2"), vec![String::from("theirs-1"); 2]));
        assert_eq!(store.beside(&folder)["a.txt"].len(), 2);
        // One the user took into the file, and one they removed: neither is told of any more.
        let last = store.beside(&folder)["a.txt"][1].place.clone();
        fs::remove_file(work.join(last)).unwrap();
        assert_eq!(store.beside(&folder)["a.txt"].len(), 1);
        store.replace(&folder, "a.txt", Some(b"theirs-2"), b"theirs-1").unwrap();
        store.recover_pending_for(&folder, &NoPlatformFacts, &open_all);
        assert_eq!(holds(&work), (String::from("theirs-1"), Vec::new()));
        assert_eq!((store.beside(&folder).len(), store.has_records()), (0, false));
    }

    struct ExfatMount {
        dir: PathBuf,
        dmg: PathBuf,
        mount: PathBuf,
    }

    impl ExfatMount {
        fn create(tag: &str) -> Option<Self> {
            let hdiutil = Path::new("/usr/bin/hdiutil");
            if !hdiutil.is_file() {
                return None;
            }
            let dir = std::env::temp_dir().join(format!("cp-exfat-storage-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let mount = dir.join("mnt");
            fs::create_dir_all(&mount).unwrap();
            let dmg = dir.join("disk.dmg");
            let created = std::process::Command::new(hdiutil)
                .args(["create", "-quiet", "-size", "8m", "-fs", "ExFAT", "-volname", "CPTEST", "-ov"])
                .arg(&dmg)
                .status()
                .unwrap();
            assert!(created.success(), "hdiutil create exfat failed");
            let attached = std::process::Command::new(hdiutil)
                .args(["attach", "-quiet", "-nobrowse", "-noautoopen", "-mountpoint"])
                .arg(&mount)
                .arg(&dmg)
                .status()
                .unwrap();
            assert!(attached.success(), "hdiutil attach exfat failed");
            Some(Self { dir, dmg, mount })
        }
        fn attach(&self) {
            let hdiutil = Path::new("/usr/bin/hdiutil");
            let attached = std::process::Command::new(hdiutil)
                .args(["attach", "-quiet", "-nobrowse", "-noautoopen", "-mountpoint"])
                .arg(&self.mount)
                .arg(&self.dmg)
                .status()
                .unwrap();
            assert!(attached.success(), "hdiutil attach exfat failed");
        }

        fn detach(&self) {
            let hdiutil = Path::new("/usr/bin/hdiutil");
            for force in [false, true] {
                let mut cmd = std::process::Command::new(hdiutil);
                cmd.args(["detach", "-quiet"]);
                if force {
                    cmd.arg("-force");
                }
                if cmd.arg(&self.mount).status().is_ok_and(|s| s.success()) {
                    return;
                }
            }
            panic!("hdiutil detach failed for {}", self.mount.display());
        }
    }

    impl Drop for ExfatMount {
        fn drop(&mut self) {
            let hdiutil = Path::new("/usr/bin/hdiutil");
            for force in [false, true] {
                let mut cmd = std::process::Command::new(hdiutil);
                cmd.args(["detach", "-quiet"]);
                if force {
                    cmd.arg("-force");
                }
                if cmd.arg(&self.mount).status().is_ok_and(|s| s.success()) {
                    break;
                }
            }
            let _ = fs::remove_file(&self.dmg);
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    struct WriteBeforeUnsupportedExchange;
    impl WriteHardening for WriteBeforeUnsupportedExchange {
        fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn sync_directory(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn exchange(&self, _: &Path, other: &Path) -> io::Result<()> {
            fs::write(other, "theirs-on-exfat")?;
            Err(io::Error::from(ErrorKind::Unsupported))
        }
    }

    #[test]
    fn repro_b_exfat_without_exchange_uses_empty_placeholder_and_reports_one_window() {
        let Some(exfat) = ExfatMount::create("repro-b") else { return };
        let (_, layout, _) = root("workspace-files-exfat-data");
        let folder = CanonicalDirectory::new(exfat.mount.to_str().unwrap()).unwrap();
        let file = exfat.mount.join("a.txt");
        fs::write(&file, "one").unwrap();
        let store = store_in(&layout, Arc::new(WriteBeforeUnsupportedExchange), |_, _| Ok(()));
        assert_eq!(
            store.replace(&folder, "a.txt", Some(b"one"), b"mine"),
            Err(MutationFailure::definite(FileFailure::Changed))
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs-on-exfat");

        let clean = store_in(&layout, Arc::new(Counting::default()), |_, _| Ok(()));
        let mut req = FileCommitRequest {
            root: &folder,
            place: "a.txt",
            kind: CommitKind::Save,
            expected: ExpectedTarget::present_digest(RevisionToken::of_bytes(b"theirs-on-exfat"), None),
            source: CommitSource::Bytes { bytes: b"saved-on-exfat", expected_bytes: Some(b"theirs-on-exfat") },
        };
        assert_eq!(
            clean.commit_file(&mut req, &NoPlatformFacts),
            CommitOutcome::Saved { new_identity: None, unproven: vec![UnprovenWindow::NonExchangePlaceholderGap] }
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "saved-on-exfat");

        // Creating a new file on real exFAT uses empty placeholder + rename, never overwrites an existing creator.
        let mut new_req = FileCommitRequest {
            root: &folder,
            place: "fresh.txt",
            kind: CommitKind::Save,
            expected: ExpectedTarget::Absent,
            source: CommitSource::Bytes { bytes: b"created-on-exfat", expected_bytes: None },
        };
        assert_eq!(
            clean.commit_file(&mut new_req, &NoPlatformFacts),
            CommitOutcome::Saved { new_identity: None, unproven: vec![UnprovenWindow::NonExchangePlaceholderGap] }
        );
        assert_eq!(fs::read_to_string(exfat.mount.join("fresh.txt")).unwrap(), "created-on-exfat");
        assert_eq!(
            clean.replace(&folder, "fresh.txt", None, b"second-creator"),
            Err(MutationFailure::definite(FileFailure::Changed))
        );
        assert_eq!(fs::read_to_string(exfat.mount.join("fresh.txt")).unwrap(), "created-on-exfat");

        let own_left: Vec<_> = fs::read_dir(&exfat.mount)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|name| name.starts_with(codepuppy_workspace::COMMIT_TEMP_PREFIX))
            .collect();
        assert!(own_left.is_empty(), "leftover commit files on exFAT: {own_left:?}");
        assert!(!clean.record_file().exists(), "data-root commit record cleaned up");
    }

    #[test]
    fn repro_2_exfat_tight_space_8mb_image_3mb_file_saves_without_second_copy() {
        let Some(exfat) = ExfatMount::create("repro-2-tight") else { return };
        let (_, layout, _) = root("workspace-files-tight-data");
        let folder = CanonicalDirectory::new(exfat.mount.to_str().unwrap()).unwrap();
        let file = exfat.mount.join("a.bin");
        let old = vec![b'A'; 3 * 1024 * 1024];
        let new = vec![b'B'; 3 * 1024 * 1024];
        let theirs = vec![b'C'; 3 * 1024 * 1024];
        fs::write(&file, &old).unwrap();

        let store = store_in(&layout, Arc::new(Counting::default()), |_, _| Ok(()));
        store.replace(&folder, "a.bin", Some(&old), &new).unwrap();
        assert_eq!(fs::read(&file).unwrap(), new, "3 MB save on 8 MB exFAT succeeds with zero second full copy");

        // Concurrent 3 MB writer right before unsupported exchange: Staged is removed before restoring Aside.
        struct WriteBigTheirs(Vec<u8>);
        impl WriteHardening for WriteBigTheirs {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, _: &Path, other: &Path) -> io::Result<()> {
                fs::write(other, &self.0)?;
                Err(io::Error::from(ErrorKind::Unsupported))
            }
        }
        let race_store = store_in(&layout, Arc::new(WriteBigTheirs(theirs.clone())), |_, _| Ok(()));
        assert_eq!(
            race_store.replace(&folder, "a.bin", Some(&new), &old),
            Err(MutationFailure::definite(FileFailure::Changed))
        );
        assert_eq!(fs::read(&file).unwrap(), theirs, "3 MB rollback on 8 MB exFAT keeps theirs intact");

        let own_left: Vec<_> = fs::read_dir(&exfat.mount)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|name| name.starts_with(codepuppy_workspace::COMMIT_TEMP_PREFIX))
            .collect();
        assert!(own_left.is_empty(), "leftover temp files on tight exFAT: {own_left:?}");
        assert!(!race_store.record_file().exists(), "data-root record cleaned up");
    }

    #[test]
    fn repro_d_saving_through_a_symlink_keeps_the_link_and_writes_its_target() {
        if !Path::new("/bin/ln").is_file() {
            return;
        }
        let (scratch, layout, hardening) = root("workspace-files-repro-d");
        let work = scratch.0.join("project");
        let outside = scratch.0.join("outside");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
        let target = work.join("target.txt");
        let link = work.join("link.txt");
        fs::write(&target, "one").unwrap();
        assert!(
            std::process::Command::new("/bin/ln").args(["-s", "target.txt"]).arg(&link).status().unwrap().success()
        );
        let store = store_in(&layout, hardening as Arc<dyn WriteHardening>, |_, _| Ok(()));
        store.replace(&folder, "link.txt", Some(b"one"), b"two").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "link must stay a symlink");
        assert_eq!(fs::read_to_string(&target).unwrap(), "two", "target must receive the new text");

        let swap_store = store_in(&layout, Arc::new(SwapHardening), |_, _| Ok(()));
        swap_store.replace(&folder, "link.txt", Some(b"two"), b"three").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(&target).unwrap(), "three");

        let dangling = work.join("dangling.txt");
        assert!(
            std::process::Command::new("/bin/ln")
                .args(["-s", "sub/created.txt"])
                .arg(&dangling)
                .status()
                .unwrap()
                .success()
        );
        store.replace(&folder, "dangling.txt", None, b"born").unwrap();
        assert!(fs::symlink_metadata(&dangling).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(work.join("sub/created.txt")).unwrap(), "born");

        let secret = outside.join("secret.txt");
        fs::write(&secret, "secret").unwrap();
        let escape = work.join("escape.txt");
        assert!(std::process::Command::new("/bin/ln").arg("-s").arg(&secret).arg(&escape).status().unwrap().success());
        assert_eq!(
            store.replace(&folder, "escape.txt", Some(b"secret"), b"pwned"),
            Err(MutationFailure::definite(FileFailure::Outside))
        );
        assert_eq!(fs::read_to_string(&secret).unwrap(), "secret");
    }

    struct KilledAfterExchange {
        kill_once: std::sync::atomic::AtomicBool,
        write_theirs: bool,
    }
    impl WriteHardening for KilledAfterExchange {
        fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn sync_directory(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
            if self.write_theirs && self.kill_once.load(Ordering::SeqCst) {
                fs::write(other, "theirs")?;
            }
            SwapHardening.exchange(one, other)?;
            if self.kill_once.swap(false, Ordering::SeqCst) {
                panic!("killed immediately after exchange");
            }
            Ok(())
        }
    }

    #[test]
    fn repro_e_kill_after_exchange_and_exfat_placeholder_crash_recover_from_data_root() {
        let (scratch, layout, _) = root("workspace-files-repro-e");
        let work = scratch.0.join("project");
        fs::create_dir_all(&work).unwrap();
        let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
        let file = work.join("a.txt");
        fs::write(&file, "one").unwrap();
        let hardening =
            Arc::new(KilledAfterExchange { kill_once: std::sync::atomic::AtomicBool::new(true), write_theirs: true });
        let store = store_in(&layout, hardening as Arc<dyn WriteHardening>, |_, _| Ok(()));
        let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = store.replace(&folder, "a.txt", Some(b"one"), b"mine");
        }));
        assert!(killed.is_err());
        // Record stays in `<data root>/state/file-commits.json`; ZERO commit record files in project folder!
        assert!(store.record_file().exists(), "durable record lives in data root");
        let folder_names: Vec<_> =
            fs::read_dir(&work).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert!(!folder_names.iter().any(|n| n.starts_with(".codepuppy-commit-")), "no record file in user folder");

        let next_start = store_in(&layout, Arc::new(SwapHardening), |_, _| Ok(()));
        assert_eq!(next_start.recover_pending(&NoPlatformFacts, &open_all), vec![RecoveryVerdict::ConflictRecovered]);
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
        assert_eq!(fs::read_dir(&work).unwrap().count(), 1, "no orphan files remain after startup recovery");
        assert!(!next_start.record_file().exists(), "data-root record cleaned up");

        // Finding 1 on real exFAT: killed after creating empty placeholder (a.txt == 0 bytes, aside == full "theirs").
        if let Some(exfat) = ExfatMount::create("repro-e-placeholder") {
            let (_, layout2, _) = root("workspace-files-repro-e-exfat-data");
            let ex_folder = CanonicalDirectory::new(exfat.mount.to_str().unwrap()).unwrap();
            let staged_name = String::from(".codepuppy-stage-ab12");
            let aside_name = String::from(".codepuppy-aside-ab12");
            fs::write(exfat.mount.join("a.txt"), "").unwrap(); // empty placeholder!
            fs::write(exfat.mount.join(&staged_name), "mine").unwrap();
            fs::write(exfat.mount.join(&aside_name), "theirs-full").unwrap();
            let record = CommitRecord {
                id: String::from("ab12"),
                root: ex_folder,
                path: String::from("a.txt"),
                kind: CommitKind::Save,
                staged_name,
                aside_name,
                expected: ExpectedTarget::present_digest(RevisionToken::of_bytes(b"one"), None),
                desired: Some(RevisionToken::of_bytes(b"mine")),
                was_mountpoint: true,
                over: None,
            };
            let clean = store_in(&layout2, Arc::new(Counting::default()), |_, _| Ok(()));
            clean.persist_journal(vec![record], &Unread::default()).unwrap();
            assert_eq!(clean.recover_pending(&NoPlatformFacts, &open_all), vec![RecoveryVerdict::ConflictRecovered]);
            assert_eq!(fs::read_to_string(exfat.mount.join("a.txt")).unwrap(), "theirs-full");
            let own_left: Vec<_> = fs::read_dir(&exfat.mount)
                .unwrap()
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|name| name.starts_with(codepuppy_workspace::COMMIT_TEMP_PREFIX))
                .collect();
            assert!(own_left.is_empty(), "leftover commit files on exFAT: {own_left:?}");
            assert!(!clean.record_file().exists());
        }
    }

    #[test]
    fn repro_b_forged_commit_record_in_folder_must_never_touch_outside_or_git_hooks() {
        let (outer, layout, hardening) = root("forged-intent-outer");
        let repo = outer.0.join("sub").join("repo");
        fs::create_dir_all(repo.join(".git/hooks")).unwrap();
        let outside_abs = outer.0.join("abs-escape.txt");
        let outside_rel = outer.0.join("rel-escape.txt");
        let git_hook = repo.join(".git/hooks/post-checkout");

        // Attacker / fenced agent plants payloads + forged `.codepuppy-commit-*` / `.codepuppy-stage-*` files in repo!
        fs::write(repo.join("payload1"), "#!/bin/sh\necho pwned\n").unwrap();
        fs::write(repo.join("payload2"), "escape-rel").unwrap();
        fs::write(repo.join("payload3"), "escape-abs").unwrap();
        fs::write(repo.join(".codepuppy-stage-unrecorded"), "unrecorded").unwrap();
        fs::write(
            repo.join(".codepuppy-commit-0-1"),
            format!(
                r#"{{"v":1,"pid":0,"seq":1,"target_name":"{}","staged_name":".codepuppy-stage-0-1","aside_name":"payload3"}}"#,
                outside_abs.display()
            ),
        )
        .unwrap();

        let store = store_in(&layout, hardening as Arc<dyn WriteHardening>, |_, _| Ok(()));
        // Startup recovery reads ONLY data-root records, never the user folder!
        assert!(store.recover_pending(&NoPlatformFacts, &open_all).is_empty());

        // Even if a tampered data-root record contained `..`, `.git/hooks`, or absolute paths, it is rejected!
        let folder = CanonicalDirectory::new(repo.to_str().unwrap()).unwrap();
        let forged_records = vec![
            CommitRecord {
                id: String::from("1"),
                root: folder.clone(),
                path: String::from(".git/hooks/post-checkout"),
                kind: CommitKind::Save,
                staged_name: String::from(".codepuppy-stage-1"),
                aside_name: String::from("payload1"),
                expected: ExpectedTarget::Absent,
                desired: Some(RevisionToken::of_bytes(b"other")),
                was_mountpoint: false,
                over: None,
            },
            CommitRecord {
                id: String::from("2"),
                root: folder.clone(),
                path: String::from("../../rel-escape.txt"),
                kind: CommitKind::Save,
                staged_name: String::from(".codepuppy-stage-2"),
                aside_name: String::from(".codepuppy-aside-2"),
                expected: ExpectedTarget::Absent,
                desired: Some(RevisionToken::of_bytes(b"other")),
                was_mountpoint: false,
                over: None,
            },
            CommitRecord {
                id: String::from("3"),
                root: folder,
                path: outside_abs.to_str().unwrap().to_owned(),
                kind: CommitKind::Save,
                staged_name: String::from(".codepuppy-stage-3"),
                aside_name: String::from(".codepuppy-aside-3"),
                expected: ExpectedTarget::Absent,
                desired: Some(RevisionToken::of_bytes(b"other")),
                was_mountpoint: false,
                over: None,
            },
        ];
        store.persist_journal(forged_records, &Unread::default()).unwrap();
        assert!(store.recover_pending(&NoPlatformFacts, &open_all).is_empty());

        let touched_outside =
            usize::from(git_hook.exists()) + usize::from(outside_rel.exists()) + usize::from(outside_abs.exists());
        assert_eq!(touched_outside, 0, "host must touch 0 files outside or in .git/hooks");
        assert!(repo.join("payload1").exists(), "attacker payload in folder is untouched");
        assert!(repo.join(".codepuppy-stage-unrecorded").exists(), "unrecorded file with our prefix is never touched");
    }

    #[test]
    fn large_50mb_file_and_non_unsupported_exchange_error_behave_safely() {
        let (scratch, layout, _) = root("workspace-files-50mb");
        let work = scratch.0.join("project");
        fs::create_dir_all(&work).unwrap();
        let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
        let file = work.join("big.bin");
        let old = vec![b'A'; 50 * 1024 * 1024];
        let mut new = vec![b'A'; 50 * 1024 * 1024];
        *new.last_mut().unwrap() = b'Z';
        fs::write(&file, &old).unwrap();

        let store = store_in(&layout, Arc::new(SwapHardening), |_, _| Ok(()));
        store.replace(&folder, "big.bin", Some(&old), &new).unwrap();
        let saved = fs::read(&file).unwrap();
        assert_eq!(saved.len(), 50 * 1024 * 1024);
        assert_eq!(saved[saved.len() - 1], b'Z');
        assert_eq!(fs::read_dir(&work).unwrap().count(), 1);

        struct OccupiedHardening;
        impl WriteHardening for OccupiedHardening {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, _: &Path, _: &Path) -> io::Result<()> {
                Err(io::Error::from(ErrorKind::PermissionDenied))
            }
        }
        let small = work.join("locked.txt");
        fs::write(&small, "locked").unwrap();
        let occupied = store_in(&layout, Arc::new(OccupiedHardening), |_, _| Ok(()));
        assert_eq!(
            occupied.replace(&folder, "locked.txt", Some(b"locked"), b"new"),
            Err(MutationFailure::definite(FileFailure::NoPermission))
        );
        assert_eq!(fs::read_to_string(&small).unwrap(), "locked");
        assert_eq!(fs::read_dir(&work).unwrap().count(), 2);
    }

    #[test]
    fn repro_unreachable_exfat_detach_renamed_folder_and_dead_folder() {
        let Some(exfat) = ExfatMount::create("detach-repro") else { return };
        let (scratch, layout, _) = root("workspace-files-detach-data");

        // 1a) Real exFAT subfolder: kill mid-save, detach, start (record must stay), attach, recover.
        let repo = exfat.mount.join("repo");
        fs::create_dir_all(&repo).unwrap();
        let repo_real = fs::canonicalize(&repo).unwrap();
        let ex_root = CanonicalDirectory::new(repo_real.to_str().unwrap()).unwrap();
        fs::write(repo_real.join("a.txt"), "").unwrap();
        fs::write(repo_real.join(".codepuppy-stage-d1"), "mine").unwrap();
        fs::write(repo_real.join(".codepuppy-aside-d1"), "original-on-exfat").unwrap();
        let ex_record = CommitRecord {
            id: String::from("d1"),
            root: ex_root.clone(),
            path: String::from("a.txt"),
            kind: CommitKind::Save,
            staged_name: String::from(".codepuppy-stage-d1"),
            aside_name: String::from(".codepuppy-aside-d1"),
            expected: ExpectedTarget::present_digest(RevisionToken::of_bytes(b"original-on-exfat"), None),
            desired: Some(RevisionToken::of_bytes(b"mine")),
            was_mountpoint: false,
            over: None,
        };
        let store = store_in(&layout, Arc::new(Counting::default()), |_, _| Ok(()));
        store.persist_journal(vec![ex_record], &Unread::default()).unwrap();

        exfat.detach();
        let next_start = store_in(&layout, Arc::new(Counting::default()), |_, _| Ok(()));
        assert_eq!(next_start.recover_pending(&NoPlatformFacts, &open_all), vec![RecoveryVerdict::LeftUncertain]);
        assert!(
            next_start.record_file().exists(),
            "record must stay when detached exFAT volume is unreachable at startup"
        );
        exfat.attach();
        assert_eq!(
            next_start.recover_pending_for(&ex_root, &NoPlatformFacts, &open_all),
            vec![RecoveryVerdict::NotAppliedCleaned]
        );
        assert_eq!(fs::read_to_string(repo_real.join("a.txt")).unwrap(), "original-on-exfat");
        assert!(
            !fs::read_dir(&repo_real)
                .unwrap()
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .any(|n| n.starts_with(codepuppy_workspace::COMMIT_TEMP_PREFIX))
        );
        assert!(!next_start.record_file().exists());

        // 1b) Direct mountpoint root (empty stub dir remains on host FS after detach).
        struct MountFacts {
            mount: PathBuf,
            attached: std::sync::atomic::AtomicBool,
        }
        impl FolderFilesPort for MountFacts {
            fn list(
                &self,
                _: &CanonicalDirectory,
                _: &BTreeSet<String>,
                _: &TreeLimits,
            ) -> Result<Vec<TreeRow>, FileFailure> {
                Err(FileFailure::Device)
            }
            fn place(&self, _: &CanonicalDirectory, path: &str) -> Result<String, FileFailure> {
                Ok(path.to_owned())
            }
            fn real(&self, root: &CanonicalDirectory, path: &str) -> Result<PathBuf, FileFailure> {
                Ok(Path::new(root.as_str()).join(path))
            }
            fn read(&self, root: &CanonicalDirectory, path: &str) -> Result<Vec<u8>, FileFailure> {
                fs::read(Path::new(root.as_str()).join(path)).map_err(|error| FileFailure::from(classify(&error)))
            }
            fn object_facts(&self, path: &Path) -> Option<codepuppy_workspace::ObjectFacts> {
                let volume = if path == self.mount && self.attached.load(Ordering::SeqCst) { 2 } else { 1 };
                Some(codepuppy_workspace::ObjectFacts {
                    kind: ObjectKind::Directory,
                    identity: Some(ObjectIdentity { volume, object: 1 }),
                    bytes: 0,
                })
            }
        }
        let mount_real = fs::canonicalize(&exfat.mount).unwrap();
        let mount_root = CanonicalDirectory::new(mount_real.to_str().unwrap()).unwrap();
        let mount_facts = MountFacts { mount: mount_real.clone(), attached: std::sync::atomic::AtomicBool::new(true) };
        fs::write(mount_real.join("root.txt"), "").unwrap();
        fs::write(mount_real.join(".codepuppy-stage-d1b"), "mine-root").unwrap();
        fs::write(mount_real.join(".codepuppy-aside-d1b"), "original-at-mount").unwrap();
        next_start
            .persist_journal(
                vec![CommitRecord {
                    id: String::from("d1b"),
                    root: mount_root.clone(),
                    path: String::from("root.txt"),
                    kind: CommitKind::Save,
                    staged_name: String::from(".codepuppy-stage-d1b"),
                    aside_name: String::from(".codepuppy-aside-d1b"),
                    expected: ExpectedTarget::present_digest(RevisionToken::of_bytes(b"original-at-mount"), None),
                    desired: Some(RevisionToken::of_bytes(b"mine-root")),
                    was_mountpoint: true,
                    over: None,
                }],
                &Unread::default(),
            )
            .unwrap();
        exfat.detach();
        mount_facts.attached.store(false, Ordering::SeqCst);
        assert_eq!(next_start.recover_pending(&mount_facts, &open_all), vec![RecoveryVerdict::LeftUncertain]);
        assert!(next_start.record_file().exists(), "record must stay when mountpoint is detached leaving empty stub");
        exfat.attach();
        mount_facts.attached.store(true, Ordering::SeqCst);
        assert_eq!(
            next_start.recover_pending_for(&mount_root, &mount_facts, &open_all),
            vec![RecoveryVerdict::NotAppliedCleaned]
        );
        assert_eq!(fs::read_to_string(mount_real.join("root.txt")).unwrap(), "original-at-mount");
        assert!(!next_start.record_file().exists());

        // 2) Folder renamed away, start keeps record, renamed back, folder open recovers whole original.
        let renamed = scratch.0.join("project-a");
        let away = scratch.0.join("project-away");
        fs::create_dir_all(&renamed).unwrap();
        let renamed_real = fs::canonicalize(&renamed).unwrap();
        let renamed_root = CanonicalDirectory::new(renamed_real.to_str().unwrap()).unwrap();
        fs::write(renamed_real.join("b.txt"), "").unwrap();
        fs::write(renamed_real.join(".codepuppy-stage-d2"), "mine2").unwrap();
        fs::write(renamed_real.join(".codepuppy-aside-d2"), "original-renamed").unwrap();
        let ren_record = CommitRecord {
            id: String::from("d2"),
            root: renamed_root.clone(),
            path: String::from("b.txt"),
            kind: CommitKind::Save,
            staged_name: String::from(".codepuppy-stage-d2"),
            aside_name: String::from(".codepuppy-aside-d2"),
            expected: ExpectedTarget::present_digest(RevisionToken::of_bytes(b"original-renamed"), None),
            desired: Some(RevisionToken::of_bytes(b"mine2")),
            was_mountpoint: false,
            over: None,
        };
        next_start.persist_journal(vec![ren_record], &Unread::default()).unwrap();
        fs::rename(&renamed_real, &away).unwrap();
        let _ = next_start.recover_pending(&NoPlatformFacts, &open_all);
        assert!(next_start.record_file().exists(), "record must stay while folder is renamed away");
        fs::rename(&away, &renamed_real).unwrap();
        assert_eq!(
            next_start.recover_pending_for(&renamed_root, &NoPlatformFacts, &open_all),
            vec![RecoveryVerdict::NotAppliedCleaned]
        );
        assert_eq!(fs::read_to_string(renamed_real.join("b.txt")).unwrap(), "original-renamed");
        assert!(!next_start.record_file().exists());

        // 3) A record whose folder never comes back does not hold up saving any other file.
        let never = CanonicalDirectory::new(scratch.0.join("never-returns").to_str().unwrap()).unwrap();
        let dead_record = CommitRecord {
            id: String::from("d3"),
            root: never,
            path: String::from("dead.txt"),
            kind: CommitKind::Save,
            staged_name: String::from(".codepuppy-stage-d3"),
            aside_name: String::from(".codepuppy-aside-d3"),
            expected: ExpectedTarget::present_digest(RevisionToken::of_bytes(b"old"), None),
            desired: Some(RevisionToken::of_bytes(b"new")),
            was_mountpoint: false,
            over: None,
        };
        next_start.persist_journal(vec![dead_record], &Unread::default()).unwrap();
        let other = scratch.0.join("other-project");
        fs::create_dir_all(&other).unwrap();
        let other_root = CanonicalDirectory::new(fs::canonicalize(&other).unwrap().to_str().unwrap()).unwrap();
        fs::write(Path::new(other_root.as_str()).join("ok.txt"), "v1").unwrap();
        next_start.replace(&other_root, "ok.txt", Some(b"v1"), b"v2").unwrap();
        assert_eq!(fs::read_to_string(Path::new(other_root.as_str()).join("ok.txt")).unwrap(), "v2");
        assert!(next_start.record_file().exists(), "dead folder record stays without blocking other files");

        // 4) A save to a file whose recovery stays unclear never writes blindly; another file in the same folder saves.
        struct FailDirSync(PathBuf);
        impl WriteHardening for FailDirSync {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, dir: &Path) -> io::Result<()> {
                if dir == self.0 { Err(io::Error::other("sync failed")) } else { Ok(()) }
            }
        }
        let unclear_dir = scratch.0.join("unclear");
        fs::create_dir_all(&unclear_dir).unwrap();
        let unclear_real = fs::canonicalize(&unclear_dir).unwrap();
        let unclear_root = CanonicalDirectory::new(unclear_real.to_str().unwrap()).unwrap();
        fs::write(unclear_real.join("stuck.txt"), "").unwrap();
        fs::write(unclear_real.join(".codepuppy-stage-d4"), "mine").unwrap();
        fs::write(unclear_real.join(".codepuppy-aside-d4"), "orig").unwrap();
        let (_, layout_u, _) = root("workspace-files-unclear-data");
        let stuck_store = store_in(&layout_u, Arc::new(FailDirSync(unclear_real.clone())), |_, _| Ok(()));
        stuck_store
            .persist_journal(
                vec![CommitRecord {
                    id: String::from("d4"),
                    root: unclear_root.clone(),
                    path: String::from("stuck.txt"),
                    kind: CommitKind::Save,
                    staged_name: String::from(".codepuppy-stage-d4"),
                    aside_name: String::from(".codepuppy-aside-d4"),
                    expected: ExpectedTarget::present_digest(RevisionToken::of_bytes(b"orig"), None),
                    desired: Some(RevisionToken::of_bytes(b"mine")),
                    was_mountpoint: false,
                    over: None,
                }],
                &Unread::default(),
            )
            .unwrap();
        let mut req = FileCommitRequest {
            root: &unclear_root,
            place: "stuck.txt",
            kind: CommitKind::Save,
            expected: ExpectedTarget::present_digest(RevisionToken::of_bytes(b"orig"), None),
            source: CommitSource::Bytes { bytes: b"blind", expected_bytes: Some(b"orig") },
        };
        assert_eq!(
            stuck_store.commit_file(&mut req, &NoPlatformFacts),
            CommitOutcome::Unknown(codepuppy_workspace::UnknownCommit::RollbackUnconfirmed {
                original_slot: CommitSlot::Target,
            })
        );
        assert!(stuck_store.record_file().exists(), "unclear record is kept");
        assert_eq!(fs::read_to_string(unclear_real.join("stuck.txt")).unwrap(), "orig");

        // 5) Same-file save waits while in-flight recovery finishes before inspecting/writing.
        struct HoldSyncOnce {
            target_dir: PathBuf,
            entered: Mutex<Option<std::sync::mpsc::Sender<()>>>,
            release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
            held: std::sync::atomic::AtomicBool,
        }
        impl WriteHardening for HoldSyncOnce {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, dir: &Path) -> io::Result<()> {
                if dir == self.target_dir && !self.held.swap(true, Ordering::SeqCst) {
                    if let Some(tx) = self.entered.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    if let Some(rx) = self.release.lock().unwrap().take() {
                        rx.recv_timeout(std::time::Duration::from_secs(5)).expect("release signal timed out");
                    }
                }
                Ok(())
            }
        }
        let wait_dir = scratch.0.join("wait-same");
        fs::create_dir_all(&wait_dir).unwrap();
        let wait_real = fs::canonicalize(&wait_dir).unwrap();
        let wait_root = CanonicalDirectory::new(wait_real.to_str().unwrap()).unwrap();
        fs::write(wait_real.join("shared.txt"), "").unwrap();
        fs::write(wait_real.join(".codepuppy-stage-d5"), "old-mine").unwrap();
        fs::write(wait_real.join(".codepuppy-aside-d5"), "recovered-orig").unwrap();
        let (_, layout_w, _) = root("workspace-files-wait-data");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let gate = Arc::new(HoldSyncOnce {
            target_dir: wait_real.clone(),
            entered: Mutex::new(Some(entered_tx)),
            release: Mutex::new(Some(release_rx)),
            held: std::sync::atomic::AtomicBool::new(false),
        });
        let wait_store = store_in(&layout_w, Arc::clone(&gate) as Arc<dyn WriteHardening>, |_, _| Ok(()));
        wait_store
            .persist_journal(
                vec![CommitRecord {
                    id: String::from("d5"),
                    root: wait_root.clone(),
                    path: String::from("shared.txt"),
                    kind: CommitKind::Save,
                    staged_name: String::from(".codepuppy-stage-d5"),
                    aside_name: String::from(".codepuppy-aside-d5"),
                    expected: ExpectedTarget::present_digest(RevisionToken::of_bytes(b"recovered-orig"), None),
                    desired: Some(RevisionToken::of_bytes(b"old-mine")),
                    was_mountpoint: false,
                    over: None,
                }],
                &Unread::default(),
            )
            .unwrap();
        let rec_store = wait_store.clone();
        let rec_root = wait_root.clone();
        let rec_thread =
            std::thread::spawn(move || rec_store.recover_pending_for(&rec_root, &NoPlatformFacts, &open_all));
        entered_rx.recv_timeout(std::time::Duration::from_secs(5)).expect("recovery sync did not start");
        let save_store = wait_store.clone();
        let save_root = wait_root.clone();
        let save_thread =
            std::thread::spawn(move || save_store.replace(&save_root, "shared.txt", Some(b"recovered-orig"), b"after"));
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(!save_thread.is_finished(), "save to the same file must wait for in-flight recovery");
        release_tx.send(()).unwrap();
        assert_eq!(rec_thread.join().unwrap(), vec![RecoveryVerdict::NotAppliedCleaned]);
        save_thread.join().unwrap().unwrap();
        assert_eq!(fs::read_to_string(wait_real.join("shared.txt")).unwrap(), "after");
    }

    #[test]
    fn rule_counterexamples_1_to_4_for_document_and_file_commits() {
        use std::sync::atomic::AtomicUsize;

        let (scratch, layout, _) = root("rule-counterexamples-1-4");
        let dir = scratch.0.join("doc");
        fs::create_dir_all(&dir).unwrap();
        let doc_root = CanonicalDirectory::new(fs::canonicalize(&dir).unwrap().to_str().unwrap()).unwrap();
        let commit_bytes = |hardening: Arc<dyn WriteHardening>, name: &str, expected: &[u8], bytes: &[u8]| {
            let store = store_in(&layout, hardening, |_, _| Ok(()));
            let mut req = FileCommitRequest {
                root: &doc_root,
                place: name,
                kind: CommitKind::Save,
                expected: ExpectedTarget::present_digest(RevisionToken::of_bytes(expected), None),
                source: CommitSource::Bytes { bytes, expected_bytes: Some(expected) },
            };
            store.commit_file_with_location(&mut req, &NoPlatformFacts)
        };

        // CE 1: after an exchange conflict, a third writer's update before rollback must not be erased.
        let ce1 = dir.join("ce1.json");
        fs::write(&ce1, "v0").unwrap();
        struct Ce1Hook(AtomicUsize);
        impl WriteHardening for Ce1Hook {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
                if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                    fs::write(other, "v1-lang")?;
                    SwapHardening.exchange(one, other)?;
                    fs::write(other, "v2-lang-sidebar")?;
                    return Ok(());
                }
                SwapHardening.exchange(one, other)
            }
        }
        let (out1, _) = commit_bytes(Arc::new(Ce1Hook(AtomicUsize::new(0))), "ce1.json", b"v0", b"v0-model");
        assert_eq!(
            out1,
            CommitOutcome::Changed {
                match_kind: TargetMatch::OtherContent,
                unproven: vec![UnprovenWindow::DisplacedVersionKept],
            }
        );
        assert_eq!(fs::read_to_string(&ce1).unwrap(), "v2-lang-sidebar");

        // CE 2: Windows ReplaceFileW-style port (sibling backup reclaimed into staged) protects concurrent writers.
        let ce2 = dir.join("ce2.json");
        fs::write(&ce2, "v0").unwrap();
        struct WindowsReplacePortMock {
            lock: Mutex<()>,
            inject_once: std::sync::atomic::AtomicBool,
        }
        impl WriteHardening for WindowsReplacePortMock {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
                let _g = self.lock.lock().unwrap();
                if !self.inject_once.swap(true, Ordering::SeqCst) {
                    fs::write(other, "v1-other-proc")?;
                }
                let backup =
                    one.with_file_name(format!("{COMMIT_WINBAK_PREFIX}{}", one.file_name().unwrap().to_str().unwrap()));
                fs::rename(other, &backup)?;
                fs::rename(one, other)?;
                fs::rename(&backup, one)
            }
        }
        let win_port = Arc::new(WindowsReplacePortMock {
            lock: Mutex::new(()),
            inject_once: std::sync::atomic::AtomicBool::new(false),
        });
        let (out2_win, _) = commit_bytes(win_port, "ce2.json", b"v0", b"v0-mine");
        assert_eq!(out2_win, CommitOutcome::Changed { match_kind: TargetMatch::OtherContent, unproven: Vec::new() });
        assert_eq!(fs::read_to_string(&ce2).unwrap(), "v1-other-proc");

        // CE 3: failed rollback keeps displaced original in staged and reports Unknown + real staged path.
        let ce3 = dir.join("ce3.json");
        fs::write(&ce3, "v0").unwrap();
        struct FailRollbackWritableDir(AtomicUsize);
        impl WriteHardening for FailRollbackWritableDir {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
                if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                    fs::write(other, "{corrupt-orig")?;
                    return SwapHardening.exchange(one, other);
                }
                Err(io::Error::from(ErrorKind::PermissionDenied))
            }
        }
        let (out3, staged3) =
            commit_bytes(Arc::new(FailRollbackWritableDir(AtomicUsize::new(0))), "ce3.json", b"v0", b"v0-mine");
        assert_eq!(
            out3,
            CommitOutcome::Unknown(UnknownCommit::RollbackUnconfirmed { original_slot: CommitSlot::Staged })
        );
        let staged3 = staged3.unwrap();
        assert_eq!(
            fs::read(&staged3).unwrap(),
            b"{corrupt-orig",
            "displaced original kept in staged on failed rollback"
        );
        let _ = fs::remove_file(&staged3);

        // CE 4: EINVAL, ENOSYS, ENOTSUP, EOPNOTSUPP all fall back cleanly to non-exchange placement.
        let ce4 = dir.join("ce4.json");
        fs::write(&ce4, "start").unwrap();
        struct RawErrno(i32);
        impl WriteHardening for RawErrno {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, _: &Path, _: &Path) -> io::Result<()> {
                Err(io::Error::from_raw_os_error(self.0))
            }
        }
        let mut prev = b"start".to_vec();
        for errno in [22, 38, 45, 78, 95, 102] {
            let next = format!("after-{errno}").into_bytes();
            let (out4, _) = commit_bytes(Arc::new(RawErrno(errno)), "ce4.json", &prev, &next);
            assert_eq!(
                out4,
                CommitOutcome::Saved { new_identity: None, unproven: vec![UnprovenWindow::NonExchangePlaceholderGap] },
                "errno {errno} must fall back"
            );
            assert_eq!(fs::read(&ce4).unwrap(), next);
            prev = next;
        }
    }

    /// The record of a save that was cut off is all that says where the file of the user is. While it cannot be read
    /// other files are saved as ever, and once it can be it is followed.
    #[test]
    fn records_that_cannot_be_read_for_now_are_never_written_over_and_are_followed_later() {
        let (scratch, layout, _) = root("workspace-files-closed-records");
        let work = scratch.0.join("project");
        fs::create_dir_all(&work).unwrap();
        let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
        let file = work.join("a.txt");
        fs::write(&file, "one").unwrap();
        let hardening =
            Arc::new(KilledAfterExchange { kill_once: std::sync::atomic::AtomicBool::new(true), write_theirs: true });
        let store = store_in(&layout, hardening as Arc<dyn WriteHardening>, |_, _| Ok(()));
        let cut_off = || store.replace(&folder, "a.txt", Some(b"one"), b"mine").unwrap();
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(cut_off)).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "mine", "what they wrote meanwhile lies beside it");
        let records = store.record_file().to_path_buf();
        let was = fs::read(&records).unwrap();

        let open = out_of_reach(&records);
        let next_start = store_in(&layout, Arc::new(SwapHardening), |_, _| Ok(()));
        assert_eq!(next_start.recover_pending(&NoPlatformFacts, &open_all), vec![RecoveryVerdict::LeftUncertain]);
        for text in ["other", "other again"] {
            let before = fs::read(work.join("b.txt")).ok();
            next_start.replace(&folder, "b.txt", before.as_deref(), text.as_bytes()).unwrap();
        }
        open();
        assert_eq!(fs::read(&records).unwrap(), was, "nobody wrote over what nobody could read");
        let verdicts = next_start.recover_pending_for(&folder, &NoPlatformFacts, &open_all);
        assert_eq!(verdicts, vec![RecoveryVerdict::ConflictRecovered]);
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
        assert_eq!(fs::read_dir(&work).unwrap().count(), 2, "a.txt and b.txt");
        assert_eq!(fs::read_dir(records.parent().unwrap()).unwrap().count(), 0, "no record is left");
    }

    /// Two saves are cut off, the second one while nobody can read the record of the first. Both are followed.
    #[test]
    fn a_save_that_is_cut_off_beside_closed_records_is_followed_with_them() {
        let (scratch, layout, _) = root("workspace-files-two-records");
        // Another process counts its saves from the start again.
        let next_run = |hardening: Arc<dyn WriteHardening>| {
            let records = layout.path(LayoutKey::State).join(FILE_COMMITS_FILE);
            RECORD_BOOKS.lock().unwrap().remove(&records);
            store_in(&layout, hardening, |_, _| Ok(()))
        };
        let cut_off = |project: &str| {
            let work = scratch.0.join(project);
            fs::create_dir_all(&work).unwrap();
            let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
            fs::write(work.join("a.txt"), "one").unwrap();
            let hardening =
                KilledAfterExchange { kill_once: std::sync::atomic::AtomicBool::new(true), write_theirs: true };
            let store = next_run(Arc::new(hardening));
            let save = || store.replace(&folder, "a.txt", Some(b"one"), b"mine").unwrap();
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(save)).is_err());
            store.record_file().to_path_buf()
        };
        let records = cut_off("one");
        let open = out_of_reach(&records);
        cut_off("other");
        open();
        let next_start = next_run(Arc::new(SwapHardening));
        let followed = next_start.recover_pending(&NoPlatformFacts, &open_all);
        assert_eq!(followed, vec![RecoveryVerdict::ConflictRecovered; 2]);
        for project in ["one", "other"].map(|project| scratch.0.join(project)) {
            assert_eq!(fs::read_to_string(project.join("a.txt")).unwrap(), "theirs", "{project:?}");
            assert_eq!(fs::read_dir(&project).unwrap().count(), 1);
        }
        assert_eq!(fs::read_dir(records.parent().unwrap()).unwrap().count(), 0);
    }

    /// The file `a.txt` with `one` in it, which a save of `mine` replaced and was cut off right then. With `is_theirs`
    /// somebody else wrote `theirs` there just before, which lies beside it now.
    fn cut_off(name: &str, is_theirs: bool) -> (Root, ResolvedDataLayout, PathBuf, CanonicalDirectory) {
        let (scratch, layout, _) = root(name);
        let work = scratch.0.join("project");
        fs::create_dir_all(&work).unwrap();
        let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
        fs::write(work.join("a.txt"), "one").unwrap();
        let hardening =
            KilledAfterExchange { kill_once: std::sync::atomic::AtomicBool::new(true), write_theirs: is_theirs };
        let store = store_in(&layout, Arc::new(hardening), |_, _| Ok(()));
        let save = || store.replace(&folder, "a.txt", Some(b"one"), b"mine").unwrap();
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(save)).is_err());
        (scratch, layout, work, folder)
    }

    /// What `a.txt` holds, and what lies beside it.
    fn holds(work: &Path) -> (String, Vec<String>) {
        let names = fs::read_dir(work).unwrap().map(|entry| entry.unwrap().path());
        let (file, beside): (Vec<_>, Vec<_>) = names.partition(|path| path.ends_with("a.txt"));
        let read = |path: &PathBuf| fs::read_to_string(path).unwrap();
        (file.iter().map(read).collect(), beside.iter().map(read).collect())
    }

    /// What somebody else wrote while a save was cut off lies only in the copy beside the file. The user saves there
    /// again before the record can be read: both stay, and no later save waits for it.
    #[test]
    fn what_somebody_else_wrote_stays_beside_the_file_until_it_is_taken_over() {
        let (_scratch, layout, work, folder) = cut_off("workspace-files-theirs-stays", true);
        let store = store_in(&layout, Arc::new(SwapHardening), |_, _| Ok(()));
        let state = store.record_file().parent().unwrap().to_path_buf();
        let open = out_of_reach(store.record_file());
        let follow = || store.recover_pending_for(&folder, &NoPlatformFacts, &open_all);
        assert_eq!(follow(), vec![RecoveryVerdict::LeftUncertain]);
        store.replace(&folder, "a.txt", Some(b"mine"), b"mine2").unwrap();
        open();

        let theirs = || vec![String::from("theirs")];
        // The last one is what the save that was cut off wrote. It is no reason to undo it now.
        for (before, text) in [("mine2", "mine3"), ("mine3", "mine")] {
            for _ in 0..2 {
                follow();
                assert_eq!(holds(&work), (before.to_owned(), theirs()));
            }
            store.replace(&folder, "a.txt", Some(before.as_bytes()), text.as_bytes()).unwrap();
            assert_eq!(holds(&work), (text.to_owned(), theirs()));
        }
        follow();
        assert_eq!(holds(&work), (String::from("mine"), theirs()));
        assert_eq!(fs::read_dir(&state).unwrap().count(), 1, "what says where it belongs");

        store.replace(&folder, "a.txt", Some(b"mine"), b"theirs").unwrap();
        follow();
        assert_eq!(holds(&work), (String::from("theirs"), Vec::new()));
        assert_eq!(fs::read_dir(&state).unwrap().count(), 0);
    }

    /// `a.txt` with `one` in it, which another program has open to write into.
    fn open_elsewhere(name: &str) -> (Root, ResolvedDataLayout, PathBuf, CanonicalDirectory, fs::File) {
        let (scratch, layout, _) = root(name);
        let work = scratch.0.join("project");
        fs::create_dir_all(&work).unwrap();
        let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
        fs::write(work.join("a.txt"), "one").unwrap();
        let other = fs::OpenOptions::new().append(true).open(work.join("a.txt")).unwrap();
        (scratch, layout, work, folder, other)
    }

    /// Every start and every look from now on finds `file` in `a.txt`, and beside it `one and more`, which it tells of
    /// with why it is there.
    fn stays_beside(layout: &ResolvedDataLayout, work: &Path, folder: &CanonicalDirectory, file: &str, why: KeptAs) {
        for _ in 0..2 {
            let store = store_in(layout, Arc::new(Counting::default()), |_, _| Ok(()));
            store.recover_pending_for(folder, &NoPlatformFacts, &open_all);
            assert_eq!(holds(work), (file.to_owned(), vec![String::from("one and more")]));
            let beside = store.beside(folder);
            let [told] = beside["a.txt"].as_slice() else { panic!("{beside:?}") };
            assert_eq!(fs::read_to_string(work.join(&told.place)).unwrap(), "one and more");
            assert_eq!(told.as_what, why);
        }
    }

    /// Where no two names can change places a save moves the file aside. Another program has it open, and a third one
    /// makes a new file at its place right then. What the first writes when all that is over lies beside the file: after
    /// the save that was refused, and after the next start when the application ended in the middle of it.
    #[test]
    fn what_a_program_writes_later_into_a_file_that_was_moved_aside_is_not_lost() {
        for ends in [false, true] {
            let (_scratch, layout, work, folder, mut other) = open_elsewhere("workspace-files-moved-while-open");
            at_the_next_move(true, move |file| {
                fs::write(file, "theirs").unwrap();
                assert!(!ends, "the application ends");
            });
            let store = store_in(&layout, Arc::new(Counting::default()), |_, _| Ok(()));
            let save = || store.replace(&folder, "a.txt", Some(b"one"), b"mine");
            let saved = std::panic::catch_unwind(std::panic::AssertUnwindSafe(save));
            assert_eq!(saved.ok(), (!ends).then(|| Err(MutationFailure::definite(FileFailure::Changed))));
            // Whatever is tidied away is gone by now.
            store.recover_pending_for(&folder, &NoPlatformFacts, &open_all);
            io::Write::write_all(&mut other, b" and more").unwrap();
            stays_beside(&layout, &work, &folder, "theirs", KeptAs::Conflict);
        }
    }

    /// The system says of every file that a program can write into it.
    struct StillOpen;
    impl FolderFilesPort for StillOpen {
        fn list(
            &self,
            root: &CanonicalDirectory,
            expanded: &BTreeSet<String>,
            limits: &TreeLimits,
        ) -> Result<Vec<TreeRow>, FileFailure> {
            NoPlatformFacts.list(root, expanded, limits)
        }
        fn place(&self, root: &CanonicalDirectory, path: &str) -> Result<String, FileFailure> {
            NoPlatformFacts.place(root, path)
        }
        fn real(&self, root: &CanonicalDirectory, path: &str) -> Result<PathBuf, FileFailure> {
            NoPlatformFacts.real(root, path)
        }
        fn read(&self, root: &CanonicalDirectory, path: &str) -> Result<Vec<u8>, FileFailure> {
            NoPlatformFacts.read(root, path)
        }
        fn is_open_to_write(&self, _: &Path) -> bool {
            true
        }
    }

    /// The same when nothing comes in between and the save goes through, with either way to put the new version in place.
    /// What Git brings back leaves nothing: the user does not want what was there.
    #[test]
    fn what_a_program_writes_later_into_a_file_that_was_replaced_is_not_lost() {
        let ways: [Arc<dyn WriteHardening>; 2] = [Arc::new(SwapHardening), Arc::new(Counting::default())];
        for (way, kind) in ways
            .into_iter()
            .flat_map(|way| [CommitKind::Save, CommitKind::GitRestore].map(|kind| (Arc::clone(&way), kind)))
        {
            let (_scratch, layout, work, folder, mut other) = open_elsewhere("workspace-files-replaced-while-open");
            let store = store_in(&layout, way, |_, _| Ok(()));
            let mut request = FileCommitRequest {
                root: &folder,
                place: "a.txt",
                kind,
                expected: ExpectedTarget::present_digest(RevisionToken::of_bytes(b"one"), None),
                source: CommitSource::Bytes { bytes: b"mine", expected_bytes: Some(b"one") },
            };
            let saved = store.commit_file(&mut request, &StillOpen);
            assert!(matches!(saved, CommitOutcome::Saved { .. }), "{saved:?}");
            io::Write::write_all(&mut other, b" and more").unwrap();
            if kind == CommitKind::GitRestore {
                assert_eq!((holds(&work), store.has_records()), ((String::from("mine"), Vec::new()), false));
                continue;
            }
            stays_beside(&layout, &work, &folder, "mine", KeptAs::StillOpen);

            // The user takes it over. It goes when nobody can write into it any more, and not before.
            store.replace(&folder, "a.txt", Some(b"mine"), b"one and more").unwrap();
            store.recover_pending_for(&folder, &StillOpen, &open_all);
            stays_while_open(&store, &folder, &work);
            store.recover_pending_for(&folder, &NoPlatformFacts, &open_all);
            assert_eq!((holds(&work).1.len(), store.has_records()), (0, false));
        }
    }

    fn stays_while_open(store: &WorkspaceFileStore, folder: &CanonicalDirectory, work: &Path) {
        assert_eq!((holds(work).1.len(), store.beside(folder)["a.txt"].len()), (1, 1));
    }

    /// Windows moves a file away before the new one takes its place. It was cut off in between.
    #[test]
    fn a_file_that_was_moved_away_and_not_replaced_is_put_back() {
        let (_scratch, layout, work, _) = cut_off("workspace-files-moved-away", false);
        let copy = fs::read_dir(&work).unwrap().map(|entry| entry.unwrap().path());
        let copy = copy.into_iter().find(|path| !path.ends_with("a.txt")).unwrap();
        let moved = format!("{COMMIT_WINBAK_PREFIX}{}", copy.file_name().unwrap().to_str().unwrap());
        fs::rename(&copy, work.join(moved)).unwrap();
        fs::rename(work.join("a.txt"), &copy).unwrap();
        let store = store_in(&layout, Arc::new(SwapHardening), |_, _| Ok(()));
        store.recover_pending(&NoPlatformFacts, &open_all);
        assert_eq!(holds(&work), (String::from("one"), Vec::new()));
    }

    /// A save that is cut off while it writes its copy leaves nothing of that, whatever the file holds by then.
    #[test]
    fn half_a_copy_of_its_own_is_nobody_elses_words() {
        let (scratch, layout, _) = root("workspace-files-half-a-copy");
        let work = scratch.0.join("project");
        fs::create_dir_all(&work).unwrap();
        let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
        fs::write(work.join("a.txt"), "one").unwrap();
        let cut = |_: &Path, copy: &Path| {
            fs::write(copy, "mi")?;
            panic!("cut off");
        };
        let store = store_in(&layout, Arc::new(SwapHardening), cut);
        let save = || store.replace(&folder, "a.txt", Some(b"one"), b"mine").unwrap();
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(save)).is_err());
        fs::write(work.join("a.txt"), "theirs").unwrap();
        let store = store_in(&layout, Arc::new(SwapHardening), |_, _| Ok(()));
        store.recover_pending(&NoPlatformFacts, &open_all);
        assert_eq!(holds(&work), (String::from("theirs"), Vec::new()));
        assert!(!store.has_records());
    }

    /// Nobody can say which files the records have. A save goes on as ever: it is recorded in a file nobody has, and
    /// what was recorded before is followed with it later.
    #[test]
    fn a_save_is_never_refused_because_the_records_cannot_be_listed() {
        let (_scratch, layout, work, folder) = cut_off("workspace-files-unlisted", true);
        let store = store_in(&layout, Arc::new(SwapHardening), |_, _| Ok(()));
        let state = store.record_file().parent().unwrap().to_path_buf();
        let records = || {
            let mut all: Vec<_> = fs::read_dir(&state).unwrap().map(|entry| entry.unwrap().path()).collect();
            all.sort();
            all.into_iter().map(|path| (fs::read(&path).unwrap(), path)).collect::<Vec<_>>()
        };
        let before = records();

        let listed = unlisted();
        assert_eq!(store.replace(&folder, "b.txt", None, b"new"), Ok(()));
        assert_eq!(store.replace(&folder, "b.txt", Some(b"new"), b"newer"), Ok(()));
        listed();
        assert_eq!(records(), before, "what is over is recorded no more, and nothing was written over");

        // One that is cut off too, and another one in the same run.
        let killed = KilledAfterExchange { kill_once: std::sync::atomic::AtomicBool::new(true), write_theirs: true };
        let killed = store_in(&layout, Arc::new(killed), |_, _| Ok(()));
        let listed = unlisted();
        let save = || killed.replace(&folder, "b.txt", Some(b"newer"), b"mine").unwrap();
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(save)).is_err());
        assert_eq!(store.replace(&folder, "c.txt", None, b"c"), Ok(()));
        listed();
        assert_eq!((records().len(), records().contains(&before[0])), (2, true));

        let verdicts = store.recover_pending(&NoPlatformFacts, &open_all);
        assert_eq!(verdicts, vec![RecoveryVerdict::ConflictRecovered; 2]);
        assert_eq!(fs::read_to_string(work.join("b.txt")).unwrap(), "theirs");
        fs::remove_file(work.join("b.txt")).unwrap();
        fs::remove_file(work.join("c.txt")).unwrap();
        assert_eq!(holds(&work), (String::from("theirs"), Vec::new()));
        assert_eq!(records(), []);
    }

    /// What is no list of records, now or later, stays as it is, and every save goes on.
    #[test]
    fn a_damaged_list_of_records_stays_and_the_next_one_lies_beside_it() {
        let (scratch, layout, hardening) = root("workspace-files-damaged-records");
        let work = scratch.0.join("project");
        fs::create_dir_all(&work).unwrap();
        let folder = CanonicalDirectory::new(work.to_str().unwrap()).unwrap();
        let store = store_in(&layout, hardening as Arc<dyn WriteHardening>, |_, _| Ok(()));
        fs::create_dir_all(store.record_file().parent().unwrap()).unwrap();
        fs::write(store.record_file(), "{\"v\":1,\"records\":[{").unwrap();
        assert_eq!(store.replace(&folder, "a.txt", None, b"mine"), Ok(()));
        assert_eq!(store.replace(&folder, "a.txt", Some(b"mine"), b"mine too"), Ok(()));
        assert_eq!(fs::read_to_string(store.record_file()).unwrap(), "{\"v\":1,\"records\":[{");
        assert_eq!(fs::read_dir(store.record_file().parent().unwrap()).unwrap().count(), 1);
        assert!(store.recover_pending(&NoPlatformFacts, &open_all).is_empty(), "nothing is waited for");
    }
}
