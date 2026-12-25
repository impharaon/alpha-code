//! The one rule for committing a user file change (plain save, explicit overwrite, and Git restore)
//! and recovering one interrupted by a process kill (I-45, ADR-060).
//!
//! This module is pure domain logic (zero I/O): adapters (`codepuppy-storage` for workspace saves and
//! `codepuppy-platform` for Git restores) prepare bytes on disk and execute each [`CommitAction`]
//! yielded by [`CommitMachine`] or [`RecoveryMachine`].

use codepuppy_contracts::primitives::RevisionToken;
use serde::{Deserialize, Serialize};

use crate::files::FileFailure;

/// Maximum atomic swap bounces while restoring a displaced version against concurrent third writers.
pub const MAX_ROLLBACK_SWAPS: usize = 8;

/// Prefix shared by every ephemeral file created during a file commit.
pub const COMMIT_TEMP_PREFIX: &str = ".codepuppy-";
pub const COMMIT_STAGE_PREFIX: &str = ".codepuppy-stage-";
pub const COMMIT_ASIDE_PREFIX: &str = ".codepuppy-aside-";
pub const COMMIT_INTENT_PREFIX: &str = ".codepuppy-commit-";
pub const COMMIT_WINBAK_PREFIX: &str = ".codepuppy-winbak-";

/// Version of the ephemeral [`CommitIntent`] JSON record.
const INTENT_VERSION: u32 = 1;

/// Platform-supplied identity of an object on disk (`(dev, ino)` on Unix, path hash + creation time on Windows).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ObjectIdentity {
    pub volume: u64,
    pub object: u64,
}

/// Kind of filesystem entry observed at a path without following a trailing symlink.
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

/// What a single observation of a filesystem slot found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetState {
    /// Nothing exists at the path.
    Absent,
    /// A regular file exists with its content revision and optional platform object identity.
    RegularFile {
        identity: Option<ObjectIdentity>,
        version: RevisionToken,
        /// Optional fallback stamp used only by Git for files whose full bytes exceeded its listing budget.
        fallback_version: Option<RevisionToken>,
    },
    /// Something other than a regular file stands at the path (directory, symlink, FIFO, socket, device).
    OtherObject { kind: ObjectKind, version: Option<RevisionToken> },
}

impl TargetState {
    /// Regular file with full-content revision and optional object identity.
    pub fn regular(identity: Option<ObjectIdentity>, version: RevisionToken) -> Self {
        Self::RegularFile { identity, version, fallback_version: None }
    }

    pub const fn identity(&self) -> Option<ObjectIdentity> {
        match self {
            Self::RegularFile { identity, .. } => *identity,
            Self::Absent | Self::OtherObject { .. } => None,
        }
    }

    /// Whether this observation is still the exact staged file we placed at `Target`.
    pub fn is_staged(&self, staged_identity: Option<ObjectIdentity>, desired: &RevisionToken) -> bool {
        match self {
            Self::RegularFile { identity, version, .. } => {
                version == desired
                    && match (staged_identity, *identity) {
                        (Some(expected), Some(observed)) => expected == observed,
                        _ => true,
                    }
            }
            Self::Absent | Self::OtherObject { .. } => false,
        }
    }
}

/// What the user saw and authorized this commit to act upon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExpectedTarget {
    /// Nothing existed at the target path (creating anew, or restoring a deleted Git file).
    Absent,
    /// A regular file existed with `version`, and optionally this exact `identity`.
    Present { version: RevisionToken, identity: Option<ObjectIdentity> },
    /// A non-regular working-tree entry seen by Git (for instance a symlink replaced over a tracked file).
    SeenObject { kind: ObjectKind, version: RevisionToken },
}

/// Classification of the observed [`TargetState`] against [`ExpectedTarget`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetMatch {
    /// Matches what the user saw (same absence, or same regular file identity and content revision).
    Matches,
    /// Expected a file, but nothing exists at the path now.
    Absent,
    /// Expected nothing, but a regular file was created meanwhile.
    CreatedMeanwhile,
    /// Expected a regular file with identity X, but another regular file (identity Y != X) stands there now.
    DeletedAndRecreated { content_also_changed: bool },
    /// A directory, symlink, FIFO or other unexpected object stands in the place.
    AnotherObject(ObjectKind),
    /// Same object identity (or identity unavailable), but its bytes changed.
    OtherContent,
}

impl TargetMatch {
    pub const fn is_match(self) -> bool {
        matches!(self, Self::Matches)
    }
}

/// Single authoritative comparison table between what the user saw and what stands on disk now.
pub fn compare_target(expected: &ExpectedTarget, observed: &TargetState) -> TargetMatch {
    match (expected, observed) {
        (ExpectedTarget::Absent, TargetState::Absent) => TargetMatch::Matches,
        (ExpectedTarget::Absent, TargetState::RegularFile { .. }) => TargetMatch::CreatedMeanwhile,
        (ExpectedTarget::Absent, TargetState::OtherObject { kind, .. }) => TargetMatch::AnotherObject(*kind),
        (ExpectedTarget::Present { .. }, TargetState::Absent) => TargetMatch::Absent,
        (ExpectedTarget::Present { .. }, TargetState::OtherObject { kind, .. }) => TargetMatch::AnotherObject(*kind),
        (
            ExpectedTarget::Present { version: expected_version, identity: expected_id },
            TargetState::RegularFile { identity: observed_id, version: observed_version, fallback_version },
        ) => {
            let same_content =
                expected_version == observed_version || fallback_version.as_ref() == Some(expected_version);
            if let (Some(exp), Some(obs)) = (*expected_id, *observed_id)
                && exp != obs
            {
                return TargetMatch::DeletedAndRecreated { content_also_changed: !same_content };
            }
            if same_content { TargetMatch::Matches } else { TargetMatch::OtherContent }
        }
        (ExpectedTarget::SeenObject { .. }, TargetState::Absent) => TargetMatch::Absent,
        (ExpectedTarget::SeenObject { .. }, TargetState::RegularFile { .. }) => {
            TargetMatch::AnotherObject(ObjectKind::RegularFile)
        }
        (
            ExpectedTarget::SeenObject { kind: expected_kind, version: expected_version },
            TargetState::OtherObject { kind: observed_kind, version: observed_version },
        ) => {
            if expected_kind != observed_kind {
                TargetMatch::AnotherObject(*observed_kind)
            } else if observed_version.as_ref() == Some(expected_version) {
                TargetMatch::Matches
            } else {
                TargetMatch::OtherContent
            }
        }
    }
}

/// Slot involved in a commit or recovery sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommitSlot {
    Target,
    Staged,
    Aside,
}

/// Mechanism that placed a file into an empty slot without overwriting any existing entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FreePlaceKind {
    /// Atomic `hard_link` into an empty slot followed by unlinking the source.
    AtomicHardLink,
    /// Atomic exclusive rename (`renamex_np(RENAME_EXCL)`, `MoveFileExW(..., 0)`, `renameat2(RENAME_NOREPLACE)`).
    AtomicExclusiveRename,
    /// `O_CREAT | O_EXCL` exclusive create + copy + fsync (used on filesystems lacking both link and exclusive rename,
    /// such as macOS exFAT).
    ExclusiveCreateCopy,
}

