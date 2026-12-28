//! What the user changed of the automations, from when it was taken on until it took effect. It is written down
//! before anything is done about it, and this is the one place that says so: the order changes are carried out in,
//! the pause a page shows before the cloud confirmed it and the runs that pause holds back are read from here. A
//! change belongs to the account it was made under. One that only the cloud of that account can carry out waits for
//! it, over the end of the application and whoever signs in meanwhile.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{
    AccountEpoch, AccountId, AutomationId, AutomationRunId, CanonicalDirectory, RequestId,
};
use serde::{Deserialize, Serialize};

use super::{
    AutomationService, AutomationTask, BeginCloudWish, CloudOwner, CloudPlace, CloudWishAnswer, CreatedOrphan,
    RunRecord, SettledCloudWish, TaskOptions,
};
use crate::{AutomationContext, DomainError, TaskSettingChange};

/// What a user changes of the automations.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CloudWish {
    /// A new one, which the cloud starts or this computer.
    Make {
        task: Box<AutomationTask>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<CanonicalDirectory>,
        options: TaskOptions,
        in_cloud: bool,
    },
    Save {
        id: AutomationId,
        change: TaskSettingChange,
    },
    Turn {
        id: AutomationId,
        enabled: bool,
    },
    PauseAll(bool),
    Remove(AutomationId),
}

impl CloudWish {
    /// The automation it is about; `None` when it is about all of them.
    pub const fn target(&self) -> Option<&AutomationId> {
        match self {
            Self::Make { task, .. } => Some(&task.id),
            Self::Save { id, .. } | Self::Turn { id, .. } | Self::Remove(id) => Some(id),
            Self::PauseAll(_) => None,
        }
    }

    /// Whether it says anew what `earlier` said, which nobody wants any more then.
    fn replaces(&self, earlier: &Self) -> bool {
        self.target() == earlier.target()
            && match (self, earlier) {
                (Self::Save { change, .. }, Self::Save { change: before, .. }) => {
                    std::mem::discriminant(change) == std::mem::discriminant(before)
                }
                (Self::Remove(_), _) => true,
                _ => std::mem::discriminant(self) == std::mem::discriminant(earlier),
            }
    }

    /// Whether it asks for a schedule in the cloud that is not there yet.
    const fn is_new_schedule(&self) -> bool {
        matches!(self, Self::Make { in_cloud: true, .. } | Self::Save { change: TaskSettingChange::InCloud(true), .. })
    }
}

/// A change that was taken on and has not taken effect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AcceptedChange {
    pub id: RequestId,
    /// Whose it is; `None` when nobody was signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// Where the clock on the wall was as it was made. The cloud is told its times as those of that clock, however late
    /// and however often it is told them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    pub wish: CloudWish,
    /// The runs that waited for their turn as it was made. A pause or a switch-off ends these and no other.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub runs: BTreeSet<AutomationRunId>,
    /// The cloud was asked to pause or to go on, and what it has now is not known: the next look at it settles that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_sent: bool,
}

/// How things stand as a change comes to an answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChangeHeard {
    /// Its account is still the one that is signed in.
    pub is_current: bool,
    /// Whoever pressed it is there to be told that it was not done, and has it at hand to press again.
    pub is_told: bool,
    /// The cloud looked at it and does not do it.
    pub is_refused: bool,
}

impl AutomationService {
    /// The changes that have not taken effect, in the order they were made.
    pub fn accepted_changes(&self) -> &[AcceptedChange] {
        &self.document.accepted
    }

    /// Whether the change `id` is still to be carried out.
    pub fn is_owed(&self, id: &RequestId) -> bool {
        self.accepted(id).is_some_and(|change| !change.is_sent)
    }

    pub(super) fn accepted(&self, id: &RequestId) -> Option<&AcceptedChange> {
        self.document.accepted.iter().find(|change| &change.id == id)
    }

    /// Takes on what `account` wants, in the place of what it wanted of the same thing before. One that cannot be
    /// written is not taken on.
    pub fn accept_change(
        &mut self,
        wish: CloudWish,
        account: Option<AccountId>,
        ctx: &AutomationContext<'_>,
    ) -> Result<RequestId, DomainError> {
        let id = ctx.ids.mint_request_id()?;
        let runs = match &wish {
            CloudWish::PauseAll(true) => self.runs_a_pause_ends(account.as_ref()),
            CloudWish::Turn { id, enabled: false } => self.waiting_runs(|run| &run.automation == id),
            _ => BTreeSet::new(),
        };
        let before = self.document.clone();
        let mut is_sent = false;
        self.document.accepted.retain(|earlier| {
            let is_replaced = earlier.account == account && wish.replaces(&earlier.wish);
            is_sent |= is_replaced && earlier.is_sent;
            !is_replaced
        });
        let zone = account.is_some().then(|| ctx.clock.local_zone());
        self.document.accepted.push(AcceptedChange { id: id.clone(), account, zone, wish, runs, is_sent });
        self.persist_or_restore(before, ctx)?;
        Ok(id)
    }

