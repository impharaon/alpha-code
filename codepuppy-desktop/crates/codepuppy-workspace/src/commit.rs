//! The one rule for committing a user file change (plain save, explicit overwrite, Git restore, and removal)
//! and recovering one interrupted by a process kill (I-45, ADR-060).
//!
//! Pure domain logic (zero I/O): `codepuppy-storage` alone implements [`CommitOps`] and runs
//! [`commit_target`] / [`remove_target`] / [`recover_commit`], persisting [`CommitRecord`] in `<data root>/state/`
//! before any temporary file appears in the user's folder.

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::RevisionToken;
use serde::{Deserialize, Serialize};

use crate::files::FileFailure;

/// Maximum atomic swap bounces while restoring a displaced version against concurrent third writers.
pub const MAX_ROLLBACK_SWAPS: usize = 8;

/// Prefixes for ephemeral files created during a commit.
pub const COMMIT_TEMP_PREFIX: &str = ".codepuppy-";
pub const COMMIT_STAGE_PREFIX: &str = ".codepuppy-stage-";
pub const COMMIT_ASIDE_PREFIX: &str = ".codepuppy-aside-";
pub const COMMIT_WINBAK_PREFIX: &str = ".codepuppy-winbak-";
/// Stands before the staged name while that copy is being written: one that has its name is whole.
pub const COMMIT_PART_PREFIX: &str = ".codepuppy-part-";

const JOURNAL_VERSION: u32 = 1;

fn is_token_tail(tail: &str) -> bool {
    !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f' | b'-'))
}

/// Whether `name` is an exact bare staged filename produced by this build (no separators, no `..`).
pub fn is_own_stage_name(name: &str) -> bool {
    name.strip_prefix(COMMIT_STAGE_PREFIX).is_some_and(is_token_tail)
}

/// Whether `name` is an exact bare aside filename produced by this build (no separators, no `..`).
pub fn is_own_aside_name(name: &str) -> bool {
    name.strip_prefix(COMMIT_ASIDE_PREFIX).is_some_and(is_token_tail)
}

/// Platform-supplied identity of an object within one run (`(dev, ino)` on Unix, `(0, creation_time)`
/// on Windows). Never persisted across runs: across runs content decides (Ruling 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ObjectIdentity {
    pub volume: u64,
    pub object: u64,
}

/// Kind of filesystem entry observed without following a trailing symlink.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ObjectKind {
    RegularFile,
    Symlink,
    Directory,
    Other,
}

/// Metadata facts about one path, reported by `codepuppy-platform`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ObjectFacts {
    pub kind: ObjectKind,
    pub identity: Option<ObjectIdentity>,
    pub bytes: u64,
}

/// A version token tagged by how it was obtained so a metadata stamp is never compared against a
/// content digest and misclassified as "different" (Finding 3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileVersion {
    Digest(RevisionToken),
    Stamp(RevisionToken),
}

/// What a single observation of a filesystem slot found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetState {
    Absent,
    RegularFile {
        identity: Option<ObjectIdentity>,
        bytes: u64,
        digest: Option<RevisionToken>,
        stamp: Option<RevisionToken>,
    },
    OtherObject {
        kind: ObjectKind,
        version: Option<FileVersion>,
    },
}

impl TargetState {
    pub fn regular(identity: Option<ObjectIdentity>, bytes: u64, digest: RevisionToken) -> Self {
        Self::RegularFile { identity, bytes, digest: Some(digest), stamp: None }
    }

    pub fn regular_stamped(identity: Option<ObjectIdentity>, bytes: u64, stamp: RevisionToken) -> Self {
        Self::RegularFile { identity, bytes, digest: None, stamp: Some(stamp) }
    }

    const fn identity(&self) -> Option<ObjectIdentity> {
        match self {
            Self::RegularFile { identity, .. } => *identity,
            _ => None,
        }
    }

    fn digest(&self) -> Option<&RevisionToken> {
        match self {
            Self::RegularFile { digest, .. } => digest.as_ref(),
            _ => None,
        }
    }

    const fn is_empty_regular(&self) -> bool {
        matches!(self, Self::RegularFile { bytes: 0, .. })
    }
}

/// What the caller expects to find at the target path before committing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExpectedTarget {
    Absent,
    Present {
        version: FileVersion,
        /// Counts within one run only; never persisted across runs.
        #[serde(skip)]
        identity: Option<ObjectIdentity>,
    },
    SeenObject {
        kind: ObjectKind,
        version: FileVersion,
    },
}

impl ExpectedTarget {
    pub fn present_digest(version: RevisionToken, identity: Option<ObjectIdentity>) -> Self {
        Self::Present { version: FileVersion::Digest(version), identity }
    }
}

/// Row of the single target-comparison table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetMatch {
    Matches,
    Absent,
    CreatedMeanwhile,
    DeletedAndRecreated {
        content_also_changed: bool,
    },
    AnotherObject(ObjectKind),
    OtherContent,
    /// Two versions of different kinds (`Digest` vs `Stamp`): not known until the digest is read.
    UnknownVersion,
}

impl TargetMatch {
    /// Same content is never a conflict, whoever made the file again (Ruling 4).
    pub const fn is_conflict(self) -> bool {
        !matches!(self, Self::Matches | Self::DeletedAndRecreated { content_also_changed: false })
    }

    pub const fn is_match(self) -> bool {
        !self.is_conflict()
    }
}

fn compare_version(
    expected: &FileVersion,
    digest: Option<&RevisionToken>,
    stamp: Option<&RevisionToken>,
) -> Option<bool> {
    match expected {
        FileVersion::Digest(exp) => digest.map(|obs| obs == exp),
        FileVersion::Stamp(exp) => stamp.map(|obs| obs == exp),
    }
}

/// THE single target-comparison table for plain save, explicit overwrite, Git restore, and recovery.
pub fn compare_target(expected: &ExpectedTarget, observed: &TargetState) -> TargetMatch {
    match (expected, observed) {
        (ExpectedTarget::Absent, TargetState::Absent) => TargetMatch::Matches,
        (ExpectedTarget::Absent, TargetState::RegularFile { .. }) => TargetMatch::CreatedMeanwhile,
        (ExpectedTarget::Absent, TargetState::OtherObject { kind, .. }) => TargetMatch::AnotherObject(*kind),
        (ExpectedTarget::Present { .. }, TargetState::Absent) => TargetMatch::Absent,
        (ExpectedTarget::Present { .. }, TargetState::OtherObject { kind, .. }) => TargetMatch::AnotherObject(*kind),
        (
            ExpectedTarget::Present { version, identity: exp_id },
            TargetState::RegularFile { identity: obs_id, digest, stamp, .. },
        ) => {
            let Some(same) = compare_version(version, digest.as_ref(), stamp.as_ref()) else {
                return TargetMatch::UnknownVersion;
            };
            if let (Some(e), Some(o)) = (exp_id, obs_id)
                && e != o
            {
                return TargetMatch::DeletedAndRecreated { content_also_changed: !same };
            }
            if same { TargetMatch::Matches } else { TargetMatch::OtherContent }
        }
        (ExpectedTarget::SeenObject { .. }, TargetState::Absent) => TargetMatch::Absent,
        (ExpectedTarget::SeenObject { .. }, TargetState::RegularFile { .. }) => {
            TargetMatch::AnotherObject(ObjectKind::RegularFile)
        }
        (
            ExpectedTarget::SeenObject { kind: exp_kind, version: exp_ver },
            TargetState::OtherObject { kind: obs_kind, version: obs_ver },
        ) => {
            if exp_kind != obs_kind {
                return TargetMatch::AnotherObject(*obs_kind);
            }
            match (exp_ver, obs_ver) {
                (FileVersion::Digest(a), Some(FileVersion::Digest(b)))
                | (FileVersion::Stamp(a), Some(FileVersion::Stamp(b))) => {
                    if a == b {
                        TargetMatch::Matches
                    } else {
                        TargetMatch::OtherContent
                    }
                }
                _ => TargetMatch::UnknownVersion,
            }
        }
    }
}

