//! Writes the files the user edits in an open folder: whole, guarded against concurrent edits,
//! made durable, with the permissions the file had, and recoverable after a process kill (I-45).
//!
//! Every commit decision (target comparison, guarded rollback, non-exchange fallback, and crash
//! recovery) lives in `codepuppy_workspace::commit`. This module prepares files on disk and runs
//! the actions that domain machine emits.

use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, RevisionToken, Sha256Hasher};
use codepuppy_workspace::{
    COMMIT_ASIDE_PREFIX, COMMIT_INTENT_PREFIX, COMMIT_STAGE_PREFIX, COMMIT_WINBAK_PREFIX, CommitAction, CommitIntent,
    CommitMachine, CommitOutcome, CommitSlot, CommitStepResult, ExchangeResult, ExpectedTarget, FileCommitRequest,
    FileFailure, FileReplacePort, FolderFilesPort, FreePlaceKind, MoveAsideResult, ObjectIdentity, ObjectKind,
    PlaceFreeResult, RecoveryAction, RecoveryMachine, RecoveryVerdict, TargetMatch, TargetState, TreeLimits, TreeRow,
};

use crate::io::{WriteHardening, classify};

/// Maximum symlink hops followed while resolving a workspace target inside its root.
const MAX_SYMLINK_HOPS: usize = 40;
/// Streaming hash buffer size so 50 MB+ files need no extra full-file copy in memory.
const HASH_CHUNK_BYTES: usize = 256 * 1024;
/// Marker prefix placed by platform `exchange` when a partial failure leaves target state unknown.
const UNCERTAIN_EXCHANGE_MARKER: &str = "file-commit-uncertain";

/// Gives the second file the permissions of the first, and refuses when nobody may write that one.
pub type KeepPermissions = fn(&Path, &Path) -> io::Result<()>;

static NEXT_COMMIT_SEQ: AtomicU64 = AtomicU64::new(1);

fn active_commits() -> &'static Mutex<HashSet<u64>> {
    static ACTIVE: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(HashSet::new()))
}

struct ActiveCommitGuard(u64);

impl ActiveCommitGuard {
    fn acquire(seq: u64) -> Self {
        active_commits().lock().unwrap_or_else(PoisonError::into_inner).insert(seq);
        Self(seq)
    }
}

impl Drop for ActiveCommitGuard {
    fn drop(&mut self) {
        active_commits().lock().unwrap_or_else(PoisonError::into_inner).remove(&self.0);
    }
}

#[derive(Clone)]
pub struct WorkspaceFileStore {
    hardening: Arc<dyn WriteHardening>,
    keep_permissions: KeepPermissions,
}

impl std::fmt::Debug for WorkspaceFileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceFileStore").finish_non_exhaustive()
    }
}

impl WorkspaceFileStore {
    pub fn new(hardening: Arc<dyn WriteHardening>, keep_permissions: KeepPermissions) -> Self {
        Self { hardening, keep_permissions }
    }

    /// Recovers and cleans up any dead-process commit intents and orphan temp files in `directory`.
    pub fn recover_directory(&self, directory: &Path, files: &dyn FolderFilesPort) -> Vec<RecoveryVerdict> {
        let Ok(entries) = fs::read_dir(directory) else {
            return Vec::new();
        };
        let mut intents = Vec::new();
        let mut orphan_temps = Vec::new();
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with(COMMIT_INTENT_PREFIX) {
                intents.push((name, entry.path()));
            } else if name.starts_with(COMMIT_STAGE_PREFIX)
                || name.starts_with(COMMIT_ASIDE_PREFIX)
                || name.starts_with(COMMIT_WINBAK_PREFIX)
            {
                orphan_temps.push((name, entry.path()));
            }
        }
        intents.sort_by(|a, b| a.0.cmp(&b.0));

        let mut handled_temps = HashSet::new();
        let mut verdicts = Vec::new();
        for (_, intent_path) in intents {
            let Ok(bytes) = fs::read(&intent_path) else {
                continue;
            };
            let Some(intent) = CommitIntent::decode(&bytes) else {
                let _ = fs::remove_file(&intent_path);
                continue;
            };
            let winbak_name = format!("{COMMIT_WINBAK_PREFIX}{}", intent.staged_name);
            if is_commit_live(intent.pid, intent.seq, files) {
                handled_temps.insert(intent.staged_name);
                handled_temps.insert(intent.aside_name);
                handled_temps.insert(winbak_name);
                continue;
            }
            handled_temps.insert(intent.staged_name.clone());
            handled_temps.insert(intent.aside_name.clone());
            handled_temps.insert(winbak_name.clone());
            let staged_path = directory.join(&intent.staged_name);
            let winbak_path = directory.join(&winbak_name);
            if fs::symlink_metadata(&staged_path).is_err() && fs::symlink_metadata(&winbak_path).is_ok() {
                let _ = fs::rename(&winbak_path, &staged_path);
            }
            if let Some(verdict) = self.recover_intent(directory, &intent_path, &intent, files) {
                verdicts.push(verdict);
            }
            let _ = fs::remove_file(&winbak_path);
        }