    /// The runs that wait for their turn and that a pause of `account` ends: its own. Without anybody signed in the
    /// pause is one of the computer.
    pub(super) fn runs_a_pause_ends(&self, account: Option<&AccountId>) -> BTreeSet<AutomationRunId> {
        self.waiting_runs(|run| account.is_none() || run.is_of_account(account))
    }

    pub(super) fn waiting_runs(&self, of: impl Fn(&RunRecord) -> bool) -> BTreeSet<AutomationRunId> {
        let waiting = self.document.runs.iter().filter(|run| run.phase.is_waiting() && of(run));
        waiting.map(|run| run.run_id.clone()).collect()
    }

    /// The pause of all automations, or its end, that `account` wants and that has not taken effect.
    pub(super) fn open_pause(&self, account: Option<&AccountId>) -> Option<(&AcceptedChange, bool)> {
        self.document.accepted.iter().find_map(|change| match change.wish {
            CloudWish::PauseAll(paused) if change.account.as_ref() == account => Some((change, paused)),
            _ => None,
        })
    }

    /// Whether only the cloud of its account can carry out `change`.
    fn is_for_its_cloud(&self, change: &AcceptedChange) -> bool {
        let there = |id| self.cloud_place(id).filter(|place| place.is_of(change.account.as_ref()));
        change.account.is_some()
            && match &change.wish {
                CloudWish::PauseAll(_) => true,
                CloudWish::Remove(id) => there(id).is_some(),
                CloudWish::Turn { id, enabled } => there(id).is_some_and(|place| *enabled || !place.is_gone()),
                CloudWish::Save { id, change } if change.is_told_to_the_cloud() && there(id).is_some() => true,
                wish => wish.is_new_schedule(),
            }
    }

    /// Whether `change` can be carried out while `account` is signed in.
    fn can_be_done_for(&self, change: &AcceptedChange, account: Option<&AccountId>) -> bool {
        change.account.as_ref() == account || !self.is_for_its_cloud(change)
    }

    /// Whether `account` still wants a schedule in the cloud for `automation` that may be there without anybody here
    /// having heard of it: the next attempt finds it, so it is not taken away.
    pub(super) fn awaits_schedule(&self, automation: &AutomationId, account: &AccountId) -> bool {
        self.document.accepted.iter().any(|change| {
            let makes = match &change.wish {
                CloudWish::Turn { id, enabled } => *enabled && self.cloud_place(id).is_some_and(CloudPlace::is_gone),
                wish => wish.is_new_schedule(),
            };
            makes && change.wish.target() == Some(automation) && change.account.as_ref() == Some(account)
        })
    }

    /// Lets go of the change `id`. The next write says so together with what it did.
    fn let_go(&mut self, id: &RequestId) {
        let before = self.document.accepted.len();
        self.document.accepted.retain(|change| &change.id != id);
        self.unsaved |= self.document.accepted.len() != before;
    }

    /// Carries out the change `id` as far as this computer can, and says what the cloud of its account is asked for.
    /// `owner` is that account when its cloud can be asked now. One of an account that is away stays owed.
    pub fn begin_change(
        &mut self,
        id: &RequestId,
        owner: Option<CloudOwner>,
        is_told: bool,
        ctx: &AutomationContext<'_>,
    ) -> Result<BeginCloudWish, DomainError> {
        // One that another took the place of is nobody's wish any more.
        let Some(change) = self.accepted(id).cloned() else { return Ok(BeginCloudWish::default()) };
        if !self.can_be_done_for(&change, ctx.unattended.current_account().as_ref()) {
            return Ok(BeginCloudWish::Settled(self.put_off(&change, is_told, ctx)));
        }
        let owed = self.document.accepted.clone();
        // What is over with this step is let go of in the same write: also a removal and a way home, which go on from
        // where the cloud has the automation. A pause is by itself.
        let is_step = match &change.wish {
            CloudWish::PauseAll(_) => false,
            CloudWish::Remove(_) | CloudWish::Save { change: TaskSettingChange::InCloud(false), .. } => true,
            _ => !self.is_for_its_cloud(&change),
        };
        if is_step {
            self.let_go(id);
        }
        let begun = self.carry_out(&change, owner, ctx);
        match &begun {
            Ok(BeginCloudWish::Open(_)) => {}
            Err(error) if !is_told && may_pass(error) => self.document.accepted = owed,
            _ => self.let_go(id),
        }
        self.flush(ctx).ok();
        begun
    }

    /// Takes in what became of the change `id` in the cloud; `answer` is `None` when that said nothing. One that was
    /// not done stays owed, unless somebody is told so or the cloud does not do it. Returns the schedule that is there
    /// without the ledger naming it, when that could not be written.
    pub fn settle_change(
        &mut self,
        id: &RequestId,
        answer: Option<CloudWishAnswer>,
        heard: ChangeHeard,
        ctx: &AutomationContext<'_>,
    ) -> (Result<SettledCloudWish, DomainError>, Option<CreatedOrphan>) {
        let change = self.accepted(id).cloned();
        let owed = self.document.accepted.clone();
        let is_done = heard.is_current && answer.as_ref().is_some_and(CloudWishAnswer::is_done);
        if is_done {
            self.let_go(id);
        }
        let (mut settled, orphan) = answer.map_or_else(
            || (Ok(SettledCloudWish { stale_epoch: !heard.is_current, ..SettledCloudWish::default() }), None),
            |answer| self.commit_answer(change.as_ref(), answer, heard.is_current, ctx),
        );
        if let Some(change) = change {
            if !heard.is_current {
                let put_off = self.put_off(&change, heard.is_told, ctx);
                settled = settled.map(|_| put_off);
            } else if is_done {
                if settled.is_err() && !heard.is_told {
                    self.document.accepted = owed;
                }
            } else if (heard.is_told || heard.is_refused) && !matches!(change.wish, CloudWish::PauseAll(_)) {
                self.let_go(id);
            }
        }
        self.flush(ctx).ok();
        (settled, orphan)
    }