/// Explicit record of a window where a filesystem without single-step exchange or exclusive rename cannot rule out
/// interruption/in-place-fd races. Never hidden and never causes a refusal to save.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnprovenWindow {
    /// Filesystem lacks single-step atomic exchange (e.g. exFAT or network drive): between moving the old target aside
    /// and placing the replacement exclusively, the target path is briefly absent, and an external holder of an
    /// already-open fd writing in-place to the moved inode after our read and before unlink cannot be blocked.
    MoveAsideGap,
    /// Filesystem lacks both hard links and exclusive rename (e.g. macOS exFAT): creating into the empty slot uses
    /// `O_CREAT | O_EXCL` + copy + fsync; a concurrent creator is never overwritten, but a hard kill mid-copy leaves
    /// a partial file at the target path.
    ExclusiveCreateCopyGap,
}

impl UnprovenWindow {
    pub const fn summary(self) -> &'static str {
        match self {
            Self::MoveAsideGap => {
                "filesystem lacks atomic exchange: brief absence between move-aside and exclusive place, and late in-place fd writes to the moved inode"
            }
            Self::ExclusiveCreateCopyGap => {
                "filesystem lacks hard links and exclusive rename: O_CREAT|O_EXCL copy can leave a partial file on hard kill mid-copy"
            }
        }
    }
}

/// Why a commit ended in an unknown state that must be verified before any further write.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnknownCommit {
    /// Placement succeeded, but syncing the parent directory was not confirmed.
    DurabilityUnconfirmed,
    /// Exchange reported an uncertain failure where the target may already have been moved.
    ExchangeUncertain,
    /// The file displaced by exchange could not be inspected.
    PostExchangeUnreadable,
    /// Restoring a displaced file failed or could not be confirmed.
    RollbackUnconfirmed,
    /// Concurrent third writers prevented guarded rollback from settling within [`MAX_ROLLBACK_SWAPS`].
    RollbackContested,
}

/// Final domain verdict of one file commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitOutcome {
    /// The desired bytes are in place and durable.
    Saved { new_identity: Option<ObjectIdentity>, unproven: Vec<UnprovenWindow> },
    /// Somebody else changed, created, deleted, recreated, or replaced the target; their state is preserved.
    Changed { match_kind: TargetMatch },
    /// Certainly failed before altering the target (or after cleanly restoring it).
    Failed(FileFailure),
    /// The commit reached an uncertain state; caller must inspect rather than write blindly.
    Unknown(UnknownCommit),
}

/// Result of attempting atomic exchange between `Staged` and `Target`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExchangeResult {
    Swapped,
    TargetMissing,
    Unsupported,
    Failed(FileFailure),
    Unknown,
}

/// Result of moving `Target` to the unique unused `Aside` slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveAsideResult {
    Moved,
    TargetMissing,
    Failed(FileFailure),
}

/// Result of placing `from` into `Target` only where nothing exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceFreeResult {
    Placed(FreePlaceKind),
    AlreadyExists,
    Failed(FileFailure),
}

/// Action yielded by [`CommitMachine`] or [`RecoveryMachine`] for the adapter to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitAction {
    Inspect(CommitSlot),
    WriteIntent,
    Exchange,
    MoveTargetToAside,
    PlaceWhereFree { from: CommitSlot },
    Remove(CommitSlot),
    RemoveIntent,
    SyncDirectory,
    Finish(CommitOutcome),
}

/// Outcome of one [`CommitAction`] fed back to [`CommitMachine::step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitStepResult {
    Inspected(Result<TargetState, FileFailure>),
    IntentWritten(Result<(), FileFailure>),
    Exchanged(ExchangeResult),
    MovedToAside(MoveAsideResult),
    PlacedWhereFree(PlaceFreeResult),
    Removed,
    Synced(Result<(), FileFailure>),
}

/// Ephemeral crash-recovery record written beside the staged file immediately before mutating `Target`
/// and removed on every normal completion, refusal, or restart recovery. Holds hashes/metadata only — never file bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitIntent {
    pub v: u32,
    pub pid: u32,
    pub seq: u64,
    pub target_name: String,
    pub staged_name: String,
    pub aside_name: String,
    pub expected_kind: Option<ObjectKind>,
    pub expected_version: Option<String>,
    pub expected_identity: Option<ObjectIdentity>,
    pub desired_version: String,
    pub staged_identity: Option<ObjectIdentity>,
}

impl CommitIntent {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pid: u32,
        seq: u64,
        target_name: String,
        staged_name: String,
        aside_name: String,
        expected: &ExpectedTarget,
        desired_version: &RevisionToken,
        staged_identity: Option<ObjectIdentity>,
    ) -> Self {
        let (expected_kind, expected_version, expected_identity) = match expected {
            ExpectedTarget::Absent => (None, None, None),
            ExpectedTarget::Present { version, identity } => {
                (Some(ObjectKind::RegularFile), Some(version.encode()), *identity)
            }
            ExpectedTarget::SeenObject { kind, version } => (Some(*kind), Some(version.encode()), None),
        };
        Self {
            v: INTENT_VERSION,
            pid,
            seq,
            target_name,
            staged_name,
            aside_name,
            expected_kind,
            expected_version,
            expected_identity,
            desired_version: desired_version.encode(),
            staged_identity,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let intent = serde_json::from_slice::<Self>(bytes).ok()?;
        (intent.v == INTENT_VERSION).then_some(intent)
    }

    pub fn expected_target(&self) -> Option<ExpectedTarget> {
        match (&self.expected_kind, &self.expected_version) {
            (None, None) => Some(ExpectedTarget::Absent),
            (Some(ObjectKind::RegularFile), Some(encoded)) => Some(ExpectedTarget::Present {
                version: RevisionToken::parse(encoded).ok()?,
                identity: self.expected_identity,
            }),
            (Some(kind), Some(encoded)) => {
                Some(ExpectedTarget::SeenObject { kind: *kind, version: RevisionToken::parse(encoded).ok()? })
            }
            _ => None,
        }
    }

    pub fn desired_revision(&self) -> Option<RevisionToken> {
        RevisionToken::parse(&self.desired_version).ok()
    }
}

/// Pure sans-I/O commit state machine shared by save, explicit overwrite, and Git restore.
#[derive(Clone, Debug)]
pub struct CommitMachine {
    expected: ExpectedTarget,
    desired_version: RevisionToken,
    staged_identity: Option<ObjectIdentity>,
    unproven: Vec<UnprovenWindow>,
    intent_written: bool,
    phase: Phase,
}

