//! Directory-write approval with a symlink-swap guard (#1994, R4).
//!
//! The card shows one directory or several, each with the `(device, inode)` it had at that moment; both
//! are part of the fingerprint. At decision time the coordinator re-stats every requested path and
//! refuses with [`DomainError::FingerprintMismatch`] when the canonical directory or its identity
//! changed — before the fence, the policy or the engine is touched. Only then does it grant the fence
//! for all of them at once, persist their folder rules (persistent scopes), record the decision and send
//! one `once` reply. A directory is only ever opened as itself, never through a parent it shares with
//! another one, and none is while any of them may not be.
//! Protected locations ([`crate::protected`]) are refused whatever the scope; a folder that only holds
//! one may be granted, and the fence keeps what is protected in it closed.

use codepuppy_contracts::entities::{
    ApprovalReceipt, ApprovalRequestId, ApprovalScope, CanonicalDirectory, DecisionId,
};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{EpochFence, MutationFailure};
use codepuppy_contracts::storage::StorageFailure;

use crate::fingerprint::{ApprovalFacts, canonical_permission_fingerprint};
use crate::partitions::{AddedCapabilityRules, PersistRulesFailure};
pub use crate::protected::{ProtectedRoots, WriteStanding};
use crate::rules::{
    AccountPartition, CapabilityGrant, CapabilityRule, CapabilityRulesDocument, EXTERNAL_DIRECTORY_ACTION,
    PolicyPartition, SavedAt,
};
use crate::{Admission, DecisionState, DomainError, PermissionsService, Ports, is_persistent};

/// The directory a write targets, as identified when the card was shown. It may have to be made yet: then it is told
/// by its path and by the folder it will be made in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DirectoryTargetIdentity {
    /// The path as the engine asked for it.
    pub requested_path: String,
    /// The real directory it resolved to.
    pub canonical_dir: CanonicalDirectory,
    pub device_id: u64,
    pub inode_id: u64,
    pub is_there: bool,
    /// Set by the resolver when the target lies in a location it protects.
    pub is_protected_subpath: bool,
}

/// The directories one request wants to write in: at least one, in the order it names them.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DirectoryTargets(Vec<DirectoryTargetIdentity>);

impl DirectoryTargets {
    /// `None` for no target at all: such a request is no directory write.
    pub fn new(targets: Vec<DirectoryTargetIdentity>) -> Option<Self> {
        (!targets.is_empty()).then_some(Self(targets))
    }

    /// The targets of a card about every one of `requested_paths`, as `restat` finds them now and with what
    /// `protected` says of each. `None` when any of them cannot be identified: the card then stands for no
    /// folder rather than for some.
    pub fn identify(
        requested_paths: &[String],
        protected: &ProtectedRoots,
        restat: impl Fn(&str) -> Result<DirectoryStat, DirectoryStatFailure>,
    ) -> Option<Self> {
        let identified = |requested_path: &String| {
            let found = restat(requested_path).ok()?;
            let target = DirectoryTargetIdentity {
                requested_path: requested_path.clone(),
                canonical_dir: found.canonical_dir,
                device_id: found.device_id,
                inode_id: found.inode_id,
                is_there: found.is_there,
                is_protected_subpath: false,
            };
            Some(DirectoryTargetIdentity { is_protected_subpath: protected.protects(&target), ..target })
        };
        Self::new(requested_paths.iter().map(identified).collect::<Option<_>>()?)
    }

    pub fn as_slice(&self) -> &[DirectoryTargetIdentity] {
        &self.0
    }

    pub fn iter(&self) -> std::slice::Iter<'_, DirectoryTargetIdentity> {
        self.0.iter()
    }

    /// The real directories, each once.
    pub fn directories(&self) -> Vec<CanonicalDirectory> {
        let mut directories: Vec<CanonicalDirectory> = Vec::with_capacity(self.0.len());
        for target in &self.0 {
            if !directories.contains(&target.canonical_dir) {
                directories.push(target.canonical_dir.clone());
            }
        }
        directories
    }

    /// The canonical `<canonical_dir>/*` resources shown on the card, matching what the fence opens
    /// and what [`folder_rule`] persists.
    pub fn card_resources(&self) -> Vec<String> {
        self.0.iter().map(|target| folder_card_resource(&target.canonical_dir)).collect()
    }
}

