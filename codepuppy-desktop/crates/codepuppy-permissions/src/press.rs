//! What the presses on one card changed, until it is known whether the engine took the answer.
//!
//! An answer for good is written down, and a folder is opened, before the engine hears of it. One [`PressChange`] keeps
//! all of that: the rule of commands, of a tool or of a folder as it was before and as it was written, the site, and
//! what was opened. It ends in one of two ways. The engine took an answer: everything stays, whatever becomes of
//! another card. Nobody took one: exactly this is taken back, and only then the card goes. A reply whose outcome is not
//! known is neither: the engine says what became of the request ([`PermissionsService::withdraw`]), or whoever follows
//! the call finds out what became of that ([`PermissionsService::looked_up`]).

use codepuppy_contracts::entities::{ApprovalRequestId, ApprovalScope, CanonicalDirectory};
use codepuppy_contracts::primitives::{EpochFence, MutationFailure};

use crate::directory_fence::{DirectoryApprovalPorts, FenceGrantFailure};
use crate::egress_documents::EgressGrantRecord;
use crate::partitions::AddedCapabilityRules;
use crate::tool_policy::ToolRuleChange;
use crate::{AwaitingReconciliation, DecisionState, DomainError, PermissionsService, Ports};

/// What an answer for good needs of one kind: what it had to add, and what it found there. An entry is the same only
/// when it is equal, and that includes when it was made: one that was taken away and made again is another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Needed<T> {
    pub(crate) added: Vec<T>,
    pub(crate) found: Vec<T>,
}

impl<T> Default for Needed<T> {
    fn default() -> Self {
        Self { added: Vec::new(), found: Vec::new() }
    }
}

impl<T: PartialEq> Needed<T> {
    /// Whether nothing had to be added, so that nothing is to be taken back.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
    }

    pub(crate) fn merge(&mut self, more: Self) {
        for (known, more) in [(&mut self.added, more.added), (&mut self.found, more.found)] {
            for entry in more {
                if !known.contains(&entry) {
                    known.push(entry);
                }
            }
        }
    }

    /// Drops what `settled` found there: the engine took that answer, so it stays.
    pub(crate) fn strip_confirmed(&mut self, settled: &Self) {
        self.added.retain(|entry| !settled.found.contains(entry));
    }

    /// Hands over to `other` what it found there: `self` is taken back, and that answer may stand.
    pub(crate) fn leave_to(&mut self, other: &mut Self) {
        let (left, kept) = std::mem::take(&mut self.added).into_iter().partition(|entry| other.found.contains(entry));
        self.added = kept;
        other.merge(Self { added: left, found: Vec::new() });
    }
}

/// What an answer for good wrote or found: the rules of commands, a site, or the rule of a tool.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PolicyWriteDelta {
    pub capability_rules: AddedCapabilityRules,
    pub sites: Needed<EgressGrantRecord>,
    pub tool_rules: Needed<ToolRuleChange>,
}

impl PolicyWriteDelta {
    pub fn has_additions(&self) -> bool {
        !(self.capability_rules.is_empty() && self.sites.is_empty() && self.tool_rules.is_empty())
    }

    fn merge(&mut self, more: Self) {
        self.capability_rules.merge(more.capability_rules);
        self.sites.merge(more.sites);
        self.tool_rules.merge(more.tool_rules);
    }

    fn strip_confirmed(&mut self, settled: &Self) {
        self.capability_rules.strip_confirmed(&settled.capability_rules);
        self.sites.strip_confirmed(&settled.sites);
        self.tool_rules.strip_confirmed(&settled.tool_rules);
        self.tool_rules.drop_covered(&settled.tool_rules);
    }

    fn leave_to(&mut self, other: &mut Self) {
        self.capability_rules.leave_to(&mut other.capability_rules);
        self.sites.leave_to(&mut other.sites);
        self.tool_rules.leave_to(&mut other.tool_rules);
        self.tool_rules.drop_covered(&other.tool_rules);
    }
}

/// What became of the request a change was made for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Standing {
    /// Its card can be answered.
    #[default]
    Open,
    /// Nobody waits for it, and the engine may have taken an answer to it.
    InDoubt,
    /// Nobody waits for it, and the engine took none.
    NotTaken,
}

