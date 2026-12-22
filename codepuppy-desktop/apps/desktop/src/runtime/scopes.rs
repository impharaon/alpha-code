//! Lifecycle scopes and their two runtime invariants (ADR-059, design §4.9 RT-08..11).
//!
//! The host keeps the six [`LifecycleScope`]s apart: the application (data root services and
//! background lanes), the account (identity and epoch), the server (engine generation and its
//! connection), each window (its own page state and the leases it holds), each workspace and each
//! session. Three rules cross them, and all live here:
//!
//! * a background receipt is applied only under the fence it was asked under ([`Receipt`]);
//! * a refusal a window was told about is answered only by a later change of its own, never by an
//!   earlier one that lands after it ([`LastRefusal`]);
//! * a lease is released by exactly its owner, generation and id ([`LeaseBook`]); closing one
//!   window never releases another window's lease.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{WindowId, WorkspaceId};
use codepuppy_contracts::primitives::{EpochFence, LeaseGeneration, LeaseId, LeaseOwner, ResourceLease};
use codepuppy_contracts::runtime::LifecycleScope;

/// The lifecycle scope a lease owner belongs to.
pub const fn scope_of(owner: &LeaseOwner) -> LifecycleScope {
    match owner {
        LeaseOwner::Application => LifecycleScope::Application,
        LeaseOwner::Window { .. } => LifecycleScope::Window,
        LeaseOwner::Workspace { .. } => LifecycleScope::Workspace,
        LeaseOwner::Session { .. } => LifecycleScope::Session,
    }
}

/// Who asked for background work and under which identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiptTag {
    /// The window whose action queued the work; `None` for host-level work.
    pub window: Option<WindowId>,
    /// The account epoch and engine generation the work was asked under.
    pub fence: EpochFence,
}

/// A finished piece of background work and who it is for.
#[derive(Debug)]
pub struct Receipt<T> {
    pub tag: ReceiptTag,
    pub outcome: T,
}

impl<T> Receipt<T> {
    /// Whether the identity the work was asked under is still the current one. A stale receipt may
    /// still carry a domain's own snapshot (which the domain fenced itself), but nothing it says is
    /// shown to a window as the current identity's result.
    pub fn is_current(&self, current: &EpochFence) -> bool {
        self.tag.fence.admits(current)
    }
}

/// The last refusal a window was told about, by the number of the change it refused. A full lane
/// refuses a change before the older ones ahead of it have landed: those say nothing about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastRefusal<E>(Option<(u64, E)>);

impl<E> Default for LastRefusal<E> {
    fn default() -> Self {
        Self(None)
    }
}

impl<E> LastRefusal<E> {
    /// Change `seq` was refused: shown unless a later change was refused already.
    pub fn refused(&mut self, seq: u64, error: E) {
        if self.0.as_ref().is_none_or(|(last, _)| *last <= seq) {
            self.0 = Some((seq, error));
        }
    }

    /// Change `seq` took effect: it answers for the refusals before it, and only those.
    pub fn committed(&mut self, seq: u64) {
        if self.0.as_ref().is_some_and(|(last, _)| *last < seq) {
            self.0 = None;
        }
    }

    /// Forgets it (the user starts over).
    pub fn clear(&mut self) {
        self.0 = None;
    }

    pub fn error(&self) -> Option<&E> {
        self.0.as_ref().map(|(_, error)| error)
    }
}

/// One lease the book holds and the workspace it was taken in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldLease {
    pub workspace: WorkspaceId,
    pub lease: ResourceLease,
}

/// The leases the host's lease owners hold, by lease id.
#[derive(Clone, Debug, Default)]
pub struct LeaseBook {
    held: BTreeMap<LeaseId, HeldLease>,
}

impl LeaseBook {
    /// Records `lease`, taken in `workspace`. A lease id is recorded once.
    pub fn record(&mut self, workspace: WorkspaceId, lease: ResourceLease) {
        self.held.entry(lease.lease_id).or_insert(HeldLease { workspace, lease });
    }

    /// Forgets the lease of `id` at `generation`: the triple names exactly one lease, so releasing
    /// it twice, or with another generation, changes nothing.
    pub fn release(&mut self, id: LeaseId, generation: LeaseGeneration) -> Option<HeldLease> {
        let matches = self.held.get(&id).is_some_and(|held| held.lease.generation == generation);
        if matches { self.held.remove(&id) } else { None }
    }