#[derive(Clone, Debug)]
enum Phase {
    PreCheck,
    WritingIntent,
    CreatingFree,
    Exchanging,
    InspectingDisplaced,
    /// Guarded rollback: verify `Target` still holds `placed_at_target` before swapping `Staged` back in.
    RollbackCheckTarget {
        conflict: TargetMatch,
        placed_at_target: TargetState,
        displaced_in_staged: TargetState,
        swaps_left: usize,
    },
    RollbackExchanging {
        conflict: TargetMatch,
        placed_at_target: TargetState,
        displaced_in_staged: TargetState,
        swaps_left: usize,
    },
    RollbackInspectingOut {
        conflict: TargetMatch,
        expected_out: TargetState,
        now_at_target: TargetState,
        swaps_left: usize,
    },
    MovingToAside,
    InspectingAside,
    PlacingAfterAside,
    RestoringAside {
        final_outcome: PendingRestoreOutcome,
    },
    RemovingAside {
        next: CleanupNext,
    },
    RemovingStaged {
        next: CleanupNext,
    },
    RemovingIntent {
        next: AfterIntentRemoved,
    },
    SyncingDir {
        new_identity: Option<ObjectIdentity>,
    },
    Done,
}

#[derive(Clone, Debug)]
enum PendingRestoreOutcome {
    Conflict(TargetMatch),
    Failure(FileFailure),
    Unknown(UnknownCommit),
}

#[derive(Clone, Debug)]
enum CleanupNext {
    RemoveStaged(AfterIntentRemoved),
    RemoveIntent(AfterIntentRemoved),
}

#[derive(Clone, Debug)]
enum AfterIntentRemoved {
    SyncDir { new_identity: Option<ObjectIdentity> },
    Finish(CommitOutcome),
}

impl CommitMachine {
    pub fn start(
        expected: ExpectedTarget,
        desired_version: RevisionToken,
        staged_identity: Option<ObjectIdentity>,
    ) -> (Self, CommitAction) {
        let machine = Self {
            expected,
            desired_version,
            staged_identity,
            unproven: Vec::new(),
            intent_written: false,
            phase: Phase::PreCheck,
        };
        (machine, CommitAction::Inspect(CommitSlot::Target))
    }

    fn record_unproven(&mut self, window: UnprovenWindow) {
        if !self.unproven.contains(&window) {
            self.unproven.push(window);
        }
    }

    fn staged_target_state(&self) -> TargetState {
        TargetState::regular(self.staged_identity, self.desired_version.clone())
    }

    fn begin_cleanup(&mut self, remove_aside: bool, remove_staged: bool, after: AfterIntentRemoved) -> CommitAction {
        if remove_aside {
            let next = if remove_staged { CleanupNext::RemoveStaged(after) } else { CleanupNext::RemoveIntent(after) };
            self.phase = Phase::RemovingAside { next };
            return CommitAction::Remove(CommitSlot::Aside);
        }
        if remove_staged {
            self.phase = Phase::RemovingStaged { next: CleanupNext::RemoveIntent(after) };
            return CommitAction::Remove(CommitSlot::Staged);
        }
        self.finish_intent_cleanup(after)
    }

    fn finish_intent_cleanup(&mut self, after: AfterIntentRemoved) -> CommitAction {
        if self.intent_written {
            self.intent_written = false;
            self.phase = Phase::RemovingIntent { next: after };
            return CommitAction::RemoveIntent;
        }
        self.after_intent(after)
    }

    fn after_intent(&mut self, after: AfterIntentRemoved) -> CommitAction {
        match after {
            AfterIntentRemoved::SyncDir { new_identity } => {
                self.phase = Phase::SyncingDir { new_identity };
                CommitAction::SyncDirectory
            }
            AfterIntentRemoved::Finish(outcome) => {
                self.phase = Phase::Done;
                CommitAction::Finish(outcome)
            }
        }
    }