/// Everything the presses on one card changed whose outcome is not known yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PressChange {
    /// What the answer allows that the rules were written for.
    scope: Option<ApprovalScope>,
    pub(crate) saved: PolicyWriteDelta,
    pub(crate) folder_rules: AddedCapabilityRules,
    /// The folders this holds open in the fence of that engine: none of them when nobody knows whether it was opened,
    /// because then the folders that others hold are all that may stay open.
    pub(crate) opened: Option<(Vec<CanonicalDirectory>, EpochFence)>,
    /// What the last answer allows that was sent without anybody knowing whether the engine took it, as far as that
    /// still stands.
    sent: Option<ApprovalScope>,
    standing: Standing,
}

impl PressChange {
    fn has_something(&self) -> bool {
        self.saved.has_additions() || !self.folder_rules.is_empty() || self.opened.is_some()
    }

    /// Whether this is to be taken back: nobody waits for the request, and the engine took no answer.
    pub(crate) fn is_over(&self) -> bool {
        self.standing == Standing::NotTaken
    }

    /// Takes it back, each part dropped as it is done, because a folder is closed once only: the rules first, so that
    /// what is left half-way is a folder that is open once. With `keeps_open` it stays so: another answer needs it.
    fn take_back(
        &mut self,
        keeps_open: bool,
        ports: &dyn Ports,
        folders: Option<&dyn DirectoryApprovalPorts>,
    ) -> Result<(), DomainError> {
        if !self.folder_rules.is_empty() {
            let undone = folders.map(|folders| folders.rollback_folder_rules(&self.folder_rules));
            undone.and_then(Result::ok).ok_or(DomainError::SaveFailed)?;
        }
        self.folder_rules = AddedCapabilityRules::default();
        if self.saved.has_additions() {
            ports.rollback_persisted_policy(&self.saved).map_err(|_| DomainError::SaveFailed)?;
        }
        self.saved = PolicyWriteDelta::default();
        // The engine may still have taken an answer, but no rule stands any more that was written for it.
        self.sent = self.sent.take().map(|_| ApprovalScope::Once);
        if let Some((held, fence)) = self.opened.as_ref().filter(|_| !keeps_open) {
            match folders.map(|folders| folders.revoke_fence_directories(held, fence)) {
                Some(Ok(()) | Err(MutationFailure::Definite { error: FenceGrantFailure::NoFence })) => {}
                Some(Err(MutationFailure::Ambiguous { .. })) => return Err(DomainError::FenceGrantUnconfirmed),
                Some(Err(MutationFailure::Definite { .. })) | None => return Err(DomainError::FenceGrantFailed),
            }
            self.opened = None;
        }
        Ok(())
    }
}

impl PermissionsService {
    /// Nobody waits for `request` any more: it was answered, here or elsewhere, or its deadline passed. It can no
    /// longer be decided, and nothing is replied. What was changed for it and never answered has to be taken back before
    /// its card goes ([`Self::settle_ended`]). An answer the engine may have taken stands or falls with its own word of
    /// whether the call goes on (`is_allowed`); without one that is looked up ([`Self::looked_up`]).
    pub fn withdraw(&mut self, request: &ApprovalRequestId, is_allowed: Option<bool>) {
        match self.snapshot.changes.get_mut(request) {
            Some(change) if change.sent.is_some() => {
                if change.standing == Standing::Open {
                    change.standing = Standing::InDoubt;
                }
            }
            Some(change) if change.has_something() => {
                change.standing = Standing::NotTaken;
                return;
            }
            _ => {
                self.snapshot.changes.remove(request);
            }
        }
        self.forget_card(request);
        if let Some(is_allowed) = is_allowed {
            self.looked_up(request, is_allowed);
        }
    }

    /// The engine that asked `request` is gone, and its card with it: no answer reaches anybody, which is what this says.
    /// What was changed for it and cannot be taken back now stays on record, for that may need the engine that comes next.
    pub fn ends_with_its_engine(&mut self, request: &ApprovalRequestId) -> DomainError {
        self.withdraw(request, None);
        self.forget_card(request);
        DomainError::StaleFence
    }

    fn forget_card(&mut self, request: &ApprovalRequestId) {
        self.snapshot.pending.remove(request);
        self.snapshot.directory_writes.remove(request);
    }

    /// Whether something stands that was changed for `request`, which is over, and the engine may have taken an answer.
    pub fn is_in_doubt(&self, request: &ApprovalRequestId) -> bool {
        self.snapshot.changes.get(request).is_some_and(|change| change.standing == Standing::InDoubt)
    }

