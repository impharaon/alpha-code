//! What the presses on one card changed, until it is known whether the engine took the answer.
//!
//! An answer for good is written down, and a folder is opened, before the engine hears of it. One fact says so, the
//! [`UnconfirmedDecision`]: the answer, and with it the rule of commands, of a tool or of a folder and the site, each as
//! it was before and as it is written. It is on the disk, in one write, before any of that is, and for as long as nobody
//! knows better. Whoever comes later settles from it: the next press, the next engine, the next run of the application,
//! and a disk that can be written again. A [`PressChange`] is that and what ends with this run.
//!
//! It ends in one of two ways. The engine took an answer: everything stays, whatever becomes of another card. Nobody
//! took one: exactly this is taken back, and only then the card goes. A reply whose outcome is not known is neither, for
//! as long as the engine that asked runs and says nothing: what it says of the answer decides, however late
//! ([`PermissionsService::withdraw`]). Once it is gone nobody can say it any more. Then a call that was carried out says
//! that its answer was taken, for it would not have run without one ([`PermissionsService::carried_out`]); that is in the
//! record, so the next run knows it too. One that failed or was broken off says nothing: it may have been let through, and
//! the user is asked again rather than never.

use std::collections::BTreeMap;

use codepuppy_contracts::entities::{
    ApprovalRequestId, ApprovalScope, CanonicalDirectory, DecisionId, PartId, PermissionFingerprint, SessionId,
};
use codepuppy_contracts::primitives::{EpochFence, MutationFailure};
use serde::{Deserialize, Serialize};

use crate::directory_fence::{DirectoryApprovalPorts, FenceGrantFailure};
use crate::egress_documents::EgressGrantRecord;
use crate::partitions::AddedCapabilityRules;
use crate::tool_policy::ToolRuleChange;
use crate::{DomainError, PermissionsService, Ports, is_persistent};

/// What an answer for good needs of one kind: what it had to add, and what it found there. An entry is the same only
/// when it is equal, and that includes when it was made: one that was taken away and made again is another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Needed<T> {
    pub(crate) added: Vec<T>,
    pub(crate) found: Vec<T>,
}

impl<T> Default for Needed<T> {
    fn default() -> Self {
        Self { added: Vec::new(), found: Vec::new() }
    }
}

impl<T> From<T> for Needed<T> {
    fn from(added: T) -> Self {
        Self { added: vec![added], ..Self::default() }
    }
}

impl<T: PartialEq> Needed<T> {
    /// Whether nothing had to be added, so that nothing is to be taken back.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
    }

    pub fn added(&self) -> &[T] {
        &self.added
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

    /// Drops what `unwritten` was to add, and did not.
    fn without(&mut self, unwritten: &Self) {
        self.added.retain(|entry| !unwritten.added.contains(entry));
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

/// What an answer for good writes or finds: the rules of commands and of folders, a site, or the rule of a tool.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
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

    fn without(&mut self, unwritten: &Self) {
        self.capability_rules.without(&unwritten.capability_rules);
        self.sites.without(&unwritten.sites);
        self.tool_rules.without(&unwritten.tool_rules);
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

/// What the user decided about one request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Decision {
    /// Minted once per decision; the same answer given again keeps it.
    pub id: DecisionId,
    /// What it allows; `None` for a rejection.
    pub allows: Option<ApprovalScope>,
    /// The facts the user was shown.
    pub fingerprint: PermissionFingerprint,
    /// The account epoch, engine generation and workspace it was made under.
    pub fence: EpochFence,
}

/// A decision nobody confirmed yet, with everything it writes for good: the one record of both, as the disk has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnconfirmedDecision {
    pub decision: Decision,
    pub written: PolicyWriteDelta,
    /// The call that asked was carried out after this answer. It holds for as long as the engine does not say otherwise.
    pub is_carried_out: bool,
}

impl UnconfirmedDecision {
    pub const fn new(decision: Decision, written: PolicyWriteDelta) -> Self {
        Self { decision, written, is_carried_out: false }
    }
}

/// Those there are, by the request each is about.
pub type UnconfirmedDecisions = BTreeMap<ApprovalRequestId, UnconfirmedDecision>;

/// What a look at the disk found of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DecisionsOnDisk {
    pub read: UnconfirmedDecisions,
    /// There may be more, which cannot be read now and may be later: nobody knows yet what is owed.
    pub is_closed: bool,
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

/// The last decision about one card, and everything the presses on it changed whose outcome is not known yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PressChange {
    /// What the disk has of it.
    pub(crate) record: UnconfirmedDecision,
    /// The folders this holds open in the fence of that engine: none of them when nobody knows whether it was opened,
    /// because then the folders that others hold are all that may stay open.
    pub(crate) opened: Option<(Vec<CanonicalDirectory>, EpochFence)>,
    /// What the last answer allows that was sent without anybody knowing whether the engine took it, as far as that
    /// still stands.
    sent: Option<ApprovalScope>,
    /// That is so of the decision itself: no other one is made before it is known.
    pub(crate) is_awaited: bool,
    standing: Standing,
    /// The call that waits for the answer, and its chat.
    asked_by: Option<(SessionId, PartId)>,
}