    pub fn step(&mut self, result: CommitStepResult) -> CommitAction {
        let phase = std::mem::replace(&mut self.phase, Phase::Done);
        match (phase, result) {
            (Phase::PreCheck, CommitStepResult::Inspected(Ok(observed))) => {
                let match_kind = compare_target(&self.expected, &observed);
                if !match_kind.is_match() {
                    return self.begin_cleanup(
                        false,
                        true,
                        AfterIntentRemoved::Finish(CommitOutcome::Changed { match_kind }),
                    );
                }
                self.phase = Phase::WritingIntent;
                CommitAction::WriteIntent
            }
            (Phase::PreCheck, CommitStepResult::Inspected(Err(err))) => {
                self.begin_cleanup(false, true, AfterIntentRemoved::Finish(CommitOutcome::Failed(err)))
            }
            (Phase::WritingIntent, CommitStepResult::IntentWritten(Ok(()))) => {
                self.intent_written = true;
                if self.expected == ExpectedTarget::Absent {
                    self.phase = Phase::CreatingFree;
                    CommitAction::PlaceWhereFree { from: CommitSlot::Staged }
                } else {
                    self.phase = Phase::Exchanging;
                    CommitAction::Exchange
                }
            }
            (Phase::WritingIntent, CommitStepResult::IntentWritten(Err(err))) => {
                self.begin_cleanup(false, true, AfterIntentRemoved::Finish(CommitOutcome::Failed(err)))
            }
            (Phase::CreatingFree, CommitStepResult::PlacedWhereFree(placed)) => match placed {
                PlaceFreeResult::Placed(kind) => {
                    if kind == FreePlaceKind::ExclusiveCreateCopy {
                        self.record_unproven(UnprovenWindow::ExclusiveCreateCopyGap);
                    }
                    let new_identity =
                        if kind == FreePlaceKind::ExclusiveCreateCopy { None } else { self.staged_identity };
                    self.begin_cleanup(false, true, AfterIntentRemoved::SyncDir { new_identity })
                }
                PlaceFreeResult::AlreadyExists => self.begin_cleanup(
                    false,
                    true,
                    AfterIntentRemoved::Finish(CommitOutcome::Changed { match_kind: TargetMatch::CreatedMeanwhile }),
                ),
                PlaceFreeResult::Failed(err) => {
                    self.begin_cleanup(false, true, AfterIntentRemoved::Finish(CommitOutcome::Failed(err)))
                }
            },
            (Phase::Exchanging, CommitStepResult::Exchanged(exchanged)) => match exchanged {
                ExchangeResult::Swapped => {
                    self.phase = Phase::InspectingDisplaced;
                    CommitAction::Inspect(CommitSlot::Staged)
                }
                ExchangeResult::TargetMissing => self.begin_cleanup(
                    false,
                    true,
                    AfterIntentRemoved::Finish(CommitOutcome::Changed { match_kind: TargetMatch::Absent }),
                ),
                ExchangeResult::Unsupported => {
                    self.record_unproven(UnprovenWindow::MoveAsideGap);
                    self.phase = Phase::MovingToAside;
                    CommitAction::MoveTargetToAside
                }
                ExchangeResult::Failed(err) => {
                    self.begin_cleanup(false, true, AfterIntentRemoved::Finish(CommitOutcome::Failed(err)))
                }
                ExchangeResult::Unknown => {
                    // Do not remove staged/intent on uncertain exchange: leave verifiable state for recovery.
                    self.phase = Phase::Done;
                    CommitAction::Finish(CommitOutcome::Unknown(UnknownCommit::ExchangeUncertain))
                }
            },
            (Phase::InspectingDisplaced, CommitStepResult::Inspected(Ok(displaced))) => {
                let match_kind = compare_target(&self.expected, &displaced);
                if match_kind.is_match() {
                    return self.begin_cleanup(
                        false,
                        true,
                        AfterIntentRemoved::SyncDir { new_identity: self.staged_identity },
                    );
                }
                // Conflict detected: inspect `Target` first before swapping `displaced` back, so a third writer
                // that already replaced or modified `Target` is never overwritten.
                self.phase = Phase::RollbackCheckTarget {
                    conflict: match_kind,
                    placed_at_target: self.staged_target_state(),
                    displaced_in_staged: displaced,
                    swaps_left: MAX_ROLLBACK_SWAPS,
                };
                CommitAction::Inspect(CommitSlot::Target)
            }
            (Phase::InspectingDisplaced, CommitStepResult::Inspected(Err(_))) => {
                self.phase = Phase::Done;
                CommitAction::Finish(CommitOutcome::Unknown(UnknownCommit::PostExchangeUnreadable))
            }
            (
                Phase::RollbackCheckTarget { conflict, placed_at_target, displaced_in_staged, swaps_left },
                CommitStepResult::Inspected(Ok(now_at_target)),
            ) => {
                if !same_observed_state(&placed_at_target, &now_at_target) {
                    // A third program already modified, replaced, or deleted `Target`: keep its state untouched.
                    return self.begin_cleanup(
                        false,
                        true,
                        AfterIntentRemoved::Finish(CommitOutcome::Changed { match_kind: conflict }),
                    );
                }
                self.phase = Phase::RollbackExchanging { conflict, placed_at_target, displaced_in_staged, swaps_left };
                CommitAction::Exchange
            }
            (Phase::RollbackCheckTarget { .. }, CommitStepResult::Inspected(Err(_))) => {
                self.phase = Phase::Done;
                CommitAction::Finish(CommitOutcome::Unknown(UnknownCommit::RollbackUnconfirmed))
            }
            (
                Phase::RollbackExchanging { conflict, placed_at_target, displaced_in_staged, swaps_left },
                CommitStepResult::Exchanged(exchanged),
            ) => match exchanged {
                ExchangeResult::Swapped => {
                    self.phase = Phase::RollbackInspectingOut {
                        conflict,
                        expected_out: placed_at_target,
                        now_at_target: displaced_in_staged,
                        swaps_left,
                    };
                    CommitAction::Inspect(CommitSlot::Staged)
                }
                ExchangeResult::TargetMissing => {
                    // A third program deleted `Target` right before rollback exchange: do not resurrect old bytes.
                    self.begin_cleanup(
                        false,
                        true,
                        AfterIntentRemoved::Finish(CommitOutcome::Changed { match_kind: conflict }),
                    )
                }
                ExchangeResult::Unsupported | ExchangeResult::Failed(_) | ExchangeResult::Unknown => {
                    self.phase = Phase::Done;
                    CommitAction::Finish(CommitOutcome::Unknown(UnknownCommit::RollbackUnconfirmed))
                }
            },
            (
                Phase::RollbackInspectingOut { conflict, expected_out, now_at_target, swaps_left },
                CommitStepResult::Inspected(Ok(came_out)),
            ) => {
                if same_observed_state(&expected_out, &came_out) {
                    // Clean guarded rollback: nobody intervened during the swap.
                    return self.begin_cleanup(
                        false,
                        true,
                        AfterIntentRemoved::Finish(CommitOutcome::Changed { match_kind: conflict }),
                    );
                }
                // A third program wrote a newer file into `Target` right before our rollback swap, so `came_out`
                // (in `Staged`) now holds that newer write while `Target` holds `now_at_target` (older).
                // Swap `came_out` back into `Target` so the newer third write wins.
                if swaps_left == 0 {
                    self.phase = Phase::Done;
                    return CommitAction::Finish(CommitOutcome::Unknown(UnknownCommit::RollbackContested));
                }
                self.phase = Phase::RollbackCheckTarget {
                    conflict,
                    placed_at_target: now_at_target,
                    displaced_in_staged: came_out,
                    swaps_left: swaps_left - 1,
                };
                CommitAction::Inspect(CommitSlot::Target)
            }
            (Phase::RollbackInspectingOut { .. }, CommitStepResult::Inspected(Err(_))) => {
                self.phase = Phase::Done;
                CommitAction::Finish(CommitOutcome::Unknown(UnknownCommit::RollbackUnconfirmed))
            }
            (Phase::MovingToAside, CommitStepResult::MovedToAside(moved)) => match moved {
                MoveAsideResult::Moved => {
                    self.phase = Phase::InspectingAside;
                    CommitAction::Inspect(CommitSlot::Aside)
                }
                MoveAsideResult::TargetMissing => self.begin_cleanup(
                    false,
                    true,
                    AfterIntentRemoved::Finish(CommitOutcome::Changed { match_kind: TargetMatch::Absent }),
                ),
                MoveAsideResult::Failed(err) => {
                    self.begin_cleanup(false, true, AfterIntentRemoved::Finish(CommitOutcome::Failed(err)))
                }
            },
            (Phase::InspectingAside, CommitStepResult::Inspected(Ok(aside))) => {
                let match_kind = compare_target(&self.expected, &aside);
                if match_kind.is_match() {
                    self.phase = Phase::PlacingAfterAside;
                    CommitAction::PlaceWhereFree { from: CommitSlot::Staged }
                } else {
                    self.phase = Phase::RestoringAside { final_outcome: PendingRestoreOutcome::Conflict(match_kind) };
                    CommitAction::PlaceWhereFree { from: CommitSlot::Aside }
                }
            }
            (Phase::InspectingAside, CommitStepResult::Inspected(Err(_))) => {
                self.phase = Phase::RestoringAside {
                    final_outcome: PendingRestoreOutcome::Unknown(UnknownCommit::PostExchangeUnreadable),
                };
                CommitAction::PlaceWhereFree { from: CommitSlot::Aside }
            }
            (Phase::PlacingAfterAside, CommitStepResult::PlacedWhereFree(placed)) => match placed {
                PlaceFreeResult::Placed(kind) => {
                    if kind == FreePlaceKind::ExclusiveCreateCopy {
                        self.record_unproven(UnprovenWindow::ExclusiveCreateCopyGap);
                    }
                    let new_identity =
                        if kind == FreePlaceKind::ExclusiveCreateCopy { None } else { self.staged_identity };
                    self.begin_cleanup(true, true, AfterIntentRemoved::SyncDir { new_identity })
                }
                PlaceFreeResult::AlreadyExists => {
                    // Another program created a file while `Target` was aside; leave theirs intact.
                    self.begin_cleanup(
                        true,
                        true,
                        AfterIntentRemoved::Finish(CommitOutcome::Changed {
                            match_kind: TargetMatch::CreatedMeanwhile,
                        }),
                    )
                }
                PlaceFreeResult::Failed(err) => {
                    self.phase = Phase::RestoringAside { final_outcome: PendingRestoreOutcome::Failure(err) };
                    CommitAction::PlaceWhereFree { from: CommitSlot::Aside }
                }
            },
            (Phase::RestoringAside { final_outcome }, CommitStepResult::PlacedWhereFree(placed)) => match placed {
                PlaceFreeResult::Placed(_) => {
                    let outcome = match final_outcome {
                        PendingRestoreOutcome::Conflict(match_kind) => CommitOutcome::Changed { match_kind },
                        PendingRestoreOutcome::Failure(err) => CommitOutcome::Failed(err),
                        PendingRestoreOutcome::Unknown(reason) => CommitOutcome::Unknown(reason),
                    };
                    self.begin_cleanup(true, true, AfterIntentRemoved::Finish(outcome))
                }
                PlaceFreeResult::AlreadyExists => {
                    // A third program wrote a new file at `Target`; keep theirs untouched and drop our temp files.
                    let match_kind = match final_outcome {
                        PendingRestoreOutcome::Conflict(kind) => kind,
                        PendingRestoreOutcome::Failure(_) | PendingRestoreOutcome::Unknown(_) => {
                            TargetMatch::CreatedMeanwhile
                        }
                    };
                    self.begin_cleanup(true, true, AfterIntentRemoved::Finish(CommitOutcome::Changed { match_kind }))
                }
                PlaceFreeResult::Failed(_) => {
                    self.phase = Phase::Done;
                    CommitAction::Finish(CommitOutcome::Unknown(UnknownCommit::RollbackUnconfirmed))
                }
            },
            (Phase::RemovingAside { next }, CommitStepResult::Removed) => match next {
                CleanupNext::RemoveStaged(after) => {
                    self.phase = Phase::RemovingStaged { next: CleanupNext::RemoveIntent(after) };
                    CommitAction::Remove(CommitSlot::Staged)
                }
                CleanupNext::RemoveIntent(after) => self.finish_intent_cleanup(after),
            },
            (Phase::RemovingStaged { next }, CommitStepResult::Removed) => match next {
                CleanupNext::RemoveStaged(after) | CleanupNext::RemoveIntent(after) => {
                    self.finish_intent_cleanup(after)
                }
            },
            (Phase::RemovingIntent { next }, CommitStepResult::Removed) => self.after_intent(next),
            (Phase::SyncingDir { new_identity }, CommitStepResult::Synced(synced)) => {
                self.phase = Phase::Done;
                match synced {
                    Ok(()) => CommitAction::Finish(CommitOutcome::Saved {
                        new_identity,
                        unproven: std::mem::take(&mut self.unproven),
                    }),
                    Err(_) => CommitAction::Finish(CommitOutcome::Unknown(UnknownCommit::DurabilityUnconfirmed)),
                }
            }
            _ => {
                self.phase = Phase::Done;
                CommitAction::Finish(CommitOutcome::Unknown(UnknownCommit::ExchangeUncertain))
            }
        }
    }
}

