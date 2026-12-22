//! Directory-write approval with a symlink-swap guard (#1994, R4).
//!
//! The card shows a directory with the `(device, inode)` it had at that moment; both are part
//! of the fingerprint. At decision time the coordinator re-stats the requested path and refuses
//! with [`DomainError::FingerprintMismatch`] when the canonical directory or its identity changed
//! — before the fence, the policy or the engine is touched. Only then does it grant the fence,
//! persist the folder rule (persistent scopes), record the decision and send one `once` reply.
//! Protected locations (`.git` internals, the desktop data root and anything above it) are
//! refused whatever the scope.

use codepuppy_contracts::entities::{
    ApprovalReceipt, ApprovalRequestId, ApprovalScope, CanonicalDirectory, DecisionId,
};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{EpochFence, MutationFailure};
use codepuppy_contracts::storage::StorageFailure;

use crate::fingerprint::{ApprovalFacts, canonical_permission_fingerprint, path_within};
use crate::rules::{CapabilityGrant, CapabilityRule, EXTERNAL_DIRECTORY_ACTION, SavedAt};
use crate::{Admission, DomainError, PermissionsService, Ports, is_persistent};

/// The directory a write targets, as identified when the card was shown.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DirectoryTargetIdentity {
    /// The path as the engine asked for it.
    pub requested_path: String,
    /// The real directory it resolved to.
    pub canonical_dir: CanonicalDirectory,
    pub device_id: u64,
    pub inode_id: u64,
    /// Set by the resolver when the target lies in a location it protects.
    pub is_protected_subpath: bool,
}

/// What a fresh stat of the requested path found.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DirectoryStat {
    pub canonical_dir: CanonicalDirectory,
    pub device_id: u64,
    pub inode_id: u64,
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

/// Locations no directory-write approval may reach: the desktop data root and any other root
/// the composition root names. `.git` internals are always protected.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProtectedRoots {
    roots: Vec<CanonicalDirectory>,
}

impl ProtectedRoots {
    pub const fn new(roots: Vec<CanonicalDirectory>) -> Self {
        Self { roots }
    }

    fn git_internal(path: &str) -> bool {
        let slashed = path.replace('\\', "/");
        let segments: Vec<&str> = slashed.split('/').collect();
        segments.iter().enumerate().any(|(index, segment)| {
            *segment == ".git" && segments.get(index + 1).is_none_or(|next| matches!(*next, "hooks" | "config"))
        })
    }

    /// Where `path`, a real path, stands under a fence that opens `writable`. A root opened inside a
    /// protected one, as the engine's own storage in the data root, is writable; `.git` internals
    /// never are.
    pub fn standing(&self, path: &str, writable: &[CanonicalDirectory]) -> WriteStanding {
        let nearest = |roots: &[CanonicalDirectory]| {
            roots.iter().map(CanonicalDirectory::as_str).filter(|root| path_within(path, root)).map(str::len).max()
        };
        let (open, closed) = (nearest(writable), nearest(&self.roots));
        if Self::git_internal(path) || (closed.is_some() && closed > open) {
            WriteStanding::Protected
        } else if open.is_some() {
            WriteStanding::Writable
        } else if self.roots.iter().any(|root| path_within(root.as_str(), path)) {
            WriteStanding::AroundProtected
        } else {
            WriteStanding::Outside
        }
    }

    /// True when granting `target` would let fenced code write a protected location: the target
    /// is flagged, lies inside `.git` (the directory itself, `hooks`, `config`), or lies inside or
    /// above a protected root.
    pub fn protects(&self, target: &DirectoryTargetIdentity) -> bool {
        let dir = target.canonical_dir.as_str();
        target.is_protected_subpath
            || Self::git_internal(dir)
            || Self::git_internal(&target.requested_path)
            || self.roots.iter().any(|root| path_within(dir, root.as_str()) || path_within(root.as_str(), dir))
    }
}

/// Where a path stands under the fence of a running engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WriteStanding {
    Writable,
    /// Inside a protected location; no answer opens it.
    Protected,
    /// It holds a protected location, as the user's home does: granting it would open that one too.
    AroundProtected,
    /// The fence keeps it closed until the user grants it.
    Outside,
}

/// The fence, the folder-rule store and the file-system identity check.
pub trait DirectoryApprovalPorts: Send + Sync {
    /// Resolves and stats the requested path now.
    fn restat(&self, requested_path: &str) -> Result<DirectoryStat, DirectoryStatFailure>;
    /// Advances the Seatbelt / Windows fence revision so fenced code may write `directory`.
    fn grant_fence_directory(
        &self,
        directory: &CanonicalDirectory,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>>;
    /// Saves the folder rule in the partition of a persistent scope.
    fn persist_folder_rule(
        &self,
        scope: &ApprovalScope,
        rule: &CapabilityRule,
    ) -> Result<(), MutationFailure<StorageFailure>>;
}

/// The rule that remembers a folder grant, as V1 saves it: the engine's `external_directory`
/// action for the directory and everything below it (`<directory>/*`).
pub fn folder_rule(directory: &CanonicalDirectory, saved_at: SavedAt) -> CapabilityRule {
    CapabilityRule::from(CapabilityGrant {
        action: EXTERNAL_DIRECTORY_ACTION.to_owned(),
        resource: format!("{}/*", directory.as_str().trim_end_matches('/')),
        exact: false,
        saved_at,
    })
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

fn verify_identity(shown: &DirectoryTargetIdentity, directory: &dyn DirectoryApprovalPorts) -> Result<(), DomainError> {
    let now = directory.restat(&shown.requested_path).map_err(|_| DomainError::TargetUnavailable)?;
    if now.canonical_dir != shown.canonical_dir || now.device_id != shown.device_id || now.inode_id != shown.inode_id {
        return Err(DomainError::FingerprintMismatch);
    }
    Ok(())
}

impl PermissionsService {
    /// Decides a directory-write request: replay, admission and the protected-location check,
    /// then the identity re-stat, then fence grant, folder rule, decision record and one `once`
    /// reply. A replay of an unconfirmed reply re-checks the identity and only replies again.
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
        if protected.protects(shown) {
            return Err(DomainError::ProtectedTarget);
        }
        verify_identity(shown, directory)?;
        let (candidate, replaying) = candidate;
        if !replaying {
            match directory.grant_fence_directory(&shown.canonical_dir, decision.fence) {
                Ok(()) => {}
                Err(MutationFailure::Definite { error: FenceGrantFailure::NoFence }) => {
                    return Err(DomainError::NoFence);
                }
                Err(MutationFailure::Definite { error: FenceGrantFailure::Refused }) => {
                    return Err(DomainError::FenceGrantFailed);
                }
                Err(MutationFailure::Ambiguous { .. }) => return Err(DomainError::FenceGrantUnconfirmed),
            }
            if is_persistent(decision.scope)
                && directory
                    .persist_folder_rule(
                        decision.scope,
                        &folder_rule(&shown.canonical_dir, SavedAt::from_utc(clock.now_utc())),
                    )
                    .is_err()
            {
                // The fence grant cannot be withdrawn; a retry grants again and saves again first.
                return Err(DomainError::SaveFailed);
            }
        }
        self.reply_and_settle(decision.request, candidate, replaying, ports, clock)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
