//! The approval desk: what stands between the engine's approval requests and the permissions
//! domain.
//!
//! The desk owns the facts of every request the user is shown. A persistent decision is written to
//! the capability rules document first; only then does the permissions domain send the single
//! `once` reply (design §4.3). A directory write is decided only through the identity re-check.
//!
//! Two more things wait for the user here. The [`EgressDesk`] holds the connections of the engines'
//! egress proxies until the user allows their destination, and remembers the sites that are allowed
//! for good. [`ComputerUse`] holds what the user allowed the computer-use driver, in memory only.
//!
//! What a chat may do without asking is its tier, which the engine goes by before it asks at all (EP-08).
//! So every request that reaches the desk is the user's to answer.
//!
//! The engine-control need belongs to the session domain and the approval-reply need to the
//! permissions domain; both are re-exported here for their callers.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use codepuppy_contracts::entities::{
    AccountEpoch, AccountId, ApprovalReceipt, ApprovalRequestId, ApprovalScope, CanonicalDirectory, DecisionId,
    EngineGeneration, PartId, PermissionFingerprint, ProjectId, RiskClassification, SessionId, WorkspaceId,
};
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{EpochFence, LeaseId, MutationFailure};
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_engine::sidecar_wire::{
    WorkspaceWriteProbe, WorkspaceWriteProbeReply, WriteApprovalKind, WriteProbeOutcome, WriteScopeOutcome,
    WriteScopeReply, WriteScopeRequest, WriteScopeResult, WriteScopeTarget,
};
use codepuppy_permissions::directory_fence::{DirectoryApprovalPorts, DirectoryWriteDecision, ProtectedRoots};
use codepuppy_permissions::egress_cua::{
    ComputerUseError, ComputerUseGrants, EgressDestination, InteractiveConfirmation, ScreenSignal,
};
use codepuppy_permissions::egress_documents::{
    EgressDialResult, EgressGrantRecord, EgressPassBasis, EgressSite, EgressSitesDocument,
};
use codepuppy_permissions::egress_held::{EgressProxyIdentity, EgressState, HeldGateVerdict, Vouched};
use codepuppy_permissions::egress_notice::EgressNotice;
use codepuppy_permissions::fingerprint::{ApprovalAction, ApprovalFacts, canonical_permission_fingerprint};
use codepuppy_permissions::free_writes::{WriteProbeVerdict, WriteScopeVerdict};
use codepuppy_permissions::network_activity::RunningWork;
use codepuppy_permissions::partitions::{PersistRulesFailure, partitions_of};
use codepuppy_permissions::press::Needed;
use codepuppy_permissions::rules::SavedAt;
use codepuppy_permissions::tool_policy::{ToolRuleChange, ToolRulePlace, ToolRules};
use codepuppy_permissions::{
    Command as PermissionsCommand, DecisionState, DomainError as PermissionsError, PermissionsService,
    PersistPolicyFailure, PolicyWriteDelta, RememberBasis, RememberPlan, RequestKind, remember_plan,
};
use codepuppy_platform::package_managers::{Destination, may_write};
use codepuppy_platform::planned_path;
use codepuppy_platform::proxy::{
    DialFailure, EgressDecision, EgressDecisionPort, EgressDenyReason, EgressDialer, EgressHost, EgressProxyHost,
    EgressRequestContext, EgressServerLimits, EgressTarget, FarEnd, LoopbackEgressServer, ProxyFence,
};
use codepuppy_storage::{ApprovalDecisionJournalStore, PersistedDecisionRecord, PolicyJsonStores};

pub use codepuppy_permissions::egress_held::{HELD_CONNECTION_MILLIS, HeldConnection};
pub use codepuppy_permissions::free_writes::WriteFence;
pub use codepuppy_permissions::{ApprovalChoice, ApprovalReplyPort, can_remember};
pub use codepuppy_session::{ControlFailure, EngineControl, EngineControlPort, controls_of};

use crate::composition::egress::{EgressListener, KnownDestinations, NotListening};

pub(crate) mod sites;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Who waits for the answer to a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalAsker {
    /// The engine, for a tool call.
    Engine,
    /// A connection the egress proxy holds. It belongs to no chat, so every chat a window shows has
    /// its card and the first answer decides it.
    Egress,
}

/// Where an approval request came from: the open workspace whose call asked. "Always" is remembered
/// for this project, whichever window's chat answers the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalOrigin {
    pub project: ProjectId,
    pub workspace: WorkspaceId,
    pub directory: CanonicalDirectory,
    /// What the engine calls the project, looked up before the desk had the request; `None` where it has none
    /// of its own.
    pub engines: Option<ProjectId>,
}

/// One approval request the engine asked for, with the facts the card shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingApproval {
    pub request: ApprovalRequestId,
    pub session: SessionId,
    pub facts: ApprovalFacts,
    pub title: String,
    pub fingerprint: PermissionFingerprint,
    /// The identity the request was asked under.
    pub fence: EpochFence,
    /// The workspace the request came from; `None` when nothing names a single one.
    pub origin: Option<ApprovalOrigin>,
    /// The call that waits for the answer, by its part of the chat; `None` when nothing names one.
    pub call: Option<PartId>,
    /// Where what it installs goes. Allowing it opens these folders for this one command.
    pub installs: Vec<Destination>,
    pub asker: ApprovalAsker,
    /// What the request itself carries (`save` and `metadata.policy`) so "always" remembers only what it names.
    pub remember: Option<RememberBasis>,
    /// The risk declared by the engine extension in `metadata.codepuppyRisk`; `None` when absent.
    pub declared_risk: Option<RiskClassification>,
    /// True for an egress card while no chat runs tools in the engine (SPEC-tool-network-egress AC-14).
    pub egress_idle: bool,
    /// The user allowed this very call for good, in the project it came from.
    pub remembered: bool,
}

impl PendingApproval {
    /// What a card drawn for this request decides.
    pub fn presented(&self) -> PresentedApproval {
        PresentedApproval {
            request: self.request.clone(),
            fingerprint: self.fingerprint,
            fence: self.fence.clone(),
            directory_write: self.facts.target_identity.is_some(),
            origin: self.origin.clone(),
            always: ApprovalChoice::always_for(&self.facts.action),
        }
    }
}

/// The approval card a window drew. Its buttons decide exactly this request, with the facts and the
/// identity it was drawn with: a press on a card another window already answered never reaches the
/// request that replaced it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentedApproval {
    pub request: ApprovalRequestId,
    pub fingerprint: PermissionFingerprint,
    pub fence: EpochFence,
    pub directory_write: bool,
    pub origin: Option<ApprovalOrigin>,
    /// What "always" is on it where that belongs to no project.
    pub always: Option<ApprovalChoice>,
}

/// The policy partition a remembered decision is saved in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecisionContext {
    pub account: Option<AccountId>,
}

/// Where a decision reads and writes: the policy documents, the rules of the tools, the engine's replies, the
/// directory-write re-check with its fence, and the locations no directory approval may reach.
pub struct DecisionStores<'a> {
    pub policy: &'a PolicyJsonStores,
    /// `None` for a host without engines.
    pub tools: Option<&'a dyn ToolRules>,
    pub replies: Option<&'a Arc<dyn ApprovalReplyPort>>,
    pub directory: &'a dyn DirectoryApprovalPorts,
    pub protected: &'a ProtectedRoots,
}

/// Approval requests waiting for the user and the permissions domain that decides them.
pub struct ApprovalDesk {
    service: PermissionsService,
    pending: Vec<PendingApproval>,
    /// Cards that went before anybody knew whether the engine took the answer.
    gone: Vec<PendingApproval>,
    journal: Option<ApprovalDecisionJournalStore>,
    /// What holds the connections of the egress proxies, once it serves this host.
    egress: Option<Arc<EgressDesk>>,
    computer_use: ComputerUse,
}

/// Why a decision did not settle.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ApprovalError {
    #[error("no approval request has this id")]
    Unknown,
    #[error("a decision id could not be minted")]
    NoDecisionId,
    #[error("the call is not allowed for good any more")]
    RuleGone,
    #[error(transparent)]
    Permissions(#[from] PermissionsError),
    #[error(transparent)]
    ComputerUse(#[from] ComputerUseError),
}

impl ApprovalDesk {
    /// A desk under `fence`. The journal's unresolved decisions are read once here.
    pub fn new(fence: EpochFence, journal: Option<ApprovalDecisionJournalStore>) -> Self {
        if let Some(journal) = &journal {
            journal.open();
        }
        Self {
            computer_use: ComputerUse::new(fence.clone()),
            service: PermissionsService::new(fence),
            pending: Vec::new(),
            gone: Vec::new(),
            journal,
            egress: None,
        }
    }

    /// The connections `egress` holds are asked about here from now on.
    pub fn serve_egress(&mut self, egress: Arc<EgressDesk>) {
        self.egress = Some(egress);
    }

    /// What the user allowed the computer-use driver. The handle never waits for a decision.
    pub const fn computer_use(&self) -> &ComputerUse {
        &self.computer_use
    }

    pub const fn service(&self) -> &PermissionsService {
        &self.service
    }

    pub fn pending(&self) -> &[PendingApproval] {
        &self.pending
    }

    /// The unresolved decision journaled for `request`, from this run or an earlier one.
    pub fn journaled(&self, request: &ApprovalRequestId) -> Option<PersistedDecisionRecord> {
        self.journal.as_ref()?.unresolved(request)
    }

    /// The pending request `request`.
    pub fn get(&self, request: &ApprovalRequestId) -> Option<&PendingApproval> {
        self.pending.iter().find(|pending| &pending.request == request)
    }

    /// Shows a request. A request whose facts name a directory target can only be decided through
    /// the directory-write path, which re-checks the target's identity.
    pub fn ask(
        &mut self,
        request: ApprovalRequestId,
        session: SessionId,
        facts: ApprovalFacts,
        title: String,
        fence: EpochFence,
        clock: &dyn ClockPort,
    ) -> Result<(), ApprovalError> {
        let fingerprint = canonical_permission_fingerprint(&facts);
        let kind = if facts.target_identity.is_some() { RequestKind::DirectoryWrite } else { RequestKind::Generic };
        let asked = PermissionsCommand::Asked { request: request.clone(), fingerprint, fence: fence.clone(), kind };
        self.service.handle(asked, &DeskPorts::default(), clock)?;
        self.pending.retain(|pending| pending.request != request);
        self.pending.push(PendingApproval {
            request,
            session,
            facts,
            title,
            fingerprint,
            fence,
            origin: None,
            call: None,
            installs: Vec::new(),
            asker: ApprovalAsker::Engine,
            remember: None,
            declared_risk: None,
            egress_idle: false,
            remembered: false,
        });
        Ok(())
    }

    /// Brings the cards of the held connections up to date: one in every chat of `shown` for each that
    /// waits, none for one that no longer does. Returns whether any card came or went.
    pub fn follow_held(&mut self, shown: &BTreeSet<SessionId>, fence: &EpochFence, clock: &dyn ClockPort) -> bool {
        let Some(egress) = &self.egress else { return false };
        let held = egress.held_for(!shown.is_empty());
        let card = |pending: &PendingApproval| pending.asker == ApprovalAsker::Egress;
        let cards = |pending: &[PendingApproval]| -> Vec<(ApprovalRequestId, SessionId, bool)> {
            let cards = pending.iter().filter(|pending| card(pending));
            cards.map(|pending| (pending.request.clone(), pending.session.clone(), pending.egress_idle)).collect()
        };
        let before = cards(&self.pending);
        for (request, _, _) in &before {
            if !held.iter().any(|connection| &connection.request == request) {
                self.service.withdraw(request, None);
            }
        }
        self.pending.retain(|pending| !card(pending) || shown.contains(&pending.session));
        self.drop_ended();
        for connection in held {
            let Ok(facts) = connection.facts() else { continue };
            let fingerprint = canonical_permission_fingerprint(&facts);
            if !self.service.snapshot().pending.contains_key(&connection.request) {
                let (request, kind) = (connection.request.clone(), RequestKind::Generic);
                let asked = PermissionsCommand::Asked { request, fingerprint, fence: fence.clone(), kind };
                if self.service.handle(asked, &DeskPorts::default(), clock).is_err() {
                    continue;
                }
            }
            for session in shown {
                if let Some(existing) =
                    self.pending.iter_mut().find(|card| card.request == connection.request && &card.session == session)
                {
                    existing.egress_idle = connection.idle;
                    continue;
                }
                self.pending.push(PendingApproval {
                    request: connection.request.clone(),
                    session: session.clone(),
                    title: connection.title(),
                    facts: facts.clone(),
                    fingerprint,
                    fence: fence.clone(),
                    origin: None,
                    call: None,
                    installs: Vec::new(),
                    asker: ApprovalAsker::Egress,
                    remember: None,
                    declared_risk: None,
                    egress_idle: connection.idle,
                    remembered: false,
                });
            }
        }
        cards(&self.pending) != before
    }

    /// The requests the user answered before, and how: computer use in a chat it was allowed for the
    /// session in, or a call that was allowed for good. They are answered without asking again.
    pub fn answered_before(&self, clock: &dyn ClockPort) -> impl Iterator<Item = (PresentedApproval, ApprovalChoice)> {
        let waiting = self.pending.iter().filter(|pending| !self.service.is_over(&pending.request));
        waiting.filter_map(|pending| {
            let choice = match pending.facts.action {
                _ if pending.remembered => ApprovalChoice::UnderRule,
                ApprovalAction::ComputerUse { .. } if self.computer_use.session_allowed(&pending.session, clock) => {
                    ApprovalChoice::UnderSession
                }
                _ => return None,
            };
            Some((pending.presented(), choice))
        })
    }

    /// The engine no longer waits for `request`: it was answered, here or by another client, or nobody did in time.
    /// `is_allowed` is what it says of the call.
    pub fn settled_by_engine(&mut self, request: &ApprovalRequestId, is_allowed: Option<bool>) {
        self.service.withdraw(request, is_allowed);
        self.drop_ended();
    }

    /// Whether anybody waits for the answer to `pending`. If its deadline passed, its client left or its engine is gone,
    /// nothing may be remembered for it: the card goes, and the policy stays as it is. The card of a connection stays
    /// while something is still to be taken back.
    fn still_awaited(&mut self, pending: &PendingApproval, stores: &DecisionStores<'_>) -> Result<(), ApprovalError> {
        let is_held = |egress: &EgressDesk| egress.is_held(&pending.request);
        let is_over = match pending.asker {
            ApprovalAsker::Egress if !self.egress.as_deref().is_some_and(is_held) => {
                self.service.withdraw(&pending.request, None);
                ApprovalError::Unknown
            }
            ApprovalAsker::Engine if stores.replies.is_some_and(|engine| !engine.is_there(&pending.fence)) => {
                self.service.ends_with_its_engine(&pending.request).into()
            }
            ApprovalAsker::Egress | ApprovalAsker::Engine => return Ok(()),
        };
        self.drop_ended();
        if self.get(&pending.request).is_some() { Ok(()) } else { Err(is_over) }
    }

    /// The cards go whose request is over. One stays while something is to be taken back that was changed for it.
    fn drop_ended(&mut self) {
        let service = &self.service;
        let waits = |card: &PendingApproval| service.snapshot().pending.contains_key(&card.request);
        let (waiting, over) = std::mem::take(&mut self.pending).into_iter().partition(waits);
        self.pending = waiting;
        self.gone.extend(over);
        self.gone.retain(|card| service.is_in_doubt(&card.request));
    }

    /// Finds out whether the engine took the answers nobody confirmed: `was_carried_out` says what became of the call
    /// of a card, or `None` for as long as nobody can. Whether that of one is known now.
    pub fn look_up_answers(&mut self, was_carried_out: impl Fn(&PendingApproval) -> Option<bool>) -> bool {
        let before = self.gone.len();
        self.gone.retain(|card| {
            let known = was_carried_out(card);
            known.inspect(|was_taken| self.service.looked_up(&card.request, *was_taken)).is_none()
        });
        self.gone.len() < before
    }

    /// Takes back what was changed for requests that ended without an answer, and lets their cards go. Whether
    /// anything was.
    pub fn settle_ended(&mut self, stores: &DecisionStores<'_>) -> bool {
        let (journal, egress) = (self.journal.as_ref(), self.egress.as_deref());
        let ports = DeskPorts { journal, egress, stores: Some(stores), decided: None };
        let is_any = self.service.settle_ended(&ports, stores.directory);
        self.drop_ended();
        is_any
    }

    /// Records where the pending `request` came from.
    pub fn bind_origin(&mut self, request: &ApprovalRequestId, origin: Option<ApprovalOrigin>) {
        if let Some(pending) = self.pending.iter_mut().find(|pending| &pending.request == request) {
            pending.origin = origin;
        }
    }

    /// Records which call waits for the pending `request`.
    pub fn bind_call(&mut self, request: &ApprovalRequestId, call: Option<PartId>) {
        if let Some(pending) = self.pending.iter_mut().find(|pending| &pending.request == request) {
            pending.call = call;
        }
    }

    /// Records where what the pending `request` installs goes.
    pub fn bind_installs(&mut self, request: &ApprovalRequestId, installs: Vec<Destination>) {
        if let Some(pending) = self.pending.iter_mut().find(|pending| &pending.request == request) {
            pending.installs = installs;
        }
    }

    /// Records what the pending `request` itself carries for "always allow" (`save` and `metadata.policy`).
    pub fn bind_remember(&mut self, request: &ApprovalRequestId, remember: Option<RememberBasis>) {
        if let Some(pending) = self.pending.iter_mut().find(|pending| &pending.request == request) {
            pending.remember = remember;
        }
    }

    /// Records the engine extension's `metadata.codepuppyRisk` classification for the pending `request`.
    pub fn bind_risk(&mut self, request: &ApprovalRequestId, risk: Option<RiskClassification>) {
        if let Some(pending) = self.pending.iter_mut().find(|pending| &pending.request == request) {
            pending.declared_risk = risk;
        }
    }

    /// Where what the pending `request` installs goes, as its card shows it.
    pub fn installs_of(&self, request: &ApprovalRequestId) -> Vec<Destination> {
        self.get(request).map(|pending| pending.installs.clone()).unwrap_or_default()
    }

    /// Looks up whether `account` allowed the pending `request` for good in the project it came from. A
    /// document that cannot be read allows nothing: the user is asked. Reads that document and nothing else.
    pub fn look_up_rule(
        &mut self,
        request: &ApprovalRequestId,
        account: Option<&AccountId>,
        policy: &PolicyJsonStores,
    ) {
        let Some(pending) = self.pending.iter_mut().find(|pending| &pending.request == request) else { return };
        let Some(origin) = &pending.origin else { return };
        let workspace_key = origin.workspace.as_str().to_owned();
        let scope = ApprovalScope::Project { project_id: origin.project.clone(), workspace_key };
        let partitions = partitions_of(&scope, account, origin.engines.clone());
        pending.remembered = policy
            .rules()
            .is_ok_and(|rules| rules.remembers_request_in(&partitions, &pending.facts, pending.remember.as_ref()));
    }

    fn mint_decision(ids: &dyn IdMintPort) -> Result<DecisionId, ApprovalError> {
        let minted = ids.mint_request_id().map_err(|_| ApprovalError::NoDecisionId)?;
        let suffix = minted.as_str().strip_prefix("req").unwrap_or(minted.as_str());
        DecisionId::new(format!("dec{suffix}")).map_err(|_| ApprovalError::NoDecisionId)
    }

    /// Decides the card `target` a window drew. The decision id of an unconfirmed earlier decision on
    /// the request (from this run or journaled by an earlier one) is reused, so retrying replays it
    /// instead of being refused as a second decision. Directory writes go through the identity
    /// re-check, fence grant and folder rule; every other remembered decision is saved as the V1
    /// capability rule of its exact call before the single `once` reply.
    pub fn decide(
        &mut self,
        target: &PresentedApproval,
        choice: ApprovalChoice,
        context: &DecisionContext,
        stores: &DecisionStores<'_>,
        clock: &dyn ClockPort,
        ids: &dyn IdMintPort,
    ) -> Result<Option<ApprovalReceipt>, ApprovalError> {
        let pending = self.get(&target.request).cloned().ok_or(ApprovalError::Unknown)?;
        self.still_awaited(&pending, stores)?;
        if pending.fingerprint != target.fingerprint {
            return Err(PermissionsError::FingerprintMismatch.into());
        }
        if &target.fence != self.service.fence() {
            return Err(PermissionsError::StaleFence.into());
        }
        if choice == ApprovalChoice::UnderRule {
            // The rule may have been taken back since it was looked up. The card then waits for the user.
            self.look_up_rule(&pending.request, context.account.as_ref(), stores.policy);
            if !self.get(&pending.request).is_some_and(|pending| pending.remembered) {
                return Err(ApprovalError::RuleGone);
            }
        }
        if choice == ApprovalChoice::UnderSession && !self.computer_use.session_allowed(&pending.session, clock) {
            return Err(ComputerUseError::NoGrant.into());
        }
        let (fence, allows) = (target.fence.clone(), choice.allows());
        let earlier = self.journal.as_ref().and_then(|journal| journal.unresolved_under(&pending.request, &fence));
        let repeated = self.service.repeats(&pending.request, allows.as_ref(), earlier.as_ref())?;
        let decision = repeated.map_or_else(|| Self::mint_decision(ids), Ok)?;
        let decided = Decided {
            card: &pending,
            account: context.account.as_ref(),
            saved_at: SavedAt::from_utc(clock.now_utc()),
            decision: &decision,
        };
        let (journal, egress) = (self.journal.as_ref(), self.egress.as_deref());
        let ports = DeskPorts { journal, egress, stores: Some(stores), decided: Some(decided) };
        let is_directory = pending.facts.target_identity.is_some();
        let mut granted = None;
        let result = match allows {
            None if is_directory => {
                self.service.reject_directory_write(&pending.request, &fence, &ports, stores.directory).map(|()| None)
            }
            None => {
                let reject = PermissionsCommand::Reject { request: pending.request.clone(), fence };
                self.service.handle(reject, &ports, clock)
            }
            Some(scope) => {
                if matches!(pending.facts.action, ApprovalAction::ComputerUse { .. }) {
                    // Before the reply: the driver may act as soon as the engine has it.
                    let confirmation =
                        InteractiveConfirmation { request: pending.request.clone(), decision: decision.clone() };
                    granted = self.computer_use.grant(&pending.session, &scope, confirmation, &fence, clock)?;
                }
                if is_directory {
                    let decision = DirectoryWriteDecision {
                        request: &pending.request,
                        decision: &decision,
                        facts: &pending.facts,
                        scope: &scope,
                        fence: &fence,
                    };
                    self.service
                        .decide_directory_write(&decision, stores.protected, &ports, stores.directory, clock)
                        .map(Some)
                } else {
                    let command = PermissionsCommand::Decide {
                        request: pending.request.clone(),
                        decision: decision.clone(),
                        fingerprint: pending.fingerprint,
                        scope,
                        fence,
                    };
                    self.service.handle(command, &ports, clock)
                }
            }
        };
        if let (Err(_), Some(lease)) = (&result, granted) {
            // The engine was not told, so nothing may act on it.
            self.computer_use.revoke(lease);
        }
        self.drop_ended();
        if result.is_err() {
            // Whoever asked may have gone meanwhile, and then nobody is left to answer again.
            self.still_awaited(&pending, stores)?;
        }
        Ok(result?)
    }

    /// An engine is about to be started under `next`. What was asked by the ones before is over.
    pub fn engine_starts(&mut self, next: &EpochFence) {
        self.service.engine_starts(next);
        self.drop_ended();
    }

    /// The account, engine generation or workspace changed: nothing shown before can be decided, and
    /// no unresolved decision of the earlier identity is replayed.
    pub fn fence_advanced(&mut self, fence: EpochFence, clock: &dyn ClockPort) {
        // Advancing the fence cannot fail.
        let ports = DeskPorts { journal: self.journal.as_ref(), ..DeskPorts::default() };
        self.service.handle(PermissionsCommand::FenceAdvanced(fence.clone()), &ports, clock).ok();
        self.computer_use.fence_changed(&fence);
        if let Some(journal) = &self.journal {
            journal.fence_advanced(&fence);
        }
        self.pending.clear();
        self.gone.clear();
    }
}

/// The tool that hands a task to the cloud. Letting it through is the user's consent for the project
/// (ADR-021#data).
pub(super) const CLOUD_DISPATCH: &str = "plugin:codepuppy-cloud:cloud_dispatch";

/// The card that is decided, and what is known of the answer.
struct Decided<'a> {
    card: &'a PendingApproval,
    account: Option<&'a AccountId>,
    saved_at: SavedAt,
    /// The id of this decision, which a rejection is journaled under while its reply is unconfirmed.
    decision: &'a DecisionId,
}

