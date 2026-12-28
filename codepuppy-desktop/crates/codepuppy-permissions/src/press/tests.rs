//! Every order of acts on two cards about one thing: allowed once, for good or refused, over and over and from another
//! window, while the disk, the journal, the fence or the reply fails, the deadline passes, the call is stopped, the
//! engine goes, the next one starts, another account is there for a while, the tool goes and comes back, the application
//! quits or crashes and runs again, or everything is cleared. Whatever the order: nothing is in force that the user did
//! not allow and the engine did not take, nothing the user allowed before is lost, no engine starts with what is to be
//! taken back, and no card stays that cannot be ended.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hasher};
use std::sync::{Mutex, MutexGuard};

use codepuppy_contracts::entities::{
    AccountEpoch, AccountId, CanonicalDirectory, DecisionId, EngineGeneration, PermissionFingerprint,
};
use codepuppy_contracts::ports::ManualClock;
use codepuppy_contracts::primitives::{AmbiguousCause, UtcTimestamp};
use codepuppy_contracts::storage::StorageFailure;

use super::*;
use crate::directory_fence::{
    CloseFencePlan, DirectoryStat, DirectoryStatFailure, DirectoryWriteDecision, FenceRevisionOutcome, OpenFencePlan,
    OpenedDirectories, ProtectedRoots, folder_rule,
};
use crate::fingerprint::{ApprovalFacts, canonical_permission_fingerprint};
use crate::partitions::{account_partition, partitions_of};
use crate::rules::{AccountPartition, CapabilityGrant, CapabilityRulesDocument, SHELL_ACTION, SavedAt};
use crate::tests::support::{dir, target, write_facts};
use crate::tests::{clock, fence, fingerprint, project, request};
use crate::tool_policy::{KnownRule, ToolPolicyRecord, ToolPolicySelector, ToolPolicyState, ToolRulePlace, ToolRules};
use crate::{Command, RequestKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Commands,
    Tool,
    Folder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Once,
    Always,
    Deny,
}

/// What goes wrong during one act.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trouble {
    Nothing,
    Journal,
    /// The journal has it, and nobody can tell.
    JournalUnseen,
    /// The journal takes nothing any more once the engine has the answer.
    JournalLater,
    /// Nobody can read what the journal has.
    JournalClosed,
    /// Nothing is written.
    Write,
    /// It is written, and nobody can tell.
    WriteUnseen,
    /// So it is, and it cannot be taken back.
    WriteStuck,
    /// The engine refuses the answer, whoever waits.
    Refused,
    /// The engine gets the answer, and nobody hears that it did.
    ReplyUnseen,
    ReplyLost,
    /// The engine ends before the answer reaches it.
    Ends,
    FenceRefuses,
    /// The fence is changed, and nobody hears that it is.
    FenceUnseen,
}

#[derive(Clone, Copy, Debug)]
enum Act {
    Press(usize, Answer, Trouble),
    /// The deadline passed, and all that is known is that nobody waits.
    TimeOut(usize),
    /// The engine says that nobody waits, and whether the call goes on: it took an answer, or the deadline passed.
    Word(usize),
    /// The call was stopped, which it does not say.
    Stop(usize),
    /// The call was carried out, if the engine let it through, and its chat shows that.
    Ran(usize),
    /// What is left of requests that are over is taken back.
    Settle(Trouble),
    /// The user changes the rule in the settings: to this, or they take it away.
    ByHand(Option<ToolPolicyState>),
    /// The connector of the tool runs, or it does not. While it does not, nobody lists the rule, and there may be one.
    Runs(bool),
    /// The engine ended, and nobody has said so yet.
    EngineEnds,
    /// It ended, and another is about to start, which goes by the rules that are left then.
    NextStarts(Trouble),
    EngineGone,
    /// Another account has the application, or the first one again. What was asked before is over.
    AccountChanges,
    /// The application quit or crashed, which ends its engine, and runs again under the same numbers.
    Restarts(Trouble),
    Clear,
}

impl Act {
    fn is_on(self, card: usize) -> bool {
        let (Self::Press(at, ..) | Self::TimeOut(at) | Self::Word(at) | Self::Stop(at) | Self::Ran(at)) = self else {
            return false;
        };
        at == card
    }
}

/// The disk, the journal, the fence and the engine, which keeps the rule of the tool, and what really happened.
#[derive(Clone, Debug)]
struct Facts {
    kind: Kind,
    trouble: Trouble,
    is_undoing: bool,
    asking: (usize, Answer),
    /// The time of the next rule, which no other one of now has.
    now: i64,
    rules: CapabilityRulesDocument,
    tool: Option<ToolPolicyRecord>,
    is_tool_there: bool,
    journal: UnconfirmedDecisions,
    /// What the journal of an earlier run has that nobody could read since: nothing is written over that.
    closed: UnconfirmedDecisions,
    held: OpenedDirectories,
    is_open: bool,
    /// Those of the first account and of the other one follow each other in one count.
    generation: u64,
    has_ended: bool,
    is_another_account: bool,
    is_next_run: bool,
    calls: [Call; 2],
    /// What the user made of the rule in the settings, if they changed it there. None at all is a choice too.
    by_hand: Option<(bool, Option<ToolPolicyRecord>)>,
    /// All of this at each moment of the act in hand at which the application may crash.
    on_the_way: Vec<Facts>,
}