/// Whether `observed` still matches `placed` (same kind, same identity when known, same version).
fn same_observed_state(placed: &TargetState, observed: &TargetState) -> bool {
    match (placed, observed) {
        (TargetState::Absent, TargetState::Absent) => true,
        (
            TargetState::RegularFile { identity: a_id, version: a_v, .. },
            TargetState::RegularFile { identity: b_id, version: b_v, .. },
        ) => {
            a_v == b_v
                && match (*a_id, *b_id) {
                    (Some(a), Some(b)) => a == b,
                    _ => true,
                }
        }
        (
            TargetState::OtherObject { kind: a_k, version: a_v },
            TargetState::OtherObject { kind: b_k, version: b_v },
        ) => a_k == b_k && a_v == b_v,
        _ => false,
    }
}

/// What recovery concluded for an interrupted commit left behind by a killed process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RecoveryVerdict {
    /// The commit had already applied cleanly; orphaned temp files were removed.
    AppliedCleaned,
    /// The commit had not taken effect (or `Target` was restored from `Aside` before applying); nothing written blindly.
    NotAppliedCleaned,
    /// Somebody else's displaced write was recovered back to `Target` (or a newer write at `Target` was kept).
    ConflictRecovered,
    /// Recovery could not safely complete; caller should treat the file as unconfirmed.
    Unknown,
}

/// Next action emitted by [`RecoveryMachine`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryAction {
    Inspect(CommitSlot),
    Exchange,
    PlaceWhereFree { from: CommitSlot },
    Remove(CommitSlot),
    RemoveIntent,
    Finish(RecoveryVerdict),
}

/// Pure sans-I/O crash-recovery state machine for an orphaned [`CommitIntent`] from a dead process.
#[derive(Clone, Debug)]
pub struct RecoveryMachine {
    expected: ExpectedTarget,
    desired_version: RevisionToken,
    staged_identity: Option<ObjectIdentity>,
    target: Option<TargetState>,
    staged: Option<TargetState>,
    phase: RecoveryPhase,
}

#[derive(Clone, Debug)]
enum RecoveryPhase {
    InspectTarget,
    InspectStaged,
    InspectAside,
    RestoreAside { verdict: RecoveryVerdict },
    RollbackCheckTarget { placed_at_target: TargetState, displaced_in_staged: TargetState, swaps_left: usize },
    RollbackExchange { placed_at_target: TargetState, displaced_in_staged: TargetState, swaps_left: usize },
    RollbackInspectOut { expected_out: TargetState, now_at_target: TargetState, swaps_left: usize },
    RemoveAside { verdict: RecoveryVerdict },
    RemoveStaged { verdict: RecoveryVerdict },
    RemoveIntent { verdict: RecoveryVerdict },
    Done,
}

impl RecoveryMachine {
    pub fn start(intent: &CommitIntent) -> Option<(Self, RecoveryAction)> {
        let expected = intent.expected_target()?;
        let desired_version = intent.desired_revision()?;
        let machine = Self {
            expected,
            desired_version,
            staged_identity: intent.staged_identity,
            target: None,
            staged: None,
            phase: RecoveryPhase::InspectTarget,
        };
        Some((machine, RecoveryAction::Inspect(CommitSlot::Target)))
    }

    fn cleanup(&mut self, verdict: RecoveryVerdict) -> RecoveryAction {
        self.phase = RecoveryPhase::RemoveAside { verdict };
        RecoveryAction::Remove(CommitSlot::Aside)
    }