    /// Whether something is to be taken back that was changed for `request`, which nobody waits for any more.
    pub fn is_over(&self, request: &ApprovalRequestId) -> bool {
        self.snapshot.changes.get(request).is_some_and(PressChange::is_over)
    }

    /// What became of the call that asked `request` tells whether the engine took an answer to it.
    pub fn looked_up(&mut self, request: &ApprovalRequestId, was_taken: bool) {
        if !self.is_in_doubt(request) {
            return;
        }
        let Some(change) = self.snapshot.changes.get_mut(request) else { return };
        if was_taken && change.sent == change.scope {
            return self.settle(request);
        }
        if was_taken {
            // It took one that only opened the folder; the rules were written for a later answer.
            change.opened = None;
        }
        change.standing = Standing::NotTaken;
    }

    /// The engine that could have taken an answer is gone, and with it everybody who waits. The one that comes after it
    /// keeps the rules of the tools of whoever is signed in: those that `is_another` had written are not for it to undo.
    pub(crate) fn nobody_answers_any_more(&mut self, is_another: bool) {
        self.snapshot.pending.clear();
        self.snapshot.directory_writes.clear();
        for change in self.snapshot.changes.values_mut().filter(|_| is_another) {
            change.saved.tool_rules = Needed::default();
        }
        self.snapshot.changes.retain(|_, change| change.has_something());
        self.snapshot.changes.values_mut().for_each(|change| change.standing = Standing::NotTaken);
    }

    /// An engine is about to be started under `next`, and goes by the rules that stand then. The one that could have taken
    /// an answer to what was asked so far is gone, so that is decided now. One that is started late, for an account that has
    /// gone, changes nothing.
    pub fn engine_starts(&mut self, next: &EpochFence) {
        let last = &self.fence;
        if next.engine_generation > last.engine_generation && next.account_epoch >= last.account_epoch {
            self.nobody_answers_any_more(next.account_epoch != last.account_epoch);
        }
    }

    /// Takes back what was changed for requests nobody waits for any more. What cannot be is tried again the next time.
    /// Whether any was.
    pub fn settle_ended(&mut self, ports: &dyn Ports, folders: &dyn DirectoryApprovalPorts) -> bool {
        let over: Vec<_> = self.snapshot.changes.keys().filter(|request| self.is_over(request)).cloned().collect();
        let mut is_any = false;
        for request in &over {
            is_any |= self.give_up(request, ports, Some(folders));
        }
        is_any
    }

    /// Before an answer that was not given yet: what a different one wrote down is taken back, and the decision is on
    /// record before anything is changed for it.
    pub(crate) fn begin(
        &mut self,
        request: &ApprovalRequestId,
        candidate: &AwaitingReconciliation,
        ports: &dyn Ports,
        folders: Option<&dyn DirectoryApprovalPorts>,
    ) -> Result<(), DomainError> {
        let earlier = self.snapshot.changes.get(request);
        let is_other = earlier.is_some_and(|earlier| earlier.scope.as_ref() != Some(&candidate.scope));
        if is_other {
            self.take_back(request, true, ports, folders).map_err(|_| DomainError::SaveFailed)?;
        }
        put_on_record(request, &DecisionState::AwaitingReconciliation(candidate.clone()), is_other, ports)
    }

    /// The record of what is changed for `request` by an answer that allows `scope`.
    pub(crate) fn change_for(&mut self, request: &ApprovalRequestId, scope: &ApprovalScope) -> &mut PressChange {
        let change = self.snapshot.changes.entry(request.clone()).or_default();
        change.scope = Some(scope.clone());
        change
    }

    pub(crate) fn wrote(&mut self, request: &ApprovalRequestId, scope: &ApprovalScope, mut delta: PolicyWriteDelta) {
        if let Some(change) = delta.tool_rules.added.pop() {
            self.tool_rules_written += 1;
            let unsettled = self.snapshot.changes.values().flat_map(|change| &change.saved.tool_rules.added);
            delta.tool_rules = change.among(unsettled, self.tool_rules_written);
        }
        self.change_for(request, scope).saved.merge(delta);
    }

    /// The answer to `request` is on its way, and nobody knows whether it arrived.
    pub(crate) fn sent(&mut self, request: &ApprovalRequestId, candidate: AwaitingReconciliation) {
        if let Some(change) = self.snapshot.changes.get_mut(request) {
            change.sent = Some(candidate.scope.clone());
        }
        self.snapshot.awaiting.insert(request.clone(), candidate);
    }