        // Remove stray staged/aside temp files left by a process killed before writing its intent file.
        for (name, path) in orphan_temps {
            if handled_temps.contains(&name) {
                continue;
            }
            if let Some((pid, seq)) = parse_temp_owner(&name)
                && !is_commit_live(pid, seq, files)
            {
                let _ = fs::remove_file(path);
            }
        }
        verdicts
    }

    fn recover_intent(
        &self,
        directory: &Path,
        intent_path: &Path,
        intent: &CommitIntent,
        files: &dyn FolderFilesPort,
    ) -> Option<RecoveryVerdict> {
        let paths = CommitPaths {
            parent: directory.to_path_buf(),
            target: directory.join(&intent.target_name),
            staged: directory.join(&intent.staged_name),
            aside: directory.join(&intent.aside_name),
            intent: intent_path.to_path_buf(),
        };
        let (mut machine, mut action) = RecoveryMachine::start(intent)?;
        loop {
            let result = match action {
                RecoveryAction::Inspect(slot) => CommitStepResult::Inspected(inspect_slot(paths.slot(slot), files)),
                RecoveryAction::Exchange => {
                    CommitStepResult::Exchanged(self.run_exchange(&paths.staged, &paths.target))
                }
                RecoveryAction::PlaceWhereFree { from } => {
                    CommitStepResult::PlacedWhereFree(self.place_where_free(paths.slot(from), &paths.target, files))
                }
                RecoveryAction::Remove(slot) => {
                    let _ = fs::remove_file(paths.slot(slot));
                    CommitStepResult::Removed
                }
                RecoveryAction::RemoveIntent => {
                    let _ = fs::remove_file(&paths.intent);
                    CommitStepResult::Removed
                }
                RecoveryAction::Finish(verdict) => return Some(verdict),
            };
            action = machine.step(result);
        }
    }

    fn commit_internal(&self, request: &FileCommitRequest<'_>, files: &dyn FolderFilesPort) -> CommitOutcome {
        let target = match resolve_target_within_root(Path::new(request.root.as_str()), request.place) {
            Ok(target) => target,
            Err(failure) => return CommitOutcome::Failed(failure),
        };
        let Some(parent) = target.parent().map(Path::to_path_buf) else {
            return CommitOutcome::Failed(FileFailure::NotAFile);
        };
        let Some(target_name) = target.file_name().and_then(|name| name.to_str()).map(str::to_owned) else {
            return CommitOutcome::Failed(FileFailure::NotAFile);
        };

        // Never create missing parent directories unless creating a new file (expected absent).
        if !parent.exists() {
            if request.expected_bytes.is_some() {
                return CommitOutcome::Changed { match_kind: TargetMatch::Absent };
            }
            if let Err(error) = fs::create_dir_all(&parent) {
                return CommitOutcome::Failed(FileFailure::from(classify(&error)));
            }
        } else {
            // Clean up any dead commit artifacts in this folder before preparing ours.
            let _ = self.recover_directory(&parent, files);
        }

        let target_exists = fs::symlink_metadata(&target).is_ok();
        let pid = std::process::id();
        let CreatedStage { seq, path: staged, file: mut staged_file, guard: _active_guard } =
            match create_unique_stage(&parent, pid) {
                Ok(created) => created,
                Err(failure) => return CommitOutcome::Failed(failure),
            };
        let staged_name = format!("{COMMIT_STAGE_PREFIX}{pid}-{seq}");
        let aside_name = format!("{COMMIT_ASIDE_PREFIX}{pid}-{seq}");
        let intent_name = format!("{COMMIT_INTENT_PREFIX}{pid}-{seq}");
        let paths = CommitPaths {
            parent: parent.clone(),
            target: target.clone(),
            staged: staged.clone(),
            aside: parent.join(&aside_name),
            intent: parent.join(&intent_name),
        };

        // Stage the new bytes, keeping the existing file's permissions and refusing readonly targets.
        let staged_ok = (|| -> io::Result<()> {
            if target_exists {
                (self.keep_permissions)(&paths.target, &paths.staged)?;
            }
            staged_file.write_all(request.bytes)?;
            staged_file.sync_all()
        })();
        drop(staged_file);
        if let Err(error) = staged_ok {
            let _ = fs::remove_file(&paths.staged);
            return CommitOutcome::Failed(FileFailure::from(classify(&error)));
        }

        let desired_version = RevisionToken::of_bytes(request.bytes);
        let staged_identity = files
            .identity_moves_with_object()
            .then(|| files.object_facts(&paths.staged).and_then(|facts| facts.identity))
            .flatten();
        let expected = match request.expected_bytes {
            Some(bytes) => {
                ExpectedTarget::Present { version: RevisionToken::of_bytes(bytes), identity: request.expected_identity }
            }
            None => ExpectedTarget::Absent,
        };
        let intent = CommitIntent::new(
            pid,
            seq,
            target_name,
            staged_name,
            aside_name,
            &expected,
            &desired_version,
            staged_identity,
        );

        let (mut machine, mut action) = CommitMachine::start(expected, desired_version, staged_identity);
        loop {
            let step = match action {
                CommitAction::Inspect(slot) => CommitStepResult::Inspected(inspect_slot(paths.slot(slot), files)),
                CommitAction::WriteIntent => CommitStepResult::IntentWritten(write_intent(&paths.intent, &intent)),
                CommitAction::Exchange => CommitStepResult::Exchanged(self.run_exchange(&paths.staged, &paths.target)),
                CommitAction::MoveTargetToAside => {
                    CommitStepResult::MovedToAside(move_target_to_aside(&paths.target, &paths.aside))
                }
                CommitAction::PlaceWhereFree { from } => {
                    CommitStepResult::PlacedWhereFree(self.place_where_free(paths.slot(from), &paths.target, files))
                }
                CommitAction::Remove(slot) => {
                    let _ = fs::remove_file(paths.slot(slot));
                    CommitStepResult::Removed
                }
                CommitAction::RemoveIntent => {
                    let _ = fs::remove_file(&paths.intent);
                    CommitStepResult::Removed
                }
                CommitAction::SyncDirectory => CommitStepResult::Synced(
                    self.hardening.sync_directory(&paths.parent).map_err(|error| FileFailure::from(classify(&error))),
                ),
                CommitAction::Finish(outcome) => return outcome,
            };
            action = machine.step(step);
        }
    }

    fn run_exchange(&self, staged: &Path, target: &Path) -> ExchangeResult {
        match self.hardening.exchange(staged, target) {
            Ok(()) => ExchangeResult::Swapped,
            Err(error) if error.kind() == ErrorKind::NotFound => ExchangeResult::TargetMissing,
            Err(error) if error.kind() == ErrorKind::Unsupported => ExchangeResult::Unsupported,
            Err(error) if error.to_string().contains(UNCERTAIN_EXCHANGE_MARKER) => ExchangeResult::Unknown,
            Err(error) => ExchangeResult::Failed(FileFailure::from(classify(&error))),
        }
    }

    fn place_where_free(&self, from: &Path, to: &Path, files: &dyn FolderFilesPort) -> PlaceFreeResult {
        if let Some(placed) = files.place_where_free(from, to) {
            return placed;
        }
        match fs::hard_link(from, to) {
            Ok(()) => {
                let _ = fs::remove_file(from);
                return PlaceFreeResult::Placed(FreePlaceKind::AtomicHardLink);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => return PlaceFreeResult::AlreadyExists,
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::Unsupported | ErrorKind::InvalidInput | ErrorKind::PermissionDenied
                ) => {}
            Err(error) => return PlaceFreeResult::Failed(FileFailure::from(classify(&error))),
        }
        match self.hardening.rename_exclusive(from, to) {
            Ok(()) => return PlaceFreeResult::Placed(FreePlaceKind::AtomicExclusiveRename),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => return PlaceFreeResult::AlreadyExists,
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::Unsupported | ErrorKind::InvalidInput | ErrorKind::PermissionDenied
                ) => {}
            Err(error) => return PlaceFreeResult::Failed(FileFailure::from(classify(&error))),
        }
        // Fallback for filesystems without hard links or exclusive rename (e.g. macOS exFAT):
        // O_CREAT | O_EXCL guarantees we never overwrite a concurrent creator.
        let mut dst = match OpenOptions::new().write(true).create_new(true).open(to) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => return PlaceFreeResult::AlreadyExists,
            Err(error) => return PlaceFreeResult::Failed(FileFailure::from(classify(&error))),
        };
        let copied = (|| -> io::Result<()> {
            let mut src = File::open(from)?;
            io::copy(&mut src, &mut dst)?;
            if let Ok(meta) = fs::metadata(from) {
                let _ = fs::set_permissions(to, meta.permissions());
            }
            dst.sync_all()
        })();
        drop(dst);
        match copied {
            Ok(()) => {
                let _ = fs::remove_file(from);
                PlaceFreeResult::Placed(FreePlaceKind::ExclusiveCreateCopy)
            }
            Err(error) => {
                let _ = fs::remove_file(to);
                PlaceFreeResult::Failed(FileFailure::from(classify(&error)))
            }
        }
    }
}