impl PressChange {
    const fn of(record: UnconfirmedDecision) -> Self {
        Self { record, opened: None, sent: None, is_awaited: false, standing: Standing::Open, asked_by: None }
    }

    fn has_something(&self) -> bool {
        self.record.written.has_additions() || self.opened.is_some()
    }

    /// Whether it makes a difference to anything whether the engine took the answer.
    fn matters(&self) -> bool {
        self.opened.is_some() || self.record.written != PolicyWriteDelta::default()
    }

    /// Whether the engine may have taken the very answer this is about.
    fn may_be_taken(&self) -> bool {
        self.standing != Standing::NotTaken && self.sent.is_some() && self.sent == self.record.decision.allows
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
        if self.record.written.has_additions() {
            ports.rollback_persisted_policy(&self.record.written).map_err(|_| DomainError::SaveFailed)?;
        }
        self.record.written = PolicyWriteDelta::default();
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
    /// The service of a run that begins under `fence`, with what the disk has of an earlier one.
    pub fn resume(fence: EpochFence, ports: &dyn Ports) -> Self {
        let mut service = Self::new(fence);
        service.look(ports);
        service
    }

    /// Takes in what an earlier run left unconfirmed, as far as it can be read. What that wrote for good stays where its
    /// call was carried out; else nobody took it: whoever could have went with it. What it only answered is given again,
    /// the same answer under the same id, if the same engine still asks.
    fn look(&mut self, ports: &dyn Ports) {
        let found = ports.look();
        self.snapshot.is_disk_closed = found.is_closed;
        let mut ran = Vec::new();
        for (request, record) in found.read {
            if self.snapshot.changes.contains_key(&request) {
                continue;
            }
            ran.extend(record.is_carried_out.then(|| request.clone()));
            let is_for_good = record.decision.allows.as_ref().is_some_and(is_persistent);
            let is_awaited = !is_for_good && record.decision.fence == self.fence;
            let standing = if is_awaited { Standing::Open } else { Standing::NotTaken };
            let left = PressChange { is_awaited, standing, ..PressChange::of(record) };
            self.snapshot.changes.insert(request, left);
        }
        ran.iter().for_each(|request| self.settle(request));
    }

    /// Nobody waits for `request` any more: it was answered, here or elsewhere, or its deadline passed. It can no
    /// longer be decided, and nothing is replied. What was changed for it and never answered has to be taken back before
    /// its card goes ([`Self::settle_ended`]). An answer the engine may have taken stands or falls with its own word of
    /// whether the call goes on (`is_allowed`), which may come after it is known that nobody waits.
    pub fn withdraw(&mut self, request: &ApprovalRequestId, is_allowed: Option<bool>) {
        match self.snapshot.changes.get_mut(request) {
            Some(change) if change.sent.is_some() && change.matters() => {
                if change.standing == Standing::Open {
                    change.standing = Standing::InDoubt;
                }
            }
            Some(change) if change.has_something() => {
                change.standing = Standing::NotTaken;
                return;
            }
            _ => drop(self.forget_change(request)),
        }
        self.forget_card(request);
        if let Some(is_allowed) = is_allowed.filter(|_| self.is_in_doubt(request)) {
            self.hears(request, is_allowed);
        }
    }

    /// The engine says whether it took an answer to `request`, of which that was in doubt.
    fn hears(&mut self, request: &ApprovalRequestId, was_taken: bool) {
        let Some(change) = self.snapshot.changes.get_mut(request) else { return };
        if was_taken && change.sent == change.record.decision.allows {
            return self.settle(request);
        }
        if was_taken {
            // It took one that only opened the folder; the rules were written for a later answer.
            change.opened = None;
        }
        change.standing = Standing::NotTaken;
        // No later run may take it for one that was.
        self.snapshot.is_disk_behind |= std::mem::take(&mut change.record.is_carried_out);
    }

    /// `call` of `session` waits for the answer to `request`.
    pub fn is_asked_by(&mut self, request: &ApprovalRequestId, session: &SessionId, call: Option<&PartId>) {
        if let Some(change) = self.snapshot.changes.get_mut(request) {
            change.asked_by = call.map(|call| (session.clone(), call.clone()));
        }
    }

    /// Notes of every answer nobody confirmed whether the call that waited for it was carried out, which `has_run` says of
    /// one that does nothing unless it is allowed. Whether that is news of any.
    pub fn carried_out(&mut self, has_run: impl Fn(&SessionId, &PartId) -> bool) -> bool {
        let has_run =
            |asked_by: &Option<(_, _)>| asked_by.as_ref().is_some_and(|(session, call)| has_run(session, call));
        let mut is_any = false;
        for change in self.snapshot.changes.values_mut() {
            let is_open = !change.record.is_carried_out && change.matters() && change.may_be_taken();
            if is_open && has_run(&change.asked_by) {
                (change.record.is_carried_out, is_any) = (true, true);
            }
        }
        self.snapshot.is_disk_behind |= is_any;
        is_any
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

    fn forget_change(&mut self, request: &ApprovalRequestId) -> Option<PressChange> {
        let change = self.snapshot.changes.remove(request);
        self.snapshot.is_disk_behind |= change.is_some();
        change
    }

    /// Whether something stands that was changed for `request`, which is over, and the engine may have taken an answer.
    pub(crate) fn is_in_doubt(&self, request: &ApprovalRequestId) -> bool {
        self.snapshot.changes.get(request).is_some_and(|change| change.standing == Standing::InDoubt)
    }

    /// Whether something is to be taken back that was changed for `request`, which nobody waits for any more.
    pub fn is_over(&self, request: &ApprovalRequestId) -> bool {
        self.snapshot.changes.get(request).is_some_and(PressChange::is_over)
    }

    /// The engine asks `request`: whatever was thought of it, somebody waits for the answer.
    pub(crate) fn is_asked(&mut self, request: &ApprovalRequestId) {
        if let Some(change) = self.snapshot.changes.get_mut(request) {
            change.standing = Standing::Open;
        }
    }

    /// The engine that could have taken an answer is gone, and with it everybody who waits. It took those whose calls were
    /// carried out.
    pub(crate) fn nobody_answers_any_more(&mut self) {
        self.snapshot.pending.clear();
        self.snapshot.directory_writes.clear();
        let ran = self.snapshot.changes.iter().filter(|(_, change)| change.record.is_carried_out);
        let ran: Vec<_> = ran.map(|(request, _)| request.clone()).collect();
        ran.iter().for_each(|request| self.settle(request));
        let known = self.snapshot.changes.len();
        self.snapshot.changes.retain(|_, change| change.has_something());
        self.snapshot.is_disk_behind |= self.snapshot.changes.len() < known;
        for change in self.snapshot.changes.values_mut() {
            (change.standing, change.is_awaited) = (Standing::NotTaken, false);
        }
    }

    /// An engine is about to be started under `next`, and goes by the rules that stand then. The one that could have taken
    /// an answer to what was asked so far is gone, so that is decided now. One that is started late, for an account that has
    /// gone, changes nothing.
    pub fn engine_starts(&mut self, next: &EpochFence) {
        let last = &self.fence;
        if next.engine_generation > last.engine_generation && next.account_epoch >= last.account_epoch {
            self.nobody_answers_any_more();
        }
    }

    /// Takes back what was changed for requests nobody waits for any more, and has the disk say what is known here. What
    /// cannot be done is tried again the next time. Whether anything was taken back.
    pub fn settle_ended(&mut self, ports: &dyn Ports, folders: &dyn DirectoryApprovalPorts) -> bool {
        if self.snapshot.is_disk_closed {
            self.look(ports);
        }
        let over: Vec<_> = self.snapshot.changes.keys().filter(|request| self.is_over(request)).cloned().collect();
        let mut is_any = false;
        for request in &over {
            is_any |= self.undo(request, ports, Some(folders));
        }
        if self.snapshot.is_disk_behind {
            self.record(ports).ok();
        }
        is_any
    }

    /// Has the disk say what is known here, in one write.
    pub(crate) fn record(&mut self, ports: &dyn Ports) -> Result<(), DomainError> {
        let changes = self.snapshot.changes.iter();
        let recorded = ports.record_decision_state(
            &changes.map(|(request, change)| (request.clone(), change.record.clone())).collect(),
        );
        self.snapshot.is_disk_behind = recorded.is_err();
        recorded.map_err(|_| DomainError::SaveFailed)
    }

    /// Puts `record` on the disk in the place of what that has of `request`, before anything is done for it. Without that
    /// nothing is, and `request` is what it was. Only an answer that writes nothing for good counts also while nobody can
    /// say what the disk has: it owes nothing.
    pub(crate) fn put_on_record(
        &mut self,
        request: &ApprovalRequestId,
        record: UnconfirmedDecision,
        ports: &dyn Ports,
    ) -> Result<(), DomainError> {
        let earlier = self.snapshot.changes.get(request).cloned();
        let owes_nothing = !record.written.has_additions();
        let change = match earlier.clone() {
            Some(earlier) => PressChange { record, ..earlier },
            None => PressChange::of(record),
        };
        self.snapshot.changes.insert(request.clone(), change);
        let recorded = self.record(ports);
        if recorded.is_ok() || (self.snapshot.is_disk_closed && owes_nothing) {
            return Ok(());
        }
        self.snapshot.changes.remove(request);
        self.snapshot.changes.extend(earlier.map(|earlier| (request.clone(), earlier)));
        recorded
    }

    /// Before an answer that was not given yet: what a different one wrote is taken back, and `decision` is on record with
    /// all it has to add, which is returned, before any of that is written.
    pub(crate) fn begin(
        &mut self,
        request: &ApprovalRequestId,
        decision: &Decision,
        ports: &dyn Ports,
        folders: Option<&dyn DirectoryApprovalPorts>,
    ) -> Result<PolicyWriteDelta, DomainError> {
        let made = |change: &PressChange| change.record.decision.allows == decision.allows;
        if !self.snapshot.changes.get(request).is_none_or(made) {
            self.take_back(request, true, ports, folders).map_err(|_| DomainError::SaveFailed)?;
        }
        let mut added = PolicyWriteDelta::default();
        if let Some(scope) = decision.allows.as_ref().filter(|scope| is_persistent(scope)) {
            added = ports.plan_policy(scope, &decision.fingerprint).map_err(|_| DomainError::SaveFailed)?;
            if let Some(change) = added.tool_rules.added.pop() {
                let unsettled = self.snapshot.changes.values().map(|change| &change.record.written.tool_rules);
                added.tool_rules = change.among(unsettled);
            }
        }
        let earlier = self.snapshot.changes.get(request);
        let mut written = earlier.map(|earlier| earlier.record.written.clone()).unwrap_or_default();
        written.merge(added.clone());
        self.put_on_record(request, UnconfirmedDecision::new(decision.clone(), written), ports)?;
        Ok(added)
    }

    /// Writes what `request` is on record with as `added`. What is certainly not written is not on record any more.
    pub(crate) fn write_down(
        &mut self,
        request: &ApprovalRequestId,
        added: &PolicyWriteDelta,
        ports: &dyn Ports,
    ) -> Result<(), DomainError> {
        let Err(failure) = ports.persist_policy(added) else { return Ok(()) };
        if let (MutationFailure::Definite { .. }, Some(change)) = (failure, self.snapshot.changes.get_mut(request)) {
            change.record.written.without(added);
        }
        Err(DomainError::SaveFailed)
    }

    /// The decision about `request` is on its way, and nobody knows whether it arrived.
    pub(crate) fn sent(&mut self, request: &ApprovalRequestId) {
        if let Some(change) = self.snapshot.changes.get_mut(request) {
            change.is_awaited = true;
            change.sent = change.record.decision.allows.clone().or(change.sent.take());
        }
    }

    /// The engine took the answer to `request`: what was changed for it stays.
    pub(crate) fn settle(&mut self, request: &ApprovalRequestId) {
        self.forget_card(request);
        let Some(taken) = self.forget_change(request) else { return };
        for other in self.snapshot.changes.values_mut() {
            other.record.written.strip_confirmed(&taken.record.written);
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
        let Some(mut change) = self.forget_change(request) else { return Ok(()) };
        for other in self.snapshot.changes.values_mut() {
            change.record.written.leave_to(&mut other.record.written);
        }
        let done = change.take_back(keeps_open, ports, folders);
        if change.has_something() {
            self.snapshot.changes.insert(request.clone(), change);
        }
        done
    }

    /// Nothing comes of the answer to `request`: what was changed for it is taken back, and the card goes if nobody
    /// waits. What the engine may have taken stays until that is known. `false` when something could not be taken back.
    fn undo(
        &mut self,
        request: &ApprovalRequestId,
        ports: &dyn Ports,
        folders: Option<&dyn DirectoryApprovalPorts>,
    ) -> bool {
        let Some(change) = self.snapshot.changes.get_mut(request) else { return true };
        change.is_awaited = false;
        let is_over = change.is_over();
        let may_be_taken = !is_over && change.sent.is_some() && change.matters();
        if may_be_taken && change.sent == change.record.decision.allows {
            return true;
        }
        let is_undone = self.take_back(request, may_be_taken, ports, folders).is_ok();
        if is_undone && is_over {
            self.forget_card(request);
        }
        is_undone
    }

    /// [`Self::undo`] for an answer the engine was not told, and the disk says so.
    pub(crate) fn give_up(
        &mut self,
        request: &ApprovalRequestId,
        ports: &dyn Ports,
        folders: Option<&dyn DirectoryApprovalPorts>,
    ) -> bool {
        let is_undone = self.undo(request, ports, folders);
        self.record(ports).ok();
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
        let is_over = *error == DomainError::UnknownRequest;
        if is_over {
            self.withdraw(request, None);
        }
        if self.give_up(request, ports, folders) && is_over { error.clone() } else { DomainError::ReplyRefused }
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