impl From<DirectoryTargetIdentity> for DirectoryTargets {
    fn from(target: DirectoryTargetIdentity) -> Self {
        Self(vec![target])
    }
}

impl<'a> IntoIterator for &'a DirectoryTargets {
    type Item = &'a DirectoryTargetIdentity;
    type IntoIter = std::slice::Iter<'a, DirectoryTargetIdentity>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// What a fresh stat of the requested path found.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DirectoryStat {
    pub canonical_dir: CanonicalDirectory,
    /// Of the directory, or where it is not there of the nearest one above it that is.
    pub device_id: u64,
    pub inode_id: u64,
    pub is_there: bool,
}

impl DirectoryStat {
    /// The folder the user opened as `path` before, only while that still is the real directory it was then
    /// and is not `protected` itself.
    pub fn still_opened(self, path: &str, protected: &ProtectedRoots) -> Option<CanonicalDirectory> {
        let found = self.canonical_dir;
        (found.as_str() == path && !protected.closes(&found)).then_some(found)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DirectoryStatFailure {
    Missing,
    Unreadable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FenceGrantFailure {
    /// The fence refused the directory.
    Refused,
    /// The engine runs without a fence; nothing can be granted.
    NoFence,
}

/// The fence, the folder-rule store and the file-system identity check.
pub trait DirectoryApprovalPorts: Send + Sync {
    /// Resolves and stats the requested path now, also when it is not there yet.
    fn restat(&self, requested_path: &str) -> Result<DirectoryStat, DirectoryStatFailure>;
    /// Advances the Seatbelt / Windows fence by one revision, so that fenced code may write every one of
    /// `directories`, or none of them. One that is not there is made, unless it lies right in the home: there the
    /// fenced code makes it, as the folder or the file it is.
    fn grant_fence_directories(
        &self,
        directories: &[CanonicalDirectory],
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>>;
    /// Closes `directories` again in the Seatbelt / Windows fence when a persistent save fails or a
    /// pre-reply open must be rolled back before clearing the decision record or sending a refusal.
    fn revoke_fence_directories(
        &self,
        directories: &[CanonicalDirectory],
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>>;
    /// Saves the folder rules in the partition of a persistent scope, in one write, returning the
    /// exact newly added entries (excluding grants that were already present beforehand).
    fn persist_folder_rules(
        &self,
        scope: &ApprovalScope,
        rules: &[CapabilityRule],
    ) -> Result<AddedCapabilityRules, PersistRulesFailure>;

    /// Takes back only the folder-rule additions in `added` from an earlier unsettled write before
    /// settling a narrower choice or rejection.
    fn rollback_folder_rules(&self, added: &AddedCapabilityRules) -> Result<(), MutationFailure<StorageFailure>>;

    /// [`Self::grant_fence_directories`] for one directory.
    fn grant_fence_directory(
        &self,
        directory: &CanonicalDirectory,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        self.grant_fence_directories(std::slice::from_ref(directory), fence)
    }

    /// [`Self::persist_folder_rules`] for one rule.
    fn persist_folder_rule(
        &self,
        scope: &ApprovalScope,
        rule: &CapabilityRule,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        self.persist_folder_rules(scope, std::slice::from_ref(rule))
            .map(|_| ())
            .map_err(PersistRulesFailure::into_mutation_failure)
    }
}

/// What a folder rule names after the folder itself: everything below it.
const BELOW: &str = "/*";

/// Whether a literal opened folder `opened` covers `target` by whole path components (`target` is
/// `opened` itself or lies strictly below `opened`; `*` and `?` in directory names are literal
/// characters, never glob patterns, and sibling prefixes such as `one` vs `one-more` never match).
pub fn directory_path_covers(opened: &str, target: &str) -> bool {
    let Some(opened) = crate::rules::normalize_literal_folder_path(opened, false) else {
        return false;
    };
    let Some(target) = crate::rules::normalize_literal_folder_path(target, false) else {
        return false;
    };
    let mut opened_parts = opened.split('/');
    let mut target_parts = target.split('/');
    loop {
        match (opened_parts.next(), target_parts.next()) {
            (Some(open_part), Some(target_part)) if open_part == target_part => {}
            (Some(_), _) => return false,
            (None, _) => return true,
        }
    }
}

/// [`directory_path_covers`] for typed canonical directories.
pub fn directory_covers(opened: &CanonicalDirectory, target: &CanonicalDirectory) -> bool {
    directory_path_covers(opened.as_str(), target.as_str())
}

/// Appends `candidate` to `folders` unless an already-listed directory covers it, removing any
/// narrower subdirectories that `candidate` itself covers while preserving order.
pub fn push_uncovered_directory(folders: &mut Vec<CanonicalDirectory>, candidate: CanonicalDirectory) {
    if folders.iter().any(|open| directory_covers(open, &candidate)) {
        return;
    }
    folders.retain(|open| !directory_covers(&candidate, open));
    folders.push(candidate);
}

/// How the running engine answered a live fence revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FenceRevisionOutcome {
    /// The engine restarted its fenced worker under the revised profile.
    Applied,
    /// The engine refused the revision; the previous profile stays in force.
    Refused,
    /// No answer arrived (or delivery was lost); whether the new profile took hold is unknown.
    Unconfirmed,
}

/// What [`OpenedDirectories::plan_open`] asks the live fence carrier to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenFencePlan {
    /// Every requested folder is already open in the active fence; existing counts were updated.
    AlreadyOpen,
    /// Compile and send a revised fence opening `minimal`.
    Revise(PendingFenceOpen),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingFenceOpen {
    holds: Vec<(CanonicalDirectory, usize)>,
    minimal: Vec<CanonicalDirectory>,
}

impl PendingFenceOpen {
    pub fn minimal(&self) -> &[CanonicalDirectory] {
        &self.minimal
    }
}

/// What [`OpenedDirectories::plan_close`] asks the live fence carrier to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloseFencePlan {
    /// Remaining holds still require the same confirmed fence; the decremented hold count was committed.
    AlreadyClosed,
    /// Compile and send a narrower fence opening only `minimal`.
    Revise(PendingFenceClose),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingFenceClose {
    holds: Vec<(CanonicalDirectory, usize)>,
    minimal: Vec<CanonicalDirectory>,
}

impl PendingFenceClose {
    pub fn minimal(&self) -> &[CanonicalDirectory] {
        &self.minimal
    }
}

/// Unsettled live-fence state for one pending directory-write request before its reply settles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnsettledFence {
    /// `grant_fence_directories` succeeded (this request owns one hold on `0` in [`OpenedDirectories`]),
    /// and either the request has not settled yet or rolling back that hold failed.
    Held(Vec<CanonicalDirectory>),
    /// `grant_fence_directories` was unconfirmed (zero confirmed holds, engine fence unconfirmed),
    /// and rolling back the unconfirmed revision failed.
    Unconfirmed(Vec<CanonicalDirectory>),
}

impl UnsettledFence {
    pub fn directories(&self) -> &[CanonicalDirectory] {
        match self {
            Self::Held(directories) | Self::Unconfirmed(directories) => directories,
        }
    }
}

/// Live-fence directory state machine for one running engine generation.
///
/// Holds one state per dynamically opened folder (`(directory, hold_count)`, in insertion order) and
/// the minimal folder list the engine last confirmed (`Some([])` at start, `None` whenever the last
/// change was unconfirmed). Every opening is paired with one release even when no revision has to be
/// sent, and while `confirmed` is `None` neither `AlreadyOpen` nor `AlreadyClosed` is returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedDirectories {
    revision: u64,
    holds: Vec<(CanonicalDirectory, usize)>,
    confirmed: Option<Vec<CanonicalDirectory>>,
}

impl Default for OpenedDirectories {
    fn default() -> Self {
        Self { revision: 0, holds: Vec::new(), confirmed: Some(Vec::new()) }
    }
}

impl OpenedDirectories {
    pub fn directories(&self) -> Vec<CanonicalDirectory> {
        self.holds.iter().map(|(directory, _)| directory.clone()).collect()
    }

    pub fn hold_count(&self, directory: &CanonicalDirectory) -> usize {
        self.holds.iter().find(|(held, _)| held == directory).map_or(0, |(_, count)| *count)
    }

    /// Currently held directories plus any missing `wanted`, for pre-checking profile compilation.
    pub fn candidate_open(&self, wanted: &[CanonicalDirectory]) -> Vec<CanonicalDirectory> {
        let mut check = self.directories();
        for directory in wanted {
            if !check.contains(directory) {
                check.push(directory.clone());
            }
        }
        check
    }

    /// Mints the next monotonic fence revision number before sending a compiled profile.
    pub fn next_revision(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }

    fn minimal_of(
        holds: &[(CanonicalDirectory, usize)],
        is_writable: impl Fn(&CanonicalDirectory) -> bool,
    ) -> Vec<CanonicalDirectory> {
        let mut minimal = Vec::new();
        for (directory, _) in holds {
            if is_writable(directory) {
                push_uncovered_directory(&mut minimal, directory.clone());
            }
        }
        minimal
    }

    /// Plans opening `wanted` against `is_base_open` (already open in the engine's fixed base fence)
    /// and `is_writable`. Commits hold increments immediately when the engine already confirmed the
    /// resulting minimal set; otherwise requires a confirmed revision.
    pub fn plan_open(
        &mut self,
        wanted: &[CanonicalDirectory],
        is_base_open: impl Fn(&CanonicalDirectory) -> bool,
        is_writable: impl Fn(&CanonicalDirectory) -> bool,
    ) -> OpenFencePlan {
        let mut unique = Vec::new();
        for directory in wanted {
            if !unique.contains(directory) {
                unique.push(directory.clone());
            }
        }
        let mut holds = self.holds.clone();
        for directory in unique {
            if is_base_open(&directory) {
                continue;
            }
            if let Some((_, count)) = holds.iter_mut().find(|(held, _)| held == &directory) {
                *count += 1;
            } else {
                holds.push((directory, 1));
            }
        }
        let minimal = Self::minimal_of(&holds, is_writable);
        if self.confirmed.as_deref() == Some(minimal.as_slice()) {
            self.holds = holds;
            return OpenFencePlan::AlreadyOpen;
        }
        OpenFencePlan::Revise(PendingFenceOpen { holds, minimal })
    }

    /// Applies the engine's answer to a planned fence opening.
    pub fn finish_open(&mut self, pending: PendingFenceOpen, outcome: FenceRevisionOutcome) {
        match outcome {
            FenceRevisionOutcome::Applied => {
                self.holds = pending.holds;
                self.confirmed = Some(pending.minimal);
            }
            FenceRevisionOutcome::Refused => {}
            FenceRevisionOutcome::Unconfirmed => {
                self.confirmed = None;
            }
        }
    }

    /// Plans releasing one hold on each of `unwanted`. Commits hold decrements immediately when the
    /// engine already confirmed the resulting minimal set; otherwise requires a confirmed revision.
    pub fn plan_close(
        &mut self,
        unwanted: &[CanonicalDirectory],
        is_writable: impl Fn(&CanonicalDirectory) -> bool,
    ) -> CloseFencePlan {
        let mut unique = Vec::new();
        for directory in unwanted {
            if !unique.contains(directory) {
                unique.push(directory.clone());
            }
        }
        let mut holds = self.holds.clone();
        for directory in unique {
            if let Some(index) = holds.iter().position(|(held, _)| held == &directory) {
                holds[index].1 -= 1;
                if holds[index].1 == 0 {
                    holds.remove(index);
                }
            }
        }
        let minimal = Self::minimal_of(&holds, is_writable);
        if self.confirmed.as_deref() == Some(minimal.as_slice()) {
            self.holds = holds;
            return CloseFencePlan::AlreadyClosed;
        }
        CloseFencePlan::Revise(PendingFenceClose { holds, minimal })
    }

    /// Applies the engine's answer to a planned fence narrowing.
    pub fn finish_close(&mut self, pending: PendingFenceClose, outcome: FenceRevisionOutcome) {
        match outcome {
            FenceRevisionOutcome::Applied => {
                self.holds = pending.holds;
                self.confirmed = Some(pending.minimal);
            }
            FenceRevisionOutcome::Refused => {}
            FenceRevisionOutcome::Unconfirmed => {
                self.confirmed = None;
            }
        }
    }
}

fn folder_card_resource(directory: &CanonicalDirectory) -> String {
    format!("{}{BELOW}", directory.as_str().trim_end_matches(['/', '\\']))
}

/// Resolves `<folder>/*` resources of an external-directory request to their canonical target
/// `<canonical_dir>/*` so the card, the saved rule and later lookups name one real folder.
pub fn canonical_folder_resources(
    resources: &[String],
    resolve: impl Fn(&str) -> Option<CanonicalDirectory>,
) -> Vec<String> {
    resources
        .iter()
        .map(|resource| {
            resource
                .strip_suffix(BELOW)
                .and_then(&resolve)
                .map_or_else(|| resource.clone(), |canonical| folder_card_resource(&canonical))
        })
        .collect()
}

/// The rule that remembers a folder grant, as V1 saves it: the engine's `external_directory`
/// action for the directory and everything below it (`<directory>/*`). It is the one record of the grant:
/// the fences to come are made from it too ([`CapabilityRulesDocument::folders_of`]).
pub fn folder_rule(directory: &CanonicalDirectory, saved_at: SavedAt) -> CapabilityRule {
    CapabilityRule::from(CapabilityGrant {
        action: EXTERNAL_DIRECTORY_ACTION.to_owned(),
        resource: folder_card_resource(directory),
        exact: false,
        saved_at,
    })
}

impl CapabilityRulesDocument {
    /// The folders `account` opened for good, in whichever of its projects: one engine works for all of
    /// them, and so does its fence. Subfolders covered by an opened ancestor are collapsed.
    pub fn folders_of(&self, account: &AccountPartition) -> Vec<CanonicalDirectory> {
        let mut folders = Vec::new();
        let rules = self.grants_of(account).filter(|rule| rule.action == EXTERNAL_DIRECTORY_ACTION && !rule.exact);
        for folder in rules.filter_map(|rule| CanonicalDirectory::new(rule.resource.strip_suffix(BELOW)?).ok()) {
            push_uncovered_directory(&mut folders, folder);
        }
        folders
    }

    /// The folders opened for good in `partitions` (under every known name of each project), deduplicated
    /// and with covered subfolders collapsed. Used by per-project terminal fences so a folder granted to
    /// one project is not opened in another project's terminal.
    pub fn folders_in(&self, partitions: &[PolicyPartition]) -> Vec<CanonicalDirectory> {
        let mut folders = Vec::new();
        let rules = self
            .grants_in(partitions)
            .into_iter()
            .filter(|rule| rule.action == EXTERNAL_DIRECTORY_ACTION && !rule.exact);
        for folder in rules.filter_map(|rule| CanonicalDirectory::new(rule.resource.strip_suffix(BELOW)?).ok()) {
            push_uncovered_directory(&mut folders, folder);
        }
        folders
    }
}

/// One user decision on a directory-write card.
#[derive(Clone, Copy, Debug)]
pub struct DirectoryWriteDecision<'a> {
    pub request: &'a ApprovalRequestId,
    pub decision: &'a DecisionId,
    /// The facts the card showed; their fingerprint must equal the one it was shown with.
    pub facts: &'a ApprovalFacts,
    pub scope: &'a ApprovalScope,
    pub fence: &'a EpochFence,
}

/// How a directory-write decision ended, in the words of the V1 card (`DirectoryWriteApprovalResult`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DirectoryWriteApprovalResult {
    Granted,
    /// The request is no longer waiting: answered elsewhere, timed out, or of an earlier identity.
    Expired,
    /// The directory, or what the card stated about it, is not what the user saw.
    Conflict,
    NoFence,
    Failed(DirectoryWriteFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DirectoryWriteFailure {
    /// A protected location; no answer opens it.
    Protected,
    /// The grant, its rule or the reply did not take hold. The same decision can be made again.
    GrantFailed,
}

impl DirectoryWriteApprovalResult {
    pub fn of(decided: &Result<ApprovalReceipt, DomainError>) -> Self {
        match decided {
            Ok(_) => Self::Granted,
            Err(DomainError::UnknownRequest | DomainError::StaleFence) => Self::Expired,
            Err(
                DomainError::FingerprintMismatch
                | DomainError::TargetUnavailable
                | DomainError::NotADirectoryTarget
                | DomainError::DecisionReused
                | DomainError::DecisionPendingReconciliation,
            ) => Self::Conflict,
            Err(DomainError::NoFence) => Self::NoFence,
            Err(DomainError::ProtectedTarget) => Self::Failed(DirectoryWriteFailure::Protected),
            Err(_) => Self::Failed(DirectoryWriteFailure::GrantFailed),
        }
    }
}

fn verify_identity(
    shown: &DirectoryTargetIdentity,
    protected: &ProtectedRoots,
    directory: &dyn DirectoryApprovalPorts,
) -> Result<(), DomainError> {
    let now = directory.restat(&shown.requested_path).map_err(|_| DomainError::TargetUnavailable)?;
    // Made since then, by the first try of this very answer or by somebody else, it is the folder the card named. Of the
    // home only what is new is anybody's to open.
    let is_made = !shown.is_there && now.is_there && !protected.is_right_in_home(shown.canonical_dir.as_str());
    let is_same = (now.device_id, now.inode_id, now.is_there) == (shown.device_id, shown.inode_id, shown.is_there);
    if now.canonical_dir != shown.canonical_dir || !(is_same || is_made) {
        return Err(DomainError::FingerprintMismatch);
    }
    Ok(())
}

impl PermissionsService {
    /// Decides a directory-write request: replay, admission and the protected-location check,
    /// then the identity re-stat, each of every target, then one fence grant, the folder rules, the
    /// decision record and one `once` reply. A replay of an unconfirmed reply re-checks the identities
    /// and only replies again.
    pub fn decide_directory_write(
        &mut self,
        decision: &DirectoryWriteDecision<'_>,
        protected: &ProtectedRoots,
        ports: &dyn Ports,
        directory: &dyn DirectoryApprovalPorts,
        clock: &dyn ClockPort,
    ) -> Result<ApprovalReceipt, DomainError> {
        let fingerprint = canonical_permission_fingerprint(decision.facts);
        let candidate =
            match self.admit(decision.request, decision.decision, &fingerprint, decision.scope, decision.fence)? {
                Admission::Settled(receipt) => return Ok(receipt),
                Admission::Fresh(candidate) => (candidate, false),
                Admission::Reconciling(candidate) => (candidate, true),
            };
        let Some(shown) = decision.facts.target_identity.as_ref() else {
            return Err(DomainError::NotADirectoryTarget);
        };
        if !self.snapshot.directory_writes.contains(decision.request) {
            // Asked as a generic request: the card never showed a directory to re-check.
            return Err(DomainError::NotADirectoryTarget);
        }
        if shown.iter().any(|target| protected.protects(target)) {
            return Err(DomainError::ProtectedTarget);
        }
        shown.iter().try_for_each(|target| verify_identity(target, protected, directory))?;
        let (candidate, replaying) = candidate;
        if !replaying {
            if let Some((prev_scope, prev_added)) = self.snapshot.unsettled_folder_rules.get(decision.request).cloned()
                && (!is_persistent(decision.scope) || &prev_scope != decision.scope)
            {
                if !prev_added.is_empty() {
                    directory.rollback_folder_rules(&prev_added).map_err(|_| DomainError::SaveFailed)?;
                }
                self.snapshot.unsettled_folder_rules.remove(decision.request);
            }
            // Write-ahead: the decision is durable before the fence opens or rules are saved.
            if ports
                .record_decision_state(decision.request, &DecisionState::AwaitingReconciliation(candidate.clone()))
                .is_err()
            {
                return Err(DomainError::SaveFailed);
            }
            let directories = shown.directories();
            let already_held =
                matches!(self.snapshot.open_unsettled_fences.get(decision.request), Some(UnsettledFence::Held(_)));
            let to_grant: &[CanonicalDirectory] = if already_held { &[] } else { &directories };
            match directory.grant_fence_directories(to_grant, decision.fence) {
                Ok(()) => {
                    self.snapshot
                        .open_unsettled_fences
                        .insert(decision.request.clone(), UnsettledFence::Held(directories.clone()));
                }
                Err(MutationFailure::Definite { error: FenceGrantFailure::NoFence }) => {
                    ports.record_decision_state(decision.request, &DecisionState::Cleared).ok();
                    return Err(DomainError::NoFence);
                }
                Err(MutationFailure::Definite { error: FenceGrantFailure::Refused }) => {
                    ports.record_decision_state(decision.request, &DecisionState::Cleared).ok();
                    return Err(DomainError::FenceGrantFailed);
                }
                Err(MutationFailure::Ambiguous { .. }) => {
                    // Close any unconfirmed fence opening before clearing the journal so a subsequent Deny
                    // never leaves the folder writable.
                    match directory.revoke_fence_directories(&directories, decision.fence) {
                        Ok(()) | Err(MutationFailure::Definite { error: FenceGrantFailure::NoFence }) => {
                            self.snapshot.open_unsettled_fences.remove(decision.request);
                            ports.record_decision_state(decision.request, &DecisionState::Cleared).ok();
                        }
                        Err(_) => {
                            let state = if already_held {
                                UnsettledFence::Held(directories)
                            } else {
                                UnsettledFence::Unconfirmed(directories)
                            };
                            self.snapshot.open_unsettled_fences.insert(decision.request.clone(), state);
                        }
                    }
                    return Err(DomainError::FenceGrantUnconfirmed);
                }
            }
            if is_persistent(decision.scope) {
                let saved_at = SavedAt::from_utc(clock.now_utc());
                let rules: Vec<_> = directories.iter().map(|opened| folder_rule(opened, saved_at.clone())).collect();
                match directory.persist_folder_rules(decision.scope, &rules) {
                    Ok(added) => {
                        self.record_unsettled_folder_rules(decision.request, decision.scope.clone(), added);
                    }
                    Err(failure) => {
                        if let PersistRulesFailure::Unconfirmed { added, .. } = failure {
                            self.record_unsettled_folder_rules(decision.request, decision.scope.clone(), added);
                        }
                        // Close the opened folder in the live fence before clearing the decision record so the
                        // answer that counts and the fence that stands remain the same.
                        match directory.revoke_fence_directories(&directories, decision.fence) {
                            Ok(()) | Err(MutationFailure::Definite { error: FenceGrantFailure::NoFence }) => {
                                self.snapshot.open_unsettled_fences.remove(decision.request);
                                ports.record_decision_state(decision.request, &DecisionState::Cleared).ok();
                            }
                            Err(_) => {
                                self.snapshot
                                    .open_unsettled_fences
                                    .insert(decision.request.clone(), UnsettledFence::Held(directories));
                            }
                        }
                        return Err(DomainError::SaveFailed);
                    }
                }
            }
        }
        let settled = self.reply_and_settle(decision.request, candidate, true, ports, clock);
        if replaying && matches!(settled, Err(DomainError::UnknownRequest)) {
            // Most likely the first reply arrived: the folder the user opened with it stays open.
            self.withdraw(decision.request);
            return settled;
        }
        if matches!(settled, Err(DomainError::ReplyRefused | DomainError::UnknownRequest)) {
            if let Some((_, added)) = self.snapshot.unsettled_folder_rules.get(decision.request).cloned()
                && (added.is_empty() || directory.rollback_folder_rules(&added).is_ok())
            {
                self.snapshot.unsettled_folder_rules.remove(decision.request);
            }
            if let Some(UnsettledFence::Held(opened)) =
                self.snapshot.open_unsettled_fences.get(decision.request).cloned()
                && matches!(
                    directory.revoke_fence_directories(&opened, decision.fence),
                    Ok(()) | Err(MutationFailure::Definite { error: FenceGrantFailure::NoFence })
                )
            {
                self.snapshot.open_unsettled_fences.remove(decision.request);
            }
        }
        match settled {
            Err(DomainError::UnknownRequest) => Err(self.found_nobody(decision.request)),
            settled => settled,
        }
    }

    /// Rejects a directory-write request, closing any unsettled fence directories opened by an earlier
    /// failed persistent grant before recording or sending the rejection.
    pub fn reject_directory_write(
        &mut self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
        ports: &dyn Ports,
        directory: &dyn DirectoryApprovalPorts,
    ) -> Result<(), DomainError> {
        if !fence.admits(&self.fence) {
            return Err(DomainError::StaleFence);
        }
        if self.snapshot.awaiting.contains_key(request) {
            return Err(DomainError::DecisionPendingReconciliation);
        }
        if let Some(unsettled) = self.snapshot.open_unsettled_fences.get(request).cloned() {
            match directory.revoke_fence_directories(unsettled.directories(), fence) {
                Ok(()) | Err(MutationFailure::Definite { error: FenceGrantFailure::NoFence }) => {
                    self.snapshot.open_unsettled_fences.remove(request);
                }
                Err(MutationFailure::Definite { error: FenceGrantFailure::Refused }) => {
                    return Err(DomainError::FenceGrantFailed);
                }
                Err(MutationFailure::Ambiguous { .. }) => {
                    return Err(DomainError::FenceGrantUnconfirmed);
                }
            }
        }
        if let Some((_, added)) = self.snapshot.unsettled_folder_rules.get(request).cloned() {
            if !added.is_empty() {
                directory.rollback_folder_rules(&added).map_err(|_| DomainError::SaveFailed)?;
            }
            self.snapshot.unsettled_folder_rules.remove(request);
        }
        self.reject(request, fence, ports)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