/// Whether a commit follows a leaf symlink (`Save`) or treats it as a tracked entry (`GitRestore`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CommitKind {
    Save,
    GitRestore,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Durable commit record kept in `<data root>/state/file-commits.json` (never in the user's folder).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRecord {
    pub id: String,
    pub root: CanonicalDirectory,
    pub path: String,
    pub kind: CommitKind,
    pub staged_name: String,
    pub aside_name: String,
    pub expected: ExpectedTarget,
    /// `None` while a streaming writer (Git index filter) is still filling `staged_name`, and when the file is to go.
    pub desired: Option<RevisionToken>,
    /// True when `root` was itself a separate filesystem mountpoint at commit time, so an empty
    /// unmounted mountpoint stub is recognized as unreachable rather than an empty folder.
    #[serde(default, skip_serializing_if = "is_false")]
    pub was_mountpoint: bool,
    /// The commit is over, and the record says only what the copy beside the file is and why it stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over: Option<KeptAs>,
}

/// Why a version stays beside its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeptAs {
    /// Somebody else was first or came in between: what was to be written is not in the file.
    Conflict,
    /// What was written is in the file. A program could still write into the one it took the place of.
    StillOpen,
}

impl CommitRecord {
    pub fn is_well_formed(&self) -> bool {
        !self.id.is_empty()
            && !self.path.is_empty()
            && is_own_stage_name(&self.staged_name)
            && is_own_aside_name(&self.aside_name)
    }
}

/// Serialized journal of in-flight file commits inside the data root.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitJournal {
    pub v: u32,
    pub records: Vec<CommitRecord>,
}

impl CommitJournal {
    pub fn new(records: Vec<CommitRecord>) -> Self {
        Self { v: JOURNAL_VERSION, records }
    }

    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let parsed: Self = serde_json::from_slice(bytes).ok()?;
        (parsed.v == JOURNAL_VERSION).then_some(parsed)
    }
}

/// Honest record of any remaining window where a concurrent writer could be lost or superseded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnprovenWindow {
    /// Volume lacks atomic exchange: brief absence between move-aside and placeholder rename, and the
    /// instant between verifying our empty placeholder and renaming over it.
    NonExchangePlaceholderGap,
    /// A version this program did not write came out of the place of the file and could not go back, or a program still
    /// has the one that was replaced open to write into it: it stays beside the target.
    DisplacedVersionKept,
}