/// What became of one call, which the host does not know by itself.
#[derive(Clone, Debug, Default)]
struct Call {
    is_over: bool,
    /// What the engine took, and whether the host heard of it.
    took: Option<Answer>,
    is_heard: bool,
    /// The rule its card wrote, and the one that stood as an answer was sent that may count: whether that was after
    /// everything the user changed in the settings.
    written: Option<bool>,
    kept: Option<bool>,
    /// Its card was to write over a rule that nobody listed.
    is_blind: bool,
    /// The folder was open as an answer was sent that may count, and was not closed for a refusal since.
    is_kept_open: bool,
}

impl Call {
    fn is_carried_out(&self) -> bool {
        matches!(self.took, Some(Answer::Once | Answer::Always))
    }
}

struct World(Mutex<Facts>);

fn unseen<E>(what: &str) -> MutationFailure<E> {
    MutationFailure::Ambiguous { correlation_id: what.to_owned(), cause: AmbiguousCause::Timeout }
}

const FULL: StorageFailure = StorageFailure::StorageFull;

impl Facts {
    /// The card in hand wrote the rule.
    fn writes(&mut self) {
        let call = &mut self.calls[self.asking.0];
        call.written = Some(true);
        call.kept = call.kept.and(call.written);
    }

    /// What nobody had heard of goes with the engine: the user is asked again rather than never.
    fn end(&mut self) {
        (self.has_ended, self.held, self.is_open) = (true, OpenedDirectories::default(), false);
        for call in &mut self.calls {
            call.is_over = true;
            call.took = call.took.filter(|_| call.is_heard);
        }
    }

    /// One more moment at which the application may crash.
    fn may_crash(&mut self) {
        let now = Self { on_the_way: Vec::new(), ..self.clone() };
        self.on_the_way.push(now);
    }
}

impl World {
    fn facts(&self) -> MutexGuard<'_, Facts> {
        self.0.lock().unwrap()
    }

    /// Whether the document can be changed now, and whether anybody hears that it was.
    fn writes(&self) -> (bool, bool) {
        let facts = self.facts();
        match (facts.trouble, facts.is_undoing) {
            (Trouble::Write, false) | (Trouble::WriteStuck, true) => (false, true),
            (Trouble::WriteUnseen | Trouble::WriteStuck, false) => (true, false),
            _ => (true, true),
        }
    }

    fn save(&self, added: &AddedCapabilityRules) -> Result<(), MutationFailure<StorageFailure>> {
        let (is_written, is_seen) = self.writes();
        if !is_written {
            return Err(MutationFailure::definite(FULL));
        }
        let mut facts = self.facts();
        facts.rules.add(added).unwrap();
        facts.writes();
        facts.may_crash();
        if is_seen { Ok(()) } else { Err(unseen("rules")) }
    }

    fn undo(&self, added: &AddedCapabilityRules) -> Result<(), MutationFailure<StorageFailure>> {
        self.facts().is_undoing = true;
        let (is_written, _) = self.writes();
        let mut facts = self.facts();
        facts.is_undoing = false;
        if !is_written {
            return Err(MutationFailure::definite(FULL));
        }
        facts.rules.rollback_added(added);
        facts.may_crash();
        Ok(())
    }

    fn saved_at(&self) -> SavedAt {
        time(self.facts().now)
    }

    fn reply(&self, answer: Answer) -> Result<(), MutationFailure<DomainError>> {
        let mut facts = self.facts();
        if facts.trouble == Trouble::Ends {
            facts.end();
        }
        if facts.has_ended {
            return Err(MutationFailure::definite(DomainError::StaleFence));
        }
        let (trouble, at) = (facts.trouble, facts.asking.0);
        // An answer for once comes after what an earlier one wrote was taken back.
        let has_rule = facts.journal.get(&card(at)).is_some_and(|made| made.written.has_additions());
        let is_without_rule = answer == Answer::Once && !has_rule;
        let call = &mut facts.calls[at];
        if trouble == Trouble::Refused {
            return Err(MutationFailure::definite(DomainError::ReplyRefused));
        }
        let is_waiting = !call.is_over;
        if is_without_rule {
            (call.written, call.kept) = (None, None);
        }
        let is_unseen = matches!(trouble, Trouble::ReplyUnseen | Trouble::ReplyLost);
        if is_waiting && trouble != Trouble::ReplyLost {
            call.is_over = true;
            call.took = Some(answer);
            call.is_heard = !is_unseen;
        }
        // Which of two unseen answers arrived nobody can tell, and it is all the same to the user, who gave both.
        if answer != Answer::Deny && (is_waiting || is_unseen) {
            call.is_kept_open = true;
            call.kept = call.written;
        }
        facts.may_crash();
        if is_unseen {
            return Err(unseen("reply"));
        }
        if is_waiting { Ok(()) } else { Err(MutationFailure::definite(DomainError::UnknownRequest)) }
    }

    fn revise(&self) -> FenceRevisionOutcome {
        match self.facts().trouble {
            Trouble::FenceRefuses => FenceRevisionOutcome::Refused,
            Trouble::FenceUnseen => FenceRevisionOutcome::Unconfirmed,
            _ => FenceRevisionOutcome::Applied,
        }
    }

    fn fenced(outcome: FenceRevisionOutcome) -> Result<(), MutationFailure<FenceGrantFailure>> {
        match outcome {
            FenceRevisionOutcome::Applied => Ok(()),
            FenceRevisionOutcome::Refused => Err(MutationFailure::definite(FenceGrantFailure::Refused)),
            FenceRevisionOutcome::Unconfirmed => Err(unseen("fence")),
        }
    }
}