    /// The account of `change` is away. It stays owed, but for a new schedule: whoever is told that there is none has
    /// it at hand still.
    fn put_off(&mut self, change: &AcceptedChange, is_told: bool, ctx: &AutomationContext<'_>) -> SettledCloudWish {
        let ends = is_told && change.wish.is_new_schedule();
        if ends {
            self.let_go(&change.id);
            self.flush(ctx).ok();
        }
        SettledCloudWish { stale_epoch: ends, ..SettledCloudWish::default() }
    }
}

/// Whether what went wrong here says nothing about the change itself.
const fn may_pass(error: &DomainError) -> bool {
    matches!(error, DomainError::Storage(_) | DomainError::StorageUnconfirmed | DomainError::InvalidState)
}

/// What this process does about the accepted changes: which it carries out now, one after the other for each
/// automation, which rest until something is different, and whose press `P` waits for which. The changes themselves
/// are in the ledger only.
#[derive(Clone, Debug)]
pub struct ChangeQueue<P> {
    presses: BTreeMap<RequestId, P>,
    begun: Vec<(RequestId, Option<AutomationId>)>,
    resting: BTreeSet<RequestId>,
    epoch: Option<AccountEpoch>,
}

impl<P> Default for ChangeQueue<P> {
    fn default() -> Self {
        Self { presses: BTreeMap::new(), begun: Vec::new(), resting: BTreeSet::new(), epoch: None }
    }
}

impl<P> ChangeQueue<P> {
    /// `press` waits for the end of the change `id`.
    pub fn waits_for(&mut self, id: RequestId, press: P) {
        self.presses.insert(id, press);
    }

    pub fn press_of(&self, id: &RequestId) -> Option<&P> {
        self.presses.get(id)
    }

    /// The change `id` is over. Returns the press that waited for it.
    pub fn end(&mut self, id: &RequestId) -> Option<P> {
        self.put_back(id);
        self.resting.remove(id);
        self.presses.remove(id)
    }

    /// The change `id` cannot be done now. Its press goes on waiting when `stays` says so, and is returned otherwise.
    pub fn rest(&mut self, id: &RequestId, stays: impl FnOnce(&P) -> bool) -> Option<P> {
        self.put_back(id);
        self.resting.insert(id.clone());
        if self.presses.get(id).is_some_and(stays) { None } else { self.presses.remove(id) }
    }

    /// Nothing was done about the change `id` so far: it has its turn again with the next.
    pub fn put_back(&mut self, id: &RequestId) {
        self.begun.retain(|(begun, _)| begun != id);
    }

    /// The cloud answers: what could not be done is worth another attempt.
    pub fn try_again(&mut self) {
        self.resting.clear();
    }

    /// The next change of `service` to carry out while `account` is signed in under `epoch`. One waits for those made
    /// before it that are about the same automation, or about all of them, unless they wait for something else.
    pub fn take_next(
        &mut self,
        service: &AutomationService,
        account: Option<&AccountId>,
        epoch: AccountEpoch,
    ) -> Option<RequestId> {
        if self.epoch.replace(epoch) != Some(epoch) {
            self.resting.clear();
        }
        let mut ahead: Vec<_> = self.begun.iter().map(|(_, of)| of.clone()).collect();
        for change in &service.document.accepted {
            let is_begun = self.begun.iter().any(|(begun, _)| *begun == change.id);
            // A press hears that its account has gone. What nobody waits for is left alone until that is back.
            let has_a_turn =
                self.presses.contains_key(&change.id) || (!change.is_sent && service.can_be_done_for(change, account));
            if is_begun || self.resting.contains(&change.id) || !has_a_turn {
                continue;
            }
            let of = change.wish.target().cloned();
            if ahead.iter().all(|other| other.is_some() && of.is_some() && *other != of) {
                self.begun.push((change.id.clone(), of));
                return Some(change.id.clone());
            }
            ahead.push(of);
        }
        None
    }

    /// The presses whose change another one took the place of before it was carried out.
    pub fn take_replaced(&mut self, service: &AutomationService) -> Vec<P> {
        let is_over =
            |id: &RequestId| service.accepted(id).is_none() && !self.begun.iter().any(|(begun, _)| begun == id);
        let over: Vec<_> = self.presses.keys().filter(|id| is_over(id)).cloned().collect();
        over.iter().filter_map(|id| self.presses.remove(id)).collect()
    }
}