impl UnprovenWindow {
    pub const fn summary(self) -> &'static str {
        match self {
            Self::NonExchangePlaceholderGap => {
                "filesystem lacks atomic exchange: brief absence after move-aside and instant between empty-placeholder check and rename"
            }
            Self::DisplacedVersionKept => {
                "a displaced version could not go back, or another program can still write into it: it stays beside the target"
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommitSlot {
    Target,
    Staged,
    Aside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnknownCommit {
    DurabilityUnconfirmed,
    ExchangeUncertain { original_slot: CommitSlot },
    RollbackUnconfirmed { original_slot: CommitSlot },
}

impl UnknownCommit {
    /// Which slot holds the displaced original (or `Target` when the target was already placed/restored).
    pub const fn original_slot(self) -> CommitSlot {
        match self {
            Self::DurabilityUnconfirmed => CommitSlot::Target,
            Self::ExchangeUncertain { original_slot } | Self::RollbackUnconfirmed { original_slot } => original_slot,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitOutcome {
    Saved { new_identity: Option<ObjectIdentity>, unproven: Vec<UnprovenWindow> },
    Changed { match_kind: TargetMatch, unproven: Vec<UnprovenWindow> },
    Failed(FileFailure),
    Unknown(UnknownCommit),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RecoveryVerdict {
    AppliedCleaned,
    ConflictRecovered,
    NotAppliedCleaned,
    /// The file stays as it was found. What came out of its place and may hold what somebody else writes stays beside
    /// it, and so does the record. Neither is waited for.
    ConflictKept,
    /// The new version is in the file. The one before it stays beside it, as a program can still write into that or did,
    /// and so does the record.
    AppliedKept,
    LeftUncertain,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExchangeResult {
    Swapped,
    TargetMissing,
    Unsupported,
    Failed(FileFailure),
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MoveAsideResult {
    Moved,
    TargetMissing,
    Failed(FileFailure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceholderResult {
    Created(Option<ObjectIdentity>),
    AlreadyExists,
    Failed(FileFailure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HardLinkResult {
    Linked,
    AlreadyExists,
    Unsupported,
    Failed(FileFailure),
}

/// Low-level slot operations implemented once by `codepuppy-storage` for commits and recovery.
pub trait CommitOps {
    fn inspect(&self, slot: CommitSlot, force_digest: bool) -> Result<TargetState, FileFailure>;
    fn exchange(&self) -> ExchangeResult;
    fn move_target_to_aside(&self) -> MoveAsideResult;
    fn hard_link_staged(&self) -> HardLinkResult;
    /// Gives what was moved aside its name back beside the one it has, only while nothing else has that name.
    fn hard_link_aside(&self) -> HardLinkResult {
        HardLinkResult::Unsupported
    }
    fn create_empty_placeholder(&self) -> PlaceholderResult;
    fn rename_to_target(&self, from: CommitSlot) -> Result<(), FileFailure>;
    fn remove(&self, slot: CommitSlot);
    /// Whether a program has the file in `slot` open and can write into it, whatever its name is by now. `false` also
    /// where nobody can say.
    fn is_open_to_write(&self, _slot: CommitSlot) -> bool {
        false
    }
    fn sync_directory(&self) -> Result<(), FileFailure>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OwnCheck {
    Yes,
    No,
    NeedDigest,
}

fn check_own_slot(
    state: &TargetState,
    expected_digest: Option<&RevisionToken>,
    expected_id: Option<ObjectIdentity>,
) -> OwnCheck {
    let TargetState::RegularFile { identity, digest, .. } = state else {
        return OwnCheck::No;
    };
    if let (Some(e_id), Some(o_id)) = (expected_id, *identity) {
        if e_id != o_id {
            return OwnCheck::No;
        }
        return match (expected_digest, digest.as_ref()) {
            (Some(e), Some(o)) if e != o => OwnCheck::No,
            _ => OwnCheck::Yes,
        };
    }
    match (expected_digest, digest.as_ref()) {
        (Some(e), Some(o)) if e == o => OwnCheck::Yes,
        (Some(_), Some(_)) | (None, _) => OwnCheck::No,
        (Some(_), None) => OwnCheck::NeedDigest,
    }
}

fn inspect_for_match(
    ops: &dyn CommitOps,
    slot: CommitSlot,
    expected: &ExpectedTarget,
) -> Result<(TargetState, TargetMatch), FileFailure> {
    let state = ops.inspect(slot, false)?;
    let m = compare_target(expected, &state);
    if m != TargetMatch::UnknownVersion {
        return Ok((state, m));
    }
    let state = ops.inspect(slot, true)?;
    let m = compare_target(expected, &state);
    Ok((state, m))
}

/// What came out of the place of the file against what was `expected` there, and whether a program can still write into
/// it. Asked in this order: what nobody has open any more stays as it is read.
fn inspect_displaced(
    ops: &dyn CommitOps,
    slot: CommitSlot,
    expected: &ExpectedTarget,
) -> Result<(TargetState, TargetMatch, bool), FileFailure> {
    let is_open = ops.is_open_to_write(slot);
    inspect_for_match(ops, slot, expected).map(|(state, m)| (state, m, is_open))
}

fn inspect_is_own(
    ops: &dyn CommitOps,
    slot: CommitSlot,
    expected_digest: Option<&RevisionToken>,
    expected_id: Option<ObjectIdentity>,
) -> Result<(TargetState, bool), FileFailure> {
    let state = ops.inspect(slot, false)?;
    match check_own_slot(&state, expected_digest, expected_id) {
        OwnCheck::Yes => Ok((state, true)),
        OwnCheck::No => Ok((state, false)),
        OwnCheck::NeedDigest => {
            let state = ops.inspect(slot, true)?;
            Ok((state.clone(), check_own_slot(&state, expected_digest, expected_id) == OwnCheck::Yes))
        }
    }
}

enum RollbackResult {
    Restored,
    Superseded,
    Uncertain(CommitSlot),
}

/// Shared guarded atomic-swap rollback for both [`commit_target`] and [`recover_commit`].
fn rollback_swap(
    ops: &dyn CommitOps,
    mut target_digest: Option<RevisionToken>,
    mut target_id: Option<ObjectIdentity>,
    mut staged_digest: Option<RevisionToken>,
    mut staged_id: Option<ObjectIdentity>,
) -> RollbackResult {
    for _ in 0..MAX_ROLLBACK_SWAPS {
        let Ok((_, still_ours)) = inspect_is_own(ops, CommitSlot::Target, target_digest.as_ref(), target_id) else {
            return RollbackResult::Uncertain(CommitSlot::Staged);
        };
        if !still_ours {
            return RollbackResult::Superseded;
        }
        match ops.exchange() {
            ExchangeResult::Swapped => {}
            ExchangeResult::TargetMissing => return RollbackResult::Superseded,
            _ => return RollbackResult::Uncertain(CommitSlot::Staged),
        }
        let Ok((out, came_back)) = inspect_is_own(ops, CommitSlot::Staged, target_digest.as_ref(), target_id) else {
            return RollbackResult::Uncertain(CommitSlot::Target);
        };
        if came_back {
            return RollbackResult::Restored;
        }
        // Third writer raced in right before rollback exchange: bounce their newer object back to Target.
        target_digest = staged_digest.take();
        target_id = staged_id.take();
        staged_digest = out.digest().cloned();
        staged_id = out.identity();
    }
    RollbackResult::Uncertain(CommitSlot::Staged)
}

enum PlaceholderOutcome {
    Placed,
    Occupied,
    Failed { err: FileFailure, existing_placeholder: Option<Option<ObjectIdentity>> },
}

/// Shared non-exchange empty-placeholder placement (C): zero extra full copy, zero half-written file.
fn place_over_placeholder(
    ops: &dyn CommitOps,
    from: CommitSlot,
    existing: Option<Option<ObjectIdentity>>,
) -> PlaceholderOutcome {
    let placeholder_id = match existing {
        Some(id) => id,
        None => match ops.create_empty_placeholder() {
            PlaceholderResult::Created(id) => id,
            PlaceholderResult::AlreadyExists => return PlaceholderOutcome::Occupied,
            PlaceholderResult::Failed(err) => return PlaceholderOutcome::Failed { err, existing_placeholder: None },
        },
    };
    let state = match ops.inspect(CommitSlot::Target, false) {
        Ok(state) => state,
        Err(err) => return PlaceholderOutcome::Failed { err, existing_placeholder: Some(placeholder_id) },
    };
    let same_id = placeholder_id.is_none() || state.identity() == placeholder_id;
    if !state.is_empty_regular() || !same_id {
        return PlaceholderOutcome::Occupied;
    }
    match ops.rename_to_target(from) {
        Ok(()) => PlaceholderOutcome::Placed,
        Err(err) => PlaceholderOutcome::Failed { err, existing_placeholder: Some(placeholder_id) },
    }
}

fn finish_synced(ops: &dyn CommitOps, outcome: CommitOutcome) -> CommitOutcome {
    if ops.sync_directory().is_ok() { outcome } else { CommitOutcome::Unknown(UnknownCommit::DurabilityUnconfirmed) }
}

/// THE single commit rule for plain save, explicit overwrite, and Git restore.
pub fn commit_target(
    ops: &dyn CommitOps,
    expected: &ExpectedTarget,
    desired: &RevisionToken,
    staged_id: Option<ObjectIdentity>,
) -> CommitOutcome {
    let mut unproven = Vec::new();
    match inspect_for_match(ops, CommitSlot::Target, expected) {
        Ok((_, m)) if m.is_conflict() => {
            ops.remove(CommitSlot::Staged);
            return CommitOutcome::Changed { match_kind: m, unproven };
        }
        Err(err) => {
            ops.remove(CommitSlot::Staged);
            return CommitOutcome::Failed(err);
        }
        Ok(_) => {}
    }

    if matches!(expected, ExpectedTarget::Absent) {
        match ops.hard_link_staged() {
            HardLinkResult::Linked => {
                ops.remove(CommitSlot::Staged);
                return finish_synced(ops, CommitOutcome::Saved { new_identity: staged_id, unproven });
            }
            HardLinkResult::AlreadyExists => {
                ops.remove(CommitSlot::Staged);
                return CommitOutcome::Changed { match_kind: TargetMatch::CreatedMeanwhile, unproven };
            }
            HardLinkResult::Failed(err) => {
                ops.remove(CommitSlot::Staged);
                return CommitOutcome::Failed(err);
            }
            HardLinkResult::Unsupported => {
                unproven.push(UnprovenWindow::NonExchangePlaceholderGap);
                return match place_over_placeholder(ops, CommitSlot::Staged, None) {
                    PlaceholderOutcome::Placed => {
                        finish_synced(ops, CommitOutcome::Saved { new_identity: staged_id, unproven })
                    }
                    PlaceholderOutcome::Occupied => {
                        ops.remove(CommitSlot::Staged);
                        CommitOutcome::Changed { match_kind: TargetMatch::CreatedMeanwhile, unproven }
                    }
                    PlaceholderOutcome::Failed { err, .. } => {
                        ops.remove(CommitSlot::Staged);
                        CommitOutcome::Failed(err)
                    }
                };
            }
        }
    }

    match ops.exchange() {
        ExchangeResult::Swapped => {
            let Ok((displaced, m, is_open)) = inspect_displaced(ops, CommitSlot::Staged, expected) else {
                return CommitOutcome::Unknown(UnknownCommit::ExchangeUncertain { original_slot: CommitSlot::Staged });
            };
            if !m.is_conflict() {
                unproven.extend(let_go(ops, CommitSlot::Staged, is_open));
                return finish_synced(ops, CommitOutcome::Saved { new_identity: staged_id, unproven });
            }
            let end =
                rollback_swap(ops, Some(desired.clone()), staged_id, displaced.digest().cloned(), displaced.identity());
            if let RollbackResult::Uncertain(original_slot) = end {
                return CommitOutcome::Unknown(UnknownCommit::RollbackUnconfirmed { original_slot });
            }
            // What came out is ours only when nobody else wrote in between.
            unproven.extend(leave_foreign(ops, Some(desired), staged_id, &[CommitSlot::Staged]));
            let changed = CommitOutcome::Changed { match_kind: m, unproven };
            if matches!(end, RollbackResult::Restored) { finish_synced(ops, changed) } else { changed }
        }
        ExchangeResult::TargetMissing => {
            ops.remove(CommitSlot::Staged);
            CommitOutcome::Changed { match_kind: TargetMatch::Absent, unproven }
        }
        ExchangeResult::Failed(err) => {
            ops.remove(CommitSlot::Staged);
            CommitOutcome::Failed(err)
        }
        ExchangeResult::Unknown => {
            CommitOutcome::Unknown(UnknownCommit::ExchangeUncertain { original_slot: CommitSlot::Staged })
        }
        ExchangeResult::Unsupported => {
            unproven.push(UnprovenWindow::NonExchangePlaceholderGap);
            commit_without_exchange(ops, expected, desired, staged_id, unproven)
        }
    }
}

fn commit_without_exchange(
    ops: &dyn CommitOps,
    expected: &ExpectedTarget,
    desired: &RevisionToken,
    staged_id: Option<ObjectIdentity>,
    mut unproven: Vec<UnprovenWindow>,
) -> CommitOutcome {
    match ops.move_target_to_aside() {
        MoveAsideResult::Moved => {}
        MoveAsideResult::TargetMissing => {
            ops.remove(CommitSlot::Staged);
            return CommitOutcome::Changed { match_kind: TargetMatch::Absent, unproven };
        }
        MoveAsideResult::Failed(err) => {
            ops.remove(CommitSlot::Staged);
            return CommitOutcome::Failed(err);
        }
    }
    let restore = |ops: &dyn CommitOps,
                   existing: Option<Option<ObjectIdentity>>,
                   on_placed: CommitOutcome,
                   conflict_kind: Option<TargetMatch>,
                   unproven: &mut Vec<UnprovenWindow>| {
        // Free `Staged` first so restoring `Aside` needs zero extra disk space (Finding 2).
        ops.remove(CommitSlot::Staged);
        match place_over_placeholder(ops, CommitSlot::Aside, existing) {
            PlaceholderOutcome::Placed => finish_synced(ops, on_placed),
            PlaceholderOutcome::Occupied => {
                unproven.extend(leave_foreign(ops, Some(desired), staged_id, &[CommitSlot::Aside]));
                CommitOutcome::Changed {
                    match_kind: conflict_kind.unwrap_or(TargetMatch::CreatedMeanwhile),
                    unproven: unproven.clone(),
                }
            }
            PlaceholderOutcome::Failed { .. } => {
                CommitOutcome::Unknown(UnknownCommit::RollbackUnconfirmed { original_slot: CommitSlot::Aside })
            }
        }
    };

    match inspect_displaced(ops, CommitSlot::Aside, expected) {
        Ok((_, m, _)) if m.is_conflict() => {
            let out = CommitOutcome::Changed { match_kind: m, unproven: unproven.clone() };
            restore(ops, None, out, Some(m), &mut unproven)
        }
        Err(err) => restore(ops, None, CommitOutcome::Failed(err), None, &mut unproven),
        Ok((.., is_open)) => match place_over_placeholder(ops, CommitSlot::Staged, None) {
            PlaceholderOutcome::Placed => {
                unproven.extend(let_go(ops, CommitSlot::Aside, is_open));
                finish_synced(ops, CommitOutcome::Saved { new_identity: staged_id, unproven })
            }
            PlaceholderOutcome::Occupied => {
                let slots = [CommitSlot::Staged, CommitSlot::Aside];
                unproven.extend(leave_foreign(ops, Some(desired), staged_id, &slots));
                CommitOutcome::Changed { match_kind: TargetMatch::CreatedMeanwhile, unproven }
            }
            PlaceholderOutcome::Failed { err, existing_placeholder } => {
                restore(ops, existing_placeholder, CommitOutcome::Failed(err), None, &mut unproven)
            }
        },
    }
}

/// Puts what was moved aside back where it was, unless something else is there by now.
fn put_back(ops: &dyn CommitOps) -> PlaceholderOutcome {
    match ops.hard_link_aside() {
        HardLinkResult::Linked => {
            ops.remove(CommitSlot::Aside);
            PlaceholderOutcome::Placed
        }
        HardLinkResult::AlreadyExists => PlaceholderOutcome::Occupied,
        HardLinkResult::Unsupported | HardLinkResult::Failed(_) => place_over_placeholder(ops, CommitSlot::Aside, None),
    }
}

/// THE single rule for removing a user file: it is moved aside, and goes only when what was moved is what the user
/// saw. Anything else goes back. [`recover_commit`] puts one back whose removal was cut short.
pub fn remove_target(ops: &dyn CommitOps, expected: &ExpectedTarget) -> CommitOutcome {
    let changed = |match_kind| CommitOutcome::Changed { match_kind, unproven: Vec::new() };
    match inspect_for_match(ops, CommitSlot::Target, expected) {
        Ok((_, m)) if m.is_conflict() => return changed(m),
        Err(err) => return CommitOutcome::Failed(err),
        Ok(_) => {}
    }
    match ops.move_target_to_aside() {
        MoveAsideResult::Moved => {}
        MoveAsideResult::TargetMissing => return changed(TargetMatch::Absent),
        MoveAsideResult::Failed(err) => return CommitOutcome::Failed(err),
    }
    let kept = match inspect_for_match(ops, CommitSlot::Aside, expected) {
        Ok((_, m)) if m.is_conflict() => changed(m),
        Err(err) => CommitOutcome::Failed(err),
        Ok(_) => {
            ops.remove(CommitSlot::Aside);
            return finish_synced(ops, CommitOutcome::Saved { new_identity: None, unproven: Vec::new() });
        }
    };
    match (put_back(ops), kept) {
        (PlaceholderOutcome::Placed, kept) => finish_synced(ops, kept),
        (PlaceholderOutcome::Occupied, CommitOutcome::Changed { match_kind, .. }) => {
            let kept = leave_foreign(ops, None, None, &[CommitSlot::Aside]);
            CommitOutcome::Changed { match_kind, unproven: kept.into_iter().collect() }
        }
        // Nobody knows what was moved aside, or it cannot go back for now: the record stays, and so does the copy.
        _ => CommitOutcome::Unknown(UnknownCommit::RollbackUnconfirmed { original_slot: CommitSlot::Aside }),
    }
}

/// Removes the version a change took the place of, which is the one the user saw. While a program has it open it stays,
/// which this says: what that writes into it later would be nowhere.
fn let_go(ops: &dyn CommitOps, slot: CommitSlot, is_open: bool) -> Option<UnprovenWindow> {
    if is_open {
        return Some(UnprovenWindow::DisplacedVersionKept);
    }
    ops.remove(slot);
    None
}

/// Removes of `slots` only what a change that did not go through made for itself: the copy it staged. Anything else
/// there came from the place of the file. Whoever opened it there may write into it later, however it reads now, so it
/// stays, which this says. So does the own copy when somebody opened it in the moment it was at that place.
fn leave_foreign(
    ops: &dyn CommitOps,
    desired: Option<&RevisionToken>,
    staged_id: Option<ObjectIdentity>,
    slots: &[CommitSlot],
) -> Option<UnprovenWindow> {
    let target = ops.inspect(CommitSlot::Target, true).ok();
    let mut kept = None;
    for slot in slots {
        let is_own = |copy: &TargetState| {
            *slot == CommitSlot::Staged
                && check_own_slot(copy, desired, staged_id) == OwnCheck::Yes
                && !ops.is_open_to_write(*slot)
        };
        // The file at its place under a second name: it was cut off right after it was linked there.
        let is_linked = |copy: &TargetState| copy.identity().is_some() && target.as_ref() == Some(copy);
        match ops.inspect(*slot, true) {
            Ok(TargetState::Absent) => {}
            Ok(copy) if is_own(&copy) || is_linked(&copy) => ops.remove(*slot),
            _ => kept = Some(UnprovenWindow::DisplacedVersionKept),
        }
    }
    kept
}

/// Ends `record` as `verdict` says without touching its target. What this program did not write stays beside it.
fn end_with(ops: &dyn CommitOps, record: &CommitRecord, verdict: RecoveryVerdict) -> RecoveryVerdict {
    let kept = leave_foreign(ops, record.desired.as_ref(), None, &[CommitSlot::Staged, CommitSlot::Aside]);
    match verdict {
        _ if kept.is_none() => verdict,
        RecoveryVerdict::AppliedCleaned => RecoveryVerdict::AppliedKept,
        _ => RecoveryVerdict::ConflictKept,
    }
}

/// Looks again at what a change that is over left beside the file, which is there `as_what`. It goes once nobody can
/// write into it any more and nothing is lost with it: the file holds the same, as when the user took it over, or it is
/// still what the user saw before they saved.
fn look_again(ops: &dyn CommitOps, expected: &ExpectedTarget, as_what: KeptAs) -> RecoveryVerdict {
    let (gone, kept) = match as_what {
        KeptAs::Conflict => (RecoveryVerdict::ConflictRecovered, RecoveryVerdict::ConflictKept),
        KeptAs::StillOpen => (RecoveryVerdict::AppliedCleaned, RecoveryVerdict::AppliedKept),
    };
    let mut verdict = gone;
    for slot in [CommitSlot::Staged, CommitSlot::Aside] {
        let is_missed = || {
            let [file, copy] = [CommitSlot::Target, slot].map(|slot| ops.inspect(slot, true).ok());
            let Some(copy) = copy else { return true };
            let is_in_the_file =
                copy.digest().is_some() && copy.digest() == file.as_ref().and_then(TargetState::digest);
            let is_as_seen = as_what == KeptAs::StillOpen && !compare_target(expected, &copy).is_conflict();
            !is_in_the_file && !is_as_seen
        };
        if matches!(ops.inspect(slot, false), Ok(TargetState::Absent)) {
            continue;
        }
        // Read once more after nobody has it open: only then it stays as it is.
        if is_missed() || ops.is_open_to_write(slot) || is_missed() {
            verdict = kept;
        } else {
            ops.remove(slot);
        }
    }
    verdict
}

/// THE single crash-recovery rule for one persisted [`CommitRecord`] from the data root.
pub fn recover_commit(ops: &dyn CommitOps, record: &CommitRecord) -> Option<RecoveryVerdict> {
    if !record.is_well_formed() {
        return None;
    }
    if let Some(as_what) = record.over {
        return Some(look_again(ops, &record.expected, as_what));
    }
    // Nothing is to be written: the copy was not whole yet, or the file was to go. Then it may be aside, and goes back.
    if record.desired.is_none() && matches!(ops.inspect(CommitSlot::Aside, false), Ok(TargetState::Absent)) {
        ops.remove(CommitSlot::Staged);
        return Some(RecoveryVerdict::NotAppliedCleaned);
    }
    let desired = record.desired.as_ref();
    let is_desired = |state: &TargetState| state.digest().is_some() && state.digest() == desired;
    let Ok(mut target) = ops.inspect(CommitSlot::Target, false) else {
        return Some(RecoveryVerdict::LeftUncertain);
    };
    let Ok(staged) = ops.inspect(CommitSlot::Staged, false) else {
        return Some(RecoveryVerdict::LeftUncertain);
    };
    let Ok(mut aside) = ops.inspect(CommitSlot::Aside, false) else {
        return Some(RecoveryVerdict::LeftUncertain);
    };

    if matches!(target, TargetState::RegularFile { digest: None, .. }) {
        let Ok(hashed) = ops.inspect(CommitSlot::Target, true) else {
            return Some(RecoveryVerdict::LeftUncertain);
        };
        target = hashed;
    }

    if !matches!(aside, TargetState::Absent) {
        if matches!(aside, TargetState::RegularFile { digest: None, .. }) {
            let Ok(hashed) = ops.inspect(CommitSlot::Aside, true) else {
                return Some(RecoveryVerdict::LeftUncertain);
            };
            aside = hashed;
        }
        let restore_verdict = if compare_target(&record.expected, &aside).is_conflict() {
            RecoveryVerdict::ConflictRecovered
        } else {
            RecoveryVerdict::NotAppliedCleaned
        };
        if matches!(target, TargetState::Absent) || target.is_empty_regular() {
            // Finding 1 & C: absent target OR empty placeholder + record means put `Aside` back;
            // Finding 2: remove `Staged` first to free disk space.
            ops.remove(CommitSlot::Staged);
            let existing = target.is_empty_regular().then_some(target.identity());
            return Some(match place_over_placeholder(ops, CommitSlot::Aside, existing) {
                PlaceholderOutcome::Placed => {
                    if ops.sync_directory().is_ok() {
                        restore_verdict
                    } else {
                        RecoveryVerdict::LeftUncertain
                    }
                }
                PlaceholderOutcome::Occupied => end_with(ops, record, RecoveryVerdict::ConflictRecovered),
                PlaceholderOutcome::Failed { .. } => RecoveryVerdict::LeftUncertain,
            });
        }
        // The new one was in place already, or the file was to go: what the user saw goes, as without the cut.
        if is_desired(&target) || desired.is_none() {
            match inspect_displaced(ops, CommitSlot::Aside, &record.expected) {
                Ok((_, m, false)) if !m.is_conflict() => ops.remove(CommitSlot::Aside),
                Ok(_) => {}
                Err(_) => return Some(RecoveryVerdict::LeftUncertain),
            }
        }
        let verdict = if is_desired(&target) {
            RecoveryVerdict::AppliedCleaned
        } else if target.digest().is_some() && target.digest() == aside.digest() {
            restore_verdict
        } else {
            RecoveryVerdict::ConflictRecovered
        };
        return Some(end_with(ops, record, verdict));
    }

    if matches!(staged, TargetState::Absent) {
        let verdict =
            if is_desired(&target) { RecoveryVerdict::AppliedCleaned } else { RecoveryVerdict::NotAppliedCleaned };
        return Some(verdict);
    }

    if is_desired(&target) {
        let Ok((displaced, m, is_open)) = inspect_displaced(ops, CommitSlot::Staged, &record.expected) else {
            return Some(RecoveryVerdict::LeftUncertain);
        };
        if !m.is_conflict() {
            let kept = let_go(ops, CommitSlot::Staged, is_open);
            return Some(match ops.sync_directory() {
                Err(_) => RecoveryVerdict::LeftUncertain,
                Ok(()) if kept.is_some() => RecoveryVerdict::AppliedKept,
                Ok(()) => RecoveryVerdict::AppliedCleaned,
            });
        }
        return Some(
            match rollback_swap(
                ops,
                desired.cloned(),
                target.identity(),
                displaced.digest().cloned(),
                displaced.identity(),
            ) {
                RollbackResult::Restored => {
                    let verdict = end_with(ops, record, RecoveryVerdict::ConflictRecovered);
                    if ops.sync_directory().is_ok() { verdict } else { RecoveryVerdict::LeftUncertain }
                }
                RollbackResult::Superseded => end_with(ops, record, RecoveryVerdict::ConflictRecovered),
                RollbackResult::Uncertain(_) => RecoveryVerdict::LeftUncertain,
            },
        );
    }
    Some(end_with(ops, record, RecoveryVerdict::NotAppliedCleaned))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    fn rev(s: &str) -> RevisionToken {
        RevisionToken::of_bytes(s.as_bytes())
    }

    fn id(n: u64) -> Option<ObjectIdentity> {
        Some(ObjectIdentity { volume: 1, object: n })
    }

    fn reg(n: u64, s: &str) -> TargetState {
        TargetState::regular(id(n), s.len() as u64, rev(s))
    }

    type ExchangeHook = Box<dyn FnOnce(&MemOps)>;

    struct MemOps {
        target: RefCell<TargetState>,
        staged: RefCell<TargetState>,
        aside: RefCell<TargetState>,
        unsupported_exchange: bool,
        fail_placeholder: bool,
        on_exchange: RefCell<Vec<ExchangeHook>>,
        /// What another program does right before and right after the file is moved aside.
        around_the_move: RefCell<[Option<ExchangeHook>; 2]>,
        next_id: RefCell<u64>,
        removed_log: RefCell<Vec<CommitSlot>>,
        /// Another program has what came out of the place of the file open.
        is_open: Cell<bool>,
    }

    impl MemOps {
        fn new(target: TargetState, staged: TargetState, aside: TargetState) -> Self {
            Self {
                target: RefCell::new(target),
                staged: RefCell::new(staged),
                aside: RefCell::new(aside),
                unsupported_exchange: false,
                fail_placeholder: false,
                on_exchange: RefCell::new(Vec::new()),
                around_the_move: RefCell::default(),
                next_id: RefCell::new(90),
                removed_log: RefCell::new(Vec::new()),
                is_open: Cell::new(false),
            }
        }

        fn slot(&self, s: CommitSlot) -> &RefCell<TargetState> {
            match s {
                CommitSlot::Target => &self.target,
                CommitSlot::Staged => &self.staged,
                CommitSlot::Aside => &self.aside,
            }
        }

        fn another(&self, moment: usize) {
            let hook = self.around_the_move.borrow_mut()[moment].take();
            hook.into_iter().for_each(|hook| hook(self));
        }

        fn link(&self, slot: CommitSlot) -> HardLinkResult {
            if !matches!(*self.target.borrow(), TargetState::Absent) {
                return HardLinkResult::AlreadyExists;
            }
            if self.unsupported_exchange {
                return HardLinkResult::Unsupported;
            }
            *self.target.borrow_mut() = self.slot(slot).borrow().clone();
            HardLinkResult::Linked
        }
    }

    impl CommitOps for MemOps {
        fn inspect(&self, slot: CommitSlot, force_digest: bool) -> Result<TargetState, FileFailure> {
            let state = self.slot(slot).borrow().clone();
            if force_digest && let TargetState::RegularFile { identity, bytes, digest: None, stamp } = state {
                return Ok(TargetState::RegularFile { identity, bytes, digest: Some(rev("big-65mb")), stamp });
            }
            Ok(state)
        }
        fn exchange(&self) -> ExchangeResult {
            if !self.on_exchange.borrow().is_empty() {
                let hook = self.on_exchange.borrow_mut().remove(0);
                hook(self);
            }
            if self.unsupported_exchange {
                return ExchangeResult::Unsupported;
            }
            if matches!(*self.target.borrow(), TargetState::Absent) {
                return ExchangeResult::TargetMissing;
            }
            std::mem::swap(&mut *self.target.borrow_mut(), &mut *self.staged.borrow_mut());
            ExchangeResult::Swapped
        }
        fn move_target_to_aside(&self) -> MoveAsideResult {
            self.another(0);
            if matches!(*self.target.borrow(), TargetState::Absent) {
                return MoveAsideResult::TargetMissing;
            }
            let old = std::mem::replace(&mut *self.target.borrow_mut(), TargetState::Absent);
            *self.aside.borrow_mut() = old;
            self.another(1);
            MoveAsideResult::Moved
        }
        fn hard_link_staged(&self) -> HardLinkResult {
            self.link(CommitSlot::Staged)
        }
        fn hard_link_aside(&self) -> HardLinkResult {
            self.link(CommitSlot::Aside)
        }
        fn create_empty_placeholder(&self) -> PlaceholderResult {
            if self.fail_placeholder {
                return PlaceholderResult::Failed(FileFailure::NoPermission);
            }
            if !matches!(*self.target.borrow(), TargetState::Absent) {
                return PlaceholderResult::AlreadyExists;
            }
            let mut n = self.next_id.borrow_mut();
            *n += 1;
            let pid = id(*n);
            *self.target.borrow_mut() = TargetState::regular(pid, 0, rev(""));
            PlaceholderResult::Created(pid)
        }
        fn rename_to_target(&self, from: CommitSlot) -> Result<(), FileFailure> {
            let moved = std::mem::replace(&mut *self.slot(from).borrow_mut(), TargetState::Absent);
            *self.target.borrow_mut() = moved;
            Ok(())
        }
        fn remove(&self, slot: CommitSlot) {
            self.removed_log.borrow_mut().push(slot);
            *self.slot(slot).borrow_mut() = TargetState::Absent;
        }
        fn is_open_to_write(&self, _: CommitSlot) -> bool {
            self.is_open.get()
        }
        fn sync_directory(&self) -> Result<(), FileFailure> {
            Ok(())
        }
    }

    #[test]
    fn target_comparison_table_tells_every_case_apart() {
        let exp_p = ExpectedTarget::present_digest(rev("one"), id(1));
        let exp_s = ExpectedTarget::SeenObject { kind: ObjectKind::Symlink, version: FileVersion::Digest(rev("l1")) };
        let cases = [
            (&ExpectedTarget::Absent, TargetState::Absent, TargetMatch::Matches, false),
            (&ExpectedTarget::Absent, reg(1, "new"), TargetMatch::CreatedMeanwhile, true),
            (
                &ExpectedTarget::Absent,
                TargetState::OtherObject { kind: ObjectKind::Directory, version: None },
                TargetMatch::AnotherObject(ObjectKind::Directory),
                true,
            ),
            (&exp_p, TargetState::Absent, TargetMatch::Absent, true),
            (&exp_p, reg(1, "one"), TargetMatch::Matches, false),
            (&exp_p, reg(1, "two"), TargetMatch::OtherContent, true),
            (&exp_p, reg(2, "one"), TargetMatch::DeletedAndRecreated { content_also_changed: false }, false),
            (&exp_p, reg(2, "two"), TargetMatch::DeletedAndRecreated { content_also_changed: true }, true),
            (
                &exp_p,
                TargetState::OtherObject { kind: ObjectKind::Symlink, version: None },
                TargetMatch::AnotherObject(ObjectKind::Symlink),
                true,
            ),
            (&exp_p, TargetState::regular_stamped(id(1), 70_000_000, rev("stamp")), TargetMatch::UnknownVersion, true),
            (
                &exp_s,
                TargetState::OtherObject { kind: ObjectKind::Symlink, version: Some(FileVersion::Digest(rev("l1"))) },
                TargetMatch::Matches,
                false,
            ),
            (
                &exp_s,
                TargetState::OtherObject { kind: ObjectKind::Symlink, version: Some(FileVersion::Digest(rev("l2"))) },
                TargetMatch::OtherContent,
                true,
            ),
        ];
        for (exp, obs, want, conflict) in cases {
            let got = compare_target(exp, &obs);
            assert_eq!((got, got.is_conflict()), (want, conflict), "{exp:?} vs {obs:?}");
        }
    }

    #[test]
    fn guarded_rollback_preserves_third_writer_and_handles_over_64mib_stamp() {
        // Third writer replaces target between swap and rollback -> displaced superseded reported.
        let ops = MemOps::new(reg(1, "one"), reg(10, "mine"), TargetState::Absent);
        ops.on_exchange.borrow_mut().push(Box::new(|o| {
            *o.target.borrow_mut() = reg(2, "theirs-1");
        }));
        let out = commit_target(&ops, &ExpectedTarget::present_digest(rev("one"), id(1)), &rev("mine"), id(10));
        assert_eq!(
            out,
            CommitOutcome::Changed {
                match_kind: TargetMatch::DeletedAndRecreated { content_also_changed: true },
                unproven: Vec::new(),
            }
        );
        assert_eq!(*ops.target.borrow(), reg(2, "theirs-1"));

        // Finding 3: >64 MiB staged file inspected only as stamp without identity -> force_digest resolves it!
        let ops = MemOps::new(
            reg(1, "mine"),
            TargetState::regular_stamped(None, 67_108_865, rev("stamp")),
            TargetState::Absent,
        );
        ops.on_exchange.borrow_mut().push(Box::new(|o| {
            *o.target.borrow_mut() = reg(2, "theirs");
        }));
        let out = commit_target(&ops, &ExpectedTarget::present_digest(rev("mine"), None), &rev("big-65mb"), None);
        assert_eq!(out, CommitOutcome::Changed { match_kind: TargetMatch::OtherContent, unproven: Vec::new() });
        assert_eq!(*ops.target.borrow(), reg(2, "theirs"));
        assert_eq!(*ops.staged.borrow(), TargetState::Absent);
    }

    /// However many write while a save is on its way, and however it is taken back: what came out of the place of the file
    /// is there again or beside it, also what the user saw, which a program may have open. Only the own copy goes.
    #[test]
    fn a_version_of_somebody_else_is_never_removed_by_a_save() {
        let writes = |number, text: &'static str| -> ExchangeHook {
            Box::new(move |ops: &MemOps| *ops.target.borrow_mut() = reg(number, text))
        };
        let seen = ExpectedTarget::present_digest(rev("one"), None);
        let ends = |ops: &MemOps| {
            let CommitOutcome::Changed { unproven, .. } = commit_target(ops, &seen, &rev("mine"), id(10)) else {
                panic!("somebody else came first");
            };
            let says = |state: &RefCell<TargetState>| state.borrow().digest().cloned();
            (unproven, [says(&ops.target), says(&ops.staged), says(&ops.aside)])
        };
        let (there, kept) = (|text: &str| Some(rev(text)), UnprovenWindow::DisplacedVersionKept);

        // Before each of the three exchanges.
        let ops = MemOps::new(reg(1, "one"), reg(10, "mine"), TargetState::Absent);
        ops.on_exchange.borrow_mut().extend([writes(2, "theirs"), writes(3, "later"), writes(4, "last")]);
        assert_eq!(ends(&ops), (vec![kept], [there("last"), there("later"), None]));
        // The second one says the same as the first, or removes the file.
        let ops = MemOps::new(reg(1, "one"), reg(10, "mine"), TargetState::Absent);
        ops.on_exchange.borrow_mut().extend([writes(2, "theirs"), writes(3, "theirs")]);
        assert_eq!(ends(&ops), (vec![kept], [there("theirs"), there("theirs"), None]));
        let ops = MemOps::new(reg(1, "one"), reg(10, "mine"), TargetState::Absent);
        let removes: ExchangeHook = Box::new(|ops| *ops.target.borrow_mut() = TargetState::Absent);
        ops.on_exchange.borrow_mut().extend([writes(2, "theirs"), removes]);
        assert_eq!(ends(&ops), (vec![kept], [None, there("theirs"), None]));
        // The own copy goes when it came back, unless somebody opened it while it was at the place of the file.
        for is_open in [false, true] {
            let ops = MemOps::new(reg(1, "one"), reg(10, "mine"), TargetState::Absent);
            ops.is_open.set(is_open);
            ops.on_exchange.borrow_mut().push(writes(2, "theirs"));
            let (unproven, own) = if is_open { (vec![kept], there("mine")) } else { (Vec::new(), None) };
            assert_eq!(ends(&ops), (unproven, [there("theirs"), own, None]));
        }

        // Where nothing can be exchanged: before the file is moved aside, and right after it.
        let gap = UnprovenWindow::NonExchangePlaceholderGap;
        for (hooks, unproven, left) in [
            ([Some(writes(2, "theirs")), Some(writes(3, "later"))], vec![gap, kept], ["later", "theirs"]),
            ([Some(writes(2, "theirs")), Some(writes(3, "theirs"))], vec![gap, kept], ["theirs", "theirs"]),
            ([None, Some(writes(3, "later"))], vec![gap, kept], ["later", "one"]),
        ] {
            let mut ops = MemOps::new(reg(1, "one"), reg(10, "mine"), TargetState::Absent);
            (ops.unsupported_exchange, ops.around_the_move) = (true, RefCell::new(hooks));
            let [target, aside] = left.map(there);
            assert_eq!(ends(&ops), (unproven, [target, None, aside]));
        }
    }

    /// Another program has the file open while it is saved. What it writes from then on goes into the version that came
    /// out, which stays: with either way to put the new one in place, and when the save was cut off right after that.
    #[test]
    fn a_version_a_program_can_still_write_into_stays_when_another_took_its_place() {
        let seen = ExpectedTarget::present_digest(rev("one"), None);
        let says = |ops: &MemOps| [&ops.target, &ops.staged, &ops.aside].map(|state| state.borrow().digest().cloned());
        let there = |text: &str| (!text.is_empty()).then(|| rev(text));
        for is_plain in [false, true] {
            for is_open in [false, true] {
                let mut ops = MemOps::new(reg(1, "one"), reg(10, "mine"), TargetState::Absent);
                (ops.unsupported_exchange, ops.is_open) = (is_plain, Cell::new(is_open));
                let gap = is_plain.then_some(UnprovenWindow::NonExchangePlaceholderGap);
                let kept = is_open.then_some(UnprovenWindow::DisplacedVersionKept);
                let unproven = gap.into_iter().chain(kept).collect();
                let saved = CommitOutcome::Saved { new_identity: id(10), unproven };
                assert_eq!(commit_target(&ops, &seen, &rev("mine"), id(10)), saved, "{is_plain} {is_open}");
                let one = if is_open { "one" } else { "" };
                let left = if is_plain { ["mine", "", one] } else { ["mine", one, ""] };
                assert_eq!(says(&ops), left.map(there), "{is_plain} {is_open}");

                let [staged, aside] =
                    if is_plain { [TargetState::Absent, reg(1, "one")] } else { [reg(1, "one"), TargetState::Absent] };
                let ops = MemOps::new(reg(10, "mine"), staged, aside);
                ops.is_open.set(is_open);
                let verdict = if is_open { RecoveryVerdict::AppliedKept } else { RecoveryVerdict::AppliedCleaned };
                assert_eq!(recover_commit(&ops, &of_a_save()), Some(verdict), "{is_plain} {is_open}");
                assert_eq!(says(&ops), left.map(there), "{is_plain} {is_open}");

                // It goes by itself when that program lets go of it and wrote nothing.
                let over = CommitRecord { over: Some(KeptAs::StillOpen), ..of_a_save() };
                assert_eq!(recover_commit(&ops, &over), Some(verdict), "{is_plain} {is_open}");
                ops.is_open.set(false);
                assert_eq!(recover_commit(&ops, &over), Some(RecoveryVerdict::AppliedCleaned));
                assert_eq!(says(&ops), ["mine", "", ""].map(there), "{is_plain} {is_open}");
            }
        }
    }

    /// What is recorded of a save of "mine" over "one".
    fn of_a_save() -> CommitRecord {
        CommitRecord {
            id: String::from("1"),
            root: CanonicalDirectory::new("/repo").unwrap(),
            path: String::from("a.txt"),
            kind: CommitKind::Save,
            staged_name: String::from(".codepuppy-stage-1"),
            aside_name: String::from(".codepuppy-aside-1"),
            expected: ExpectedTarget::present_digest(rev("one"), None),
            desired: Some(rev("mine")),
            was_mountpoint: false,
            over: None,
        }
    }

    #[test]
    fn non_exchange_placeholder_protocol_records_single_window_and_frees_staged_before_restore() {
        let mut ops = MemOps::new(reg(1, "one"), reg(10, "mine"), TargetState::Absent);
        ops.unsupported_exchange = true;
        let out = commit_target(&ops, &ExpectedTarget::present_digest(rev("one"), id(1)), &rev("mine"), id(10));
        assert_eq!(
            out,
            CommitOutcome::Saved { new_identity: id(10), unproven: vec![UnprovenWindow::NonExchangePlaceholderGap] }
        );
        assert_eq!(*ops.target.borrow(), reg(10, "mine"));
        assert_eq!(*ops.aside.borrow(), TargetState::Absent);

        // Concurrent writer before move-aside -> Staged removed FIRST, Aside restored over placeholder!
        let mut ops = MemOps::new(reg(1, "one"), reg(10, "mine"), TargetState::Absent);
        ops.unsupported_exchange = true;
        ops.on_exchange.borrow_mut().push(Box::new(|o| {
            *o.target.borrow_mut() = reg(2, "theirs");
        }));
        let out = commit_target(&ops, &ExpectedTarget::present_digest(rev("one"), id(1)), &rev("mine"), id(10));
        assert_eq!(
            out,
            CommitOutcome::Changed {
                match_kind: TargetMatch::DeletedAndRecreated { content_also_changed: true },
                unproven: vec![UnprovenWindow::NonExchangePlaceholderGap],
            }
        );
        assert_eq!(*ops.target.borrow(), reg(2, "theirs"));
        assert_eq!(*ops.removed_log.borrow(), vec![CommitSlot::Staged]);

        // When non-exchange placement and restore both fail after deleting Staged, Unknown names CommitSlot::Aside.
        let mut ops = MemOps::new(reg(1, "one"), reg(10, "mine"), TargetState::Absent);
        ops.unsupported_exchange = true;
        ops.fail_placeholder = true;
        let out = commit_target(&ops, &ExpectedTarget::present_digest(rev("one"), id(1)), &rev("mine"), id(10));
        assert_eq!(
            out,
            CommitOutcome::Unknown(UnknownCommit::RollbackUnconfirmed { original_slot: CommitSlot::Aside })
        );
        assert_eq!(*ops.staged.borrow(), TargetState::Absent);
        assert_eq!(*ops.aside.borrow(), reg(1, "one"));
    }

    #[test]
    fn repro_1_recovery_puts_aside_back_over_empty_placeholder_and_rejects_bad_names() {
        let rec = CommitRecord {
            id: String::from("1-deadbeef"),
            root: CanonicalDirectory::new("/repo").unwrap(),
            path: String::from("a.txt"),
            kind: CommitKind::Save,
            staged_name: String::from(".codepuppy-stage-1-deadbeef"),
            aside_name: String::from(".codepuppy-aside-1-deadbeef"),
            expected: ExpectedTarget::present_digest(rev("one"), None),
            desired: Some(rev("mine")),
            was_mountpoint: false,
            over: None,
        };
        let journal = CommitJournal::new(vec![rec.clone()]);
        assert_eq!(CommitJournal::decode(&journal.encode()), Some(journal));
        assert!(!is_own_stage_name("../evil"));
        assert!(!is_own_aside_name(".git/hooks/post-checkout"));

        // Target is empty placeholder (0 bytes), Aside holds complete "theirs": MUST restore Aside!
        let ops = MemOps::new(reg(99, ""), reg(10, "mine"), reg(2, "theirs"));
        assert_eq!(recover_commit(&ops, &rec), Some(RecoveryVerdict::ConflictRecovered));
        assert_eq!(*ops.target.borrow(), reg(2, "theirs"), "Aside must be put back over empty placeholder");
        assert_eq!(*ops.staged.borrow(), TargetState::Absent);
        assert_eq!(*ops.aside.borrow(), TargetState::Absent);
    }

    /// Another program writes at every moment of a removal: only what the user saw goes.
    #[test]
    fn a_removal_takes_only_what_was_seen_and_leaves_what_another_program_wrote() {
        let seen = ExpectedTarget::present_digest(rev("one"), None);
        let writes = |text: &'static str| -> Option<ExchangeHook> {
            Some(Box::new(move |ops: &MemOps| *ops.target.borrow_mut() = reg(7, text)))
        };
        for is_plain in [false, true] {
            let removed = |hooks| {
                let mut ops = MemOps::new(reg(1, "one"), TargetState::Absent, TargetState::Absent);
                (ops.unsupported_exchange, ops.around_the_move) = (is_plain, RefCell::new(hooks));
                let out = remove_target(&ops, &seen);
                (out, [&ops.target, &ops.aside].map(|state| state.borrow().digest().cloned()))
            };
            let left = |target: &str| [(!target.is_empty()).then(|| rev(target)), None];
            let gone = CommitOutcome::Saved { new_identity: None, unproven: Vec::new() };
            let changed = |unproven| CommitOutcome::Changed { match_kind: TargetMatch::OtherContent, unproven };
            assert_eq!(removed([None, None]), (gone.clone(), left("")));
            assert_eq!(removed([writes("theirs"), None]), (changed(Vec::new()), left("theirs")));
            assert_eq!(removed([None, writes("new")]), (gone, left("new")), "one that is made anew stays");
            let kept = changed(vec![UnprovenWindow::DisplacedVersionKept]);
            let both = ["later", "theirs"].map(|text| Some(rev(text)));
            assert_eq!(removed([writes("theirs"), writes("later")]), (kept, both), "and so does one before it");
        }
        let ops = MemOps::new(reg(2, "two"), TargetState::Absent, TargetState::Absent);
        assert!(matches!(remove_target(&ops, &seen), CommitOutcome::Changed { .. }));
        assert_eq!(*ops.target.borrow(), reg(2, "two"), "it was another one before the press arrived");
    }

    /// The program ended while a file was being removed: it is there again, and what was written since stays.
    #[test]
    fn a_removal_that_was_cut_short_puts_the_file_back() {
        use RecoveryVerdict::{ConflictKept, ConflictRecovered, NotAppliedCleaned};
        let record = CommitRecord {
            id: String::from("1"),
            root: CanonicalDirectory::new("/repo").unwrap(),
            path: String::from("a.txt"),
            kind: CommitKind::GitRestore,
            staged_name: String::from(".codepuppy-stage-1"),
            aside_name: String::from(".codepuppy-aside-1"),
            expected: ExpectedTarget::present_digest(rev("one"), None),
            desired: None,
            was_mountpoint: false,
            over: None,
        };
        let state = |number, text: &str| if text.is_empty() { TargetState::Absent } else { reg(number, text) };
        // The file and what was moved aside; then the verdict and what is left.
        for (before, verdict, after) in [
            (["", "one"], NotAppliedCleaned, ["one", ""]),
            (["", "theirs"], ConflictRecovered, ["theirs", ""]),
            (["one", "one"], NotAppliedCleaned, ["one", ""]),
            (["new", "one"], ConflictRecovered, ["new", ""]),
            (["new", "theirs"], ConflictKept, ["new", "theirs"]),
            (["theirs", "theirs"], ConflictKept, ["theirs", "theirs"]),
            (["", ""], NotAppliedCleaned, ["", ""]),
            (["one", ""], NotAppliedCleaned, ["one", ""]),
        ] {
            let ops = MemOps::new(state(1, before[0]), TargetState::Absent, state(3, before[1]));
            assert_eq!(recover_commit(&ops, &record), Some(verdict), "{before:?}");
            let left = [&ops.target, &ops.aside].map(|state| state.borrow().digest().cloned());
            assert_eq!(left, after.map(|text| (!text.is_empty()).then(|| rev(text))), "{before:?}");
        }
        // It was linked back to its place and is still aside too: one file, which keeps the name it had.
        let ops = MemOps::new(reg(1, "theirs"), TargetState::Absent, reg(1, "theirs"));
        assert_eq!(recover_commit(&ops, &record), Some(ConflictRecovered));
        assert_eq!((&*ops.target.borrow(), &*ops.aside.borrow()), (&reg(1, "theirs"), &TargetState::Absent));
    }

    /// Whatever became of the file: only the own copy goes, and what a save that was through took the place of. The rest
    /// stays until the file holds it and nobody can write into it any more.
    #[test]
    fn a_copy_that_came_from_the_place_of_the_file_goes_only_when_nothing_can_be_lost_with_it() {
        use RecoveryVerdict::{AppliedCleaned, AppliedKept, ConflictKept, ConflictRecovered, NotAppliedCleaned};
        let record = of_a_save();
        // The file, the copy that was staged and the one that was moved aside; then the verdict and what is left.
        let cases = [
            (["mine2", "theirs", ""], ConflictKept, ["mine2", "theirs", ""]),
            (["one", "theirs", ""], ConflictKept, ["one", "theirs", ""]),
            (["", "theirs", ""], ConflictKept, ["", "theirs", ""]),
            (["mine2", "mine", "theirs"], ConflictKept, ["mine2", "", "theirs"]),
            (["mine", "", "theirs"], AppliedKept, ["mine", "", "theirs"]),
            (["mine", "theirs", ""], ConflictRecovered, ["theirs", "", ""]),
            (["", "mine", "theirs"], ConflictRecovered, ["theirs", "", ""]),
            (["theirs", "theirs", ""], ConflictKept, ["theirs", "theirs", ""]),
            (["theirs", "mine", ""], NotAppliedCleaned, ["theirs", "", ""]),
            (["mine2", "one", ""], ConflictKept, ["mine2", "one", ""]),
            (["mine2", "mine", "one"], ConflictKept, ["mine2", "", "one"]),
            (["mine", "one", ""], AppliedCleaned, ["mine", "", ""]),
            (["mine", "", "one"], AppliedCleaned, ["mine", "", ""]),
        ];
        let state = |number, text: &str| if text.is_empty() { TargetState::Absent } else { reg(number, text) };
        let says = |state: &RefCell<TargetState>| state.borrow().digest().cloned();
        for (before, verdict, after) in cases {
            let ops = MemOps::new(state(1, before[0]), state(2, before[1]), state(3, before[2]));
            let after = after.map(|text| (!text.is_empty()).then(|| rev(text)));
            assert_eq!(recover_commit(&ops, &record), Some(verdict), "{before:?}");
            assert_eq!([says(&ops.target), says(&ops.staged), says(&ops.aside)], after, "{before:?}");
            let as_what = match verdict {
                ConflictKept => Some(KeptAs::Conflict),
                AppliedKept => Some(KeptAs::StillOpen),
                _ => None,
            };
            if as_what.is_some() {
                let over = CommitRecord { over: as_what, ..record.clone() };
                let copy = after[1].clone().or(after[2].clone());
                *ops.target.borrow_mut() = reg(4, "something else");
                assert_eq!(recover_commit(&ops, &over), Some(verdict), "{before:?}");
                *ops.target.borrow_mut() = TargetState::regular(id(4), 1, copy.clone().unwrap());
                ops.is_open.set(true);
                assert_eq!(recover_commit(&ops, &over), Some(verdict), "{before:?}: taken over, and still open");
                assert_eq!(says(&ops.staged).or(says(&ops.aside)), copy);
                ops.is_open.set(false);
                let gone = if verdict == AppliedKept { AppliedCleaned } else { ConflictRecovered };
                assert_eq!(recover_commit(&ops, &over), Some(gone), "{before:?}: taken over");
                assert_eq!((says(&ops.staged), says(&ops.aside)), (None, None));
            }
        }
    }
}