struct CommitPaths {
    parent: PathBuf,
    target: PathBuf,
    staged: PathBuf,
    aside: PathBuf,
    intent: PathBuf,
}

impl CommitPaths {
    fn slot(&self, slot: CommitSlot) -> &Path {
        match slot {
            CommitSlot::Target => &self.target,
            CommitSlot::Staged => &self.staged,
            CommitSlot::Aside => &self.aside,
        }
    }
}

struct CreatedStage {
    seq: u64,
    path: PathBuf,
    file: File,
    guard: ActiveCommitGuard,
}

fn create_unique_stage(parent: &Path, pid: u32) -> Result<CreatedStage, FileFailure> {
    for _ in 0..64 {
        let seq = NEXT_COMMIT_SEQ.fetch_add(1, Ordering::Relaxed);
        let guard = ActiveCommitGuard::acquire(seq);
        let path = parent.join(format!("{COMMIT_STAGE_PREFIX}{pid}-{seq}"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok(CreatedStage { seq, path, file, guard }),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(FileFailure::from(classify(&error))),
        }
    }
    Err(FileFailure::Device)
}

fn write_intent(path: &Path, intent: &CommitIntent) -> Result<(), FileFailure> {
    let failed = |error: io::Error| FileFailure::from(classify(&error));
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).map_err(failed)?;
    let write_res = file.write_all(&intent.encode()).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_res {
        let _ = fs::remove_file(path);
        return Err(failed(error));
    }
    Ok(())
}

fn move_target_to_aside(target: &Path, aside: &Path) -> MoveAsideResult {
    if fs::symlink_metadata(aside).is_ok() {
        return MoveAsideResult::Failed(FileFailure::Device);
    }
    match fs::rename(target, aside) {
        Ok(()) => MoveAsideResult::Moved,
        Err(error) if error.kind() == ErrorKind::NotFound => MoveAsideResult::TargetMissing,
        Err(error) => MoveAsideResult::Failed(FileFailure::from(classify(&error))),
    }
}