    pub fn step(&mut self, result: CommitStepResult) -> RecoveryAction {
        let phase = std::mem::replace(&mut self.phase, RecoveryPhase::Done);
        match (phase, result) {
            (RecoveryPhase::InspectTarget, CommitStepResult::Inspected(Ok(state))) => {
                self.target = Some(state);
                self.phase = RecoveryPhase::InspectStaged;
                RecoveryAction::Inspect(CommitSlot::Staged)
            }
            (RecoveryPhase::InspectStaged, CommitStepResult::Inspected(Ok(state))) => {
                self.staged = Some(state);
                self.phase = RecoveryPhase::InspectAside;
                RecoveryAction::Inspect(CommitSlot::Aside)
            }
            (RecoveryPhase::InspectAside, CommitStepResult::Inspected(Ok(aside))) => {
                let target = self.target.take().unwrap_or(TargetState::Absent);
                let staged = self.staged.take().unwrap_or(TargetState::Absent);
                self.decide(target, staged, aside)
            }
            (
                RecoveryPhase::InspectTarget | RecoveryPhase::InspectStaged | RecoveryPhase::InspectAside,
                CommitStepResult::Inspected(Err(_)),
            ) => RecoveryAction::Finish(RecoveryVerdict::Unknown),
            (RecoveryPhase::RestoreAside { verdict }, CommitStepResult::PlacedWhereFree(placed)) => match placed {
                PlaceFreeResult::Placed(_) => self.cleanup(verdict),
                PlaceFreeResult::AlreadyExists => self.cleanup(RecoveryVerdict::ConflictRecovered),
                PlaceFreeResult::Failed(_) => RecoveryAction::Finish(RecoveryVerdict::Unknown),
            },
            (
                RecoveryPhase::RollbackCheckTarget { placed_at_target, displaced_in_staged, swaps_left },
                CommitStepResult::Inspected(Ok(now_at_target)),
            ) => {
                if !same_observed_state(&placed_at_target, &now_at_target) {
                    return self.cleanup(RecoveryVerdict::ConflictRecovered);
                }
                self.phase = RecoveryPhase::RollbackExchange { placed_at_target, displaced_in_staged, swaps_left };
                RecoveryAction::Exchange
            }
            (
                RecoveryPhase::RollbackExchange { placed_at_target, displaced_in_staged, swaps_left },
                CommitStepResult::Exchanged(exchanged),
            ) => match exchanged {
                ExchangeResult::Swapped => {
                    self.phase = RecoveryPhase::RollbackInspectOut {
                        expected_out: placed_at_target,
                        now_at_target: displaced_in_staged,
                        swaps_left,
                    };
                    RecoveryAction::Inspect(CommitSlot::Staged)
                }
                ExchangeResult::TargetMissing => self.cleanup(RecoveryVerdict::ConflictRecovered),
                ExchangeResult::Unsupported | ExchangeResult::Failed(_) | ExchangeResult::Unknown => {
                    RecoveryAction::Finish(RecoveryVerdict::Unknown)
                }
            },
            (
                RecoveryPhase::RollbackInspectOut { expected_out, now_at_target, swaps_left },
                CommitStepResult::Inspected(Ok(came_out)),
            ) => {
                if same_observed_state(&expected_out, &came_out) {
                    return self.cleanup(RecoveryVerdict::ConflictRecovered);
                }
                if swaps_left == 0 {
                    return RecoveryAction::Finish(RecoveryVerdict::Unknown);
                }
                self.phase = RecoveryPhase::RollbackCheckTarget {
                    placed_at_target: now_at_target,
                    displaced_in_staged: came_out,
                    swaps_left: swaps_left - 1,
                };
                RecoveryAction::Inspect(CommitSlot::Target)
            }
            (
                RecoveryPhase::RollbackCheckTarget { .. } | RecoveryPhase::RollbackInspectOut { .. },
                CommitStepResult::Inspected(Err(_)),
            ) => RecoveryAction::Finish(RecoveryVerdict::Unknown),
            (RecoveryPhase::RemoveAside { verdict }, CommitStepResult::Removed) => {
                self.phase = RecoveryPhase::RemoveStaged { verdict };
                RecoveryAction::Remove(CommitSlot::Staged)
            }
            (RecoveryPhase::RemoveStaged { verdict }, CommitStepResult::Removed) => {
                self.phase = RecoveryPhase::RemoveIntent { verdict };
                RecoveryAction::RemoveIntent
            }
            (RecoveryPhase::RemoveIntent { verdict }, CommitStepResult::Removed) => RecoveryAction::Finish(verdict),
            _ => RecoveryAction::Finish(RecoveryVerdict::Unknown),
        }
    }