impl Ports for World {
    fn plan_policy(
        &self,
        scope: &ApprovalScope,
        _: &PermissionFingerprint,
    ) -> Result<PolicyWriteDelta, StorageFailure> {
        let kind = self.facts().kind;
        let rule = match kind {
            Kind::Commands => None,
            Kind::Folder => Some(folder_rule(&folder(), self.saved_at())),
            Kind::Tool => {
                {
                    let mut facts = self.facts();
                    let (at, is_listed) = (facts.asking.0, facts.is_tool_there);
                    facts.calls[at].is_blind |= !is_listed;
                }
                let change = ToolRuleChange::plan(self, place(), rule_of(ToolPolicyState::Enabled))?;
                return Ok(PolicyWriteDelta { tool_rules: change.into(), ..PolicyWriteDelta::default() });
            }
        };
        let command = || CapabilityGrant {
            action: SHELL_ACTION.to_owned(),
            resource: String::from("cargo check"),
            exact: true,
            saved_at: self.saved_at(),
        };
        let rules = [rule.unwrap_or_else(|| command().into())];
        let capability_rules = self.facts().rules.needs(&partitions_of(scope, None, None), &rules).unwrap();
        Ok(PolicyWriteDelta { capability_rules, ..PolicyWriteDelta::default() })
    }

    fn persist_policy(&self, delta: &PolicyWriteDelta) -> Result<(), MutationFailure<StorageFailure>> {
        if self.facts().kind != Kind::Tool {
            return self.save(&delta.capability_rules);
        }
        if delta.tool_rules.is_empty() {
            self.facts().writes();
        }
        delta.tool_rules.added().iter().try_for_each(|change| change.write(self))
    }

    fn rollback_persisted_policy(&self, delta: &PolicyWriteDelta) -> Result<(), MutationFailure<StorageFailure>> {
        if self.facts().kind != Kind::Tool {
            return self.undo(&delta.capability_rules);
        }
        self.facts().is_undoing = true;
        let undone = delta.tool_rules.take_back(self);
        self.facts().is_undoing = false;
        undone
    }