    /// The engine took the answer to `request`: what was changed for it stays.
    pub(crate) fn settle(&mut self, request: &ApprovalRequestId) {
        self.forget_card(request);
        let Some(taken) = self.snapshot.changes.remove(request) else { return };
        for other in self.snapshot.changes.values_mut() {
            other.saved.strip_confirmed(&taken.saved);
            other.folder_rules.strip_confirmed(&taken.folder_rules);
        }
    }

    /// Takes back what was changed for `request`, except for what another answer needs that may have been taken. What
    /// could not be stays on record.
    pub(crate) fn take_back(
        &mut self,
        request: &ApprovalRequestId,
        keeps_open: bool,
        ports: &dyn Ports,
        folders: Option<&dyn DirectoryApprovalPorts>,
    ) -> Result<(), DomainError> {
        let Some(mut change) = self.snapshot.changes.remove(request) else { return Ok(()) };
        for other in self.snapshot.changes.values_mut() {
            change.saved.leave_to(&mut other.saved);
            change.folder_rules.leave_to(&mut other.folder_rules);
        }
        let done = change.take_back(keeps_open, ports, folders);
        if change.has_something() {
            self.snapshot.changes.insert(request.clone(), change);
        }
        done
    }

    /// Nothing comes of the answer to `request`: what was changed for it is taken back, and the card goes if nobody
    /// waits. What the engine may have taken stays until that is known. `false` when something could not be taken back.
    pub(crate) fn undo(
        &mut self,
        request: &ApprovalRequestId,
        ports: &dyn Ports,
        folders: Option<&dyn DirectoryApprovalPorts>,
    ) -> bool {
        let Some(change) = self.snapshot.changes.get(request) else { return true };
        let is_over = change.is_over();
        let may_be_taken = !is_over && change.sent.is_some();
        if may_be_taken && change.sent == change.scope {
            return true;
        }
        let is_undone = self.take_back(request, may_be_taken, ports, folders).is_ok();
        if is_undone && is_over {
            self.forget_card(request);
        }
        is_undone
    }

    /// [`Self::undo`] for an answer the engine was not told: with it goes the record of the decision.
    pub(crate) fn give_up(
        &mut self,
        request: &ApprovalRequestId,
        ports: &dyn Ports,
        folders: Option<&dyn DirectoryApprovalPorts>,
    ) -> bool {
        let is_undone = self.undo(request, ports, folders);
        if is_undone {
            ports.record_decision_state(request, &DecisionState::Cleared).ok();
        }
        is_undone
    }

    /// The engine did not take a reply to `request`, because of `error`. When it knows of nobody who waits, the request
    /// is over: an engine that stops a call says nothing of the question the call had asked. The card stays while
    /// something could not be taken back: every press on it tries that again. Whether that engine is there at all is for
    /// the host to ask, before an answer and after one that failed ([`Self::ends_with_its_engine`]).
    pub(crate) fn not_taken(
        &mut self,
        request: &ApprovalRequestId,
        error: &DomainError,
        ports: &dyn Ports,
        folders: Option<&dyn DirectoryApprovalPorts>,
    ) -> DomainError {
        // The durable record may stay as it was; that only refuses other decisions.
        ports.record_decision_state(request, &DecisionState::Cleared).ok();
        let is_over = *error == DomainError::UnknownRequest;
        if is_over {
            self.withdraw(request, None);
        }
        if self.undo(request, ports, folders) && is_over { error.clone() } else { DomainError::ReplyRefused }
    }

    /// What a press on a card says whose request is over: it only takes back what is left of that.
    pub(crate) fn end(
        &mut self,
        request: &ApprovalRequestId,
        ports: &dyn Ports,
        folders: Option<&dyn DirectoryApprovalPorts>,
    ) -> DomainError {
        if self.give_up(request, ports, folders) { DomainError::UnknownRequest } else { DomainError::ReplyRefused }
    }
}

/// Puts a decision on record, before anything is done for it. When that fails, the record of the one that was taken back
/// for it (`is_instead`) goes all the same: it would refuse every other answer.
pub(crate) fn put_on_record(
    request: &ApprovalRequestId,
    state: &DecisionState,
    is_instead: bool,
    ports: &dyn Ports,
) -> Result<(), DomainError> {
    let recorded = ports.record_decision_state(request, state);
    if recorded.is_err() && is_instead {
        ports.record_decision_state(request, &DecisionState::Cleared).ok();
    }
    recorded.map_err(|_| DomainError::SaveFailed)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