/// Inspects `path` without following a trailing symlink: distinguishes absent, symlink, directory,
/// special object, and regular file (stream-hashed in 256 KB chunks).
fn inspect_slot(path: &Path, files: &dyn FolderFilesPort) -> Result<TargetState, FileFailure> {
    let failed = |error: io::Error| FileFailure::from(classify(&error));
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(TargetState::Absent),
        Err(error) => return Err(failed(error)),
    };
    if meta.file_type().is_symlink() {
        return Ok(TargetState::OtherObject { kind: ObjectKind::Symlink, version: None });
    }
    if meta.is_dir() {
        return Ok(TargetState::OtherObject { kind: ObjectKind::Directory, version: None });
    }
    if !meta.is_file() {
        return Ok(TargetState::OtherObject { kind: ObjectKind::Other, version: None });
    }
    let identity: Option<ObjectIdentity> = files.object_facts(path).and_then(|facts| facts.identity);
    let version = hash_file_streaming(path)?;
    Ok(TargetState::regular(identity, version))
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

fn is_commit_live(pid: u32, seq: u64, files: &dyn FolderFilesPort) -> bool {
    if pid == std::process::id() {
        return active_commits().lock().unwrap_or_else(PoisonError::into_inner).contains(&seq);
    }
    files.process_alive(pid).unwrap_or(false)
}

fn parse_temp_owner(name: &str) -> Option<(u32, u64)> {
    let trimmed = name.strip_prefix(COMMIT_WINBAK_PREFIX).unwrap_or(name);
    let rest = trimmed.strip_prefix(COMMIT_STAGE_PREFIX).or_else(|| trimmed.strip_prefix(COMMIT_ASIDE_PREFIX))?;
    let (pid, seq) = rest.split_once('-')?;
    Some((pid.parse().ok()?, seq.parse().ok()?))
}

/// Resolves `place` inside `root`, following symlinks (including dangling symlinks whose target lies
/// inside `root`) so symlinks remain symlinks and their target receives the write, while any symlink
/// escaping `root` or entering `.git` is refused.
fn resolve_target_within_root(root: &Path, place: &str) -> Result<PathBuf, FileFailure> {
    let rel = Path::new(place);
    if place.is_empty() || rel.is_absolute() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(FileFailure::Outside);
    }
    let root_real = fs::canonicalize(root).map_err(|error| {
        if error.kind() == ErrorKind::NotFound { FileFailure::Missing } else { FileFailure::from(classify(&error)) }
    })?;
    let mut current = root_real.join(rel);
    let mut hops = 0usize;
    'resolve: loop {
        let suffix = current.strip_prefix(&root_real).map_err(|_| FileFailure::Outside)?.to_path_buf();
        if suffix.as_os_str().is_empty() {
            return Err(FileFailure::Outside);
        }
        let mut cursor = root_real.clone();
        let parts: Vec<std::ffi::OsString> = suffix
            .components()
            .filter_map(|c| match c {
                Component::Normal(part) => Some(part.to_os_string()),
                _ => None,
            })
            .collect();
        for (idx, part) in parts.iter().enumerate() {
            if part.to_str().is_some_and(|name| name.eq_ignore_ascii_case(".git")) {
                return Err(FileFailure::Outside);
            }
            cursor.push(part);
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
                    // Check remaining non-existent components for `.git`.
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
        if !current.starts_with(&root_real) || current == root_real {
            return Err(FileFailure::Outside);
        }
        return Ok(current);
    }
}

/// Normalizes `.` and `..` lexically, then canonicalizes the deepest existing prefix so paths
/// through `/var` vs `/private/var` compare consistently against `root_real`.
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