    /// Takes every lease `owner` holds, and only those.
    pub fn take_owned_by(&mut self, owner: &LeaseOwner) -> Vec<HeldLease> {
        let ids: Vec<LeaseId> =
            self.held.iter().filter(|(_, held)| &held.lease.owner == owner).map(|(id, _)| *id).collect();
        ids.into_iter().filter_map(|id| self.held.remove(&id)).collect()
    }

    /// The leases `owner` holds now.
    pub fn owned_by(&self, owner: &LeaseOwner) -> Vec<HeldLease> {
        self.held.values().filter(|held| &held.lease.owner == owner).cloned().collect()
    }

    /// Forgets everything (a data clear).
    pub fn clear(&mut self) {
        self.held.clear();
    }

    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration};

    use super::*;

    fn workspace() -> WorkspaceId {
        WorkspaceId::new("ws-scopes").unwrap()
    }

    fn lease(id: u64, owner: LeaseOwner) -> ResourceLease {
        ResourceLease { lease_id: LeaseId::new(id), owner, generation: LeaseGeneration::new(1) }
    }

    fn fence(epoch: u64) -> EpochFence {
        EpochFence {
            account_epoch: AccountEpoch::new(epoch),
            engine_generation: EngineGeneration::new(1),
            workspace_id: None,
        }
    }

    #[test]
    fn only_the_four_lease_owner_scopes_map_to_lease_owners() {
        let owners = [
            LeaseOwner::Application,
            LeaseOwner::Window { id: WindowId::new(1) },
            LeaseOwner::Workspace { id: workspace() },
            LeaseOwner::Session { id: codepuppy_contracts::entities::SessionId::new("s-1").unwrap() },
        ];
        for owner in &owners {
            assert!(scope_of(owner).owns_leases());
        }
        let mapped: Vec<LifecycleScope> = owners.iter().map(scope_of).collect();
        assert!(!mapped.contains(&LifecycleScope::Account) && !mapped.contains(&LifecycleScope::Server));
    }

    #[test]
    fn closing_one_window_takes_only_that_windows_leases() {
        let (a, b) = (LeaseOwner::Window { id: WindowId::new(1) }, LeaseOwner::Window { id: WindowId::new(2) });
        let mut book = LeaseBook::default();
        book.record(workspace(), lease(10, a.clone()));
        book.record(workspace(), lease(11, b.clone()));
        book.record(workspace(), lease(12, LeaseOwner::Application));
        let taken = book.take_owned_by(&a);
        assert_eq!(taken.iter().map(|held| held.lease.lease_id).collect::<Vec<_>>(), [LeaseId::new(10)]);
        assert_eq!(book.owned_by(&b).len(), 1, "the other window keeps its lease");
        assert_eq!(book.owned_by(&LeaseOwner::Application).len(), 1, "application work keeps its lease");
        assert!(book.take_owned_by(&a).is_empty(), "taking again takes nothing");
    }

    #[test]
    fn a_lease_is_released_once_by_its_exact_generation() {
        let owner = LeaseOwner::Window { id: WindowId::new(3) };
        let mut book = LeaseBook::default();
        book.record(workspace(), lease(20, owner));
        assert_eq!(book.release(LeaseId::new(20), LeaseGeneration::new(2)), None, "another generation is not it");
        assert!(book.release(LeaseId::new(20), LeaseGeneration::new(1)).is_some());
        assert_eq!(book.release(LeaseId::new(20), LeaseGeneration::new(1)), None, "releasing twice is a no-op");
        assert!(book.is_empty());
    }

    #[test]
    fn a_receipt_is_current_only_under_the_fence_it_was_asked_under() {
        let receipt = Receipt { tag: ReceiptTag { window: None, fence: fence(1) }, outcome: () };
        assert!(receipt.is_current(&fence(1)));
        assert!(!receipt.is_current(&fence(2)), "a receipt of an earlier account is stale");
    }
    #[test]
    fn only_a_later_change_answers_for_a_refusal() {
        let mut shown = LastRefusal::default();
        shown.refused(5, "full");
        shown.committed(4);
        assert_eq!(shown.error(), Some(&"full"), "an older change landing later says nothing about it");
        shown.refused(3, "older");
        assert_eq!(shown.error(), Some(&"full"), "nor does an older refusal replace it");
        shown.committed(6);
        assert_eq!(shown.error(), None);
        shown.refused(7, "again");
        shown.clear();
        assert_eq!(shown.error(), None);
    }
}