    fn reply_once(&self, _: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<DomainError>> {
        let answer = self.facts().asking.1;
        self.reply(answer)
    }

    fn reply_reject(&self, _: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<DomainError>> {
        self.reply(Answer::Deny)
    }

    fn look(&self) -> DecisionsOnDisk {
        let mut facts = self.facts();
        if facts.trouble == Trouble::JournalClosed {
            return DecisionsOnDisk { is_closed: true, ..DecisionsOnDisk::default() };
        }
        let read = std::mem::take(&mut facts.closed);
        facts.journal.extend(read.clone());
        DecisionsOnDisk { read, is_closed: false }
    }

    fn record_decision_state(&self, decisions: &UnconfirmedDecisions) -> Result<(), MutationFailure<StorageFailure>> {
        let mut facts = self.facts();
        let is_answered = facts.calls[facts.asking.0].took.is_some();
        if facts.trouble == Trouble::Journal || (facts.trouble == Trouble::JournalLater && is_answered) {
            return Err(MutationFailure::definite(FULL));
        }
        facts.journal.clone_from(decisions);
        facts.may_crash();
        if facts.trouble == Trouble::JournalUnseen { Err(unseen("journal")) } else { Ok(()) }
    }
}

impl ToolRules for World {
    fn rule(&self, place: &ToolRulePlace, _: &ToolPolicySelector) -> Result<KnownRule, StorageFailure> {
        let facts = self.facts();
        if facts.has_ended || place.account != facts.account() {
            return Err(StorageFailure::Other);
        }
        Ok(match &facts.tool {
            _ if !facts.is_tool_there => KnownRule::Unlisted,
            Some(rule) => KnownRule::Is(rule.clone()),
            None => KnownRule::Nothing,
        })
    }

    fn set(
        &self,
        place: &ToolRulePlace,
        _: &ToolPolicySelector,
        rule: Option<&ToolPolicyRecord>,
        is_answer: bool,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let (is_written, is_seen) = self.writes();
        let mut facts = self.facts();
        if !is_written || facts.has_ended || place.account != facts.account() {
            return Err(MutationFailure::definite(FULL));
        }
        facts.tool = rule.cloned();
        if is_answer {
            facts.writes();
        }
        facts.may_crash();
        if is_seen { Ok(()) } else { Err(unseen("tool")) }
    }
}

impl DirectoryApprovalPorts for World {
    fn restat(&self, _: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
        Ok(DirectoryStat { canonical_dir: folder(), device_id: 1, inode_id: 7, is_there: true })
    }

    fn grant_fence_directories(
        &self,
        directories: &[CanonicalDirectory],
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        assert_eq!(
            fence.engine_generation.get(),
            self.facts().generation,
            "nothing is opened for an engine that is gone"
        );
        let outcome = self.revise();
        let mut facts = self.facts();
        if facts.has_ended {
            return Err(unseen("fence"));
        }
        let OpenFencePlan::Revise(plan) = facts.held.plan_open(directories, |_| false, |_| true) else { return Ok(()) };
        if outcome != FenceRevisionOutcome::Refused {
            facts.is_open = !plan.minimal().is_empty();
        }
        facts.held.finish_open(plan, outcome);
        Self::fenced(outcome)
    }

    fn revoke_fence_directories(
        &self,
        directories: &[CanonicalDirectory],
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        let outcome = self.revise();
        let mut facts = self.facts();
        if facts.has_ended || fence.engine_generation.get() != facts.generation {
            return Ok(());
        }
        let CloseFencePlan::Revise(plan) = facts.held.plan_close(directories, |_| true) else { return Ok(()) };
        if outcome != FenceRevisionOutcome::Refused {
            facts.is_open = !plan.minimal().is_empty();
        }
        facts.held.finish_close(plan, outcome);
        Self::fenced(outcome)
    }
}

fn time(nth: i64) -> SavedAt {
    SavedAt::from_utc(UtcTimestamp::from_epoch_millis(1_700_000_000_000 + nth))
}

fn folder() -> CanonicalDirectory {
    dir("/outside/shared")
}

fn place() -> ToolRulePlace {
    let account = AccountPartition::Anonymous;
    ToolRulePlace { account, directory: Some(dir("/work/repo")), is_everywhere: false }
}

fn rule_of(state: ToolPolicyState) -> ToolPolicyRecord {
    let about = ToolPolicySelector::Tool { canonical: String::from("mcp:notes:read") };
    ToolPolicyRecord::new(about, state, Some(format!("sha256:{}", "ab".repeat(32)))).unwrap()
}

fn card(at: usize) -> ApprovalRequestId {
    request(["per_1", "per_2"][at])
}

/// The call that asks for `card(at)`.
fn part(at: usize) -> PartId {
    PartId::new(format!("tool:call_{at}")).unwrap()
}

fn of_generation(generation: u64) -> EpochFence {
    EpochFence { engine_generation: EngineGeneration::new(generation), ..fence(1) }
}

impl Facts {
    /// Whose rules the engine keeps.
    fn account(&self) -> AccountPartition {
        let other = AccountId::new("usr_2").unwrap();
        account_partition(self.is_another_account.then_some(&other))
    }
}

/// One moment: what the service knows, and what is.
struct Moment {
    service: PermissionsService,
    world: World,
}

impl Clone for Moment {
    fn clone(&self) -> Self {
        let world = World(Mutex::new(self.world.facts().clone()));
        Self { service: self.service.clone(), world }
    }
}

impl Moment {
    /// Both cards are shown. `is_known`: the user had made up their mind about it before.
    fn new(kind: Kind, is_known: bool) -> Self {
        let facts = Facts {
            kind,
            trouble: Trouble::Nothing,
            is_undoing: false,
            asking: (0, Answer::Deny),
            now: 1,
            rules: CapabilityRulesDocument::default(),
            tool: None,
            is_tool_there: true,
            journal: UnconfirmedDecisions::new(),
            closed: UnconfirmedDecisions::new(),
            held: OpenedDirectories::default(),
            is_open: false,
            generation: 1,
            has_ended: false,
            is_another_account: false,
            is_next_run: false,
            calls: [Call::default(), Call::default()],
            by_hand: None,
            on_the_way: Vec::new(),
        };
        let service = PermissionsService::new(of_generation(1));
        let mut moment = Self { service, world: World(Mutex::new(facts)) };
        if is_known {
            let ports: &dyn Ports = &moment.world;
            match kind {
                Kind::Tool => moment.world.facts().tool = Some(rule_of(ToolPolicyState::Ask)),
                Kind::Commands | Kind::Folder => {
                    ports.persist_policy(&ports.plan_policy(&project(), &fingerprint(1)).unwrap()).unwrap();
                }
            }
            moment.world.facts().calls = [Call::default(), Call::default()];
        }
        for at in [0, 1] {
            let asked = Command::Asked {
                request: card(at),
                fingerprint: moment.shown(),
                fence: of_generation(1),
                kind: if kind == Kind::Folder { RequestKind::DirectoryWrite } else { RequestKind::Generic },
            };
            moment.service.handle(asked, &moment.world, &clock()).unwrap();
        }
        moment
    }

    fn write(&self) -> ApprovalFacts {
        write_facts(target("/outside/shared", "/outside/shared", 1, 7))
    }

    fn shown(&self) -> PermissionFingerprint {
        let is_folder = self.world.facts().kind == Kind::Folder;
        if is_folder { canonical_permission_fingerprint(&self.write()) } else { fingerprint(1) }
    }

    /// As the desk does it: nobody waits for an answer once the engine that asked is gone, and that may be so before it is
    /// decided or by the time that came to nothing.
    fn press(&mut self, at: usize, answer: Answer, trouble: Trouble) -> Result<(), DomainError> {
        self.is_awaited(at)?;
        let decided = self.decides(at, answer, trouble);
        if decided.is_err() {
            self.is_awaited(at)?;
        }
        decided
    }

    fn is_awaited(&mut self, at: usize) -> Result<(), DomainError> {
        if !self.world.facts().has_ended {
            return Ok(());
        }
        Err(self.service.ends_with_its_engine(&card(at)))
    }

    fn decides(&mut self, at: usize, answer: Answer, trouble: Trouble) -> Result<(), DomainError> {
        let (request, clock): (_, ManualClock) = (card(at), clock());
        let generation = {
            let mut facts = self.world.facts();
            (facts.trouble, facts.asking) = (trouble, (at, answer));
            facts.generation
        };
        let fence = of_generation(generation);
        let scope = match answer {
            Answer::Once => Some(ApprovalScope::Once),
            Answer::Always => Some(project()),
            Answer::Deny => None,
        };
        // A second window may still show a card that is gone.
        let is_shown = self.service.snapshot().pending.contains_key(&request);
        // The desk asks this before it decides.
        let repeated = self.service.repeats(&request, scope.as_ref())?;
        // Any id that nothing knows.
        let known = format!("{:?}{:?}", self.service, self.world.facts().journal);
        let fresh = (1..).map(|nth| format!("dec_{nth}")).find(|id| !known.contains(id)).unwrap();
        let id = repeated.unwrap_or_else(|| DecisionId::new(fresh).unwrap());
        let is_folder = self.world.facts().kind == Kind::Folder;
        let decided = match &scope {
            None => {
                let folders: &dyn DirectoryApprovalPorts = &self.world;
                self.service.reject(&request, &id, &fence, &self.world, Some(folders))
            }
            Some(scope) => {
                let receipt = if is_folder {
                    let facts = self.write();
                    let decision = DirectoryWriteDecision {
                        request: &request,
                        decision: &id,
                        facts: &facts,
                        scope,
                        fence: &fence,
                    };
                    let protected = ProtectedRoots::default();
                    self.service.decide_directory_write(&decision, &protected, &self.world, &self.world, &clock)
                } else {
                    self.service.decide(&request, &id, &fingerprint(1), scope, &fence, &self.world, &clock)
                };
                receipt.map(drop)
            }
        };
        self.service.is_asked_by(&request, &SessionId::new("ses_1").unwrap(), Some(&part(at)));
        // A narrower answer counts as far as it came with taking back what an earlier one left.
        let left = self.service.snapshot().changes.get(&request);
        let has_no_rule = left.is_none_or(|left| !left.record.written.has_additions());
        let mut facts = self.world.facts();
        facts.trouble = Trouble::Nothing;
        let is_closed = answer == Answer::Deny && left.is_none_or(|left| left.opened.is_none());
        let is_taken = is_shown && decided != Err(DomainError::DecisionPendingReconciliation);
        if is_taken && has_no_rule && answer != Answer::Always {
            let call = &mut facts.calls[at];
            (call.written, call.kept) = (None, None);
            call.is_kept_open &= !is_closed;
        }
        decided
    }

    /// Forgets what can make no difference any more, so that the same moment is known again.
    fn settles(&mut self) {
        self.service.snapshot.receipts.clear();
        let mut facts = self.world.facts();
        facts.asking = (0, Answer::Deny);
        let known = format!("{:?}{:?}{:?}", facts.rules, facts.journal, self.service.snapshot.changes);
        facts.now = (1..).find(|nth| !known.contains(time(*nth).as_str())).unwrap();
    }

    fn does(&mut self, act: Act) {
        match act {
            Act::Press(at, answer, trouble) => drop(self.press(at, answer, trouble)),
            Act::TimeOut(at) => {
                self.world.facts().calls[at].is_over = true;
                self.service.withdraw(&card(at), None);
            }
            Act::Word(at) => {
                let took = {
                    let call = &mut self.world.facts().calls[at];
                    (call.is_over, call.is_heard) = (true, true);
                    call.took
                };
                self.service.withdraw(&card(at), Some(matches!(took, Some(Answer::Once | Answer::Always))));
                assert!(!self.service.is_in_doubt(&card(at)), "{took:?}: the engine said it");
            }
            Act::Stop(at) => self.world.facts().calls[at].is_over = true,
            Act::Ran(at) => {
                if self.world.facts().calls[at].is_carried_out() {
                    self.service.carried_out(|_, call| *call == part(at));
                }
                let change = self.service.snapshot().changes.get(&card(at));
                self.world.facts().calls[at].is_heard |= change.is_some_and(|change| change.record.is_carried_out);
            }
            Act::Settle(trouble) => {
                self.world.facts().trouble = trouble;
                self.service.settle_ended(&self.world, &self.world);
                self.world.facts().trouble = Trouble::Nothing;
            }
            Act::ByHand(state) => {
                let mut facts = self.world.facts();
                facts.by_hand = Some((false, state.map(rule_of)));
                for call in &mut facts.calls {
                    call.written = call.written.map(|_| false);
                    call.kept = call.kept.map(|_| false);
                }
                match facts.kind {
                    Kind::Tool => facts.tool = state.map(rule_of),
                    Kind::Commands | Kind::Folder => {
                        facts.rules.clear(&partitions_of(&project(), None, None));
                    }
                }
            }
            Act::Runs(is_there) => self.world.facts().is_tool_there = is_there,
            Act::EngineEnds => self.world.facts().end(),
            Act::NextStarts(trouble) => {
                let next = {
                    let mut facts = self.world.facts();
                    facts.end();
                    of_generation(facts.generation + 1)
                };
                self.service.engine_starts(&next);
                self.does(Act::Settle(trouble));
            }
            Act::Restarts(trouble) => {
                {
                    let mut facts = self.world.facts();
                    facts.end();
                    // Nothing of it was read by the next run.
                    let written = std::mem::take(&mut facts.journal);
                    facts.closed.extend(written);
                    let Facts { calls, closed, .. } = &mut *facts;
                    for (at, call) in calls.iter_mut().enumerate() {
                        // Of an answer that is still on record nobody knows any more whether the engine took it, unless its
                        // call was carried out: the user is asked again rather than never.
                        let left = closed.get(&card(at));
                        call.took = call.took.filter(|_| left.is_none_or(|left| left.is_carried_out));
                        call.is_kept_open = false;
                    }
                    (facts.is_next_run, facts.trouble) = (true, trouble);
                }
                self.service = PermissionsService::resume(self.service.fence().clone(), &self.world);
                self.does(Act::Settle(trouble));
                self.world.facts().has_ended = false;
            }
            Act::EngineGone | Act::AccountChanges | Act::Clear => {
                let next = {
                    let mut facts = self.world.facts();
                    facts.end();
                    facts.is_another_account ^= matches!(act, Act::AccountChanges);
                    (facts.has_ended, facts.generation) = (false, facts.generation + 1);
                    of_generation(facts.generation)
                };
                if matches!(act, Act::Clear) {
                    let mut facts = self.world.facts();
                    (facts.rules, facts.tool) = (CapabilityRulesDocument::default(), None);
                    (facts.journal, facts.closed) = Default::default();
                    facts.by_hand = None;
                    facts.calls = [(); 2].map(|()| Call { is_over: true, ..Call::default() });
                    drop(facts);
                    self.service = PermissionsService::new(next);
                } else {
                    self.service.handle(Command::FenceAdvanced(next), &self.world, &clock()).unwrap();
                }
            }
        }
    }

    /// The rule that is in force.
    fn in_force(&self) -> (bool, Option<ToolPolicyRecord>) {
        let facts = self.world.facts();
        (!facts.rules.grants_in(&partitions_of(&project(), None, None)).is_empty(), facts.tool.clone())
    }

    /// The rule and the folder that ought to be once nobody waits any more: what was there or what the user made of it
    /// in the settings, unless the engine took an answer for good after that.
    fn ought(
        &self,
        before: &(bool, Option<ToolPolicyRecord>),
        is_cleared: bool,
    ) -> ((bool, Option<ToolPolicyRecord>), bool) {
        let facts = self.world.facts();
        let is_allowed = facts.calls.iter().any(|call| call.is_carried_out() && call.kept == Some(true));
        let rule = match (facts.kind, &facts.by_hand) {
            (Kind::Tool, _) if is_allowed => (false, Some(rule_of(ToolPolicyState::Enabled))),
            (Kind::Commands | Kind::Folder, _) if is_allowed => (true, None),
            (_, Some(made)) => made.clone(),
            _ if is_cleared => (false, None),
            _ => before.clone(),
        };
        // A folder is open for as long as the engine it was opened for.
        let is_open = facts.kind == Kind::Folder
            && facts.generation == 1
            && !facts.has_ended
            && facts.calls.iter().any(|call| call.is_carried_out() && call.is_kept_open);
        (rule, is_open)
    }

    /// Everybody stops waiting, an engine of the account runs, and nothing goes wrong any more. The engine says at last
    /// what it took (`is_told`), or it goes without a word.
    fn rests(&mut self, is_told: bool) {
        self.does(Act::Runs(true));
        for at in [0, 1] {
            self.does(Act::TimeOut(at));
            if is_told {
                self.does(Act::Word(at));
            }
        }
        let (is_another_account, has_ended) = {
            let facts = self.world.facts();
            // What an earlier run only answered is kept for the engine it was answered to.
            (facts.is_another_account, !is_told || facts.has_ended || facts.is_next_run)
        };
        if is_another_account {
            self.does(Act::AccountChanges);
        } else if has_ended {
            self.does(Act::EngineGone);
        }
        self.does(Act::Settle(Trouble::Nothing));
    }

    fn mark(&self) -> u64 {
        struct Hashed(DefaultHasher);
        impl std::fmt::Write for Hashed {
            fn write_str(&mut self, text: &str) -> std::fmt::Result {
                self.0.write(text.as_bytes());
                Ok(())
            }
        }
        let mut hashed = Hashed(DefaultHasher::new());
        std::fmt::write(&mut hashed, format_args!("{:?}{:?}", self.service, *self.world.facts())).unwrap();
        hashed.0.finish()
    }
}

fn acts(kind: Kind) -> Vec<Act> {
    use Trouble::*;
    let fence: &[Trouble] = if kind == Kind::Folder { &[FenceRefuses, FenceUnseen] } else { &[] };
    let mut acts = vec![Act::ByHand(None), Act::EngineEnds, Act::EngineGone, Act::Clear];
    acts.push(Act::AccountChanges);
    acts.extend([Nothing, WriteStuck, Journal, JournalClosed].map(Act::Restarts));
    if kind == Kind::Tool {
        acts.extend([Act::ByHand(Some(ToolPolicyState::Disabled)), Act::Runs(false), Act::Runs(true)]);
    }
    acts.extend([Nothing, WriteStuck].map(Act::NextStarts));
    acts.extend([Nothing, WriteStuck].iter().chain(fence).map(|trouble| Act::Settle(*trouble)));
    for at in [0, 1] {
        acts.extend([Act::TimeOut(at), Act::Word(at), Act::Stop(at), Act::Ran(at)]);
        for (answer, troubles) in [
            (Answer::Once, &[WriteStuck, Refused, ReplyUnseen, ReplyLost, Ends][..]),
            (Answer::Always, &[Write, WriteUnseen, WriteStuck, Refused, ReplyUnseen, ReplyLost, Ends]),
            (Answer::Deny, &[WriteStuck, Refused, ReplyUnseen, ReplyLost, Ends]),
        ] {
            let troubles = [Nothing, Journal, JournalUnseen, JournalLater].iter().chain(troubles).chain(fence);
            acts.extend(troubles.map(|trouble| Act::Press(at, answer, *trouble)));
        }
    }
    acts
}

fn walk(kind: Kind, is_known: bool) {
    let start = Moment::new(kind, is_known);
    let before = start.in_force();
    let acts = acts(kind);
    let (mut seen, mut crashed) = (HashSet::from([start.mark()]), HashSet::new());
    let mut from = vec![(start, Vec::new())];
    for step in 1..=ACTS {
        let mut next = Vec::new();
        for (moment, way) in &from {
            for act in &acts {
                // The cards are alike until one of them is touched.
                if act.is_on(1) && !way.iter().any(|act: &Act| act.is_on(0)) {
                    continue;
                }
                let mut then = moment.clone();
                then.does(*act);
                let mut way: Vec<Act> = way.clone();
                way.push(*act);
                for facts in then.on_the_way() {
                    if crashed.insert(facts.mark()) {
                        facts.goes_on_in_the_next_run(&before, &way);
                    }
                }
                then.settles();
                if !seen.insert(then.mark()) {
                    continue;
                }
                then.holds(&before, &way);
                if step < ACTS {
                    next.push((then, way));
                }
            }
        }
        from = next;
    }
}

impl Moment {
    /// Whether what is in force is what ought to be. While nobody knows what the engine made of the last change of its
    /// fence, less may be open than is held: the next change says it again.
    fn is_as_it_ought(&self, before: &(bool, Option<ToolPolicyRecord>), is_cleared: bool) -> bool {
        let (rule, ought_open) = self.ought(before, is_cleared);
        let mut facts = self.world.facts().clone();
        let is_known = facts.held.plan_close(&[], |_| true) == CloseFencePlan::AlreadyClosed;
        // The user had been asked about a tool whose rule nobody listed as an answer wrote over it: so they are again.
        let asks_again = facts.calls.iter().any(|call| call.is_blind && !call.is_carried_out())
            && self.in_force() == (false, Some(rule_of(ToolPolicyState::Ask)));
        (self.in_force() == rule || asks_again) && (facts.is_open == ought_open || (ought_open && !is_known))
    }

    /// What the last act left at each moment at which the application might have crashed meanwhile.
    fn on_the_way(&self) -> Vec<Self> {
        let moments = std::mem::take(&mut self.world.facts().on_the_way);
        let of = |facts| Self {
            service: PermissionsService::new(self.service.fence().clone()),
            world: World(Mutex::new(facts)),
        };
        moments.into_iter().map(of).collect()
    }

    /// The application crashes now: the next run, which has only what is on the disk, comes to what ought to be.
    fn goes_on_in_the_next_run(&self, before: &(bool, Option<ToolPolicyRecord>), way: &[Act]) {
        let is_cleared = way.iter().any(|act| matches!(act, Act::Clear));
        let mut next = self.clone();
        next.does(Act::Restarts(Trouble::Nothing));
        next.rests(false);
        let (was, is) = (self.world.facts(), next.world.facts().clone());
        assert!(next.is_as_it_ought(before, is_cleared), "crashed in {way:?}\n{was:?}\n{is:?}");
        let left = next.service.snapshot();
        assert!(
            left.changes.is_empty() && is.journal.is_empty() && is.closed.is_empty(),
            "crashed in {way:?}\n{was:?}\n{left:?}"
        );
    }

    fn holds(&self, before: &(bool, Option<ToolPolicyRecord>), way: &[Act]) {
        let is_cleared = way.iter().any(|act| matches!(act, Act::Clear));
        self.goes_on_in_the_next_run(before, way);
        // The disk says what is known here, unless it is known not to.
        let known = self.service.snapshot().changes.iter();
        let known: UnconfirmedDecisions = known.map(|(card, change)| (card.clone(), change.record.clone())).collect();
        let is_behind = self.service.snapshot().is_disk_behind;
        assert!(is_behind || self.world.facts().journal == known, "{way:?}\n{:?}", self.service.snapshot());
        // Nothing is in force that is neither the word of the user nor on record to be settled.
        let facts = self.world.facts().clone();
        let is_recorded = self.service.snapshot().changes.values().any(PressChange::has_something)
            || facts.closed.values().any(|left| left.written.has_additions());
        let is_right = is_recorded || self.is_as_it_ought(before, is_cleared);
        assert!(is_right, "{way:?}\n{:?}\n{facts:?}", self.service.snapshot());
        // The rule of a tool is taken back by the next engine itself, once that has the tool.
        let starts = matches!(way.last(), Some(Act::NextStarts(Trouble::Nothing) | Act::Restarts(Trouble::Nothing)));
        assert!(!(starts && facts.kind != Kind::Tool && is_recorded), "{way:?}\n{:?}", self.service.snapshot());
        // A card is gone only when nothing is left to take back, except with its engine.
        let is_engine_gone = facts.has_ended || facts.generation > 1 || facts.is_next_run;
        for (request, change) in &self.service.snapshot().changes {
            let is_shown = self.service.snapshot().pending.contains_key(request);
            assert!(is_shown || change.sent.is_some() || is_engine_gone, "{way:?}");
        }
        // At rest everything is as it ought to be, and nothing is on record.
        for is_told in [true, false] {
            let mut later = self.clone();
            later.rests(is_told);
            let is_right = later.is_as_it_ought(before, is_cleared);
            assert!(is_right, "{way:?}, told: {is_told}\n{facts:?}\n{:?}", later.world.facts());
            let left = later.service.snapshot();
            assert!(left.changes.is_empty() && left.pending.is_empty(), "{way:?}, told: {is_told}\n{left:?}");
            assert_eq!(later.world.facts().journal, UnconfirmedDecisions::new(), "{way:?}, told: {is_told}");
        }
        // Every card that is shown can be refused, unless an answer is on its way: then that can be given again.
        let mut user = self.clone();
        user.does(Act::Runs(true));
        for at in [0, 1] {
            let is_shown = |user: &Self| user.service.snapshot().pending.contains_key(&card(at));
            let change = user.service.snapshot().changes.get(&card(at)).filter(|change| change.is_awaited);
            let answer = match change.and_then(|change| change.record.decision.allows.as_ref()) {
                None => Answer::Deny,
                Some(ApprovalScope::Once) => Answer::Once,
                Some(_) => Answer::Always,
            };
            if is_shown(self) {
                user.press(at, answer, Trouble::Nothing).ok();
            }
            assert!(!is_shown(&user), "{way:?}\n{:?}", user.service.snapshot());
        }
    }
}

/// How many acts follow each other. Five hold as well, and take a minute.
const ACTS: usize = 3;

#[test]
fn whatever_the_order_only_what_the_user_allowed_and_the_engine_took_is_in_force() {
    std::thread::scope(|threads| {
        for kind in [Kind::Commands, Kind::Tool, Kind::Folder] {
            for is_known in [false, true] {
                threads.spawn(move || walk(kind, is_known));
            }
        }
    });
}

/// What was asked is over once an engine starts in the place of the one that asked, for whichever account. It is not for
/// one that starts late for an account that has gone, while the next one has its engine.
#[test]
fn only_an_engine_that_comes_after_the_one_that_asked_ends_what_was_asked() {
    for (account, generation, is_over) in [(1, 1, false), (1, 2, true), (2, 2, true), (0, 2, false)] {
        let mut moment = Moment::new(Kind::Commands, false);
        let next = EpochFence { account_epoch: AccountEpoch::new(account), ..of_generation(generation) };
        moment.service.engine_starts(&next);
        assert_eq!(moment.service.snapshot().pending.is_empty(), is_over, "{account}, {generation}");
    }
}

/// The next engine keeps the rules of another account: what an answer of the one before left cannot be undone there.
/// It stays on record until an engine of its own account runs, in whichever run of the application.
#[test]
fn the_rule_of_a_tool_is_taken_back_by_the_next_engine_of_its_account() {
    for is_next_run in [false, true] {
        let mut moment = Moment::new(Kind::Tool, true);
        moment.press(0, Answer::Always, Trouble::ReplyLost).unwrap_err();
        for (is_another, left) in [(true, ToolPolicyState::Enabled), (false, ToolPolicyState::Ask)] {
            moment.does(Act::AccountChanges);
            if is_next_run {
                moment.does(Act::Restarts(Trouble::Nothing));
            }
            moment.does(Act::Settle(Trouble::Nothing));
            assert_eq!(moment.in_force().1, Some(rule_of(left)), "{is_another}, {is_next_run}");
            assert_eq!(moment.service.snapshot().has_leftovers(), is_another, "{is_next_run}");
            assert_eq!(moment.world.facts().journal.is_empty(), !is_another, "{is_next_run}");
        }
    }
}