/// The permissions ports of the desk. What only asks reaches neither the policy nor the engine.
#[derive(Default)]
struct DeskPorts<'a> {
    journal: Option<&'a ApprovalDecisionJournalStore>,
    egress: Option<&'a EgressDesk>,
    stores: Option<&'a DecisionStores<'a>>,
    decided: Option<Decided<'a>>,
}

impl DeskPorts<'_> {
    /// What holds the connection this decision is about, where that goes and the decision; the engine is not asked
    /// about it.
    fn held(&self) -> Option<(&EgressDesk, &EgressDestination, &DecisionId)> {
        let Decided { card, decision, .. } = self.decided.as_ref()?;
        match &card.facts.action {
            ApprovalAction::NetworkTunnel { destination } if card.asker == ApprovalAsker::Egress => {
                Some((self.egress?, destination, decision))
            }
            _ => None,
        }
    }

    fn replies(&self) -> Result<&dyn ApprovalReplyPort, MutationFailure<PermissionsError>> {
        let replies = self.stores.and_then(|stores| stores.replies);
        replies.map(AsRef::as_ref).ok_or(MutationFailure::definite(PermissionsError::ReplyRefused))
    }
}

impl codepuppy_permissions::Ports for DeskPorts<'_> {
    fn persist_policy(
        &self,
        scope: &ApprovalScope,
        fingerprint: &PermissionFingerprint,
    ) -> Result<PolicyWriteDelta, PersistPolicyFailure> {
        const REFUSED: PersistPolicyFailure = PersistPolicyFailure::Definite(StorageFailure::Other);
        let Some((stores, Decided { card, account, saved_at, .. })) = self.stores.zip(self.decided.as_ref()) else {
            return Err(REFUSED);
        };
        if *fingerprint != card.fingerprint {
            return Err(REFUSED);
        }
        match remember_plan(&card.facts, card.remember.as_ref(), saved_at.clone()) {
            Some(RememberPlan::EgressSite) => {
                let (egress, destination, _) = self.held().ok_or(REFUSED)?;
                let sites = egress.remember_added(&card.request, destination, saved_at.clone())?;
                Ok(PolicyWriteDelta { sites, ..PolicyWriteDelta::default() })
            }
            Some(RememberPlan::ToolPolicy { directory, record }) => {
                let directory = directory
                    .as_deref()
                    .and_then(|dir| CanonicalDirectory::new(dir).ok())
                    .or_else(|| card.origin.as_ref().map(|origin| origin.directory.clone()))
                    .or_else(|| card.facts.workspace_directory.clone());
                let place = ToolRulePlace { directory, is_everywhere: matches!(scope, ApprovalScope::User) };
                ToolRuleChange::write(stores.tools.ok_or(REFUSED)?, place, record)
            }
            Some(RememberPlan::CapabilityRules(rules)) => {
                let engines = card.origin.as_ref().and_then(|origin| origin.engines.clone());
                let partitions = partitions_of(scope, *account, engines);
                if partitions.is_empty() {
                    return Ok(PolicyWriteDelta::default());
                }
                let of = |capability_rules| PolicyWriteDelta { capability_rules, ..PolicyWriteDelta::default() };
                stores.policy.save_added_rules(&partitions, &rules).map(of).map_err(|failure| match failure {
                    PersistRulesFailure::Definite(error) => PersistPolicyFailure::Definite(error),
                    PersistRulesFailure::Unconfirmed { failure, added } => {
                        PersistPolicyFailure::Unconfirmed { failure, delta: Box::new(of(added)) }
                    }
                })
            }
            Some(RememberPlan::DirectoryWrite) | None => Err(REFUSED),
        }
    }

    fn reply_once(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionsError>> {
        let Some((egress, destination, decision)) = self.held() else {
            return self.replies()?.reply_once(request, fence);
        };
        let is_allowed = egress.allow(request, destination, decision.clone());
        is_allowed.then_some(()).ok_or(MutationFailure::definite(PermissionsError::UnknownRequest))
    }

    fn reply_reject(
        &self,
        request: &ApprovalRequestId,
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<PermissionsError>> {
        let Some((egress, ..)) = self.held() else { return self.replies()?.reply_reject(request, fence) };
        // A connection that went in the meantime was refused already.
        egress.deny(request);
        Ok(())
    }

    fn record_decision_state(
        &self,
        request: &ApprovalRequestId,
        state: &DecisionState,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let Some(journal) = self.journal else { return Ok(()) };
        journal.record_decision_state(request, state, self.decided.as_ref().map(|decided| decided.decision))
    }

    fn rollback_persisted_policy(&self, delta: &PolicyWriteDelta) -> Result<(), MutationFailure<StorageFailure>> {
        // What nobody takes back stays on record.
        const NOBODY: MutationFailure<StorageFailure> = MutationFailure::definite(StorageFailure::Other);
        let stores = self.stores.ok_or(NOBODY)?;
        if !delta.sites.is_empty() {
            self.egress.ok_or(NOBODY)?.rollback_added_site(&delta.sites)?;
        }
        if !delta.tool_rules.is_empty() {
            delta.tool_rules.take_back(stores.tools.ok_or(NOBODY)?)?;
        }
        stores.policy.rollback_added_rules(&delta.capability_rules)
    }
}

// ── computer use ─────────────────────────────────────────────────────────────────────────────

/// Thread-safe handle over [`ComputerUseGrants`] shared by the driver, emergency stop and the desk.
#[derive(Clone)]
pub struct ComputerUse(Arc<Mutex<ComputerUseGrants>>);

impl ComputerUse {
    fn new(fence: EpochFence) -> Self {
        Self(Arc::new(Mutex::new(ComputerUseGrants::new(fence))))
    }

    pub fn authorize(&self, session: &SessionId, clock: &dyn ClockPort) -> Result<(), ComputerUseError> {
        lock(&self.0).authorize(session, clock)
    }

    pub fn stop(&self) -> usize {
        lock(&self.0).stop()
    }

    pub fn screen(&self, signal: ScreenSignal) -> usize {
        lock(&self.0).screen(signal)
    }

    pub(super) fn fence_changed(&self, fence: &EpochFence) {
        lock(&self.0).fence_changed(fence);
    }

    fn session_allowed(&self, session: &SessionId, clock: &dyn ClockPort) -> bool {
        lock(&self.0).session_allowed(session, clock)
    }

    fn grant(
        &self,
        session: &SessionId,
        scope: &ApprovalScope,
        confirmation: InteractiveConfirmation,
        fence: &EpochFence,
        clock: &dyn ClockPort,
    ) -> Result<Option<LeaseId>, ComputerUseError> {
        lock(&self.0).grant(session, scope, confirmation, fence, clock)
    }

    fn revoke(&self, lease: LeaseId) {
        lock(&self.0).revoke(lease);
    }
}

// ── writes outside the workspace, as a running engine asks about them ────────────────────────────

/// Answers what a running engine asks about writing somewhere by passing [`planned_path`] and OS write
/// facts into [`WriteFence`] and [`ProtectedRoots`]. Runs on the engine's threads.
#[derive(Clone)]
pub struct SidecarWrites {
    protected: Arc<dyn Fn() -> ProtectedRoots + Send + Sync>,
}

impl SidecarWrites {
    pub const fn new(protected: Arc<dyn Fn() -> ProtectedRoots + Send + Sync>) -> Self {
        Self { protected }
    }

    pub fn write_probe(&self, probe: &WorkspaceWriteProbe, fence: Option<&WriteFence>) -> WorkspaceWriteProbeReply {
        let real = planned_path(&probe.target_path);
        let (outcome, detail) = match WriteFence::probe_verdict(fence, real.as_deref(), &(self.protected)()) {
            WriteProbeVerdict::Writable => (WriteProbeOutcome::Writable, None),
            WriteProbeVerdict::DeniedProtected => (WriteProbeOutcome::Denied, Some("a protected location")),
            WriteProbeVerdict::DeniedOutside => (WriteProbeOutcome::Denied, Some("outside the writable folders")),
            WriteProbeVerdict::Unknown => (WriteProbeOutcome::Unknown, None),
        };
        WorkspaceWriteProbeReply { outcome, detail: detail.map(str::to_owned) }
    }

    pub fn write_scope(&self, request: &WriteScopeRequest, fence: Option<&WriteFence>) -> WriteScopeReply {
        let protected = (self.protected)();
        let targets = request
            .targets
            .iter()
            .map(|target| {
                let resolved = WriteFence::scope_verdict(
                    fence,
                    planned_path(&target.absolute),
                    planned_path(&target.directory),
                    |real| Path::new(real).symlink_metadata().is_ok(),
                    &protected,
                    |directory, real| [directory, real].map(Path::new).into_iter().any(may_write),
                );
                let outcome = match resolved.verdict {
                    WriteScopeVerdict::NoFence => WriteScopeOutcome::NoFence,
                    WriteScopeVerdict::Protected => WriteScopeOutcome::Protected,
                    WriteScopeVerdict::Fixed => WriteScopeOutcome::Fixed,
                    WriteScopeVerdict::Writable => WriteScopeOutcome::Writable,
                    WriteScopeVerdict::NoRight => WriteScopeOutcome::NoRight,
                    WriteScopeVerdict::NeedsApproval => WriteScopeOutcome::NeedsApproval,
                    WriteScopeVerdict::Ineligible => WriteScopeOutcome::Ineligible,
                };
                WriteScopeTarget {
                    absolute: target.absolute.clone(),
                    outcome,
                    real_directory: resolved.opened.unwrap_or_else(|| target.directory.clone()),
                    kind: if resolved.is_new_path { WriteApprovalKind::NewPath } else { WriteApprovalKind::Directory },
                }
            })
            .collect();
        WriteScopeReply {
            result: WriteScopeResult::Resolved { revision: fence.map_or(0, |fence| fence.revision), targets },
        }
    }
}

// ── the connections of the egress proxies ────────────────────────────────────────────────────

/// How often a held connection looks whether its client, its lease and its deadline still stand.
const HELD_TICK: Duration = Duration::from_millis(200);

/// How an engine is told what became of a connection.
pub type TellEngine = Arc<dyn Fn(EgressNotice) + Send + Sync>;

#[derive(Default)]
struct DeskEgress {
    servers: Vec<(Arc<EgressProxyHost>, LoopbackEgressServer)>,
    tell: Option<(EngineGeneration, TellEngine)>,
    policy: EgressState,
}

impl DeskEgress {
    fn open_fences(&self) -> Vec<EgressProxyIdentity> {
        self.servers.iter().map(|(proxy, _)| proxy_identity(proxy.current_fence())).collect()
    }

    fn deliver(&self, notices: Vec<EgressNotice>) {
        if let Some((engine, tell)) = &self.tell
            && self.policy.hearing_engine() == Some(*engine)
        {
            for notice in notices {
                tell(notice);
            }
        }
    }
}

/// The egress policy of this computer. It serves the engines' proxies on loopback ports, hands connection
/// facts and time to [`EgressState`], holds waiting threads on [`Self::changed`], and writes V1's egress
/// documents (`state/egress`).
pub struct EgressDesk {
    own: Weak<Self>,
    documents: PolicyJsonStores,
    clock: Arc<dyn ClockPort>,
    ids: Arc<dyn IdMintPort>,
    dialer: Arc<dyn EgressDialer>,
    /// Where the application itself sends its engines.
    known: OnceLock<Arc<dyn KnownDestinations>>,
    limits: EgressServerLimits,
    /// Names the passes of this run in the pass log.
    run: [u8; 16],
    state: Mutex<DeskEgress>,
    /// An answer, or a site that came: held connections look again.
    changed: Condvar,
    /// Held over the read, change and write of a document.
    writing: Mutex<()>,
}

const fn proxy_identity(fence: ProxyFence) -> EgressProxyIdentity {
    EgressProxyIdentity { account_epoch: fence.account_epoch, engine_generation: fence.engine_generation }
}

fn destination_of(target: &EgressTarget) -> Option<EgressDestination> {
    let host = match &target.host {
        EgressHost::Name(name) => name.clone(),
        EgressHost::Ipv4(address) => address.to_string(),
        EgressHost::Ipv6(address) => address.to_string(),
    };
    EgressDestination::new(&host, target.port).ok()
}

const fn denied(reason: EgressDenyReason) -> EgressDecision {
    EgressDecision::Deny { reason }
}

fn decision_of(verdict: HeldGateVerdict) -> EgressDecision {
    match verdict {
        HeldGateVerdict::Approved => EgressDecision::Approved,
        HeldGateVerdict::AllowPublic(_) => EgressDecision::AllowPublic,
        HeldGateVerdict::NeedsApproval { host, port } => EgressDecision::NeedsApproval { host, port },
        HeldGateVerdict::DenyUnregistered => denied(EgressDenyReason::Unregistered),
        HeldGateVerdict::DenyUser => denied(EgressDenyReason::UserDenied),
        HeldGateVerdict::DenyTimeout => denied(EgressDenyReason::ApprovalTimeout),
        HeldGateVerdict::DenyUnavailable => denied(EgressDenyReason::ApprovalUnavailable),
    }
}

impl EgressDesk {
    /// The desk over the egress documents of `documents`. Destinations are reached through `dialer`;
    /// `run` is sixteen random bytes that name this run in the pass log.
    pub fn new(
        documents: PolicyJsonStores,
        clock: Arc<dyn ClockPort>,
        ids: Arc<dyn IdMintPort>,
        dialer: Arc<dyn EgressDialer>,
        run: [u8; 16],
    ) -> Arc<Self> {
        Arc::new_cyclic(|own| Self {
            own: Weak::clone(own),
            documents,
            clock,
            ids,
            dialer,
            known: OnceLock::new(),
            limits: EgressServerLimits::default(),
            run,
            state: Mutex::default(),
            changed: Condvar::new(),
            writing: Mutex::default(),
        })
    }

    /// Lets the connections to what `known` names through without a question. The first one stays.
    pub fn send_engines_to(&self, known: Arc<dyn KnownDestinations>) {
        self.known.set(known).ok();
    }

    /// The connections that wait for the user now, oldest first.
    pub fn held(&self) -> Vec<HeldConnection> {
        let state = lock(&self.state);
        state.policy.held(&state.open_fences())
    }

    /// Like [`Self::held`], marking open questions as seen when at least one chat is showing cards.
    fn held_for(&self, has_shown_chat: bool) -> Vec<HeldConnection> {
        let mut state = lock(&self.state);
        let open = state.open_fences();
        state.policy.held_for(has_shown_chat, &open)
    }

    fn is_held(&self, request: &ApprovalRequestId) -> bool {
        self.held().iter().any(|held| &held.request == request)
    }

    /// The remembered sites, read when they were not yet. What cannot be read is not written over either.
    fn read_sites(&self) -> Result<EgressSitesDocument, StorageFailure> {
        if let Some(sites) = lock(&self.state).policy.sites().cloned() {
            return Ok(sites);
        }
        let sites = self.documents.egress_sites()?;
        self.adopt(sites.clone());
        Ok(sites)
    }

    /// Puts `sites` in force.
    fn adopt(&self, sites: EgressSitesDocument) {
        let mut state = lock(&self.state);
        let open = state.open_fences();
        let notices = state.policy.adopt(sites, self.clock.as_ref(), &open);
        state.deliver(notices);
    }

    fn save_sites(&self, sites: &EgressSitesDocument) -> Result<(), MutationFailure<StorageFailure>> {
        let saved = self.documents.save_egress_sites(sites);
        lock(&self.state).policy.sites_saved(saved.is_ok());
        saved
    }

    /// The sites the user allowed for good. Reads the document the first time; not from a frame.
    pub fn sites(&self) -> Result<Vec<EgressGrantRecord>, StorageFailure> {
        let _writing = lock(&self.writing);
        self.read_sites().map(|sites| sites.sites().to_vec())
    }

    /// Takes back `site`: its connections are closed and what the user allowed for it ends at once,
    /// whether or not the document can be written. Not from a frame.
    pub fn forget_site(&self, site: &EgressSite) -> Result<(), MutationFailure<StorageFailure>> {
        let _writing = lock(&self.writing);
        let mut sites = self.read_sites().map_err(MutationFailure::definite)?;
        sites.forget(site);
        self.adopt(sites.clone());
        self.close_refused();
        self.save_sites(&sites)
    }

    /// Remembers the site of `destination` on every port for as long as somebody waits for the answer to `request`: on
    /// disk first, then in force. Says what the answer needs of it.
    fn remember_added(
        &self,
        request: &ApprovalRequestId,
        destination: &EgressDestination,
        at: SavedAt,
    ) -> Result<Needed<EgressGrantRecord>, PersistPolicyFailure> {
        const REFUSED: PersistPolicyFailure = PersistPolicyFailure::Definite(StorageFailure::Other);
        let site = EgressSite::of(destination.host()).map_err(|_| REFUSED)?;
        let _writing = lock(&self.writing);
        if !self.is_held(request) {
            return Err(REFUSED);
        }
        let mut document = self.read_sites().map_err(PersistPolicyFailure::Definite)?;
        let sites = document.remember_added(site, at);
        match self.save_sites(&document) {
            Ok(()) => {}
            Err(MutationFailure::Definite { error }) => return Err(PersistPolicyFailure::Definite(error)),
            Err(failure) => {
                let delta = Box::new(PolicyWriteDelta { sites, ..PolicyWriteDelta::default() });
                return Err(PersistPolicyFailure::Unconfirmed { failure, delta });
            }
        }
        let mut state = lock(&self.state);
        let open = state.open_fences();
        let notices = state.policy.allow_for_good(request, document, self.clock.as_ref(), &open);
        state.deliver(notices);
        self.changed.notify_all();
        Ok(sites)
    }

    fn rollback_added_site(&self, added: &Needed<EgressGrantRecord>) -> Result<(), MutationFailure<StorageFailure>> {
        let _writing = lock(&self.writing);
        let mut sites = self.read_sites().map_err(MutationFailure::definite)?;
        if sites.rollback_added(added) {
            self.adopt(sites.clone());
            self.close_refused();
        } else if !lock(&self.state).policy.has_unsaved_sites() {
            // Else the disk may still hold it, although it is not in force here.
            return Ok(());
        }
        self.save_sites(&sites)
    }

    fn allow(&self, request: &ApprovalRequestId, destination: &EgressDestination, decision: DecisionId) -> bool {
        let mut state = lock(&self.state);
        let open = state.open_fences();
        let (approved, notices) = state.policy.allow(request, destination, decision, self.clock.as_ref(), &open);
        if approved {
            state.deliver(notices);
            self.changed.notify_all();
        }
        approved
    }

    fn deny(&self, request: &ApprovalRequestId) {
        let mut state = lock(&self.state);
        let notices = state.policy.deny(request, self.clock.as_ref());
        state.deliver(notices);
        self.changed.notify_all();
    }

    /// Clears every in-memory "for this run" egress pass and open question, and what the documents do not hold yet, before
    /// they are removed (data clear). What is written meanwhile goes with them. Not from a frame.
    pub fn clear_this_run(&self) {
        let _writing = lock(&self.writing);
        lock(&self.state).policy.clear_this_run();
        self.changed.notify_all();
        self.close_refused();
    }

    /// Advances every served proxy's policy fence to `account_epoch`, revoking all "for this run"
    /// passes and open questions of the previous account across engine and terminal proxies alike.
    pub fn account_changed(&self, account_epoch: AccountEpoch) {
        lock(&self.state).policy.account_changed(account_epoch);
        self.changed.notify_all();
        self.close_refused();
    }

    pub fn set_pass_basis(&self, engine: EngineGeneration, basis: Option<EgressPassBasis>) {
        if lock(&self.state).policy.set_pass_basis(engine, basis, self.clock.as_ref()) {
            self.changed.notify_all();
        }
    }

    pub fn speak_to(&self, proxy: &Arc<EgressProxyHost>, generation: EngineGeneration, tell: TellEngine) {
        let mut state = lock(&self.state);
        let served = state.servers.iter().position(|(known, _)| Arc::ptr_eq(known, proxy));
        if let Some(index) = served
            && state.policy.hear_on(index, generation)
        {
            state.tell = Some((generation, tell));
        }
    }

    pub fn set_running(&self, engine: EngineGeneration, work: Vec<RunningWork>) {
        let mut state = lock(&self.state);
        let open = state.open_fences();
        let notices = state.policy.set_running(engine, work, &open);
        state.deliver(notices);
    }

    /// Closes every tunnel the policy no longer admits. What is known is looked up for it, so not from a frame.
    pub(crate) fn close_refused(&self) {
        let proxies: Vec<Arc<EgressProxyHost>> =
            lock(&self.state).servers.iter().map(|(proxy, _)| Arc::clone(proxy)).collect();
        // Each asks this desk again, so the lock is not held here.
        for (proxy, host) in proxies.iter().enumerate() {
            host.close_refused(&EgressGate::new(Weak::clone(&self.own), proxy));
        }
    }

    fn mint_request(&self) -> Option<ApprovalRequestId> {
        let minted = self.ids.mint_request_id().ok()?;
        let suffix = minted.as_str().strip_prefix("req").unwrap_or(minted.as_str());
        ApprovalRequestId::new(format!("net{suffix}")).ok()
    }

    /// Holds a connection until [`EgressState::poll_hold`] settles it by answer, 45 s deadline or client disconnect.
    fn hold(
        &self,
        proxy: usize,
        fence: ProxyFence,
        destination: &EgressDestination,
        waiting: &dyn Fn() -> bool,
    ) -> HeldGateVerdict {
        let id = proxy_identity(fence);
        let (request, started) = {
            let mut state = lock(&self.state);
            let open = state.open_fences();
            let Some((request, started, notices)) =
                state.policy.begin_hold(proxy, id, destination, self.clock.as_ref(), &open, || self.mint_request())
            else {
                return HeldGateVerdict::DenyUnavailable;
            };
            state.deliver(notices);
            (request, started)
        };
        loop {
            // Asks the proxy and the socket, so not under the lock.
            let wanted = waiting();
            let mut state = lock(&self.state);
            let open = state.open_fences();
            if let Some((verdict, notices)) =
                state.policy.poll_hold(&request, proxy, id, destination, started, self.clock.as_ref(), wanted, &open)
            {
                state.deliver(notices);
                return verdict;
            }
            drop(self.changed.wait_timeout(state, HELD_TICK).unwrap_or_else(PoisonError::into_inner));
        }
    }

    /// Writes what the log does not hold yet. What cannot be written holds nothing up: it is kept and written with
    /// the next.
    fn write_log(&self) {
        let _writing = lock(&self.writing);
        // Whoever wrote before this may have taken it along.
        let Some((records, end)) = lock(&self.state).policy.unlogged() else { return };
        let written = self.documents.log_egress(&records, end);
        lock(&self.state).policy.logged(records.len(), written.ok());
    }
}

impl EgressListener for EgressDesk {
    fn desk(&self) -> Option<Arc<EgressDesk>> {
        self.own.upgrade()
    }

    fn listen(&self, proxy: &Arc<EgressProxyHost>, fence: ProxyFence) -> Result<u16, NotListening> {
        {
            // Sites that cannot be read allow nothing: their connections are asked about.
            let _writing = lock(&self.writing);
            self.read_sites().ok();
        }
        let mut state = lock(&self.state);
        if let Some((_, server)) = state.servers.iter().find(|(known, _)| Arc::ptr_eq(known, proxy)) {
            return Ok(server.port());
        }
        let gate = Arc::new(EgressGate::new(Weak::clone(&self.own), state.policy.served_len()));
        let server = LoopbackEgressServer::start(Arc::clone(proxy), gate, Arc::clone(&self.dialer), self.limits)
            .map_err(|_| NotListening)?;
        let port = server.port();
        state.policy.register_proxy(proxy_identity(fence)).map_err(|_| NotListening)?;
        state.servers.push((Arc::clone(proxy), server));
        Ok(port)
    }
}

const fn result_of(result: Result<(), DialFailure>) -> EgressDialResult {
    match result {
        Ok(()) => EgressDialResult::Connected,
        Err(DialFailure::TimedOut) => EgressDialResult::TimedOut,
        Err(DialFailure::ProxyUnreachable) => EgressDialResult::ProxyUnreachable,
        Err(DialFailure::ProxyRefused) => EgressDialResult::ProxyRefused,
        Err(DialFailure::ProxyLogin) => EgressDialResult::ProxyLogin,
        Err(DialFailure::ProxyUnsupported) => EgressDialResult::ProxyUnsupported,
        Err(DialFailure::ProxyLoop) => EgressDialResult::ProxyLoop,
        // What does not lead anywhere, or not where it may, was not let through.
        Err(
            DialFailure::Unreachable | DialFailure::Unresolved | DialFailure::NonPublic | DialFailure::ThisComputer,
        ) => EgressDialResult::Unreachable,
    }
}

/// The desk as the connections of one proxy ask it, each by one of its own.
struct EgressGate {
    desk: Weak<EgressDesk>,
    proxy: usize,
    /// What let its connection pass without a question, when it was judged.
    vouched: Mutex<Option<Vouched>>,
}

impl EgressGate {
    fn new(desk: Weak<EgressDesk>, proxy: usize) -> Self {
        Self { desk, proxy, vouched: Mutex::default() }
    }

    fn decided(&self, verdict: HeldGateVerdict) -> EgressDecision {
        if let HeldGateVerdict::AllowPublic(vouched) = &verdict {
            *lock(&self.vouched) = Some(vouched.clone());
        }
        decision_of(verdict)
    }
}

impl EgressDecisionPort for EgressGate {
    fn of_one(&self) -> Option<Arc<dyn EgressDecisionPort>> {
        Some(Arc::new(Self::new(Weak::clone(&self.desk), self.proxy)))
    }

    fn decide(&self, context: &EgressRequestContext, target: &EgressTarget) -> EgressDecision {
        let Some((desk, destination)) = self.desk.upgrade().zip(destination_of(target)) else {
            return denied(EgressDenyReason::Unregistered);
        };
        // What is known is looked up in documents, so not under the lock; the domain decides precedence.
        let is_known = desk.known.get().is_some_and(|known| known.knows(&destination));
        let id = proxy_identity(context.fence);
        self.decided(lock(&desk.state).policy.judge(self.proxy, id, &destination, is_known))
    }

    fn await_decision(
        &self,
        context: &EgressRequestContext,
        target: &EgressTarget,
        waiting: &dyn Fn() -> bool,
    ) -> EgressDecision {
        let Some((desk, destination)) = self.desk.upgrade().zip(destination_of(target)) else {
            return denied(EgressDenyReason::Unregistered);
        };
        self.decided(desk.hold(self.proxy, context.fence, &destination, waiting))
    }

    fn let_through(&self, target: &EgressTarget, end: FarEnd) -> Option<u64> {
        let (desk, destination) = self.desk.upgrade().zip(destination_of(target))?;
        let (vouched, is_unseen, at) = (lock(&self.vouched).clone()?, end == FarEnd::Unseen, desk.clock.now_utc());
        let number = lock(&desk.state).policy.record_pass(desk.run, &vouched, &destination, is_unseen, at)?;
        desk.write_log();
        Some(number)
    }

    fn dialled(&self, connection: u64, result: Result<(), DialFailure>) {
        let Some(desk) = self.desk.upgrade() else { return };
        lock(&desk.state).policy.record_dial(desk.run, connection, result_of(result));
        desk.write_log();
    }

    fn leads_astray(&self, context: &EgressRequestContext, target: &EgressTarget, failure: DialFailure) {
        let Some((desk, destination)) = self.desk.upgrade().zip(destination_of(target)) else { return };
        // Nobody is asked about it, so no question has a name for it.
        let Some(request) = desk.mint_request() else { return };
        let is_this = failure == DialFailure::ThisComputer;
        let state = lock(&desk.state);
        if let Some(notice) =
            state.policy.leads_astray(self.proxy, proxy_identity(context.fence), request, destination, is_this)
        {
            state.deliver(vec![notice]);
        }
    }
}

#[cfg(test)]
impl EgressDesk {
    /// Enters the held-connection gate directly for in-process application tests without direct socket IO.
    pub(super) fn await_for_test(
        &self,
        fence: ProxyFence,
        host: &str,
        port: u16,
        waiting: &dyn Fn() -> bool,
    ) -> EgressDecision {
        let Ok(destination) = EgressDestination::new(host, port) else {
            return denied(EgressDenyReason::Unregistered);
        };
        decision_of(self.hold(0, fence, &destination, waiting))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::PathBuf;
    use std::thread::JoinHandle;

    use codepuppy_contracts::entities::{AccountEpoch, CanonicalToolId, EngineGeneration, ToolOrigin};
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::ports::{ManualClock, SequentialIdMint};
    use codepuppy_contracts::primitives::UtcTimestamp;
    use codepuppy_contracts::storage::RawReadOutcome;
    use codepuppy_permissions::egress_cua::{ComputerUseClass, MAX_COMPUTER_USE_SESSION_MILLIS};
    use codepuppy_permissions::egress_documents::{
        EgressPassRecord, EgressPassSession, EgressPassTier, EgressSessionRef,
    };
    use codepuppy_permissions::egress_notice::EgressWord;
    use codepuppy_permissions::network_activity::WorkKind;
    use codepuppy_permissions::partitions::AddedCapabilityRules;
    use codepuppy_platform::OsSecretSource;
    use codepuppy_platform::proxy::DirectDialer;
    use codepuppy_storage::PolicyDocument;

    use super::*;
    use crate::application::input::tests::run_tool;

    mod clear;
    mod press;

    /// An isolated temporary data root for one test desk, removed on drop so no persisted policy leaks
    /// between tests (adapter-only file IO via system tools per G4 R5).
    struct TestRoot {
        path: PathBuf,
        policy: PolicyJsonStores,
        journal: ApprovalDecisionJournalStore,
    }

    impl TestRoot {
        fn new(tag: &str) -> Self {
            let make = "cd \"$(mktemp -d \"./cp-desk-$1.XXXXXX\")\" && pwd -P";
            let made = run_tool("/bin/sh", &["-c", make, "sh", tag], &std::env::temp_dir());
            let path = PathBuf::from(made.trim_end());
            assert!(path.is_absolute(), "no temp folder made for {tag}");
            let root = DataRoot::new(path.clone()).unwrap();
            let layout = DataRootLayout { channel: BuildChannel::Dev, root };
            let composed = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            Self { path, policy: composed.policy, journal: composed.approval_journal }
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            run_tool("/bin/rm", &["-rf", &self.path.to_string_lossy()], &std::env::temp_dir());
        }
    }

    const T1: ProxyFence =
        ProxyFence { account_epoch: AccountEpoch::new(1), engine_generation: EngineGeneration::new(1) };
    const T2: ProxyFence = ProxyFence { engine_generation: EngineGeneration::new(2), ..T1 };

    const fn identity(fence: ProxyFence) -> EpochFence {
        EpochFence {
            account_epoch: fence.account_epoch,
            engine_generation: fence.engine_generation,
            workspace_id: None,
        }
    }

    fn host_fence() -> EpochFence {
        identity(T1)
    }

    fn session(name: &str) -> SessionId {
        SessionId::new(name).unwrap()
    }

    fn to(host: &str, port: u16) -> EgressTarget {
        EgressTarget { host: EgressHost::Name(host.to_owned()), port }
    }

    /// An egress desk that serves one proxy, asked as the connections of one engine ask it.
    struct Egress {
        _root: TestRoot,
        clock: Arc<ManualClock>,
        desk: Arc<EgressDesk>,
        proxy: Arc<EgressProxyHost>,
        lease: LeaseId,
    }

    impl Egress {
        fn new() -> Self {
            let root = TestRoot::new("egress");
            let documents = root.policy.clone();
            Self::over(root, documents)
        }

        fn over(root: TestRoot, documents: PolicyJsonStores) -> Self {
            let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000)));
            let ids = Arc::new(SequentialIdMint::default());
            let desk = EgressDesk::new(documents, clock.clone(), ids, Arc::new(DirectDialer::default()), [7; 16]);
            let proxy = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), T1));
            let port = desk.listen(&proxy, T1).unwrap();
            assert_eq!(desk.listen(&proxy, T1), Ok(port), "a served proxy keeps its port");
            let lease = proxy.mint_engine_lease(T1).unwrap().lease;
            Self { _root: root, clock, desk, proxy, lease }
        }

        fn gate(&self) -> EgressGate {
            EgressGate::new(Arc::downgrade(&self.desk), 0)
        }

        fn decide(&self, target: &EgressTarget) -> EgressDecision {
            self.gate().decide(&EgressRequestContext { lease: self.lease, fence: T1 }, target)
        }

        /// A connection to `target` that waits for the user, as its own thread.
        fn connect(&self, target: &EgressTarget) -> JoinHandle<EgressDecision> {
            let (gate, target, proxy) = (self.gate(), target.clone(), Arc::clone(&self.proxy));
            let context = EgressRequestContext { lease: self.lease, fence: T1 };
            std::thread::spawn(move || gate.await_decision(&context, &target, &|| proxy.current_fence() == T1))
        }

        /// The connections held once `connections` wait in all.
        fn held(&self, connections: usize) -> Vec<HeldConnection> {
            for _ in 0..500 {
                let waiting = lock(&self.desk.state).policy.waiting_count();
                if waiting == connections {
                    return self.desk.held();
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("the connections never waited");
        }

        fn remembers_nothing(&self) -> bool {
            self.desk.documents.read(PolicyDocument::EgressSites) == Ok(RawReadOutcome::Missing)
        }

        /// An approval desk with this egress and the cards of what it holds, in two chats.
        fn cards(&self) -> ApprovalDesk {
            let mut desk = ApprovalDesk::new(host_fence(), None);
            desk.serve_egress(Arc::clone(&self.desk));
            self.follow(&mut desk);
            desk
        }

        fn follow(&self, desk: &mut ApprovalDesk) -> bool {
            let shown = BTreeSet::from([session("ses_a"), session("ses_b")]);
            desk.follow_held(&shown, &host_fence(), self.clock.as_ref())
        }

        fn answer(
            &self,
            desk: &mut ApprovalDesk,
            card: &PresentedApproval,
            choice: ApprovalChoice,
        ) -> Result<Option<ApprovalReceipt>, ApprovalError> {
            decide(desk, card, choice, &self.desk.documents, None, self.clock.as_ref())
        }
    }

    /// One sequence for every decision: an id is never used for two requests.
    static IDS: std::sync::LazyLock<SequentialIdMint> = std::sync::LazyLock::new(SequentialIdMint::default);

    fn decide(
        desk: &mut ApprovalDesk,
        card: &PresentedApproval,
        choice: ApprovalChoice,
        policy: &PolicyJsonStores,
        replies: Option<&Arc<dyn ApprovalReplyPort>>,
        clock: &dyn ClockPort,
    ) -> Result<Option<ApprovalReceipt>, ApprovalError> {
        let directory = crate::composition::local::LocalDirectoryApprovals { stores: policy, account: None };
        let protected = ProtectedRoots::default();
        let stores = DecisionStores { policy, tools: None, replies, directory: &directory, protected: &protected };
        desk.decide(card, choice, &DecisionContext { account: None }, &stores, clock, &*IDS)
    }

    const TIMED_OUT: EgressDecision = denied(EgressDenyReason::ApprovalTimeout);
    const REFUSED: EgressDecision = denied(EgressDenyReason::UserDenied);
    const ALLOWED: EgressDecision = EgressDecision::Approved;

    fn asks(decision: &EgressDecision) -> bool {
        matches!(decision, EgressDecision::NeedsApproval { .. })
    }

    #[test]
    fn an_answer_once_lets_every_waiting_connection_through_for_this_engine_only() {
        let egress = Egress::new();
        let target = to("api.example.com", 443);
        assert!(asks(&egress.decide(&target)));
        let connections = [egress.connect(&target), egress.connect(&target)];
        let held = egress.held(2);
        assert_eq!(held.len(), 1, "one question for the destination: {held:?}");

        let mut desk = egress.cards();
        let shown: Vec<_> = desk.pending().iter().map(|card| (card.session.clone(), card.title.as_str())).collect();
        let title = "api.example.com:443";
        assert_eq!(shown, [(session("ses_a"), title), (session("ses_b"), title)], "a card in every chat");
        let (first, second) = (desk.pending()[0].presented(), desk.pending()[1].presented());
        let receipt = egress.answer(&mut desk, &first, ApprovalChoice::Once).unwrap().unwrap();
        assert_eq!((receipt.scope, receipt.request_id), (ApprovalScope::Once, held[0].request.clone()));
        for connection in connections {
            assert_eq!(connection.join().unwrap(), ALLOWED);
        }
        assert_eq!(egress.answer(&mut desk, &second, ApprovalChoice::Deny), Err(ApprovalError::Unknown));
        assert!(egress.remembers_nothing(), "nothing is remembered");

        assert_eq!(egress.decide(&target), ALLOWED, "the same engine is not asked twice");
        assert!(asks(&egress.decide(&to("api.example.com", 80))), "another port was never shown");
        let next = EgressRequestContext { lease: egress.lease, fence: T2 };
        assert_eq!(
            egress.gate().decide(&next, &target),
            ALLOWED,
            "the next engine under the same account keeps ThisRun"
        );
        assert_eq!(egress.decide(&target), denied(EgressDenyReason::Unregistered), "and the earlier one is over");
    }

    #[test]
    fn this_run_network_lease_survives_engine_replacement_and_clears_on_account_change() {
        let egress = Egress::new();
        let target = to("run-lease.example.com", 443);
        let connection = egress.connect(&target);
        egress.held(1);
        let mut desk = egress.cards();
        let card = desk.pending()[0].presented();
        egress.answer(&mut desk, &card, ApprovalChoice::Once).unwrap().unwrap();
        assert_eq!(connection.join().unwrap(), ALLOWED);

        // Replacing the engine under the same account must keep the "for this run" lease.
        egress.proxy.advance_fence(T2);
        let next_engine = EgressRequestContext { lease: egress.lease, fence: T2 };
        assert_eq!(
            egress.gate().decide(&next_engine, &target),
            ALLOWED,
            "for-this-run lease must survive engine generation replacement"
        );
        assert_eq!(egress.desk.listing().this_run.len(), 1, "settings still lists active ThisRun lease");
        assert_eq!(
            egress.decide(&target),
            denied(EgressDenyReason::Unregistered),
            "stale engine generation is still refused"
        );

        // Switching accounts clears all ThisRun leases.
        let other_account =
            ProxyFence { account_epoch: AccountEpoch::new(2), engine_generation: EngineGeneration::new(3) };
        egress.proxy.advance_fence(other_account);
        let next_account = EgressRequestContext { lease: egress.lease, fence: other_account };
        assert!(asks(&egress.gate().decide(&next_account, &target)), "account change must clear ThisRun lease");
        assert!(egress.desk.listing().this_run.is_empty());
    }

    #[test]
    fn a_held_connection_is_refused_at_its_deadline_while_the_card_remains_answerable() {
        let egress = Egress::new();
        let target = to("late.example.com", 443);
        let connection = egress.connect(&target);
        egress.held(1);
        let mut desk = egress.cards();
        let card = desk.pending()[0].presented();
        egress.clock.advance_millis(44_999);
        assert_eq!(egress.desk.held().len(), 1);
        egress.clock.advance_millis(1);
        assert_eq!(connection.join().unwrap(), TIMED_OUT, "the timed-out connection itself is still refused");
        assert_eq!(egress.desk.held().len(), 1, "the unanswered card stays for the user");
        // Denying after timeout dismisses the card cleanly without remembering anything.
        assert_eq!(egress.answer(&mut desk, &card, ApprovalChoice::Deny), Ok(None));
        assert!(desk.pending().is_empty(), "the card goes from every chat once answered");
        assert!(egress.remembers_nothing(), "a denial remembers nothing");

        // The next connection asks anew, and reuses the open card if it times out while unanswered.
        let connection = egress.connect(&target);
        egress.held(1);
        assert!(egress.follow(&mut desk));
        assert_ne!(desk.pending()[0].request, card.request);
        let next_card = desk.pending()[0].presented();
        egress.clock.advance_millis(45_000);
        assert_eq!(connection.join().unwrap(), TIMED_OUT);
        assert!(!egress.follow(&mut desk) && desk.pending().len() == 2, "unanswered card stays in both chats");
        assert!(egress.answer(&mut desk, &next_card, ApprovalChoice::AlwaysEverywhere).is_ok());
        assert_eq!(egress.decide(&target), ALLOWED, "remembered site counts for the next try");
    }

    #[test]
    fn timed_out_or_disconnected_network_question_stays_answerable_for_the_next_try() {
        let egress = Egress::new();
        let target = to("late-retry.example.com", 443);
        let connection = egress.connect(&target);
        egress.held(1);
        let mut desk = egress.cards();
        let card = desk.pending()[0].presented();

        // First connection times out at 45s, but the unanswered card stays and approving lets the next try through.
        egress.clock.advance_millis(45_000);
        assert_eq!(connection.join().unwrap(), TIMED_OUT);
        assert_eq!(egress.desk.held().len(), 1, "unanswered card stays after 45s timeout");
        assert!(!egress.follow(&mut desk), "card does not vanish from chats");
        assert!(egress.answer(&mut desk, &card, ApprovalChoice::Once).is_ok());
        assert_eq!(egress.decide(&target), ALLOWED, "answer counts for the next try");

        // Short client disconnect (`waiting == 0`, e.g. curl --connect-timeout 3) also keeps the card answerable.
        let short = to("short-timeout.example.com", 443);
        let is_open = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (gate, open, wanted) = (egress.gate(), Arc::clone(&is_open), short.clone());
        let context = EgressRequestContext { lease: egress.lease, fence: T1 };
        let client = std::thread::spawn(move || {
            gate.await_decision(&context, &wanted, &|| open.load(std::sync::atomic::Ordering::SeqCst))
        });
        egress.held(1);
        egress.follow(&mut desk);
        let card = desk.pending()[0].presented();
        is_open.store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(client.join().unwrap(), denied(EgressDenyReason::Unregistered));
        assert_eq!(egress.desk.held().len(), 1, "unanswered card stays after client disconnect");
        assert!(egress.answer(&mut desk, &card, ApprovalChoice::AlwaysEverywhere).is_ok());
        assert_eq!(egress.decide(&short), ALLOWED, "remembered site lets the next try through");
    }

    #[test]
    fn a_refusal_holds_for_the_connections_it_was_given_and_is_not_remembered() {
        let egress = Egress::new();
        let target = to("no.example.com", 443);
        let connection = egress.connect(&target);
        egress.held(1);
        let mut desk = egress.cards();
        let card = desk.pending()[0].presented();
        assert_eq!(egress.answer(&mut desk, &card, ApprovalChoice::Deny), Ok(None));
        assert_eq!(connection.join().unwrap(), REFUSED);
        assert!(asks(&egress.decide(&target)), "the next connection asks again");

        // A question ends with the identity it was asked for: its card answers nothing.
        let connection = egress.connect(&target);
        egress.held(1);
        egress.follow(&mut desk);
        let card = desk.pending()[0].presented();
        egress.proxy.advance_fence(T2);
        assert_eq!(egress.answer(&mut desk, &card, ApprovalChoice::Once), Err(ApprovalError::Unknown));
        assert_eq!(connection.join().unwrap(), denied(EgressDenyReason::Unregistered));
    }

    /// What let a chat's connections pass, `revision` changes after the engine began.
    fn passes_for(chat: &str, revision: u64) -> EgressPassBasis {
        let directory = CanonicalDirectory::new("/work").unwrap();
        let session = EgressSessionRef { generation: 1, session: session(chat), directory };
        EgressPassBasis::new(vec![EgressPassSession { session, tier: EgressPassTier::Allow }], revision).unwrap()
    }

    /// The name of a connection is still looked up when the chat ends that let it pass, and another one lets its own
    /// pass. Each is in the log with the chat it passed for (BR-05).
    #[test]
    fn what_passed_without_a_question_is_logged_with_what_let_it_pass() {
        let (egress, engine) = (Egress::new(), T1.engine_generation);
        let context = EgressRequestContext { lease: egress.lease, fence: T1 };
        let proxy = egress.gate();
        let passes = [("ses_a", to("a.example.com", 443)), ("ses_b", to("b.example.com", 443))];
        let connections = passes.each_ref().map(|(chat, target)| {
            egress.desk.set_pass_basis(engine, Some(passes_for(chat, 1)));
            let connection = proxy.of_one().unwrap();
            assert_eq!(connection.decide(&context, target), EgressDecision::AllowPublic);
            egress.desk.set_pass_basis(engine, None);
            connection
        });
        let at = SavedAt::from_utc(egress.clock.now_utc());
        let ought = |number: usize| {
            let (chat, target) = &passes[number - 1];
            let (number, destination) = (u64::try_from(number).unwrap(), destination_of(target).unwrap());
            EgressPassRecord::new([7; 16], number, at.clone(), &destination, &passes_for(chat, 1))
        };
        for (connection, (_, target)) in connections.iter().zip(&passes) {
            connection.let_through(target, FarEnd::Seen);
        }
        assert_eq!(egress.desk.documents.egress_passes(), Ok(vec![ought(1), ought(2)]));
    }

    /// The disk fails as a site is taken back. That counts at once, and the next try sees to the disk although nothing
    /// is left to take back here: else the site was allowed again at the next start.
    #[test]
    fn a_site_that_the_disk_did_not_let_go_of_is_taken_off_it_by_the_next_try() {
        let egress = Egress::new();
        let (site, at) = (EgressDestination::new("registry.example", 443).unwrap(), egress.clock.now_utc());
        let connection = egress.connect(&to("registry.example", 443));
        let request = &egress.held(1)[0].request;
        let added = egress.desk.remember_added(request, &site, SavedAt::from_utc(at)).unwrap();
        assert_eq!((connection.join().unwrap(), egress.decide(&to("registry.example", 443))), (ALLOWED, ALLOWED));
        let documents = &egress.desk.documents;
        let folder = documents.path(PolicyDocument::EgressSites).parent().unwrap().to_string_lossy().into_owned();
        let may = |mode: &str| run_tool("/bin/chmod", &[mode, &folder], &std::env::temp_dir());
        may("500");
        assert!(egress.desk.rollback_added_site(&added).is_err());
        assert!(asks(&egress.decide(&to("registry.example", 443))));
        may("700");
        egress.desk.rollback_added_site(&added).unwrap();
        assert_eq!(documents.egress_sites(), Ok(EgressSitesDocument::default()));
    }

    #[test]
    fn an_engine_hears_of_its_own_connections_for_as_long_as_somebody_waits() {
        let egress = Egress::new();
        let work = |shell: &str| {
            let directory = CanonicalDirectory::new("/work").unwrap();
            let session = EgressSessionRef { generation: 1, session: session("ses_a"), directory };
            RunningWork::new(WorkKind::Shell(shell.to_owned()), session)
        };
        let heard: Arc<Mutex<Vec<EgressNotice>>> = Arc::default();
        let hears = Arc::clone(&heard);
        let engine = T1.engine_generation;
        egress.desk.speak_to(&egress.proxy, engine, Arc::new(move |notice| lock(&hears).push(notice)));
        let said = || -> Vec<_> {
            std::mem::take(&mut *lock(&heard)).into_iter().map(|notice| (notice.word, notice.to.len())).collect()
        };
        egress.desk.set_running(engine, vec![work("one")]);

        // A second connection to it is no news, a second program is.
        let target = to("shared.example.com", 443);
        let is_open = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (gate, open, wanted) = (egress.gate(), Arc::clone(&is_open), target.clone());
        let context = EgressRequestContext { lease: egress.lease, fence: T1 };
        let gives_up = std::thread::spawn(move || {
            gate.await_decision(&context, &wanted, &|| open.load(std::sync::atomic::Ordering::SeqCst))
        });
        egress.held(1);
        let stays = egress.connect(&target);
        egress.held(2);
        assert_eq!(said(), [(EgressWord::Waiting, 1)]);
        egress.desk.set_running(engine, vec![work("one"), work("two")]);
        egress.desk.set_running(engine, vec![work("two")]);
        assert_eq!(said(), [(EgressWord::Waiting, 2)]);

        // One gives up while the card is still there; then nobody decides.
        is_open.store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(gives_up.join().unwrap(), denied(EgressDenyReason::Unregistered));
        assert_eq!(said(), []);
        egress.clock.advance_millis(45_000);
        assert_eq!((stays.join().unwrap(), said()), (TIMED_OUT, vec![(EgressWord::TimedOut, 2)]));

        // The terminals of the user leave through a proxy of their own, and an engine that is gone has no say.
        let terminals = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), T1));
        egress.desk.listen(&terminals, T1).unwrap();
        let gate = EgressGate::new(Arc::downgrade(&egress.desk), 1);
        gate.leads_astray(&context, &target, DialFailure::NonPublic);
        assert_eq!(said(), []);
        let late = Arc::new(|_| panic!("an engine another took the place of"));
        egress.desk.speak_to(&egress.proxy, EngineGeneration::new(0), late);
        egress.desk.set_running(EngineGeneration::new(0), Vec::new());
        egress.gate().leads_astray(&context, &target, DialFailure::NonPublic);
        assert_eq!(said(), [(EgressWord::NonPublic, 1)]);
    }

    /// The engine's approval endpoint, which can refuse a reply, or say nothing to it.
    #[derive(Default)]
    struct Replies {
        sent: Mutex<Vec<&'static str>>,
        refusal: Mutex<Option<PermissionsError>>,
        is_silent: std::sync::atomic::AtomicBool,
    }

    impl Replies {
        fn note(&self, reply: &'static str) -> Result<(), MutationFailure<PermissionsError>> {
            lock(&self.sent).push(reply);
            if self.is_silent.load(std::sync::atomic::Ordering::SeqCst) {
                let cause = codepuppy_contracts::primitives::AmbiguousCause::Timeout;
                return Err(MutationFailure::Ambiguous { correlation_id: reply.to_owned(), cause });
            }
            lock(&self.refusal).clone().map_or(Ok(()), |error| Err(MutationFailure::definite(error)))
        }
    }

    impl ApprovalReplyPort for Replies {
        fn reply_once(&self, _: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<PermissionsError>> {
            self.note("once")
        }

        fn reply_reject(&self, _: &ApprovalRequestId, _: &EpochFence) -> Result<(), MutationFailure<PermissionsError>> {
            self.note("reject")
        }
    }

    #[test]
    fn computer_use_is_allowed_call_by_call_or_for_the_session_and_ends_at_once() {
        let root = TestRoot::new("computer-use");
        let documents = root.policy.clone();
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000));
        let replies = Arc::new(Replies::default());
        let port: Arc<dyn ApprovalReplyPort> = replies.clone();
        let mut desk = ApprovalDesk::new(host_fence(), None);
        let driver = desk.computer_use().clone();
        let (own, other) = (session("ses_a"), session("ses_b"));
        let ask = |desk: &mut ApprovalDesk, name: &str| {
            let facts = ApprovalFacts {
                canonical_tool_id: CanonicalToolId::new("builtin::computer").unwrap(),
                origin: ToolOrigin::Builtin,
                namespace: None,
                action: ApprovalAction::ComputerUse { class: ComputerUseClass::Act },
                normalized_resources: Vec::new(),
                binding_evidence_digest: None,
                workspace_directory: None,
                target_identity: None,
            };
            let request = ApprovalRequestId::new(name).unwrap();
            desk.ask(request, session("ses_a"), facts, name.to_owned(), host_fence(), &clock).unwrap();
            desk.pending().last().unwrap().presented()
        };
        let answer = |desk: &mut ApprovalDesk, card: &PresentedApproval, choice| {
            decide(desk, card, choice, &documents, Some(&port), &clock)
        };
        const NO_GRANT: Result<(), ComputerUseError> = Err(ComputerUseError::NoGrant);

        // Once: one call, of the chat that asked.
        let card = ask(&mut desk, "per_once");
        assert_eq!(driver.authorize(&own, &clock), NO_GRANT);
        answer(&mut desk, &card, ApprovalChoice::Once).unwrap();
        assert_eq!(driver.authorize(&other, &clock), NO_GRANT);
        assert_eq!((driver.authorize(&own, &clock), driver.authorize(&own, &clock)), (Ok(()), NO_GRANT));

        // An answer the engine never took allows nothing.
        let card = ask(&mut desk, "per_lost");
        *lock(&replies.refusal) = Some(PermissionsError::ReplyRefused);
        assert!(answer(&mut desk, &card, ApprovalChoice::Session).is_err());
        assert_eq!(driver.authorize(&own, &clock), NO_GRANT);
        *lock(&replies.refusal) = None;

        // For the session: every call, and the next request needs no answer.
        assert_eq!(answer(&mut desk, &card, ApprovalChoice::Session).unwrap().unwrap().scope, ApprovalScope::Session);
        assert_eq!((driver.authorize(&own, &clock), driver.authorize(&own, &clock)), (Ok(()), Ok(())));
        let next = ask(&mut desk, "per_next");
        assert_eq!(desk.answered_before(&clock).next(), Some((next.clone(), ApprovalChoice::UnderSession)));
        answer(&mut desk, &next, ApprovalChoice::UnderSession).unwrap();

        // Stopped: the next call is refused, and so is an answer on its way in the user's name.
        let next = ask(&mut desk, "per_after");
        assert_eq!(driver.stop(), 1, "answering under the session gave nothing of its own");
        assert_eq!((driver.authorize(&own, &clock), desk.answered_before(&clock).next()), (NO_GRANT, None));
        let sent = lock(&replies.sent).len();
        assert_eq!(answer(&mut desk, &next, ApprovalChoice::UnderSession), Err(ComputerUseError::NoGrant.into()));
        assert_eq!((lock(&replies.sent).len(), desk.pending().len()), (sent, 1), "the user is asked");

        // An hour, a locked screen and another identity end it too.
        answer(&mut desk, &next, ApprovalChoice::Session).unwrap();
        clock.advance_millis(MAX_COMPUTER_USE_SESSION_MILLIS);
        assert_eq!(driver.authorize(&own, &clock), NO_GRANT);
        let card = ask(&mut desk, "per_locked");
        answer(&mut desk, &card, ApprovalChoice::Session).unwrap();
        assert_eq!((driver.screen(ScreenSignal::Locked), driver.screen(ScreenSignal::Visible)), (1, 0));
        assert_eq!(driver.authorize(&own, &clock), NO_GRANT);
        let card = ask(&mut desk, "per_fence");
        answer(&mut desk, &card, ApprovalChoice::Session).unwrap();
        desk.fence_advanced(identity(T2), &clock);
        assert_eq!(driver.authorize(&own, &clock), NO_GRANT);
    }

    #[test]
    fn a_call_is_not_answered_under_a_rule_that_was_taken_back_after_it_was_looked_up() {
        let root = TestRoot::new("late");
        let policy = root.policy.clone();
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000));
        let replies = Arc::new(Replies::default());
        let port: Arc<dyn ApprovalReplyPort> = replies.clone();
        let mut desk = ApprovalDesk::new(host_fence(), None);
        let origin = ApprovalOrigin {
            project: ProjectId::new("prj_1").unwrap(),
            workspace: WorkspaceId::new("wsp_1").unwrap(),
            directory: CanonicalDirectory::new("/nowhere/at/all").unwrap(),
            engines: Some(ProjectId::new("engine-1").unwrap()),
        };
        let ask = |desk: &mut ApprovalDesk, name: &str| {
            let facts = ApprovalFacts {
                canonical_tool_id: CanonicalToolId::new("builtin::shell").unwrap(),
                origin: ToolOrigin::Builtin,
                namespace: None,
                action: ApprovalAction::Shell { program: "cargo".to_owned() },
                normalized_resources: vec!["cargo test".to_owned()],
                binding_evidence_digest: None,
                workspace_directory: None,
                target_identity: None,
            };
            let request = ApprovalRequestId::new(name).unwrap();
            desk.ask(request.clone(), session("ses_a"), facts, name.to_owned(), host_fence(), &clock).unwrap();
            desk.bind_origin(&request, Some(origin.clone()));
            desk.look_up_rule(&request, None, &policy);
            desk.pending().last().unwrap().presented()
        };
        let card = ask(&mut desk, "per_1");
        assert_eq!(desk.answered_before(&clock).next(), None);
        let always = ApprovalChoice::Always { project: origin.project.clone(), workspace_key: "wsp_1".to_owned() };
        decide(&mut desk, &card, always, &policy, Some(&port), &clock).unwrap();
        let card = ask(&mut desk, "per_2");
        assert_eq!(desk.answered_before(&clock).next(), Some((card.clone(), ApprovalChoice::UnderRule)));
        decide(&mut desk, &card, ApprovalChoice::UnderRule, &policy, Some(&port), &clock).unwrap();
        assert_eq!(lock(&replies.sent).len(), 2);

        // The user takes the rule back while the answer is on its way.
        let card = ask(&mut desk, "per_3");
        assert_eq!(desk.answered_before(&clock).next(), Some((card.clone(), ApprovalChoice::UnderRule)));
        let scope = ApprovalScope::Project { project_id: origin.project.clone(), workspace_key: "wsp_1".to_owned() };
        let partitions = partitions_of(&scope, None, origin.engines.clone());
        policy.take_back_rule(&partitions, "shell", "cargo test").unwrap();
        let late = decide(&mut desk, &card, ApprovalChoice::UnderRule, &policy, Some(&port), &clock);
        assert_eq!((late, lock(&replies.sent).len()), (Err(ApprovalError::RuleGone), 2), "nothing is allowed");
        assert_eq!((desk.answered_before(&clock).next(), desk.pending().len()), (None, 1), "the user is asked");
        decide(&mut desk, &card, ApprovalChoice::Deny, &policy, Some(&port), &clock).unwrap();
        assert_eq!(lock(&replies.sent).last(), Some(&"reject"));

        // The call was stopped, which the engine does not say. Its card goes with the first press on it.
        let card = ask(&mut desk, "per_4");
        *lock(&replies.refusal) = Some(PermissionsError::UnknownRequest);
        let gone = decide(&mut desk, &card, ApprovalChoice::Once, &policy, Some(&port), &clock);
        assert_eq!((gone, desk.pending().len()), (Err(PermissionsError::UnknownRequest.into()), 0));
    }

    #[test]
    fn identity_axis_always_allow_persists_tool_policy_with_binding_digest_and_refuses_ruleset_or_missing_digest() {
        use codepuppy_contracts::primitives::Sha256Digest;
        use codepuppy_permissions::PolicyBasis;
        use codepuppy_permissions::tool_policy::{ToolPolicyRecord, ToolPolicySelector, ToolPolicyState};

        let root = TestRoot::new("tool-policy-always");
        let policy = root.policy.clone();
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000));
        let replies = Arc::new(Replies::default());
        let port: Arc<dyn ApprovalReplyPort> = replies.clone();
        let saved = press::Tools::default();
        let mut desk = ApprovalDesk::new(host_fence(), None);
        let origin = ApprovalOrigin {
            project: ProjectId::new("prj_1").unwrap(),
            workspace: WorkspaceId::new("wsp_1").unwrap(),
            directory: CanonicalDirectory::new("/work/repo").unwrap(),
            engines: None,
        };
        let digest = format!("sha256:{}", "b".repeat(64));
        let parsed = Sha256Digest::parse_prefixed(&digest).unwrap();
        let ask_tool = |desk: &mut ApprovalDesk, id: &str, canonical: &str, by_policy: bool, dig: Option<&str>| {
            let tool_origin = if canonical.starts_with("mcp:") { ToolOrigin::Mcp } else { ToolOrigin::Plugin };
            let facts = ApprovalFacts {
                canonical_tool_id: CanonicalToolId::new(canonical).unwrap(),
                origin: tool_origin,
                namespace: (tool_origin == ToolOrigin::Mcp).then(|| String::from("github")),
                action: ApprovalAction::Tool,
                normalized_resources: vec![String::from("call:1")],
                binding_evidence_digest: dig.map(|_| parsed),
                workspace_directory: Some(origin.directory.clone()),
                target_identity: None,
            };
            let request = ApprovalRequestId::new(id).unwrap();
            desk.ask(request.clone(), session("ses_a"), facts, canonical.to_owned(), host_fence(), &clock).unwrap();
            desk.bind_origin(&request, Some(origin.clone()));
            desk.bind_remember(
                &request,
                Some(RememberBasis {
                    action: canonical.to_owned(),
                    save: Vec::new(),
                    policy: Some(PolicyBasis {
                        by_policy,
                        canonical: Some(canonical.to_owned()),
                        binding_digest: dig.map(str::to_owned),
                        directory: Some(String::from("/work/repo")),
                    }),
                    access: None,
                }),
            );
            desk.pending().last().unwrap().presented()
        };
        let always = || ApprovalChoice::Always { project: origin.project.clone(), workspace_key: "wsp_1".to_owned() };
        let run_decide = |desk: &mut ApprovalDesk, card: &PresentedApproval| {
            let directory = crate::composition::local::LocalDirectoryApprovals { stores: &policy, account: None };
            let protected = ProtectedRoots::default();
            let stores = DecisionStores {
                policy: &policy,
                tools: Some(&saved),
                replies: Some(&port),
                directory: &directory,
                protected: &protected,
            };
            desk.decide(card, always(), &DecisionContext { account: None }, &stores, &clock, &*IDS)
        };

        for (id, canonical) in
            [("per_mcp", "mcp:github:create_issue"), ("per_cloud", "plugin:codepuppy-cloud:cloud_dispatch")]
        {
            let card = ask_tool(&mut desk, id, canonical, true, Some(&digest));
            run_decide(&mut desk, &card).unwrap();
        }
        let recorded = lock(&saved.0).clone();
        assert_eq!(recorded.len(), 2);
        let place = ToolRulePlace { directory: Some(origin.directory.clone()), is_everywhere: false };
        assert_eq!(
            recorded[0],
            (
                place.clone(),
                ToolPolicyRecord::new(
                    ToolPolicySelector::Tool { canonical: String::from("mcp:github:create_issue") },
                    ToolPolicyState::Enabled,
                    Some(digest.clone()),
                )
                .unwrap()
            )
        );
        assert_eq!(
            recorded[1],
            (
                place,
                ToolPolicyRecord::new(
                    ToolPolicySelector::Tool { canonical: String::from("plugin:codepuppy-cloud:cloud_dispatch") },
                    ToolPolicyState::Enabled,
                    Some(digest.clone()),
                )
                .unwrap()
            )
        );
        // Ruleset ask and missing digest refuse persistent always-allow cleanly.
        let ruleset = ask_tool(&mut desk, "per_ruleset", "mcp:github:create_issue", false, Some(&digest));
        assert_eq!(run_decide(&mut desk, &ruleset), Err(ApprovalError::Permissions(PermissionsError::SaveFailed)));
        let no_digest = ask_tool(&mut desk, "per_nodigest", "plugin:acme:tool", true, None);
        assert_eq!(run_decide(&mut desk, &no_digest), Err(ApprovalError::Permissions(PermissionsError::SaveFailed)));
    }

    #[test]
    fn failed_folder_save_or_ambiguous_fence_still_accepts_deny_and_once_and_leaves_clean_journal() {
        use codepuppy_contracts::primitives::AmbiguousCause;
        use codepuppy_permissions::directory_fence::{
            DirectoryStat, DirectoryStatFailure, DirectoryTargetIdentity, DirectoryTargets, FenceGrantFailure,
        };
        use codepuppy_permissions::rules::CapabilityRule;
        use std::sync::atomic::{AtomicU8, Ordering};

        let root = TestRoot::new("journal");
        let policy = root.policy.clone();
        let journal = root.journal.clone();

        struct FaultyDir {
            /// 0 = ok, 1 = persist SaveFailed, 2 = grant Ambiguous
            mode: AtomicU8,
            fence_open: std::sync::atomic::AtomicBool,
        }
        impl DirectoryApprovalPorts for FaultyDir {
            fn restat(&self, path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
                Ok(DirectoryStat {
                    canonical_dir: CanonicalDirectory::new(path).unwrap(),
                    device_id: 1,
                    inode_id: 2,
                    is_there: true,
                })
            }
            fn grant_fence_directories(
                &self,
                _: &[CanonicalDirectory],
                _: &EpochFence,
            ) -> Result<(), MutationFailure<FenceGrantFailure>> {
                if self.mode.load(Ordering::SeqCst) == 2 {
                    Err(MutationFailure::Ambiguous {
                        correlation_id: String::from("fence-1"),
                        cause: AmbiguousCause::Timeout,
                    })
                } else {
                    self.fence_open.store(true, Ordering::SeqCst);
                    Ok(())
                }
            }
            fn revoke_fence_directories(
                &self,
                _: &[CanonicalDirectory],
                _: &EpochFence,
            ) -> Result<(), MutationFailure<FenceGrantFailure>> {
                self.fence_open.store(false, Ordering::SeqCst);
                Ok(())
            }
            fn persist_folder_rules(
                &self,
                _: &ApprovalScope,
                _: &[CapabilityRule],
            ) -> Result<AddedCapabilityRules, PersistRulesFailure> {
                if self.mode.load(Ordering::SeqCst) == 1 {
                    Err(PersistRulesFailure::Definite(StorageFailure::StorageFull))
                } else {
                    Ok(AddedCapabilityRules::default())
                }
            }
            fn rollback_folder_rules(&self, _: &AddedCapabilityRules) -> Result<(), MutationFailure<StorageFailure>> {
                Ok(())
            }
        }

        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000));
        let replies = Arc::new(Replies::default());
        let port: Arc<dyn ApprovalReplyPort> = replies.clone();
        let mut desk = ApprovalDesk::new(host_fence(), Some(journal.clone()));
        let dir_ports = FaultyDir { mode: AtomicU8::new(0), fence_open: std::sync::atomic::AtomicBool::new(false) };
        let protected = ProtectedRoots::default();
        let always = || ApprovalChoice::Always {
            project: ProjectId::new("prj_1").unwrap(),
            workspace_key: String::from("wsp_1"),
        };
        let ask_dir = |desk: &mut ApprovalDesk, id: &str| {
            let target = DirectoryTargetIdentity {
                requested_path: String::from("/work/out"),
                canonical_dir: CanonicalDirectory::new("/work/out").unwrap(),
                device_id: 1,
                inode_id: 2,
                is_there: true,
                is_protected_subpath: false,
            };
            let facts = ApprovalFacts {
                canonical_tool_id: CanonicalToolId::new("builtin::write").unwrap(),
                origin: ToolOrigin::Builtin,
                namespace: None,
                action: ApprovalAction::Write,
                normalized_resources: vec![String::from("/work/out/*")],
                binding_evidence_digest: None,
                workspace_directory: None,
                target_identity: DirectoryTargets::new(vec![target]),
            };
            let request = ApprovalRequestId::new(id).unwrap();
            desk.ask(request, session("ses_a"), facts, id.to_owned(), host_fence(), &clock).unwrap();
            desk.pending().last().unwrap().presented()
        };

        for (label, fault_mode, expected_err) in [
            ("save_fail", 1, PermissionsError::SaveFailed),
            ("ambiguous_fence", 2, PermissionsError::FenceGrantUnconfirmed),
        ] {
            // Case A: failed Always -> restart journal is clean -> Deny still works.
            let card_deny = ask_dir(&mut desk, &format!("per_{label}_deny"));
            dir_ports.mode.store(fault_mode, Ordering::SeqCst);
            let stores = DecisionStores {
                policy: &policy,
                tools: None,
                replies: Some(&port),
                directory: &dir_ports,
                protected: &protected,
            };
            assert_eq!(
                desk.decide(&card_deny, always(), &DecisionContext { account: None }, &stores, &clock, &*IDS),
                Err(ApprovalError::Permissions(expected_err.clone())),
                "{label}/deny initial always"
            );
            let restarted = ApprovalDesk::new(host_fence(), Some(journal.clone()));
            assert_eq!(
                restarted.journaled(&card_deny.request),
                None,
                "{label}/deny: after restart journal must not claim an unconfirmed decision"
            );
            dir_ports.mode.store(0, Ordering::SeqCst);
            assert_eq!(
                desk.decide(
                    &card_deny,
                    ApprovalChoice::Deny,
                    &DecisionContext { account: None },
                    &stores,
                    &clock,
                    &*IDS
                ),
                Ok(None),
                "{label}/deny: Deny must still be accepted after pre-reply failure"
            );
            assert_eq!(lock(&replies.sent).last(), Some(&"reject"));
            assert!(
                !dir_ports.fence_open.load(Ordering::SeqCst),
                "{label}/deny: fence opened before failed Always must be closed again once user says Deny"
            );

            // Case B: failed Always -> restart journal is clean -> Once still works.
            dir_ports.fence_open.store(false, Ordering::SeqCst);
            let card_once = ask_dir(&mut desk, &format!("per_{label}_once"));
            dir_ports.mode.store(fault_mode, Ordering::SeqCst);
            assert_eq!(
                desk.decide(&card_once, always(), &DecisionContext { account: None }, &stores, &clock, &*IDS),
                Err(ApprovalError::Permissions(expected_err)),
                "{label}/once initial always"
            );
            let restarted = ApprovalDesk::new(host_fence(), Some(journal.clone()));
            assert_eq!(
                restarted.journaled(&card_once.request),
                None,
                "{label}/once: after restart journal must not claim an unconfirmed decision"
            );
            dir_ports.mode.store(0, Ordering::SeqCst);
            let receipt = desk
                .decide(&card_once, ApprovalChoice::Once, &DecisionContext { account: None }, &stores, &clock, &*IDS)
                .unwrap_or_else(|err| panic!("{label}/once: Once must still be accepted: {err:?}"))
                .expect("Once receipt");
            assert_eq!(receipt.scope, ApprovalScope::Once);
            assert_eq!(lock(&replies.sent).last(), Some(&"once"));
            assert!(dir_ports.fence_open.load(Ordering::SeqCst), "{label}/once: Once leaves fence open");
            dir_ports.fence_open.store(false, Ordering::SeqCst);
        }
    }

    #[test]
    fn this_run_egress_permission_ends_on_data_clear_and_account_change_in_new_terminal_and_survives_engine_restart() {
        use crate::composition::egress::{EngineEgress, WayOut};
        use crate::composition::engine::EngineStart;
        use crate::runtime::resource_registry::CancelFlag;
        use codepuppy_contracts::entities::EnginePurpose;
        use codepuppy_platform::proxy::{GateVerdict, parse_request_head};
        use codepuppy_platform::{HostTarget, OsSecretSource};

        let egress_fixture = Egress::new();
        let desk = Arc::clone(&egress_fixture.desk);
        let engine_proxy = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), T1));
        let engine_egress = EngineEgress::new(engine_proxy, Some(desk.clone())).on(HostTarget::MacOs);

        let verdict_for = |out: &WayOut, authority: &str| -> GateVerdict {
            let bearer = out.credential.expose_secret();
            let raw = format!(
                "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Authorization: Bearer {bearer}\r\n\r\n"
            );
            let (idx, proxy) = {
                let state = lock(&desk.state);
                state
                    .servers
                    .iter()
                    .enumerate()
                    .find(|(_, (_, server))| server.port() == out.port)
                    .map(|(i, (proxy, _))| (i, Arc::clone(proxy)))
                    .expect("served proxy on port")
            };
            let gate = EgressGate::new(Arc::downgrade(&desk), idx);
            proxy.admit(raw.as_bytes(), &gate)
        };
        let approve_on_port = |out: &WayOut, host: &str| {
            let bearer = out.credential.expose_secret();
            let raw = format!(
                "CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\nProxy-Authorization: Bearer {bearer}\r\n\r\n"
            );
            let parsed = parse_request_head(raw.as_bytes()).unwrap();
            let (idx, fence) = {
                let state = lock(&desk.state);
                state
                    .servers
                    .iter()
                    .enumerate()
                    .find(|(_, (_, server))| server.port() == out.port)
                    .map(|(i, (proxy, _))| (i, proxy.current_fence()))
                    .unwrap()
            };
            let gate = EgressGate::new(Arc::downgrade(&desk), idx);
            let ctx = EgressRequestContext { lease: LeaseId::new(1), fence };
            let waiting = std::thread::spawn(move || gate.await_decision(&ctx, &parsed.target, &|| true));
            egress_fixture.held(1);
            let mut cards = egress_fixture.cards();
            let card = cards.pending()[0].presented();
            egress_fixture.answer(&mut cards, &card, ApprovalChoice::Once).unwrap();
            assert_eq!(waiting.join().unwrap(), ALLOWED);
        };

        let start = |account_epoch: u64, generation: u64| EngineStart {
            purpose: EnginePurpose::Interactive,
            account_epoch: AccountEpoch::new(account_epoch),
            generation: EngineGeneration::new(generation),
            cancel: CancelFlag::default(),
        };

        // 1) Engine approves `engine-run.example.com:443` for this run; plain engine restart keeps it.
        let eng1 = engine_egress.way_out(&start(1, 1)).unwrap().unwrap();
        approve_on_port(&eng1, "engine-run.example.com");
        let eng2 = engine_egress.way_out(&start(1, 2)).unwrap().unwrap();
        assert!(
            matches!(verdict_for(&eng2, "engine-run.example.com:443"), GateVerdict::Tunnel { .. }),
            "plain restart of the engine must keep for-this-run permission"
        );

        // 2) Terminal approves `term-clear.example.com:443` for this run; data clear (`reset`) ends it in a new terminal.
        let term1 = engine_egress.terminals_way_out().unwrap().unwrap();
        approve_on_port(&term1, "term-clear.example.com");
        assert!(matches!(verdict_for(&term1, "term-clear.example.com:443"), GateVerdict::Tunnel { .. }));

        engine_egress.reset();
        let term_after_clear = engine_egress.terminals_way_out().unwrap().unwrap();
        let after_clear = verdict_for(&term_after_clear, "term-clear.example.com:443");
        assert!(
            matches!(after_clear, GateVerdict::AwaitApproval { .. }),
            "new terminal after data clear must ask again instead of inheriting ThisRun, got {after_clear:?}"
        );

        // 3) Terminal approves `term-acct.example.com:443` for this run; account change ends it in a new terminal.
        let term2 = engine_egress.terminals_way_out().unwrap().unwrap();
        approve_on_port(&term2, "term-acct.example.com");
        assert!(matches!(verdict_for(&term2, "term-acct.example.com:443"), GateVerdict::Tunnel { .. }));

        engine_egress.account_changed(AccountEpoch::new(2));
        let term_after_acct = engine_egress.terminals_way_out().unwrap().unwrap();
        let after_acct = verdict_for(&term_after_acct, "term-acct.example.com:443");
        assert!(
            matches!(after_acct, GateVerdict::AwaitApproval { .. }),
            "new terminal after account change must ask again instead of inheriting ThisRun, got {after_acct:?}"
        );
        approve_on_port(&term_after_acct, "term-acct.example.com");
        assert!(
            matches!(verdict_for(&term_after_acct, "term-acct.example.com:443"), GateVerdict::Tunnel { .. }),
            "approving in the new terminal under the new account must succeed"
        );
    }

    #[test]
    fn waiterless_egress_card_is_settled_when_another_answer_allows_its_destination() {
        let egress = Egress::new();
        let a = to("a.example.com", 443);
        let b = to("b.example.com", 443);

        // Card A times out at 45s and remains open with zero waiters.
        let conn_a = egress.connect(&a);
        egress.held(1);
        let mut desk = egress.cards();
        egress.clock.advance_millis(45_000);
        assert_eq!(conn_a.join().unwrap(), TIMED_OUT);
        assert_eq!(egress.desk.held().len(), 1, "card A stays open with zero waiters");

        // Card B for another host of the same site (`example.com`) arrives and is answered AlwaysEverywhere.
        let conn_b = egress.connect(&b);
        egress.held(1);
        assert!(egress.follow(&mut desk));
        let card_b = desk.pending().iter().find(|card| card.title == "b.example.com:443").expect("card B").presented();
        egress.answer(&mut desk, &card_b, ApprovalChoice::AlwaysEverywhere).unwrap();
        assert_eq!(conn_b.join().unwrap(), ALLOWED);

        // Waiterless card A is now covered by `example.com` and must be settled automatically.
        assert!(
            egress.desk.held().is_empty(),
            "waiterless card A must be settled once example.com is allowed, left: {:?}",
            egress.desk.held()
        );
        egress.follow(&mut desk);
        assert!(desk.pending().is_empty(), "settled waiterless card must vanish from every chat");
    }

    #[test]
    fn answer_after_45s_deadline_never_lets_expired_connection_through_and_counts_for_next_try() {
        let egress = Egress::new();
        let target = to("late-answer.example.com", 443);

        // Hold first connection, advance clock to 45s deadline, and answer AlwaysEverywhere BEFORE waiting thread settles.
        let conn1 = egress.connect(&target);
        egress.held(1);
        let mut desk = egress.cards();
        let card = desk.pending()[0].presented();
        egress.clock.advance_millis(45_000);
        egress.answer(&mut desk, &card, ApprovalChoice::AlwaysEverywhere).unwrap();

        assert_eq!(
            conn1.join().unwrap(),
            TIMED_OUT,
            "an answer arriving at or after the 45s deadline must NOT let the expired connection through"
        );
        assert_eq!(
            egress.connect(&target).join().unwrap(),
            ALLOWED,
            "the late Always answer must still count for the next connection try"
        );
    }

    #[test]
    fn ambiguous_rule_save_reads_back_from_disk_and_takes_rule_out_on_subsequent_deny_across_restart() {
        use codepuppy_contracts::primitives::AmbiguousCause;
        use codepuppy_permissions::directory_fence::{
            DirectoryStat, DirectoryStatFailure, DirectoryTargetIdentity, DirectoryTargets, FenceGrantFailure,
        };
        use codepuppy_permissions::rules::{AccountPartition, CapabilityRule};
        use codepuppy_storage::io::WriteHardening;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct UnsyncedDirHardening;
        impl WriteHardening for UnsyncedDirHardening {
            fn restrict_to_owner(&self, _: &Path) -> std::io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> std::io::Result<()> {
                Err(std::io::ErrorKind::Other.into())
            }
        }

        let root = TestRoot::new("obs2-ambiguous");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.path.clone()).unwrap() };
        let resolved = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap().layout;
        let unsure_policy = PolicyJsonStores::new(&resolved, Arc::new(UnsyncedDirHardening));
        let clean_policy = root.policy.clone();
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000));
        let replies = Arc::new(Replies::default());
        let port: Arc<dyn ApprovalReplyPort> = replies.clone();
        let origin = ApprovalOrigin {
            project: ProjectId::new("prj_1").unwrap(),
            workspace: WorkspaceId::new("wsp_1").unwrap(),
            directory: CanonicalDirectory::new("/work/repo").unwrap(),
            engines: Some(ProjectId::new("eng_1").unwrap()),
        };
        let always = || ApprovalChoice::Always { project: origin.project.clone(), workspace_key: "wsp_1".to_owned() };

        // 1) Atomic rename landed on disk, only directory sync returned Ambiguous: read-back confirms `there = saved`.
        let mut desk = ApprovalDesk::new(host_fence(), Some(root.journal.clone()));
        let shell_facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::shell").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Shell { program: "cargo".to_owned() },
            normalized_resources: vec!["cargo check".to_owned()],
            binding_evidence_digest: None,
            workspace_directory: Some(origin.directory.clone()),
            target_identity: None,
        };
        let req1 = ApprovalRequestId::new("per_obs2_saved").unwrap();
        desk.ask(req1.clone(), session("ses_a"), shell_facts.clone(), "cargo check".to_owned(), host_fence(), &clock)
            .unwrap();
        desk.bind_origin(&req1, Some(origin.clone()));
        let card1 = desk.pending().last().unwrap().presented();
        let receipt = decide(&mut desk, &card1, always(), &unsure_policy, Some(&port), &clock)
            .expect("ambiguous directory sync after rename landed on disk must succeed via read-back");
        assert!(receipt.is_some());
        assert_eq!(lock(&replies.sent).as_slice(), ["once"]);

        // 2) Folder save wrote to disk and returned Ambiguous while read-back itself could not confirm yet;
        // user sees failure and clicks Deny -> rule is taken out of disk across a restart!
        struct FlickeringFolderPorts<'a> {
            stores: &'a PolicyJsonStores,
            flicker: AtomicBool,
        }
        impl DirectoryApprovalPorts for FlickeringFolderPorts<'_> {
            fn restat(&self, path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
                Ok(DirectoryStat {
                    canonical_dir: CanonicalDirectory::new(path).unwrap(),
                    device_id: 1,
                    inode_id: 2,
                    is_there: true,
                })
            }
            fn grant_fence_directories(
                &self,
                _: &[CanonicalDirectory],
                _: &EpochFence,
            ) -> Result<(), MutationFailure<FenceGrantFailure>> {
                Ok(())
            }
            fn revoke_fence_directories(
                &self,
                _: &[CanonicalDirectory],
                _: &EpochFence,
            ) -> Result<(), MutationFailure<FenceGrantFailure>> {
                Ok(())
            }
            fn persist_folder_rules(
                &self,
                scope: &ApprovalScope,
                rules: &[CapabilityRule],
            ) -> Result<AddedCapabilityRules, PersistRulesFailure> {
                let project = crate::composition::local::ProjectDirectoryApprovals {
                    local: crate::composition::local::LocalDirectoryApprovals { stores: self.stores, account: None },
                    engines: Some(ProjectId::new("eng_1").unwrap()),
                    engine: None,
                };
                let added = project.persist_folder_rules(scope, rules)?;
                if self.flicker.load(Ordering::SeqCst) {
                    return Err(PersistRulesFailure::Unconfirmed {
                        failure: MutationFailure::Ambiguous {
                            correlation_id: String::from("dir-sync"),
                            cause: AmbiguousCause::Transport,
                        },
                        added,
                    });
                }
                Ok(added)
            }
            fn rollback_folder_rules(
                &self,
                added: &AddedCapabilityRules,
            ) -> Result<(), MutationFailure<StorageFailure>> {
                if self.flicker.load(Ordering::SeqCst) {
                    return Err(MutationFailure::definite(StorageFailure::StorageFull));
                }
                let project = crate::composition::local::ProjectDirectoryApprovals {
                    local: crate::composition::local::LocalDirectoryApprovals { stores: self.stores, account: None },
                    engines: Some(ProjectId::new("eng_1").unwrap()),
                    engine: None,
                };
                project.rollback_folder_rules(added)
            }
        }

        let dir_target = DirectoryTargetIdentity {
            requested_path: String::from("/work/ambig-out"),
            canonical_dir: CanonicalDirectory::new("/work/ambig-out").unwrap(),
            device_id: 1,
            inode_id: 2,
            is_there: true,
            is_protected_subpath: false,
        };
        let dir_facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::write").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Write,
            normalized_resources: vec![String::from("/work/ambig-out/*")],
            binding_evidence_digest: None,
            workspace_directory: Some(origin.directory.clone()),
            target_identity: DirectoryTargets::new(vec![dir_target]),
        };
        let req2 = ApprovalRequestId::new("per_obs2_deny").unwrap();
        desk.ask(req2.clone(), session("ses_a"), dir_facts, "ambig-out".to_owned(), host_fence(), &clock).unwrap();
        desk.bind_origin(&req2, Some(origin.clone()));
        let card2 = desk.pending().last().unwrap().presented();
        let flickering = FlickeringFolderPorts { stores: &clean_policy, flicker: AtomicBool::new(true) };
        let protected = ProtectedRoots::default();
        let stores = DecisionStores {
            policy: &clean_policy,
            tools: None,
            replies: Some(&port),
            directory: &flickering,
            protected: &protected,
        };
        assert_eq!(
            desk.decide(&card2, always(), &DecisionContext { account: None }, &stores, &clock, &*IDS),
            Err(ApprovalError::Permissions(PermissionsError::SaveFailed))
        );
        // The bytes actually landed on disk before the ambiguous error!
        assert_eq!(
            clean_policy.folders_of(&AccountPartition::Anonymous),
            [CanonicalDirectory::new("/work/ambig-out").unwrap()]
        );
        // User now clicks Deny: the unconfirmed persistent folder rule must be taken back out of disk!
        flickering.flicker.store(false, Ordering::SeqCst);
        assert_eq!(
            desk.decide(&card2, ApprovalChoice::Deny, &DecisionContext { account: None }, &stores, &clock, &*IDS),
            Ok(None)
        );
        // Reopening stores on the same data root (as after a restart) finds NO folder rule left behind!
        let reopened = PolicyJsonStores::new(&resolved, Arc::new(crate::composition::PlatformWriteHardening));
        assert!(
            reopened.folders_of(&AccountPartition::Anonymous).is_empty(),
            "Deny after an ambiguous folder-rule save must take the rule out of disk across a restart"
        );
    }

    #[test]
    fn unconfirmed_always_followed_by_allow_once_rolls_back_disk_rule_across_restart() {
        use codepuppy_contracts::primitives::AmbiguousCause;
        use codepuppy_permissions::directory_fence::{
            DirectoryStat, DirectoryStatFailure, DirectoryTargetIdentity, DirectoryTargets, FenceGrantFailure,
        };
        use codepuppy_permissions::rules::{AccountPartition, CapabilityRule};
        use codepuppy_storage::io::WriteHardening;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct FlickeringFolderOncePorts<'a> {
            stores: &'a PolicyJsonStores,
            flicker: AtomicBool,
        }
        impl DirectoryApprovalPorts for FlickeringFolderOncePorts<'_> {
            fn restat(&self, path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
                Ok(DirectoryStat {
                    canonical_dir: CanonicalDirectory::new(path).unwrap(),
                    device_id: 1,
                    inode_id: 3,
                    is_there: true,
                })
            }
            fn grant_fence_directories(
                &self,
                _: &[CanonicalDirectory],
                _: &EpochFence,
            ) -> Result<(), MutationFailure<FenceGrantFailure>> {
                Ok(())
            }
            fn revoke_fence_directories(
                &self,
                _: &[CanonicalDirectory],
                _: &EpochFence,
            ) -> Result<(), MutationFailure<FenceGrantFailure>> {
                Ok(())
            }
            fn persist_folder_rules(
                &self,
                scope: &ApprovalScope,
                rules: &[CapabilityRule],
            ) -> Result<AddedCapabilityRules, PersistRulesFailure> {
                let project = crate::composition::local::ProjectDirectoryApprovals {
                    local: crate::composition::local::LocalDirectoryApprovals { stores: self.stores, account: None },
                    engines: Some(ProjectId::new("eng_1").unwrap()),
                    engine: None,
                };
                let added = project.persist_folder_rules(scope, rules)?;
                if self.flicker.load(Ordering::SeqCst) {
                    return Err(PersistRulesFailure::Unconfirmed {
                        failure: MutationFailure::Ambiguous {
                            correlation_id: String::from("dir-sync"),
                            cause: AmbiguousCause::Transport,
                        },
                        added,
                    });
                }
                Ok(added)
            }
            fn rollback_folder_rules(
                &self,
                added: &AddedCapabilityRules,
            ) -> Result<(), MutationFailure<StorageFailure>> {
                if self.flicker.load(Ordering::SeqCst) {
                    return Err(MutationFailure::definite(StorageFailure::StorageFull));
                }
                let project = crate::composition::local::ProjectDirectoryApprovals {
                    local: crate::composition::local::LocalDirectoryApprovals { stores: self.stores, account: None },
                    engines: Some(ProjectId::new("eng_1").unwrap()),
                    engine: None,
                };
                project.rollback_folder_rules(added)
            }
        }

        struct HideOnSyncHardening {
            hide: AtomicBool,
        }
        impl WriteHardening for HideOnSyncHardening {
            fn restrict_to_owner(&self, _: &Path) -> std::io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, dir: &Path) -> std::io::Result<()> {
                if self.hide.load(Ordering::SeqCst) {
                    run_tool("/bin/chmod", &["000", &dir.to_string_lossy()], &std::env::temp_dir());
                    return Err(std::io::ErrorKind::Other.into());
                }
                Ok(())
            }
        }

        let root = TestRoot::new("c5-once-rollback");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.path.clone()).unwrap() };
        let resolved = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap().layout;
        let clean_policy = root.policy.clone();
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000));
        let replies = Arc::new(Replies::default());
        let port: Arc<dyn ApprovalReplyPort> = replies.clone();
        let origin = ApprovalOrigin {
            project: ProjectId::new("prj_1").unwrap(),
            workspace: WorkspaceId::new("wsp_1").unwrap(),
            directory: CanonicalDirectory::new("/work/repo").unwrap(),
            engines: Some(ProjectId::new("eng_1").unwrap()),
        };
        let always = || ApprovalChoice::Always { project: origin.project.clone(), workspace_key: "wsp_1".to_owned() };

        // 1) Folder-write card: Always lands on disk with Ambiguous error, user switches to Once -> rule gone across restart!
        let mut desk = ApprovalDesk::new(host_fence(), Some(root.journal.clone()));
        let dir_target = DirectoryTargetIdentity {
            requested_path: String::from("/work/only-once"),
            canonical_dir: CanonicalDirectory::new("/work/only-once").unwrap(),
            device_id: 1,
            inode_id: 3,
            is_there: true,
            is_protected_subpath: false,
        };
        let dir_facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::write").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Write,
            normalized_resources: vec![String::from("/work/only-once/*")],
            binding_evidence_digest: None,
            workspace_directory: Some(origin.directory.clone()),
            target_identity: DirectoryTargets::new(vec![dir_target]),
        };
        let req_dir = ApprovalRequestId::new("per_c5_dir").unwrap();
        desk.ask(req_dir.clone(), session("ses_a"), dir_facts, "only-once".to_owned(), host_fence(), &clock).unwrap();
        desk.bind_origin(&req_dir, Some(origin.clone()));
        let card_dir = desk.pending().last().unwrap().presented();
        let flickering = FlickeringFolderOncePorts { stores: &clean_policy, flicker: AtomicBool::new(true) };
        let protected = ProtectedRoots::default();
        let stores = DecisionStores {
            policy: &clean_policy,
            tools: None,
            replies: Some(&port),
            directory: &flickering,
            protected: &protected,
        };
        assert_eq!(
            desk.decide(&card_dir, always(), &DecisionContext { account: None }, &stores, &clock, &*IDS),
            Err(ApprovalError::Permissions(PermissionsError::SaveFailed))
        );
        flickering.flicker.store(false, Ordering::SeqCst);
        let once_receipt = desk
            .decide(&card_dir, ApprovalChoice::Once, &DecisionContext { account: None }, &stores, &clock, &*IDS)
            .unwrap()
            .unwrap();
        assert_eq!(once_receipt.scope, ApprovalScope::Once);

        // 2) Generic shell card: Always lands on disk with Ambiguous error, user switches to Once -> rule gone across restart!
        let hide_hardening = Arc::new(HideOnSyncHardening { hide: AtomicBool::new(true) });
        let flickering_policy = PolicyJsonStores::new(&resolved, hide_hardening.clone());
        let policy_dir = flickering_policy.path(PolicyDocument::CapabilityRules).parent().unwrap().to_path_buf();
        let shell_facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::shell").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Shell { program: "cargo".to_owned() },
            normalized_resources: vec!["cargo check".to_owned()],
            binding_evidence_digest: None,
            workspace_directory: Some(origin.directory.clone()),
            target_identity: None,
        };
        let req_sh = ApprovalRequestId::new("per_c5_sh").unwrap();
        desk.ask(req_sh.clone(), session("ses_a"), shell_facts, "cargo check".to_owned(), host_fence(), &clock)
            .unwrap();
        desk.bind_origin(&req_sh, Some(origin.clone()));
        let card_sh = desk.pending().last().unwrap().presented();
        assert_eq!(
            decide(&mut desk, &card_sh, always(), &flickering_policy, Some(&port), &clock),
            Err(ApprovalError::Permissions(PermissionsError::SaveFailed))
        );
        hide_hardening.hide.store(false, Ordering::SeqCst);
        run_tool("/bin/chmod", &["700", &policy_dir.to_string_lossy()], &std::env::temp_dir());
        let sh_receipt =
            decide(&mut desk, &card_sh, ApprovalChoice::Once, &clean_policy, Some(&port), &clock).unwrap().unwrap();
        assert_eq!(sh_receipt.scope, ApprovalScope::Once);

        let reopened = PolicyJsonStores::new(&resolved, Arc::new(crate::composition::PlatformWriteHardening));
        assert!(
            reopened.folders_of(&AccountPartition::Anonymous).is_empty(),
            "switching from failed Always to Once must roll back the persisted folder rule across restart"
        );
        let partitions = partitions_of(
            &ApprovalScope::Project { project_id: origin.project, workspace_key: "wsp_1".to_owned() },
            None,
            origin.engines,
        );
        assert!(
            reopened.rules().unwrap().grants_in(&partitions).is_empty(),
            "switching from failed Always to Once must roll back the persisted command rule across restart"
        );
    }

    #[test]
    fn persisted_rule_followed_by_journal_failure_is_rolled_back_on_subsequent_deny_across_restart() {
        use codepuppy_storage::io::WriteHardening;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct UnsyncedDirHardening;
        impl WriteHardening for UnsyncedDirHardening {
            fn restrict_to_owner(&self, _: &Path) -> std::io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> std::io::Result<()> {
                Err(std::io::ErrorKind::Other.into())
            }
        }
        struct FailingJournalHardening {
            fail: AtomicBool,
        }
        impl WriteHardening for FailingJournalHardening {
            fn restrict_to_owner(&self, _: &Path) -> std::io::Result<()> {
                if self.fail.load(Ordering::SeqCst) {
                    return Err(std::io::ErrorKind::PermissionDenied.into());
                }
                Ok(())
            }
            fn sync_directory(&self, _: &Path) -> std::io::Result<()> {
                Ok(())
            }
        }

        let root = TestRoot::new("c6-journal-fail");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.path.clone()).unwrap() };
        let resolved = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap().layout;
        let unsure_policy = PolicyJsonStores::new(&resolved, Arc::new(UnsyncedDirHardening));
        let journal_hardening = Arc::new(FailingJournalHardening { fail: AtomicBool::new(true) });
        let journal = ApprovalDecisionJournalStore::new(&resolved, journal_hardening.clone());
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000));
        let replies = Arc::new(Replies::default());
        let port: Arc<dyn ApprovalReplyPort> = replies.clone();
        let origin = ApprovalOrigin {
            project: ProjectId::new("prj_1").unwrap(),
            workspace: WorkspaceId::new("wsp_1").unwrap(),
            directory: CanonicalDirectory::new("/work/repo").unwrap(),
            engines: Some(ProjectId::new("eng_1").unwrap()),
        };

        let mut desk = ApprovalDesk::new(host_fence(), Some(journal));
        let shell_facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::shell").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Shell { program: "cargo".to_owned() },
            normalized_resources: vec!["cargo check".to_owned()],
            binding_evidence_digest: None,
            workspace_directory: Some(origin.directory.clone()),
            target_identity: None,
        };
        let req = ApprovalRequestId::new("per_c6").unwrap();
        desk.ask(req.clone(), session("ses_a"), shell_facts.clone(), "cargo check".to_owned(), host_fence(), &clock)
            .unwrap();
        desk.bind_origin(&req, Some(origin.clone()));
        let card = desk.pending().last().unwrap().presented();
        let always = ApprovalChoice::Always { project: origin.project.clone(), workspace_key: "wsp_1".to_owned() };

        // Policy directory-sync fails but read-back confirms rule on disk; THEN journal write fails -> SaveFailed!
        assert_eq!(
            decide(&mut desk, &card, always, &unsure_policy, Some(&port), &clock),
            Err(ApprovalError::Permissions(PermissionsError::SaveFailed))
        );
        // Storage heals; user clicks Deny -> the rule written during the failed Always must be withdrawn!
        journal_hardening.fail.store(false, Ordering::SeqCst);
        assert_eq!(decide(&mut desk, &card, ApprovalChoice::Deny, &root.policy, Some(&port), &clock), Ok(None));

        let reopened = PolicyJsonStores::new(&resolved, Arc::new(crate::composition::PlatformWriteHardening));
        let mut restarted_desk = ApprovalDesk::new(host_fence(), Some(root.journal.clone()));
        let req2 = ApprovalRequestId::new("per_c6_next").unwrap();
        restarted_desk
            .ask(req2.clone(), session("ses_a"), shell_facts, "cargo check".to_owned(), host_fence(), &clock)
            .unwrap();
        restarted_desk.bind_origin(&req2, Some(origin.clone()));
        restarted_desk.look_up_rule(&req2, None, &reopened);
        assert!(
            !restarted_desk.get(&req2).unwrap().remembered,
            "Deny after post-readback journal failure must withdraw `cargo check` across restart"
        );
    }

    #[test]
    fn rollback_of_unsettled_compound_command_preserves_previously_allowed_rules_across_restart() {
        use codepuppy_storage::io::WriteHardening;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct HideOnSyncHardening {
            hide: AtomicBool,
        }
        impl WriteHardening for HideOnSyncHardening {
            fn restrict_to_owner(&self, _: &Path) -> std::io::Result<()> {
                Ok(())
            }
            fn sync_directory(&self, dir: &Path) -> std::io::Result<()> {
                if self.hide.load(Ordering::SeqCst) {
                    run_tool("/bin/chmod", &["000", &dir.to_string_lossy()], &std::env::temp_dir());
                    return Err(std::io::ErrorKind::Other.into());
                }
                Ok(())
            }
        }

        let root = TestRoot::new("c7-preserve-prior");
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.path.clone()).unwrap() };
        let resolved = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap().layout;
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000));
        let replies = Arc::new(Replies::default());
        let port: Arc<dyn ApprovalReplyPort> = replies.clone();
        let origin = ApprovalOrigin {
            project: ProjectId::new("prj_1").unwrap(),
            workspace: WorkspaceId::new("wsp_1").unwrap(),
            directory: CanonicalDirectory::new("/work/repo").unwrap(),
            engines: Some(ProjectId::new("eng_1").unwrap()),
        };
        let always = || ApprovalChoice::Always { project: origin.project.clone(), workspace_key: "wsp_1".to_owned() };

        // 1) Project permanently allows `cargo test` first.
        let mut desk = ApprovalDesk::new(host_fence(), Some(root.journal.clone()));
        let prior_facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::shell").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Shell { program: "cargo".to_owned() },
            normalized_resources: vec!["cargo test".to_owned()],
            binding_evidence_digest: None,
            workspace_directory: Some(origin.directory.clone()),
            target_identity: None,
        };
        let req_prior = ApprovalRequestId::new("per_c7_prior").unwrap();
        desk.ask(req_prior.clone(), session("ses_a"), prior_facts, "cargo test".to_owned(), host_fence(), &clock)
            .unwrap();
        desk.bind_origin(&req_prior, Some(origin.clone()));
        let card_prior = desk.pending().last().unwrap().presented();
        decide(&mut desk, &card_prior, always(), &root.policy, Some(&port), &clock).unwrap();

        // 2) Compound command `cargo test && cargo fmt`: Always lands on disk, read-back temporarily fails, then user clicks Deny.
        clock.advance_millis(5_000);
        let hide_hardening = Arc::new(HideOnSyncHardening { hide: AtomicBool::new(true) });
        let flickering_policy = PolicyJsonStores::new(&resolved, hide_hardening.clone());
        let policy_dir = flickering_policy.path(PolicyDocument::CapabilityRules).parent().unwrap().to_path_buf();
        let compound_facts = ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::shell").unwrap(),
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::Shell { program: "cargo".to_owned() },
            normalized_resources: vec!["cargo test".to_owned(), "cargo fmt".to_owned()],
            binding_evidence_digest: None,
            workspace_directory: Some(origin.directory.clone()),
            target_identity: None,
        };
        let req_cmp = ApprovalRequestId::new("per_c7_cmp").unwrap();
        desk.ask(
            req_cmp.clone(),
            session("ses_a"),
            compound_facts,
            "cargo test && fmt".to_owned(),
            host_fence(),
            &clock,
        )
        .unwrap();
        desk.bind_origin(&req_cmp, Some(origin.clone()));
        let card_cmp = desk.pending().last().unwrap().presented();
        assert_eq!(
            decide(&mut desk, &card_cmp, always(), &flickering_policy, Some(&port), &clock),
            Err(ApprovalError::Permissions(PermissionsError::SaveFailed))
        );

        hide_hardening.hide.store(false, Ordering::SeqCst);
        run_tool("/bin/chmod", &["700", &policy_dir.to_string_lossy()], &std::env::temp_dir());
        assert_eq!(decide(&mut desk, &card_cmp, ApprovalChoice::Deny, &root.policy, Some(&port), &clock), Ok(None));

        let reopened = PolicyJsonStores::new(&resolved, Arc::new(crate::composition::PlatformWriteHardening));
        let partitions = partitions_of(
            &ApprovalScope::Project { project_id: origin.project, workspace_key: "wsp_1".to_owned() },
            None,
            origin.engines,
        );
        let kept: Vec<String> =
            reopened.rules().unwrap().grants_in(&partitions).into_iter().map(|g| g.resource.clone()).collect();
        assert_eq!(
            kept,
            [String::from("cargo test")],
            "rolling back unsettled compound command must remove `cargo fmt` and preserve pre-existing `cargo test`"
        );
    }

    #[test]
    fn hold_reads_deadline_clock_under_state_lock_so_paused_waiter_never_admits_late_approval() {
        use codepuppy_contracts::ports::MonotonicInstant;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct InterleavingClock {
            inner: Arc<ManualClock>,
            armed: AtomicBool,
            saw_locked_read: AtomicBool,
            on_unlocked_read: Mutex<Option<Box<dyn FnOnce() + Send>>>,
            state_is_unlocked: Mutex<Option<Box<dyn Fn() -> bool + Send + Sync>>>,
        }
        impl ClockPort for InterleavingClock {
            fn now_utc(&self) -> UtcTimestamp {
                self.inner.now_utc()
            }
            fn monotonic(&self) -> MonotonicInstant {
                let before = self.inner.monotonic();
                if self.armed.load(Ordering::SeqCst) {
                    let unlocked = lock(&self.state_is_unlocked).as_ref().is_some_and(|check| check());
                    if unlocked && self.armed.swap(false, Ordering::SeqCst) {
                        if let Some(fire) = lock(&self.on_unlocked_read).take() {
                            fire();
                        }
                        return before;
                    }
                    self.saw_locked_read.store(true, Ordering::SeqCst);
                }
                before
            }
        }

        let root = TestRoot::new("d8-lock-clock");
        let manual = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000)));
        let clock = Arc::new(InterleavingClock {
            inner: Arc::clone(&manual),
            armed: AtomicBool::new(false),
            saw_locked_read: AtomicBool::new(false),
            on_unlocked_read: Mutex::new(None),
            state_is_unlocked: Mutex::new(None),
        });
        let ids = Arc::new(SequentialIdMint::default());
        let egress_desk =
            EgressDesk::new(root.policy.clone(), clock.clone(), ids, Arc::new(DirectDialer::default()), [9; 16]);
        let weak_for_probe = Arc::downgrade(&egress_desk);
        *lock(&clock.state_is_unlocked) =
            Some(Box::new(move || weak_for_probe.upgrade().is_some_and(|d| d.state.try_lock().is_ok())));

        let proxy = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), T1));
        egress_desk.listen(&proxy, T1).unwrap();
        let lease = proxy.mint_engine_lease(T1).unwrap().lease;
        let target = to("race-45s.example.com", 443);

        let gate = EgressGate::new(Arc::downgrade(&egress_desk), 0);
        let context = EgressRequestContext { lease, fence: T1 };
        let ready_for_44999 = Arc::new(AtomicBool::new(false));
        let ready_clone = Arc::clone(&ready_for_44999);
        let clock_for_wait = Arc::clone(&clock);
        let manual_for_wait = Arc::clone(&manual);
        let egress_for_wait = Arc::clone(&egress_desk);

        let waiter = std::thread::spawn(move || {
            gate.await_decision(&context, &target, &|| {
                if ready_clone.swap(false, Ordering::SeqCst) {
                    let manual_inner = Arc::clone(&manual_for_wait);
                    let egress_inner = Arc::clone(&egress_for_wait);
                    let clock_inner = Arc::clone(&clock_for_wait);
                    let approve_at_45001 = move || {
                        manual_inner.advance_millis(2);
                        let mut cards = ApprovalDesk::new(host_fence(), None);
                        cards.serve_egress(Arc::clone(&egress_inner));
                        let shown = BTreeSet::from([session("ses_a")]);
                        cards.follow_held(&shown, &host_fence(), clock_inner.as_ref());
                        let card = cards.pending()[0].presented();
                        decide(
                            &mut cards,
                            &card,
                            ApprovalChoice::AlwaysEverywhere,
                            &egress_inner.documents,
                            None,
                            clock_inner.as_ref(),
                        )
                        .unwrap();
                    };
                    *lock(&clock_for_wait.on_unlocked_read) = Some(Box::new(approve_at_45001));
                    clock_for_wait.armed.store(true, Ordering::SeqCst);
                }
                true
            })
        });

        for _ in 0..500 {
            if lock(&egress_desk.state).policy.waiting_count() == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(lock(&egress_desk.state).policy.waiting_count(), 1);
        manual.advance_millis(44_999);
        ready_for_44999.store(true, Ordering::SeqCst);
        egress_desk.changed.notify_all();

        for _ in 0..500 {
            if !ready_for_44999.load(Ordering::SeqCst)
                && (!clock.armed.load(Ordering::SeqCst) || clock.saw_locked_read.load(Ordering::SeqCst))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            clock.saw_locked_read.load(Ordering::SeqCst),
            "poll_hold must read monotonic time while holding the EgressDesk state lock"
        );
        if clock.armed.swap(false, Ordering::SeqCst)
            && let Some(fire) = lock(&clock.on_unlocked_read).take()
        {
            fire();
        }

        let target_again = to("race-45s.example.com", 443);
        assert_eq!(
            waiter.join().unwrap(),
            TIMED_OUT,
            "waiter paused at 44,999ms before acquiring state lock must NOT admit an approval given at 45,001ms"
        );
        let gate_next = EgressGate::new(Arc::downgrade(&egress_desk), 0);
        assert_eq!(
            gate_next.decide(&EgressRequestContext { lease, fence: T1 }, &target_again),
            ALLOWED,
            "late Always at 45,001ms still counts for the next try"
        );
    }
}