/// Fallback `FolderFilesPort` used only when `FileReplacePort::replace` is called directly without
/// a platform observer.
struct NoPlatformFacts;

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
        let request = FileCommitRequest { root, place, expected_bytes: expected, expected_identity: None, bytes };
        match self.commit_file(&request, &NoPlatformFacts) {
            CommitOutcome::Saved { .. } => Ok(()),
            CommitOutcome::Changed { .. } => Err(MutationFailure::definite(FileFailure::Changed)),
            CommitOutcome::Failed(failure) => Err(MutationFailure::definite(failure)),
            CommitOutcome::Unknown(_) => Err(MutationFailure::Ambiguous {
                correlation_id: place.to_owned(),
                cause: AmbiguousCause::DurabilityUnconfirmed,
            }),
        }
    }

    fn commit_file(&self, request: &FileCommitRequest<'_>, files: &dyn FolderFilesPort) -> CommitOutcome {
        self.commit_internal(request, files)
    }

    fn recover_orphans(
        &self,
        root: &CanonicalDirectory,
        subdirs: &[String],
        files: &dyn FolderFilesPort,
    ) -> Vec<RecoveryVerdict> {
        let Ok(root_real) = fs::canonicalize(Path::new(root.as_str())) else {
            return Vec::new();
        };
        let mut visited = BTreeSet::new();
        let mut verdicts = Vec::new();
        if visited.insert(root_real.clone()) {
            verdicts.extend(self.recover_directory(&root_real, files));
        }
        for sub in subdirs {
            if sub.is_empty() {
                continue;
            }
            let rel = Path::new(sub);
            if rel.is_absolute() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
                continue;
            }
            let Ok(real) = fs::canonicalize(root_real.join(rel)) else {
                continue;
            };
            if real.starts_with(&root_real) && visited.insert(real.clone()) {
                verdicts.extend(self.recover_directory(&real, files));
            }
        }
        verdicts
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
    use crate::test_support::{Counting, root};

    #[test]
    fn a_file_takes_the_permissions_of_the_one_it_replaces_and_a_new_one_has_none_to_take() {
        let (scratch, _, hardening) = root("workspace-files");
        fs::create_dir_all(&scratch.0).unwrap();
        let folder = CanonicalDirectory::new(scratch.0.to_str().unwrap()).unwrap();
        fs::write(scratch.0.join("a.txt"), "one").unwrap();

        // Stands for the platform's own, which another crate tests: marks the copy, or refuses.
        let marks: KeepPermissions = |original, copy| {
            assert!(original.ends_with("a.txt"));
            fs::write(copy.with_file_name("asked"), "")
        };
        let store = WorkspaceFileStore::new(Arc::clone(&hardening) as Arc<dyn WriteHardening>, marks);
        store.replace(&folder, "deep/new.txt", None, b"new").unwrap();
        assert_eq!(fs::read(scratch.0.join("deep/new.txt")).unwrap(), b"new");
        assert!(!scratch.0.join("deep/asked").exists());
        store.replace(&folder, "a.txt", Some(b"one"), b"two").unwrap();
        assert!(scratch.0.join("asked").exists());
        assert_eq!(fs::read(scratch.0.join("a.txt")).unwrap(), b"two");
        assert_eq!((hardening.restricted(), hardening.synced.load(Ordering::SeqCst)), (0, 2));

        let refuses: KeepPermissions = |_, _| Err(io::Error::from(ErrorKind::PermissionDenied));
        let store = WorkspaceFileStore::new(Arc::new(Counting::default()), refuses);
        assert_eq!(
            store.replace(&folder, "a.txt", Some(b"two"), b"three"),
            Err(MutationFailure::definite(FileFailure::NoPermission))
        );
        assert_eq!(fs::read(scratch.0.join("a.txt")).unwrap(), b"two", "it is as it was");
    }

    #[test]
    fn a_change_that_comes_while_the_new_file_is_prepared_is_not_written_over() {
        let (scratch, _, hardening) = root("workspace-files-meanwhile");
        fs::create_dir_all(&scratch.0).unwrap();
        let folder = CanonicalDirectory::new(scratch.0.to_str().unwrap()).unwrap();
        let file = scratch.0.join("a.txt");
        fs::write(&file, "one").unwrap();
        // The last thing asked about the original before the new file takes its place.
        let writes: KeepPermissions = |original, _| fs::write(original, "theirs");
        let store = WorkspaceFileStore::new(Arc::clone(&hardening) as Arc<dyn WriteHardening>, writes);
        let changed = Err(MutationFailure::definite(FileFailure::Changed));
        assert_eq!(store.replace(&folder, "a.txt", Some(b"one"), b"two"), changed);
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
        assert_eq!(store.replace(&folder, "a.txt", None, b"two"), changed, "one that was gone is there again");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1, "nothing is left of what was prepared");
        fs::remove_file(&file).unwrap();
        assert_eq!(store.replace(&folder, "a.txt", Some(b"theirs"), b"two"), changed);
        assert!(!file.exists());
    }

    /// Another program saves the file at the moment the new one takes its place.
    struct SavedMeanwhile;

    impl WriteHardening for SavedMeanwhile {
        fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
            Ok(())
        }

        fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
            Ok(())
        }

        fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
            if fs::read(other)? == b"one" {
                fs::write(other.with_extension("theirs"), "theirs")?;
                fs::rename(other.with_extension("theirs"), other)?;
            }
            let aside = other.with_extension("aside");
            fs::rename(other, &aside)?;
            fs::rename(one, other)?;
            fs::rename(aside, one)
        }
    }

    #[test]
    fn what_is_saved_as_the_new_file_takes_its_place_is_put_back() {
        let (scratch, _, _) = root("workspace-files-at-once");
        fs::create_dir_all(&scratch.0).unwrap();
        let folder = CanonicalDirectory::new(scratch.0.to_str().unwrap()).unwrap();
        fs::write(scratch.0.join("a.txt"), "one").unwrap();
        let store = WorkspaceFileStore::new(Arc::new(SavedMeanwhile), |_, _| Ok(()));
        let changed = Err(MutationFailure::definite(FileFailure::Changed));
        assert_eq!(store.replace(&folder, "a.txt", Some(b"one"), b"two"), changed);
        assert_eq!(fs::read_to_string(scratch.0.join("a.txt")).unwrap(), "theirs");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1, "nothing is left of what was prepared");
    }

    /// (a) A third program saves `a.txt` between the exchange and the rollback: putting back must not clobber it.
    struct ThirdWriterDuringRollback;

    impl WriteHardening for ThirdWriterDuringRollback {
        fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
            Ok(())
        }

        fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
            Ok(())
        }

        fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
            let first = fs::read(other)?;
            if first == b"one" {
                fs::write(other, "theirs-1")?;
            }
            let aside = other.with_extension("aside");
            fs::rename(other, &aside)?;
            fs::rename(one, other)?;
            fs::rename(&aside, one)?;
            if first == b"one" {
                fs::write(other, "theirs-2")?;
            }
            Ok(())
        }
    }

    #[test]
    fn repro_a_third_writer_between_exchange_and_rollback_is_not_overwritten() {
        let (scratch, _, _) = root("workspace-files-repro-a");
        fs::create_dir_all(&scratch.0).unwrap();
        let folder = CanonicalDirectory::new(scratch.0.to_str().unwrap()).unwrap();
        let file = scratch.0.join("a.txt");
        fs::write(&file, "one").unwrap();
        let store = WorkspaceFileStore::new(Arc::new(ThirdWriterDuringRollback), |_, _| Ok(()));
        assert_eq!(
            store.replace(&folder, "a.txt", Some(b"one"), b"two"),
            Err(MutationFailure::definite(FileFailure::Changed))
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs-2", "third writer must not be lost on rollback");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1, "no temporary file left behind");
    }

    /// (a2) Third writer races in AFTER the rollback pre-check, right before the rollback exchange executes!
    struct ThirdWriterAtRollbackExchange(std::sync::atomic::AtomicUsize);

    impl WriteHardening for ThirdWriterAtRollbackExchange {
        fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
            Ok(())
        }

        fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
            Ok(())
        }

        fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
            let call = self.0.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                fs::write(other, "theirs-1")?;
            } else if call == 1 {
                // Races right before rollback exchange!
                fs::write(other, "theirs-2")?;
            }
            let aside = other.with_extension("aside");
            fs::rename(other, &aside)?;
            fs::rename(one, other)?;
            fs::rename(&aside, one)
        }
    }

    #[test]
    fn third_writer_racing_at_rollback_exchange_is_restored_over_older_theirs() {
        let (scratch, _, _) = root("workspace-files-a2");
        fs::create_dir_all(&scratch.0).unwrap();
        let folder = CanonicalDirectory::new(scratch.0.to_str().unwrap()).unwrap();
        let file = scratch.0.join("a.txt");
        fs::write(&file, "one").unwrap();
        let store = WorkspaceFileStore::new(
            Arc::new(ThirdWriterAtRollbackExchange(std::sync::atomic::AtomicUsize::new(0))),
            |_, _| Ok(()),
        );
        assert_eq!(
            store.replace(&folder, "a.txt", Some(b"one"), b"two"),
            Err(MutationFailure::definite(FileFailure::Changed))
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs-2");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    }

    /// Real exFAT volume mounted with `-nobrowse -noautoopen -mountpoint` and always detached on drop.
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
        fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
            Ok(())
        }

        fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
            Ok(())
        }

        fn exchange(&self, _one: &Path, other: &Path) -> io::Result<()> {
            fs::write(other, "theirs-on-exfat")?;
            Err(io::Error::from(ErrorKind::Unsupported))
        }
    }

    #[test]
    fn repro_b_exfat_without_exchange_does_not_overwrite_concurrent_writer() {
        let Some(exfat) = ExfatMount::create("repro-b") else { return };
        let folder = CanonicalDirectory::new(exfat.mount.to_str().unwrap()).unwrap();
        let file = exfat.mount.join("a.txt");
        fs::write(&file, "one").unwrap();
        let store = WorkspaceFileStore::new(Arc::new(WriteBeforeUnsupportedExchange), |_, _| Ok(()));
        let outcome = store.replace(&folder, "a.txt", Some(b"one"), b"mine");
        assert_eq!(outcome, Err(MutationFailure::definite(FileFailure::Changed)));
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs-on-exfat");

        // Normal save on real exFAT succeeds without refusing or asking, leaves no temp files,
        // and explicitly reports the unproven windows in CommitOutcome.
        let clean = WorkspaceFileStore::new(Arc::new(Counting::default()), |_, _| Ok(()));
        let req = FileCommitRequest {
            root: &folder,
            place: "a.txt",
            expected_bytes: Some(b"theirs-on-exfat"),
            expected_identity: None,
            bytes: b"saved-on-exfat",
        };
        let report = clean.commit_file(&req, &NoPlatformFacts);
        assert_eq!(
            report,
            CommitOutcome::Saved {
                new_identity: None,
                unproven: vec![UnprovenWindow::MoveAsideGap, UnprovenWindow::ExclusiveCreateCopyGap],
            }
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "saved-on-exfat");

        // Creating a new file on real exFAT succeeds when free and never overwrites an existing creator.
        let new_req = FileCommitRequest {
            root: &folder,
            place: "fresh.txt",
            expected_bytes: None,
            expected_identity: None,
            bytes: b"created-on-exfat",
        };
        assert_eq!(
            clean.commit_file(&new_req, &NoPlatformFacts),
            CommitOutcome::Saved { new_identity: None, unproven: vec![UnprovenWindow::ExclusiveCreateCopyGap] }
        );
        assert_eq!(fs::read_to_string(exfat.mount.join("fresh.txt")).unwrap(), "created-on-exfat");
        assert_eq!(
            clean.replace(&folder, "fresh.txt", None, b"second-creator"),
            Err(MutationFailure::definite(FileFailure::Changed))
        );
        assert_eq!(fs::read_to_string(exfat.mount.join("fresh.txt")).unwrap(), "created-on-exfat");

        // No temporary files of ours remain on exFAT.
        let own_left: Vec<_> = fs::read_dir(&exfat.mount)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|name| name.starts_with(codepuppy_workspace::COMMIT_TEMP_PREFIX))
            .collect();
        assert!(own_left.is_empty(), "leftover commit files on exFAT: {own_left:?}");
    }

    #[test]
    fn repro_d_saving_through_a_symlink_keeps_the_link_and_writes_its_target() {
        if !Path::new("/bin/ln").is_file() {
            return;
        }
        let (scratch, _, hardening) = root("workspace-files-repro-d");
        let (outside, _, _) = root("workspace-files-repro-d-outside");
        fs::create_dir_all(&scratch.0).unwrap();
        fs::create_dir_all(&outside.0).unwrap();
        let folder = CanonicalDirectory::new(scratch.0.to_str().unwrap()).unwrap();
        let target = scratch.0.join("target.txt");
        let link = scratch.0.join("link.txt");
        fs::write(&target, "one").unwrap();
        assert!(
            std::process::Command::new("/bin/ln").args(["-s", "target.txt"]).arg(&link).status().unwrap().success()
        );
        let store = WorkspaceFileStore::new(hardening as Arc<dyn WriteHardening>, |_, _| Ok(()));
        store.replace(&folder, "link.txt", Some(b"one"), b"two").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "link must stay a symlink");
        assert_eq!(fs::read_to_string(&target).unwrap(), "two", "target must receive the new text");

        // Also through the atomic exchange path (not only the non-exchange fallback): link still stays a symlink!
        struct ExchangeHardening;
        impl WriteHardening for ExchangeHardening {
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
        let swap_store = WorkspaceFileStore::new(Arc::new(ExchangeHardening), |_, _| Ok(()));
        swap_store.replace(&folder, "link.txt", Some(b"two"), b"three").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(&target).unwrap(), "three");

        // Racing symlink swapped into `target.txt` right before exchange: symlink is preserved, never followed/destroyed!
        struct RacingSymlinkBeforeExchange(PathBuf);
        impl WriteHardening for RacingSymlinkBeforeExchange {
            fn restrict_to_owner(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> io::Result<()> {
                Ok(())
            }
            fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
                if fs::symlink_metadata(other).is_ok_and(|m| m.is_file()) {
                    fs::remove_file(other)?;
                    let linked = std::process::Command::new("/bin/ln").arg("-s").arg(&self.0).arg(other).status()?;
                    assert!(linked.success());
                }
                let aside = other.with_extension("swap");
                fs::rename(other, &aside)?;
                fs::rename(one, other)?;
                fs::rename(&aside, one)
            }
        }
        let racing_target = scratch.0.join("raced.txt");
        let decoy = scratch.0.join("decoy.txt");
        fs::write(&racing_target, "one").unwrap();
        fs::write(&decoy, "one").unwrap();
        let racing_store = WorkspaceFileStore::new(Arc::new(RacingSymlinkBeforeExchange(decoy.clone())), |_, _| Ok(()));
        assert_eq!(
            racing_store.replace(&folder, "raced.txt", Some(b"one"), b"two"),
            Err(MutationFailure::definite(FileFailure::Changed))
        );
        assert!(
            fs::symlink_metadata(&racing_target).unwrap().file_type().is_symlink(),
            "racing symlink must be swapped back intact, not followed or destroyed"
        );
        assert_eq!(fs::read_to_string(&decoy).unwrap(), "one");

        // Dangling symlink pointing inside workspace: creating anew writes target and keeps link.
        let dangling = scratch.0.join("dangling.txt");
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
        assert_eq!(fs::read_to_string(scratch.0.join("sub/created.txt")).unwrap(), "born");

        // Symlink escaping workspace (existing or dangling) is refused without touching outside.
        let secret = outside.0.join("secret.txt");
        fs::write(&secret, "secret").unwrap();
        let escape = scratch.0.join("escape.txt");
        assert!(std::process::Command::new("/bin/ln").arg("-s").arg(&secret).arg(&escape).status().unwrap().success());
        assert_eq!(
            store.replace(&folder, "escape.txt", Some(b"secret"), b"pwned"),
            Err(MutationFailure::definite(FileFailure::Outside))
        );
        assert_eq!(fs::read_to_string(&secret).unwrap(), "secret");
        assert!(fs::symlink_metadata(&escape).unwrap().file_type().is_symlink());
    }

    /// (e) Process dies right after exchange completes (before inspecting displaced bytes or cleaning up).
    struct KilledAfterExchange {
        kill_once: std::sync::atomic::AtomicBool,
        write_theirs: bool,
    }

    impl WriteHardening for KilledAfterExchange {
        fn restrict_to_owner(&self, _path: &Path) -> io::Result<()> {
            Ok(())
        }

        fn sync_directory(&self, _directory: &Path) -> io::Result<()> {
            Ok(())
        }

        fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
            if self.write_theirs && self.kill_once.load(Ordering::SeqCst) {
                fs::write(other, "theirs")?;
            }
            let aside = other.with_extension("aside");
            fs::rename(other, &aside)?;
            fs::rename(one, other)?;
            fs::rename(&aside, one)?;
            if self.kill_once.swap(false, Ordering::SeqCst) {
                panic!("killed immediately after exchange");
            }
            Ok(())
        }
    }

    #[test]
    fn repro_e_kill_after_exchange_leaves_orphan_and_loses_theirs_today() {
        // Case 1: Program B wrote "theirs" just before exchange, then app was killed right after exchange.
        let (scratch, _, _) = root("workspace-files-repro-e");
        fs::create_dir_all(&scratch.0).unwrap();
        let folder = CanonicalDirectory::new(scratch.0.to_str().unwrap()).unwrap();
        let file = scratch.0.join("a.txt");
        fs::write(&file, "one").unwrap();
        let hardening =
            Arc::new(KilledAfterExchange { kill_once: std::sync::atomic::AtomicBool::new(true), write_theirs: true });
        let store = WorkspaceFileStore::new(hardening.clone() as Arc<dyn WriteHardening>, |_, _| Ok(()));
        let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = store.replace(&folder, "a.txt", Some(b"one"), b"mine");
        }));
        assert!(killed.is_err());
        // Simulate next startup: recover_orphans restores "theirs" to a.txt and leaves ZERO files of ours!
        let verdicts = store.recover_orphans(&folder, &[], &NoPlatformFacts);
        assert_eq!(verdicts, vec![RecoveryVerdict::ConflictRecovered]);
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
        let left: Vec<_> = fs::read_dir(&scratch.0).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left.len(), 1, "no orphan files may remain after restart: {left:?}");

        // Case 2: Nobody else wrote before exchange, then app was killed right after exchange.
        // Next start sees displaced file == expected -> leaves "mine" intact and cleans up staged + intent!
        let (scratch2, _, _) = root("workspace-files-repro-e-clean");
        fs::create_dir_all(&scratch2.0).unwrap();
        let folder2 = CanonicalDirectory::new(scratch2.0.to_str().unwrap()).unwrap();
        let file2 = scratch2.0.join("a.txt");
        fs::write(&file2, "one").unwrap();
        let hardening2 =
            Arc::new(KilledAfterExchange { kill_once: std::sync::atomic::AtomicBool::new(true), write_theirs: false });
        let store2 = WorkspaceFileStore::new(hardening2 as Arc<dyn WriteHardening>, |_, _| Ok(()));
        let killed2 = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = store2.replace(&folder2, "a.txt", Some(b"one"), b"mine");
        }));
        assert!(killed2.is_err());
        let verdicts2 = store2.recover_orphans(&folder2, &[], &NoPlatformFacts);
        assert_eq!(verdicts2, vec![RecoveryVerdict::AppliedCleaned]);
        assert_eq!(fs::read_to_string(&file2).unwrap(), "mine");
        assert_eq!(fs::read_dir(&scratch2.0).unwrap().count(), 1, "no orphan files left after restart");

        // Case 3: Killed mid-move-aside on real exFAT (a.txt absent, aside holds "one", staged holds "mine").
        // Recovery MUST restore "one" from aside to a.txt, NEVER write "mine" blindly, and leave zero temp files!
        if let Some(exfat) = ExfatMount::create("repro-e-exfat") {
            let ex_folder = CanonicalDirectory::new(exfat.mount.to_str().unwrap()).unwrap();
            let dead_pid = 999_999u32;
            let seq = 7u64;
            let staged_name = format!("{COMMIT_STAGE_PREFIX}{dead_pid}-{seq}");
            let aside_name = format!("{COMMIT_ASIDE_PREFIX}{dead_pid}-{seq}");
            let intent_name = format!("{COMMIT_INTENT_PREFIX}{dead_pid}-{seq}");
            fs::write(exfat.mount.join(&staged_name), "mine").unwrap();
            fs::write(exfat.mount.join(&aside_name), "one").unwrap();
            let intent = CommitIntent::new(
                dead_pid,
                seq,
                String::from("a.txt"),
                staged_name,
                aside_name,
                &ExpectedTarget::Present { version: RevisionToken::of_bytes(b"one"), identity: None },
                &RevisionToken::of_bytes(b"mine"),
                None,
            );
            fs::write(exfat.mount.join(&intent_name), intent.encode()).unwrap();
            let clean = WorkspaceFileStore::new(Arc::new(Counting::default()), |_, _| Ok(()));
            let ex_verdicts = clean.recover_orphans(&ex_folder, &[], &NoPlatformFacts);
            assert_eq!(ex_verdicts, vec![RecoveryVerdict::NotAppliedCleaned]);
            assert_eq!(fs::read_to_string(exfat.mount.join("a.txt")).unwrap(), "one");
            let own_left: Vec<_> = fs::read_dir(&exfat.mount)
                .unwrap()
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|name| name.starts_with(codepuppy_workspace::COMMIT_TEMP_PREFIX))
                .collect();
            assert!(own_left.is_empty(), "leftover commit files on exFAT after recovery: {own_left:?}");
        }
    }

    #[test]
    fn large_50mb_file_and_non_unsupported_exchange_error_behave_safely() {
        let (scratch, _, _) = root("workspace-files-50mb");
        fs::create_dir_all(&scratch.0).unwrap();
        let folder = CanonicalDirectory::new(scratch.0.to_str().unwrap()).unwrap();
        let file = scratch.0.join("big.bin");
        let old = vec![b'A'; 50 * 1024 * 1024];
        let mut new = vec![b'A'; 50 * 1024 * 1024];
        *new.last_mut().unwrap() = b'Z';
        fs::write(&file, &old).unwrap();

        // Atomic swap mock simulating exchange on 50 MB file.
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
        let store = WorkspaceFileStore::new(Arc::new(SwapHardening), |_, _| Ok(()));
        store.replace(&folder, "big.bin", Some(&old), &new).unwrap();
        let saved = fs::read(&file).unwrap();
        assert_eq!(saved.len(), 50 * 1024 * 1024);
        assert_eq!(saved[saved.len() - 1], b'Z');
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);

        // Busy/PermissionDenied from exchange must NEVER fall back to move-aside or rename.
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
        let small = scratch.0.join("locked.txt");
        fs::write(&small, "locked").unwrap();
        let occupied = WorkspaceFileStore::new(Arc::new(OccupiedHardening), |_, _| Ok(()));
        assert_eq!(
            occupied.replace(&folder, "locked.txt", Some(b"locked"), b"new"),
            Err(MutationFailure::definite(FileFailure::NoPermission))
        );
        assert_eq!(fs::read_to_string(&small).unwrap(), "locked");
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 2);
    }
}