    fn decide(&mut self, target: TargetState, staged: TargetState, aside: TargetState) -> RecoveryAction {
        // Case 1: `Aside` exists — crashed during non-exchange move-aside.
        if aside != TargetState::Absent {
            if target == TargetState::Absent {
                // Never write `Staged` blindly; put `Aside` back into the empty `Target` slot.
                let verdict = if compare_target(&self.expected, &aside).is_match() {
                    RecoveryVerdict::NotAppliedCleaned
                } else {
                    RecoveryVerdict::ConflictRecovered
                };
                self.phase = RecoveryPhase::RestoreAside { verdict };
                return RecoveryAction::PlaceWhereFree { from: CommitSlot::Aside };
            }
            // `Target` is already populated (either `PlaceWhereFree(Staged -> Target)` finished or another writer wrote).
            let verdict = if compare_target(&self.expected, &aside).is_match() {
                RecoveryVerdict::AppliedCleaned
            } else {
                RecoveryVerdict::ConflictRecovered
            };
            return self.cleanup(verdict);
        }

        // Case 2: `Staged` exists (no `Aside`).
        if staged != TargetState::Absent {
            // Subcase 2a: `Staged` still holds our own staged file -> killed before exchange or after rollback.
            if staged.is_staged(self.staged_identity, &self.desired_version) {
                let verdict = if target.is_staged(None, &self.desired_version) {
                    RecoveryVerdict::AppliedCleaned
                } else {
                    RecoveryVerdict::NotAppliedCleaned
                };
                return self.cleanup(verdict);
            }
            // Subcase 2b: `Staged` holds the displaced `expected` file -> exchange succeeded cleanly!
            if compare_target(&self.expected, &staged).is_match() {
                return self.cleanup(RecoveryVerdict::AppliedCleaned);
            }
            // Subcase 2c: `Staged` holds somebody else's displaced write (`theirs`)!
            // Restore it back into `Target` ONLY if `Target` still holds our staged file.
            if target.is_staged(self.staged_identity, &self.desired_version) {
                self.phase = RecoveryPhase::RollbackExchange {
                    placed_at_target: target,
                    displaced_in_staged: staged,
                    swaps_left: MAX_ROLLBACK_SWAPS,
                };
                return RecoveryAction::Exchange;
            }
            // Somebody else already modified, replaced, or deleted `Target`: keep their state untouched.
            return self.cleanup(RecoveryVerdict::ConflictRecovered);
        }

        // Case 3: Neither `Staged` nor `Aside` remains — just remove the stale intent marker.
        let verdict = if target.is_staged(None, &self.desired_version) {
            RecoveryVerdict::AppliedCleaned
        } else {
            RecoveryVerdict::NotAppliedCleaned
        };
        self.cleanup(verdict)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn id(n: u64) -> Option<ObjectIdentity> {
        Some(ObjectIdentity { volume: 1, object: n })
    }

    fn rev(text: &str) -> RevisionToken {
        RevisionToken::of_bytes(text.as_bytes())
    }

    /// One table covering absent, created-meanwhile, deleted-and-recreated, another object, other content, and match.
    #[test]
    fn target_comparison_table_tells_every_case_apart() {
        let rows: Vec<(&str, ExpectedTarget, TargetState, TargetMatch)> = vec![
            ("absent matches absent", ExpectedTarget::Absent, TargetState::Absent, TargetMatch::Matches),
            (
                "absent vs created meanwhile",
                ExpectedTarget::Absent,
                TargetState::regular(id(2), rev("new")),
                TargetMatch::CreatedMeanwhile,
            ),
            (
                "absent vs directory",
                ExpectedTarget::Absent,
                TargetState::OtherObject { kind: ObjectKind::Directory, version: None },
                TargetMatch::AnotherObject(ObjectKind::Directory),
            ),
            (
                "absent vs symlink",
                ExpectedTarget::Absent,
                TargetState::OtherObject { kind: ObjectKind::Symlink, version: None },
                TargetMatch::AnotherObject(ObjectKind::Symlink),
            ),
            (
                "present vs absent",
                ExpectedTarget::Present { version: rev("one"), identity: id(1) },
                TargetState::Absent,
                TargetMatch::Absent,
            ),
            (
                "present vs deleted and recreated same bytes",
                ExpectedTarget::Present { version: rev("one"), identity: id(1) },
                TargetState::regular(id(2), rev("one")),
                TargetMatch::DeletedAndRecreated { content_also_changed: false },
            ),
            (
                "present vs deleted and recreated other bytes",
                ExpectedTarget::Present { version: rev("one"), identity: id(1) },
                TargetState::regular(id(2), rev("two")),
                TargetMatch::DeletedAndRecreated { content_also_changed: true },
            ),
            (
                "present vs directory",
                ExpectedTarget::Present { version: rev("one"), identity: id(1) },
                TargetState::OtherObject { kind: ObjectKind::Directory, version: None },
                TargetMatch::AnotherObject(ObjectKind::Directory),
            ),
            (
                "present vs symlink",
                ExpectedTarget::Present { version: rev("one"), identity: id(1) },
                TargetState::OtherObject { kind: ObjectKind::Symlink, version: None },
                TargetMatch::AnotherObject(ObjectKind::Symlink),
            ),
            (
                "present vs other special object",
                ExpectedTarget::Present { version: rev("one"), identity: id(1) },
                TargetState::OtherObject { kind: ObjectKind::Other, version: None },
                TargetMatch::AnotherObject(ObjectKind::Other),
            ),
            (
                "present vs same inode other content",
                ExpectedTarget::Present { version: rev("one"), identity: id(1) },
                TargetState::regular(id(1), rev("theirs")),
                TargetMatch::OtherContent,
            ),
            (
                "present vs same inode same content",
                ExpectedTarget::Present { version: rev("one"), identity: id(1) },
                TargetState::regular(id(1), rev("one")),
                TargetMatch::Matches,
            ),
            (
                "seen symlink matches same link",
                ExpectedTarget::SeenObject { kind: ObjectKind::Symlink, version: rev("a link to b") },
                TargetState::OtherObject { kind: ObjectKind::Symlink, version: Some(rev("a link to b")) },
                TargetMatch::Matches,
            ),
            (
                "seen symlink vs retargeted symlink",
                ExpectedTarget::SeenObject { kind: ObjectKind::Symlink, version: rev("a link to b") },
                TargetState::OtherObject { kind: ObjectKind::Symlink, version: Some(rev("a link to c")) },
                TargetMatch::OtherContent,
            ),
            (
                "seen symlink vs regular file",
                ExpectedTarget::SeenObject { kind: ObjectKind::Symlink, version: rev("a link to b") },
                TargetState::regular(id(3), rev("x")),
                TargetMatch::AnotherObject(ObjectKind::RegularFile),
            ),
        ];
        for (name, expected, observed, want) in rows {
            assert_eq!(compare_target(&expected, &observed), want, "{name}");
        }
    }

    #[test]
    fn guarded_rollback_preserves_third_writer_both_before_and_during_rollback_swap() {
        // Case 1: Third writer modifies `Target` between initial exchange and rollback check.
        let (mut m, mut a) =
            CommitMachine::start(ExpectedTarget::Present { version: rev("one"), identity: id(1) }, rev("mine"), id(10));
        assert_eq!(a, CommitAction::Inspect(CommitSlot::Target));
        a = m.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(1), rev("one")))));
        assert_eq!(a, CommitAction::WriteIntent);
        a = m.step(CommitStepResult::IntentWritten(Ok(())));
        assert_eq!(a, CommitAction::Exchange);
        a = m.step(CommitStepResult::Exchanged(ExchangeResult::Swapped));
        assert_eq!(a, CommitAction::Inspect(CommitSlot::Staged));
        // Program B's "theirs-1" came out!
        a = m.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(2), rev("theirs-1")))));
        assert_eq!(a, CommitAction::Inspect(CommitSlot::Target));
        // Program C already wrote "theirs-2" to Target! Machine must NOT swap back!
        a = m.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(3), rev("theirs-2")))));
        assert_eq!(a, CommitAction::Remove(CommitSlot::Staged));
        a = m.step(CommitStepResult::Removed);
        assert_eq!(a, CommitAction::RemoveIntent);
        a = m.step(CommitStepResult::Removed);
        assert_eq!(
            a,
            CommitAction::Finish(CommitOutcome::Changed {
                match_kind: TargetMatch::DeletedAndRecreated { content_also_changed: true }
            })
        );

        // Case 2: Third writer races in AFTER rollback check and BEFORE rollback exchange!
        let (mut m, a) =
            CommitMachine::start(ExpectedTarget::Present { version: rev("one"), identity: id(1) }, rev("mine"), id(10));
        assert_eq!(a, CommitAction::Inspect(CommitSlot::Target));
        let a = m.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(1), rev("one")))));
        assert_eq!(a, CommitAction::WriteIntent);
        let a = m.step(CommitStepResult::IntentWritten(Ok(())));
        assert_eq!(a, CommitAction::Exchange);
        let a = m.step(CommitStepResult::Exchanged(ExchangeResult::Swapped));
        assert_eq!(a, CommitAction::Inspect(CommitSlot::Staged));
        // Displaced is theirs-1
        let a = m.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(2), rev("theirs-1")))));
        assert_eq!(a, CommitAction::Inspect(CommitSlot::Target));
        // Rollback pre-check still sees our staged file (id 10, "mine")
        let a = m.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(10), rev("mine")))));
        assert_eq!(a, CommitAction::Exchange);
        let a = m.step(CommitStepResult::Exchanged(ExchangeResult::Swapped));
        assert_eq!(a, CommitAction::Inspect(CommitSlot::Staged));
        // Surprise! Program C wrote "theirs-2" (id 3) right before rollback exchange, so "theirs-2" came out!
        let a = m.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(3), rev("theirs-2")))));
        // Machine must bounce "theirs-2" back into Target (checking Target still has "theirs-1")!
        assert_eq!(a, CommitAction::Inspect(CommitSlot::Target));
        let a = m.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(2), rev("theirs-1")))));
        assert_eq!(a, CommitAction::Exchange);
        let a = m.step(CommitStepResult::Exchanged(ExchangeResult::Swapped));
        assert_eq!(a, CommitAction::Inspect(CommitSlot::Staged));
        // Now "theirs-1" came back out, meaning "theirs-2" is safely at Target!
        let a = m.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(2), rev("theirs-1")))));
        assert_eq!(a, CommitAction::Remove(CommitSlot::Staged));
        let a = m.step(CommitStepResult::Removed);
        assert_eq!(a, CommitAction::RemoveIntent);
        let a = m.step(CommitStepResult::Removed);
        assert!(matches!(a, CommitAction::Finish(CommitOutcome::Changed { .. })));
    }

    #[test]
    fn non_exchange_filesystem_records_unproven_windows_and_never_overwrites() {
        let (mut m, a) =
            CommitMachine::start(ExpectedTarget::Present { version: rev("one"), identity: id(1) }, rev("mine"), id(10));
        assert_eq!(a, CommitAction::Inspect(CommitSlot::Target));
        let a = m.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(1), rev("one")))));
        assert_eq!(a, CommitAction::WriteIntent);
        let a = m.step(CommitStepResult::IntentWritten(Ok(())));
        assert_eq!(a, CommitAction::Exchange);
        let a = m.step(CommitStepResult::Exchanged(ExchangeResult::Unsupported));
        assert_eq!(a, CommitAction::MoveTargetToAside);
        let a = m.step(CommitStepResult::MovedToAside(MoveAsideResult::Moved));
        assert_eq!(a, CommitAction::Inspect(CommitSlot::Aside));
        let a = m.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(1), rev("one")))));
        assert_eq!(a, CommitAction::PlaceWhereFree { from: CommitSlot::Staged });
        let a = m.step(CommitStepResult::PlacedWhereFree(PlaceFreeResult::Placed(FreePlaceKind::ExclusiveCreateCopy)));
        assert_eq!(a, CommitAction::Remove(CommitSlot::Aside));
        let a = m.step(CommitStepResult::Removed);
        assert_eq!(a, CommitAction::Remove(CommitSlot::Staged));
        let a = m.step(CommitStepResult::Removed);
        assert_eq!(a, CommitAction::RemoveIntent);
        let a = m.step(CommitStepResult::Removed);
        assert_eq!(a, CommitAction::SyncDirectory);
        let a = m.step(CommitStepResult::Synced(Ok(())));
        assert_eq!(
            a,
            CommitAction::Finish(CommitOutcome::Saved {
                new_identity: None,
                unproven: vec![UnprovenWindow::MoveAsideGap, UnprovenWindow::ExclusiveCreateCopyGap],
            })
        );
    }

    #[test]
    fn recovery_restores_displaced_theirs_and_never_writes_staged_blindly() {
        let intent = CommitIntent::new(
            42,
            1,
            String::from("a.txt"),
            String::from(".codepuppy-stage-42-1"),
            String::from(".codepuppy-aside-42-1"),
            &ExpectedTarget::Present { version: rev("one"), identity: id(1) },
            &rev("mine"),
            id(10),
        );
        assert_eq!(CommitIntent::decode(&intent.encode()), Some(intent.clone()));

        // Killed right after exchange when Program B wrote "theirs" before exchange:
        // Target holds our staged (id 10, "mine"), Staged holds Program B's (id 2, "theirs").
        let (mut r, a) = RecoveryMachine::start(&intent).unwrap();
        assert_eq!(a, RecoveryAction::Inspect(CommitSlot::Target));
        let a = r.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(10), rev("mine")))));
        assert_eq!(a, RecoveryAction::Inspect(CommitSlot::Staged));
        let a = r.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(2), rev("theirs")))));
        assert_eq!(a, RecoveryAction::Inspect(CommitSlot::Aside));
        let a = r.step(CommitStepResult::Inspected(Ok(TargetState::Absent)));
        // Must swap "theirs" back into Target!
        assert_eq!(a, RecoveryAction::Exchange);
        let a = r.step(CommitStepResult::Exchanged(ExchangeResult::Swapped));
        assert_eq!(a, RecoveryAction::Inspect(CommitSlot::Staged));
        let a = r.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(10), rev("mine")))));
        assert_eq!(a, RecoveryAction::Remove(CommitSlot::Aside));
        let a = r.step(CommitStepResult::Removed);
        assert_eq!(a, RecoveryAction::Remove(CommitSlot::Staged));
        let a = r.step(CommitStepResult::Removed);
        assert_eq!(a, RecoveryAction::RemoveIntent);
        let a = r.step(CommitStepResult::Removed);
        assert_eq!(a, RecoveryAction::Finish(RecoveryVerdict::ConflictRecovered));

        // Killed on exFAT after moving old Target into Aside (Target is absent):
        // Must restore Aside back to Target, NEVER write Staged blindly!
        let (mut r, a) = RecoveryMachine::start(&intent).unwrap();
        assert_eq!(a, RecoveryAction::Inspect(CommitSlot::Target));
        let a = r.step(CommitStepResult::Inspected(Ok(TargetState::Absent)));
        assert_eq!(a, RecoveryAction::Inspect(CommitSlot::Staged));
        let a = r.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(10), rev("mine")))));
        assert_eq!(a, RecoveryAction::Inspect(CommitSlot::Aside));
        let a = r.step(CommitStepResult::Inspected(Ok(TargetState::regular(id(1), rev("one")))));
        assert_eq!(a, RecoveryAction::PlaceWhereFree { from: CommitSlot::Aside });
        let a = r.step(CommitStepResult::PlacedWhereFree(PlaceFreeResult::Placed(FreePlaceKind::ExclusiveCreateCopy)));
        assert_eq!(a, RecoveryAction::Remove(CommitSlot::Aside));
        let a = r.step(CommitStepResult::Removed);
        assert_eq!(a, RecoveryAction::Remove(CommitSlot::Staged));
        let a = r.step(CommitStepResult::Removed);
        assert_eq!(a, RecoveryAction::RemoveIntent);
        let a = r.step(CommitStepResult::Removed);
        assert_eq!(a, RecoveryAction::Finish(RecoveryVerdict::NotAppliedCleaned));
    }
}
