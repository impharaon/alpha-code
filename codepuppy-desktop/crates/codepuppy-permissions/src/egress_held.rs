//! State machine of outbound connections held at the egress proxies (SPEC-tool-network-egress).
//!
//! Takes proxy identities, destinations, site documents, running session work and monotonic/UTC time,
//! and answers with gate verdicts, open card facts, engine side-notices and pass log records.
//! Waiting threads, loopback sockets and document writes stay in the host adapter.

use std::collections::BTreeMap;
use std::sync::Arc;

use codepuppy_contracts::entities::{
    AccountEpoch, ApprovalRequestId, CanonicalToolId, DecisionId, EngineGeneration, IdError, ToolOrigin,
};
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{EpochFence, LeaseId, UtcTimestamp};

use crate::egress_cua::{EgressDestination, EgressError, EgressPolicy, PassBasis};
use crate::egress_documents::{
    EgressDialRecord, EgressDialResult, EgressLogRecord, EgressPassBasis, EgressPassRecord, EgressSitesDocument,
};
use crate::egress_notice::{EgressNotice, EgressTold, EgressWord};
use crate::fingerprint::{ApprovalAction, ApprovalFacts};
use crate::network_activity::RunningWork;
use crate::rules::{RuleEffect, SavedAt};

/// How long a held connection waits for the user (45 s). Then it is refused, never let through.
pub const HELD_CONNECTION_MILLIS: u64 = 45_000;

/// Names `host` and `port` as an approval card and settings row show them.
pub fn egress_place(host: &str, port: u16) -> String {
    if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }
}

/// A connection the egress proxy holds until the user decides about its destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldConnection {
    pub request: ApprovalRequestId,
    pub destination: EgressDestination,
    /// True while no chat runs tools in the engine (SPEC-tool-network-egress AC-14).
    pub idle: bool,
}

impl HeldConnection {
    pub fn title(&self) -> String {
        egress_place(self.destination.host(), self.destination.port())
    }

    pub fn facts(&self) -> Result<ApprovalFacts, IdError> {
        Ok(ApprovalFacts {
            canonical_tool_id: CanonicalToolId::new("builtin::network")?,
            origin: ToolOrigin::Builtin,
            namespace: None,
            action: ApprovalAction::NetworkTunnel { destination: self.destination.clone() },
            normalized_resources: vec![self.title()],
            binding_evidence_digest: None,
            workspace_directory: None,
            target_identity: None,
        })
    }
}

/// The `(account_epoch, engine_generation)` identity of an egress proxy lease.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EgressProxyIdentity {
    pub account_epoch: AccountEpoch,
    pub engine_generation: EngineGeneration,
}

impl EgressProxyIdentity {
    /// Account-scoped fence for "for this run" egress leases (SPEC-tool-network-egress BR-04/BR-14/AC-18):
    /// leases survive engine generation replacements and clear only on account change, explicit revoke or quit.
    pub const fn account_fence(self) -> EpochFence {
        EpochFence {
            account_epoch: self.account_epoch,
            engine_generation: EngineGeneration::new(0),
            workspace_id: None,
        }
    }
}

/// Domain verdict for an outbound connection at a served proxy slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeldGateVerdict {
    Approved,
    AllowPublic(Vouched),
    NeedsApproval { host: String, port: u16 },
    DenyUnregistered,
    DenyUser,
    DenyTimeout,
    DenyUnavailable,
}

/// What let a connection pass that nobody was asked about, as it was when the connection was judged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vouched {
    basis: Arc<EgressPassBasis>,
    /// The last number that was forgotten by then.
    after: u64,
}

/// What the user let through for this application run under the active account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunGrant {
    pub lease: LeaseId,
    pub destination: EgressDestination,
    pub at: UtcTimestamp,
}

/// Aggregated connections to one destination that a tier let through without asking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassedDestination {
    pub host: String,
    pub port: u16,
    pub count: usize,
    pub first: SavedAt,
    pub last: SavedAt,
}

/// Aggregates pass log records by `(host, port)` in deterministic order.
pub fn summarize_passes<'a>(records: impl IntoIterator<Item = &'a EgressPassRecord>) -> Vec<PassedDestination> {
    let mut passes: BTreeMap<(String, u16), PassedDestination> = BTreeMap::new();
    for record in records {
        let (host, port, at) = (record.host().to_owned(), record.port(), record.at().clone());
        let known = passes.entry((host.clone(), port)).or_insert_with(|| PassedDestination {
            host,
            port,
            count: 0,
            first: at.clone(),
            last: at.clone(),
        });
        known.count += 1;
        known.first = known.first.clone().min(at.clone());
        known.last = known.last.clone().max(at);
    }
    passes.into_values().collect()
}

/// The question about one destination, and the connections that wait for its answer.
#[cfg_attr(test, derive(Clone))]
struct Question {
    held: HeldConnection,
    told: EgressTold,
    proxy: usize,
    fence: EgressProxyIdentity,
    waiting: usize,
    /// True once at least one open chat has been shown a card for this question (`network-egress-approval.ts:294`).
    seen: bool,
    allowed: Option<bool>,
    decided_at: Option<MonotonicInstant>,
}

/// Which running engine hears side-notices about unapproved connections on its proxy, and what runs in it.
#[cfg_attr(test, derive(Clone))]
struct Hearer {
    engine: EngineGeneration,
    proxy: usize,
    running: Vec<RunningWork>,
}

impl Hearer {
    fn hears(&self, proxy: usize, fence: EgressProxyIdentity) -> bool {
        (proxy, fence.engine_generation) == (self.proxy, self.engine)
    }

    fn hear(&self, question: &mut Question, word: EgressWord) -> Option<EgressNotice> {
        self.hears(question.proxy, question.fence).then(|| question.told.say(word, &self.running)).flatten()
    }
}

impl Question {
    fn answered(&mut self, is_allowed: bool, now: MonotonicInstant) {
        self.allowed = Some(is_allowed);
        self.decided_at = Some(now);
    }
}

/// Pure state machine of held outbound connections, proxy policies, site rules and engine notices.
#[derive(Default)]
#[cfg_attr(test, derive(Clone))]
pub struct EgressState {
    /// The latest identity seen on each proxy that is served: an engine that is gone never comes back.
    served: Vec<EgressProxyIdentity>,
    /// The site rules and what was allowed for this run, for every proxy alike (BR-04, BR-14). It is the account's, so
    /// it outlives an engine. `None` until a proxy is served.
    policy: Option<EgressPolicy>,
    hearer: Option<Hearer>,
    /// `None` until the sites document was read, and while it cannot be.
    sites: Option<EgressSitesDocument>,
    questions: Vec<Question>,
    /// The engine that said last whether connections pass without a question.
    vouching: Option<EngineGeneration>,
    /// Why they do and since when; `None` while they do not.
    vouched: Option<(Vouched, MonotonicInstant)>,
    has_running_work: bool,
    /// Numbers the connections that were let through without a question.
    passes: u64,
    /// The last number of before the last data clear: what goes back to it or to one before is told of no more.
    forgotten: u64,
    /// Lines of the pass log that are not on disk yet.
    unlogged: Vec<EgressLogRecord>,
    /// Where the whole lines of the pass log end; `None` until it was read.
    log_end: Option<usize>,
    /// The disk may hold other sites than [`Self::sites`]: the last change did not reach it, or was not to count.
    has_unsaved_sites: bool,
    approvals: u64,
    /// Counts changes of what the settings page lists.
    revision: u64,
}

impl EgressState {
    pub const fn sites(&self) -> Option<&EgressSitesDocument> {
        self.sites.as_ref()
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether the last change of the sites `is_saved`.
    pub const fn sites_saved(&mut self, is_saved: bool) {
        self.has_unsaved_sites = !is_saved;
        self.revision += 1;
    }

    pub const fn has_unsaved_sites(&self) -> bool {
        self.has_unsaved_sites
    }

    pub const fn served_len(&self) -> usize {
        self.served.len()
    }

    /// Total number of connections currently waiting across all open questions.
    pub fn waiting_count(&self) -> usize {
        self.questions.iter().map(|question| question.waiting).sum()
    }

    /// Registers a new served proxy slot under `fence`. What is allowed already is allowed there too.
    pub fn register_proxy(&mut self, fence: EgressProxyIdentity) -> Result<usize, EgressError> {
        if self.policy.is_none() {
            let rules = self.sites.iter().flat_map(|sites| sites.sites());
            let rules = rules.filter_map(|record| record.site.rule().ok());
            self.policy = Some(EgressPolicy::new(fence.account_fence(), rules, u32::MAX)?);
        }
        self.served.push(fence);
        Ok(self.served.len() - 1)
    }

    /// What the policy says about `destination` for a lease of `fence`, without asking anybody.
    /// `is_known` carries whether `destination` is a configured static, account or connector endpoint:
    /// unregistered fences and explicit `Deny` rules still refuse, while a known destination overrides
    /// `NeedsApproval` and `AllowPublic` to `Approved`.
    pub fn judge(
        &mut self,
        proxy: usize,
        fence: EgressProxyIdentity,
        destination: &EgressDestination,
        is_known: bool,
    ) -> HeldGateVerdict {
        let vouched = self.vouched.as_ref().map(|(vouched, _)| vouched.clone());
        let Some((seen, policy)) = self.served.get_mut(proxy).zip(self.policy.as_mut()) else {
            return HeldGateVerdict::DenyUnregistered;
        };
        *seen = fence.max(*seen);
        if fence.account_epoch > policy.fence().account_epoch {
            policy.advance_fence(fence.account_fence());
        }
        // Its engine is gone, or its account: a proxy that was not told yet still names that one.
        if *seen != fence || fence.account_epoch != policy.fence().account_epoch {
            return HeldGateVerdict::DenyUnregistered;
        }
        match policy.effective_effect(destination) {
            Some(RuleEffect::Allow) => HeldGateVerdict::Approved,
            Some(RuleEffect::Deny) => HeldGateVerdict::DenyUser,
            Some(RuleEffect::Ask) | None if policy.is_approved(destination) || is_known => HeldGateVerdict::Approved,
            Some(RuleEffect::Ask) | None => vouched.map_or_else(
                || HeldGateVerdict::NeedsApproval { host: destination.host().to_owned(), port: destination.port() },
                HeldGateVerdict::AllowPublic,
            ),
        }
    }

    fn is_open(&self, question: &Question, open_fences: &[EgressProxyIdentity]) -> bool {
        question.allowed.is_none() && open_fences.get(question.proxy).copied() == Some(question.fence)
    }

    fn say(&mut self, request: &ApprovalRequestId, word: EgressWord) -> Vec<EgressNotice> {
        let Self { hearer: Some(hearer), questions, .. } = self else { return Vec::new() };
        questions
            .iter_mut()
            .filter(|question| &question.held.request == request)
            .filter_map(|question| hearer.hear(question, word))
            .collect()
    }

    /// A connection of `request` waits no longer. A card that was shown stays when the last one ran out or gave up
    /// unanswered: the answer counts for the next try. One whose last connection `is_through` without an answer asks
    /// about nothing any more, and a refusal would refuse nothing.
    fn leave(&mut self, request: &ApprovalRequestId, is_through: bool, open_fences: &[EgressProxyIdentity]) {
        for question in self.questions.iter_mut().filter(|question| &question.held.request == request) {
            question.waiting = question.waiting.saturating_sub(1);
        }
        self.questions.retain(|question| {
            question.waiting > 0
                || (question.seen
                    && question.allowed.is_none()
                    && !(is_through && &question.held.request == request)
                    && open_fences.get(question.proxy).copied() == Some(question.fence))
        });
    }

    /// Answers every open question about what is allowed now, and tells it.
    fn settle_allowed(&mut self, now: MonotonicInstant, open_fences: &[EgressProxyIdentity]) -> Vec<EgressNotice> {
        let Self { policy: Some(policy), questions, hearer, .. } = self else { return Vec::new() };
        let mut notices = Vec::new();
        for question in questions.iter_mut() {
            let is_open = question.allowed.is_none()
                && question.fence.account_epoch == policy.fence().account_epoch
                && open_fences.get(question.proxy).copied() == Some(question.fence);
            let destination = &question.held.destination;
            if is_open
                && (policy.effective_effect(destination) == Some(RuleEffect::Allow) || policy.is_approved(destination))
            {
                question.answered(true, now);
                notices.extend(hearer.as_ref().and_then(|hearer| hearer.hear(question, EgressWord::Allowed)));
            }
        }
        questions.retain(|question| question.waiting > 0 || (question.seen && question.allowed.is_none()));
        notices
    }

    /// Adopts `sites` as the remembered site rules in force, withdrawing any removed site and settling
    /// newly covered open questions using monotonic time read while holding this state.
    pub fn adopt(
        &mut self,
        sites: EgressSitesDocument,
        clock: &dyn ClockPort,
        open_fences: &[EgressProxyIdentity],
    ) -> Vec<EgressNotice> {
        let now = clock.monotonic();
        let known = self.sites.iter().flat_map(|known| known.sites());
        let gone = known.filter(|known| !sites.sites().iter().any(|kept| kept.site == known.site));
        if let Some(policy) = &mut self.policy {
            for site in gone.filter_map(|record| record.site.rule().ok()) {
                policy.withdraw_site(&site);
            }
            for rule in sites.sites().iter().filter_map(|record| record.site.rule().ok()) {
                policy.set_rule(rule);
            }
        }
        self.sites = Some(sites);
        let notices = self.settle_allowed(now, open_fences);
        self.revision += 1;
        notices
    }

    /// Adopts `sites`, which are on disk, as the answer that allows for good what `request` asks about. Once nobody waits
    /// for that answer any more they are not to count, and stay on disk only until that is written again.
    pub fn allow_for_good(
        &mut self,
        request: &ApprovalRequestId,
        sites: EgressSitesDocument,
        clock: &dyn ClockPort,
        open_fences: &[EgressProxyIdentity],
    ) -> Vec<EgressNotice> {
        if self.asked(request, open_fences).is_none() {
            self.sites_saved(false);
            return Vec::new();
        }
        self.adopt(sites, clock, open_fences)
    }

    /// The question of `request`, for as long as it can be answered.
    fn asked(&self, request: &ApprovalRequestId, open_fences: &[EgressProxyIdentity]) -> Option<&Question> {
        let mut asked = self.questions.iter().filter(|question| &question.held.request == request);
        asked.find(|question| self.is_open(question, open_fences))
    }

    /// Open questions waiting for the user under `open_fences`, oldest first.
    pub fn held(&self, open_fences: &[EgressProxyIdentity]) -> Vec<HeldConnection> {
        let idle = !self.has_running_work;
        self.questions
            .iter()
            .filter(|question| self.is_open(question, open_fences))
            .map(|question| HeldConnection { idle, ..question.held.clone() })
            .collect()
    }

    /// Like [`Self::held`], marking open questions as seen when at least one chat is showing cards.
    pub fn held_for(&mut self, has_shown_chat: bool, open_fences: &[EgressProxyIdentity]) -> Vec<HeldConnection> {
        if has_shown_chat {
            for question in &mut self.questions {
                if question.allowed.is_none() && open_fences.get(question.proxy).copied() == Some(question.fence) {
                    question.seen = true;
                }
            }
        }
        self.held(open_fences)
    }

    /// Lets the connections of `request` through for this run, settling covered open questions.
    pub fn allow(
        &mut self,
        request: &ApprovalRequestId,
        destination: &EgressDestination,
        decision: DecisionId,
        clock: &dyn ClockPort,
        open_fences: &[EgressProxyIdentity],
    ) -> (bool, Vec<EgressNotice>) {
        let now = clock.monotonic();
        let site = self.policy.as_ref().and_then(|policy| policy.effective_effect(destination));
        if site != Some(RuleEffect::Allow) {
            let asked = self.asked(request, open_fences);
            let Some((proxy, fence)) = asked.map(|question| (question.proxy, question.fence)) else {
                return (false, Vec::new());
            };
            self.approvals += 1;
            let lease = LeaseId::new(self.approvals);
            self.judge(proxy, fence, destination, false);
            let approved = self.policy.as_mut().is_some_and(|policy| {
                policy.approve_once(lease, destination, decision, &fence.account_fence(), clock).is_ok()
            });
            if !approved {
                return (false, Vec::new());
            }
        }
        let notices = self.settle_allowed(now, open_fences);
        self.revision += 1;
        (true, notices)
    }

    /// Refuses the connections of `request`, and says so, also when they have ended by now: whoever heard that nobody
    /// decided hears what was decided. Subsequent connections to the destination ask again.
    pub fn deny(&mut self, request: &ApprovalRequestId, clock: &dyn ClockPort) -> Vec<EgressNotice> {
        let now = clock.monotonic();
        let mut asked = self.questions.iter_mut().filter(|question| &question.held.request == request);
        let notices = if let Some(question) = asked.find(|question| question.allowed.is_none()) {
            question.answered(false, now);
            self.say(request, EgressWord::UserDenied)
        } else {
            Vec::new()
        };
        self.questions.retain(|question| question.waiting > 0 || question.allowed.is_none());
        self.revision += 1;
        notices
    }

    /// Withdraws a single "for this run" approval lease.
    pub fn withdraw_lease(&mut self, lease: LeaseId) {
        if let Some(policy) = &mut self.policy {
            policy.release(lease);
        }
        self.revision += 1;
    }

    /// Clears every in-memory "for this run" egress pass and open question, and what is kept for the documents, which
    /// go with it (data clear). What was judged or let through before has nothing to be told of later.
    pub fn clear_this_run(&mut self) {
        if let Some(policy) = &mut self.policy {
            policy.clear_passes();
        }
        self.questions.clear();
        self.vouched = None;
        self.has_running_work = false;
        self.passes += 1;
        self.forgotten = self.passes;
        self.unlogged.clear();
        self.log_end = None;
        self.has_unsaved_sites = false;
        self.revision += 1;
    }

    /// Moves on to `account_epoch`: what was allowed for this run under the previous account ends, and so do its open
    /// questions, of the engine and the terminals alike.
    pub fn account_changed(&mut self, account_epoch: AccountEpoch) {
        let next = EgressProxyIdentity { account_epoch, engine_generation: EngineGeneration::new(0) };
        if let Some(policy) = self.policy.as_mut().filter(|policy| account_epoch > policy.fence().account_epoch) {
            policy.advance_fence(next.account_fence());
        }
        self.questions.retain(|question| question.fence.account_epoch >= account_epoch);
        self.vouched = None;
        self.has_running_work = false;
        self.revision += 1;
    }

    /// Updates whether unapproved public connections pass under `engine`'s session permission tier.
    /// Returns `true` when `engine` is current (`>= vouching`), ignoring stale engines.
    pub fn set_pass_basis(
        &mut self,
        engine: EngineGeneration,
        basis: Option<EgressPassBasis>,
        clock: &dyn ClockPort,
    ) -> bool {
        let now = clock.monotonic();
        if Some(engine) < self.vouching {
            return false;
        }
        if self.vouching != Some(engine) && basis.is_none() {
            self.has_running_work = false;
        }
        self.vouching = Some(engine);
        let since = self.vouched.as_ref().map_or(now, |(_, since)| *since);
        self.vouched = basis.map(|basis| (Vouched { basis: Arc::new(basis), after: self.forgotten }, since));
        true
    }

    /// Registers `generation` on `proxy` as the engine that hears side-notices when it is at least as
    /// new as any previous listener.
    pub fn hear_on(&mut self, proxy: usize, generation: EngineGeneration) -> bool {
        let is_latest = self.hearer.as_ref().is_none_or(|hearer| hearer.engine <= generation);
        if proxy < self.served.len() && is_latest {
            self.hearer = Some(Hearer { engine: generation, proxy, running: Vec::new() });
            true
        } else {
            false
        }
    }

    pub fn hearing_engine(&self) -> Option<EngineGeneration> {
        self.hearer.as_ref().map(|hearer| hearer.engine)
    }

    /// Updates the work running in `engine` and emits `Waiting` notices for newly joined work on open questions.
    pub fn set_running(
        &mut self,
        engine: EngineGeneration,
        work: Vec<RunningWork>,
        open_fences: &[EgressProxyIdentity],
    ) -> Vec<EgressNotice> {
        if self.vouching.is_none_or(|vouching| engine >= vouching) {
            self.has_running_work = !work.is_empty();
        }
        let Some(hearer) = self.hearer.as_mut().filter(|hearer| hearer.engine == engine) else {
            return Vec::new();
        };
        hearer.running = work;
        let held = self.held(open_fences);
        let mut notices = Vec::new();
        for connection in held {
            notices.extend(self.say(&connection.request, EgressWord::Waiting));
        }
        notices
    }

    /// Asks about a connection for `(proxy, fence, destination)`, together with those that wait for the same answer,
    /// reading its monotonic start instant while holding this state and emitting its initial `Waiting` notice. A card
    /// nobody waits for any more is about those that did: this one gets a card of its own.
    pub fn begin_hold(
        &mut self,
        proxy: usize,
        fence: EgressProxyIdentity,
        destination: &EgressDestination,
        clock: &dyn ClockPort,
        open_fences: &[EgressProxyIdentity],
        mint_request: impl FnOnce() -> Option<ApprovalRequestId>,
    ) -> Option<(ApprovalRequestId, MonotonicInstant, Vec<EgressNotice>)> {
        let started = clock.monotonic();
        let same = |question: &Question| {
            question.waiting > 0
                && question.proxy == proxy
                && question.fence == fence
                && question.held.destination == *destination
        };
        let open = self.questions.iter().position(|held| same(held) && self.is_open(held, open_fences));
        let request = if let Some(question) = open.and_then(|index| self.questions.get_mut(index)) {
            question.waiting += 1;
            question.held.request.clone()
        } else {
            let request = mint_request()?;
            let held = HeldConnection {
                request: request.clone(),
                destination: destination.clone(),
                idle: !self.has_running_work,
            };
            let told = EgressTold::new(request.clone(), destination.clone());
            self.questions.push(Question {
                held,
                told,
                proxy,
                fence,
                waiting: 1,
                seen: false,
                allowed: None,
                decided_at: None,
            });
            request
        };
        let notices = self.say(&request, EgressWord::Waiting);
        Some((request, started, notices))
    }

    /// Evaluates one step of a waiting connection, reading `clock.monotonic()` while holding this
    /// state (`started` + 45 s deadline, client `wanted`, user answer and current policy). Returns
    /// `None` while the connection must keep waiting; when settled, leaves the question and returns
    /// `(verdict, notices)`.
    #[allow(
        clippy::too_many_arguments,
        reason = "one poll step compares request, proxy identity, destination and time"
    )]
    pub fn poll_hold(
        &mut self,
        request: &ApprovalRequestId,
        proxy: usize,
        fence: EgressProxyIdentity,
        destination: &EgressDestination,
        started: MonotonicInstant,
        clock: &dyn ClockPort,
        wanted: bool,
        open_fences: &[EgressProxyIdentity],
    ) -> Option<(HeldGateVerdict, Vec<EgressNotice>)> {
        let now = clock.monotonic();
        let deadline_nanos = HELD_CONNECTION_MILLIS * 1_000_000;
        let expired = now.saturating_elapsed_since(started) >= deadline_nanos;
        let Some(question) = self.questions.iter().find(|question| &question.held.request == request) else {
            // The question was taken away, by a data clear or with its account. The user refused nothing.
            let verdict = match (wanted, expired) {
                (false, _) => HeldGateVerdict::DenyUnregistered,
                (true, true) => HeldGateVerdict::DenyTimeout,
                (true, false) => HeldGateVerdict::DenyUnavailable,
            };
            return Some((verdict, Vec::new()));
        };
        let within_deadline = |at: Option<MonotonicInstant>| match at {
            Some(at) => at.saturating_elapsed_since(started) < deadline_nanos,
            None => !expired,
        };
        let (answer, decided_at, is_last) = (question.allowed, question.decided_at, question.waiting == 1);
        let judged = self.judge(proxy, fence, destination, false);
        let verdict = match (answer, judged) {
            _ if !wanted => Some(HeldGateVerdict::DenyUnregistered),
            (Some(false), _) => {
                Some(if within_deadline(decided_at) { HeldGateVerdict::DenyUser } else { HeldGateVerdict::DenyTimeout })
            }
            (_, HeldGateVerdict::NeedsApproval { .. }) => expired.then_some(HeldGateVerdict::DenyTimeout),
            (_, passes @ HeldGateVerdict::AllowPublic(_)) => {
                let since = self.vouched.as_ref().map(|(_, since)| *since);
                Some(if within_deadline(since) { passes } else { HeldGateVerdict::DenyTimeout })
            }
            (_, decided) => Some(if within_deadline(decided_at) { decided } else { HeldGateVerdict::DenyTimeout }),
        }?;
        let is_through = matches!(verdict, HeldGateVerdict::Approved | HeldGateVerdict::AllowPublic(_));
        let word = match verdict {
            _ if is_through => EgressWord::Allowed,
            HeldGateVerdict::DenyUser => EgressWord::UserDenied,
            _ => EgressWord::TimedOut,
        };
        // What the user said was told as he said it, and while others wait nothing is decided yet.
        let notices = if answer.is_none() && is_last { self.say(request, word) } else { Vec::new() };
        self.leave(request, is_through, open_fences);
        Some((verdict, notices))
    }

    /// Side-notice when a tunnel is refused because it leads to a non-public network or this computer.
    pub fn leads_astray(
        &self,
        proxy: usize,
        fence: EgressProxyIdentity,
        request: ApprovalRequestId,
        destination: EgressDestination,
        is_this_computer: bool,
    ) -> Option<EgressNotice> {
        let word = if is_this_computer { EgressWord::ThisComputer } else { EgressWord::NonPublic };
        let hearer = self.hearer.as_ref().filter(|hearer| hearer.hears(proxy, fence))?;
        EgressTold::new(request, destination).say(word, &hearer.running)
    }

    /// Has a connection logged that `vouched` let through without a question, and returns its number in `run`. One that
    /// was judged before a data clear has none.
    pub fn record_pass(
        &mut self,
        run: [u8; 16],
        vouched: &Vouched,
        destination: &EgressDestination,
        unseen_end: bool,
        now_utc: UtcTimestamp,
    ) -> Option<u64> {
        if vouched.after != self.forgotten {
            return None;
        }
        self.passes += 1;
        let at = SavedAt::from_utc(now_utc);
        let record = EgressPassRecord::new(run, self.passes, at, destination, &vouched.basis);
        self.unlogged.push(EgressLogRecord::Pass(if unseen_end { record.to_an_unseen_end() } else { record }));
        Some(self.passes)
    }

    /// Has it logged what became of connection `number` of `run`, unless a data clear took that since.
    pub fn record_dial(&mut self, run: [u8; 16], number: u64, result: EgressDialResult) {
        if number > self.forgotten {
            self.unlogged.push(EgressLogRecord::Dial(EgressDialRecord::new(run, number, result)));
        }
    }

    /// The lines the pass log does not hold yet, oldest first, and where it ends, if that is known.
    pub fn unlogged(&self) -> Option<(Vec<EgressLogRecord>, Option<usize>)> {
        (!self.unlogged.is_empty()).then(|| (self.unlogged.clone(), self.log_end))
    }

    /// The first `count` of them are in the log, which ends at `end` now. Without an end they could not be written: they
    /// are kept for the next time, and it is read once more, for it may hold half of a line, or be another one.
    pub fn logged(&mut self, count: usize, end: Option<usize>) {
        if end.is_some() {
            self.unlogged.drain(..count.min(self.unlogged.len()));
        }
        self.log_end = end;
        self.revision += 1;
    }

    /// What is allowed for this run, while a proxy works for the account that allowed it.
    pub fn this_run_grants(&self, open_fences: &[EgressProxyIdentity]) -> Vec<RunGrant> {
        let works_for = |account| open_fences.iter().any(|open| open.account_epoch == account);
        let policy = self.policy.iter().filter(|policy| works_for(policy.fence().account_epoch));
        policy
            .flat_map(EgressPolicy::passes)
            .filter(|pass| matches!(pass.basis, PassBasis::Approval { .. }))
            .map(|pass| RunGrant { lease: pass.lease, destination: pass.destination.clone(), at: pass.issued_at })
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{CanonicalDirectory, SessionId};
    use codepuppy_contracts::ports::ManualClock;

    use super::*;
    use crate::egress_documents::{EgressPassSession, EgressPassTier, EgressSessionRef, EgressSite};
    use crate::network_activity::WorkKind;

    mod walk;

    const F1: EgressProxyIdentity =
        EgressProxyIdentity { account_epoch: AccountEpoch::new(1), engine_generation: EngineGeneration::new(1) };
    const F2: EgressProxyIdentity =
        EgressProxyIdentity { account_epoch: AccountEpoch::new(1), engine_generation: EngineGeneration::new(2) };
    const ACCT2: EgressProxyIdentity =
        EgressProxyIdentity { account_epoch: AccountEpoch::new(2), engine_generation: EngineGeneration::new(3) };

    fn clock() -> ManualClock {
        ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_765_000_000_000))
    }

    fn dest(host: &str, port: u16) -> EgressDestination {
        EgressDestination::new(host, port).unwrap()
    }

    fn req(id: &str) -> ApprovalRequestId {
        ApprovalRequestId::new(id).unwrap()
    }

    fn dec(id: &str) -> DecisionId {
        DecisionId::new(id).unwrap()
    }

    fn work(shell: &str) -> RunningWork {
        let directory = CanonicalDirectory::new("/work").unwrap();
        let session = EgressSessionRef { generation: 1, session: SessionId::new("ses_a").unwrap(), directory };
        RunningWork::new(WorkKind::Shell(shell.to_owned()), session)
    }

    /// All that runs works under a tier that lets public addresses pass.
    fn vouched() -> Option<EgressPassBasis> {
        let directory = CanonicalDirectory::new("/work").unwrap();
        let session = EgressSessionRef { generation: 1, session: SessionId::new("ses_1").unwrap(), directory };
        EgressPassBasis::new(vec![EgressPassSession { session, tier: EgressPassTier::Allow }], 1)
    }

    #[test]
    fn shared_question_this_run_survival_across_engine_restart_and_clearing_on_account_or_reset() {
        let clock = clock();
        let mut state = EgressState::default();
        assert_eq!(state.register_proxy(F1), Ok(0));
        let api = dest("api.example.com", 443);
        let open = [F1];

        assert_eq!(
            state.judge(0, F1, &api, false),
            HeldGateVerdict::NeedsApproval { host: String::from("api.example.com"), port: 443 }
        );
        let (r1, started, _) = state.begin_hold(0, F1, &api, &clock, &open, || Some(req("net_1"))).unwrap();
        let (r2, _, _) = state.begin_hold(0, F1, &api, &clock, &open, || Some(req("net_2"))).unwrap();
        assert_eq!((r1.as_str(), r2.as_str(), state.waiting_count()), ("net_1", "net_1", 2));
        assert_eq!(state.held_for(true, &open).len(), 1);
        assert!(state.held(&open)[0].idle, "no running work yet => idle flag set");
        assert_eq!(state.poll_hold(&r1, 0, F1, &api, started, &clock, true, &open), None);

        // Allowing once lets both waiting connections through and survives engine generation F2, not port 80 or stale F1.
        assert_eq!(state.allow(&r1, &api, dec("dec_1"), &clock, &open), (true, Vec::new()));
        for _ in 0..2 {
            assert_eq!(
                state.poll_hold(&r1, 0, F1, &api, started, &clock, true, &open),
                Some((HeldGateVerdict::Approved, Vec::new()))
            );
        }
        assert!(matches!(
            state.judge(0, F1, &dest("api.example.com", 80), false),
            HeldGateVerdict::NeedsApproval { .. }
        ));
        assert_eq!(state.judge(0, F2, &api, false), HeldGateVerdict::Approved, "ThisRun survives engine replacement");
        assert_eq!(state.judge(0, F1, &api, false), HeldGateVerdict::DenyUnregistered, "stale engine refused");
        assert_eq!(state.this_run_grants(&[F2]).len(), 1);

        // Account change revokes ThisRun across proxies.
        state.account_changed(ACCT2.account_epoch);
        assert!(matches!(state.judge(0, ACCT2, &api, false), HeldGateVerdict::NeedsApproval { .. }));
        assert!(state.this_run_grants(&[ACCT2]).is_empty());

        // Data clear (`clear_this_run`) revokes ThisRun under the same account.
        let (r3, _, _) = state.begin_hold(0, ACCT2, &api, &clock, &[ACCT2], || Some(req("net_3"))).unwrap();
        assert!(state.allow(&r3, &api, dec("dec_2"), &clock, &[ACCT2]).0);
        assert_eq!(state.judge(0, ACCT2, &api, false), HeldGateVerdict::Approved);
        state.clear_this_run();
        assert!(matches!(state.judge(0, ACCT2, &api, false), HeldGateVerdict::NeedsApproval { .. }));
    }

    #[test]
    fn deadline_45s_refuses_expired_connection_even_on_late_answer_and_keeps_seen_card_for_next_try() {
        let clock = clock();
        let mut state = EgressState::default();
        state.register_proxy(F1).unwrap();
        let open = [F1];
        let late = dest("late.example.com", 443);

        // 1) Seen card stays open after 45s timeout and after short client disconnect; unseen card leaves.
        let (r_unseen, t0, _) =
            state.begin_hold(0, F1, &dest("unseen.example.com", 443), &clock, &open, || Some(req("net_u"))).unwrap();
        assert_eq!(
            state.poll_hold(&r_unseen, 0, F1, &dest("unseen.example.com", 443), t0, &clock, false, &open),
            Some((HeldGateVerdict::DenyUnregistered, Vec::new()))
        );
        assert!(state.held(&open).is_empty(), "unseen card drops once waiter disconnects");

        let (r_seen, t0, _) = state.begin_hold(0, F1, &late, &clock, &open, || Some(req("net_s"))).unwrap();
        state.held_for(true, &open);
        clock.advance_millis(44_999);
        assert_eq!(state.poll_hold(&r_seen, 0, F1, &late, t0, &clock, true, &open), None);
        clock.advance_millis(1);

        // Answer arrives AT 45,000ms (after deadline) BEFORE waiting connection polls: old connection MUST time out,
        // while the site/lease counts for the next try!
        let mut sites = EgressSitesDocument::default();
        sites.remember(EgressSite::of(late.host()).unwrap(), SavedAt::from_utc(clock.now_utc()));
        state.adopt(sites, &clock, &open);
        assert_eq!(
            state.poll_hold(&r_seen, 0, F1, &late, t0, &clock, true, &open),
            Some((HeldGateVerdict::DenyTimeout, Vec::new())),
            "late answer at/after 45s deadline must never let expired connection through"
        );
        assert_eq!(state.judge(0, F1, &late, false), HeldGateVerdict::Approved, "late Always counts for next try");
    }

    #[test]
    fn waiterless_card_settles_on_site_allow_and_only_current_engine_hears_own_proxy_notices() {
        let clock = clock();
        let mut state = EgressState::default();
        state.register_proxy(F1).unwrap();
        state.register_proxy(F1).unwrap();
        let open = [F1, F1];
        assert!(state.hear_on(0, F1.engine_generation));
        assert!(!state.hear_on(0, EngineGeneration::new(0)), "stale engine never overwrites hearer");
        assert!(state.set_running(F1.engine_generation, vec![work("w1")], &open).is_empty());

        let a = dest("a.example.com", 443);
        let (ra, t0, notices) = state.begin_hold(0, F1, &a, &clock, &open, || Some(req("net_a"))).unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].word, EgressWord::Waiting);
        state.held_for(true, &open);

        // Second program joins while waiting -> hears Waiting.
        let joined = state.set_running(F1.engine_generation, vec![work("w1"), work("w2")], &open);
        assert_eq!((joined.len(), joined[0].to.len()), (1, 2));

        // Client disconnects early (`wanted == false`) -> waiterless seen card stays open.
        assert_eq!(
            state.poll_hold(&ra, 0, F1, &a, t0, &clock, false, &open),
            Some((
                HeldGateVerdict::DenyUnregistered,
                vec![EgressNotice {
                    request: ra.clone(),
                    destination: a.clone(),
                    word: EgressWord::TimedOut,
                    to: joined[0].to.clone(),
                }]
            ))
        );
        assert_eq!(state.held(&open).len(), 1, "waiterless seen card stays open");

        // Adopting `example.com` settles waiterless card `a.example.com` and emits Allowed!
        let mut sites = EgressSitesDocument::default();
        sites.remember(EgressSite::of("b.example.com").unwrap(), SavedAt::from_utc(clock.now_utc()));
        let settled = state.adopt(sites, &clock, &open);
        assert_eq!(settled.len(), 1);
        assert_eq!((settled[0].request.as_str(), settled[0].word), ("net_a", EgressWord::Allowed));
        assert!(state.held(&open).is_empty());

        // Terminal proxy (slot 1) emits no engine notice; engine proxy (slot 0) emits NonPublic/ThisComputer.
        assert_eq!(state.leads_astray(1, F1, req("net_t"), a.clone(), false), None);
        assert_eq!(state.leads_astray(0, F1, req("net_e"), a, true).map(|n| n.word), Some(EgressWord::ThisComputer));
    }

    #[test]
    fn pass_basis_vouches_within_deadline_and_mints_summarized_pass_records() {
        let clock = clock();
        let mut state = EgressState::default();
        state.register_proxy(F1).unwrap();
        assert!(state.set_pass_basis(F1.engine_generation, vouched(), &clock));
        assert!(!state.set_pass_basis(EngineGeneration::new(0), None, &clock), "stale engine ignored");

        let pub_dest = dest("cdn.test", 443);
        let passes = |state: &mut EgressState| match state.judge(0, F1, &pub_dest, false) {
            HeldGateVerdict::AllowPublic(vouched) => vouched,
            other => panic!("{other:?}"),
        };
        let first = passes(&mut state);
        assert_eq!(
            state.judge(0, F1, &pub_dest, true),
            HeldGateVerdict::Approved,
            "known destination overrides AllowPublic so it is not logged as an unapproved tier pass"
        );
        let logs = |state: &mut EgressState, vouched, unseen_end| {
            state.record_pass([3; 16], vouched, &pub_dest, unseen_end, clock.now_utc())
        };
        assert_eq!(logs(&mut state, &first, false), Some(1));
        clock.advance_millis(5_000);
        assert_eq!(logs(&mut state, &first, true), Some(2));
        let (lines, end) = state.unlogged().unwrap();
        assert_eq!((lines.len(), end), (2, None));
        let summary = summarize_passes(lines.iter().filter_map(EgressLogRecord::as_pass));
        assert_eq!(summary.len(), 1);
        assert_eq!((summary[0].host.as_str(), summary[0].port, summary[0].count), ("cdn.test", 443, 2));
        assert!(summary[0].first < summary[0].last);

        // The command that wanted it ended while its name was still looked up, and one of another chat ran since. It goes
        // there all the same, so it is logged all the same (BR-05), with what let it through and not with the later. A
        // data clear forgets that.
        assert!(state.set_pass_basis(F1.engine_generation, None, &clock));
        let directory = CanonicalDirectory::new("/work").unwrap();
        let session = EgressSessionRef { generation: 1, session: SessionId::new("ses_2").unwrap(), directory };
        let later = EgressPassBasis::new(vec![EgressPassSession { session, tier: EgressPassTier::Unsandboxed }], 2);
        assert!(state.set_pass_basis(F1.engine_generation, later.clone(), &clock));
        let second = passes(&mut state);
        assert!(state.set_pass_basis(F1.engine_generation, None, &clock));
        assert!(matches!(state.judge(0, F1, &pub_dest, false), HeldGateVerdict::NeedsApproval { .. }));
        state.logged(2, Some(200));
        let at = SavedAt::from_utc(clock.now_utc());
        let ought = [(3, &first, vouched()), (4, &second, later)].map(|(number, let_through, basis)| {
            assert_eq!(logs(&mut state, let_through, false), Some(number));
            EgressLogRecord::Pass(EgressPassRecord::new([3; 16], number, at.clone(), &pub_dest, &basis.unwrap()))
        });
        assert_eq!(state.unlogged(), Some((ought.to_vec(), Some(200))));
        state.clear_this_run();
        assert_eq!((logs(&mut state, &first, false), state.unlogged()), (None, None));
        assert!(state.set_pass_basis(F1.engine_generation, vouched(), &clock));
        let next = passes(&mut state);
        assert!(logs(&mut state, &next, false).is_some());
        assert_eq!(state.unlogged().unwrap().1, None, "it is another log by now");
    }

    /// A card asks about the connection that waits. Once the tier let it through (BR-05), a refusal would refuse nothing.
    /// Until then the assistant knows why its program does not go on (AC-12).
    #[test]
    fn a_card_and_what_was_said_of_it_go_with_the_last_connection_that_a_tier_lets_through_unanswered() {
        let clock = clock();
        let mut state = EgressState::default();
        state.register_proxy(F1).unwrap();
        state.hear_on(0, F1.engine_generation);
        let (open, api) = ([F1], dest("api.example.com", 443));
        state.set_running(F1.engine_generation, vec![work("w1")], &open);
        let (card, first, said) = state.begin_hold(0, F1, &api, &clock, &open, || Some(req("net_1"))).unwrap();
        assert_eq!(said.iter().map(|notice| notice.word).collect::<Vec<_>>(), [EgressWord::Waiting]);
        let (_, second, said) = state.begin_hold(0, F1, &api, &clock, &open, || None).unwrap();
        assert_eq!((said, state.held_for(true, &open).len()), (Vec::new(), 1));

        let looks = |state: &mut EgressState, at| {
            let (verdict, said) = state.poll_hold(&card, 0, F1, &api, at, &clock, true, &open)?;
            assert!(matches!(verdict, HeldGateVerdict::AllowPublic(_)), "{verdict:?}");
            Some(said.iter().map(|notice| notice.word).collect::<Vec<_>>())
        };
        state.set_pass_basis(F1.engine_generation, vouched(), &clock);
        assert_eq!(looks(&mut state, first), Some(Vec::new()), "the other one still waits");
        // The tier is lowered before the other one looks: the user is still asked about that.
        state.set_pass_basis(F1.engine_generation, None, &clock);
        assert_eq!(looks(&mut state, second), None);
        assert_eq!(state.held(&open).len(), 1);

        state.set_pass_basis(F1.engine_generation, vouched(), &clock);
        assert_eq!(looks(&mut state, second), Some(vec![EgressWord::Allowed]));
        assert_eq!(state.held(&open), [], "nothing waits, and nothing was left unanswered");
    }

    /// A card is about the connections it was shown for (AC-18). The program tries once more after they gave up: the
    /// refusal of the old card is not one of the new try, which the user is asked about by itself.
    #[test]
    fn a_connection_that_comes_when_nobody_waits_any_more_is_asked_about_by_itself() {
        let clock = clock();
        let (open, api) = ([F1], dest("api.example.com", 443));
        for is_allowed in [false, true] {
            let mut state = EgressState::default();
            state.register_proxy(F1).unwrap();
            let (old, at, _) = state.begin_hold(0, F1, &api, &clock, &open, || Some(req("net_a"))).unwrap();
            state.held_for(true, &open);
            assert!(state.poll_hold(&old, 0, F1, &api, at, &clock, false, &open).is_some(), "its client gave up");
            let (new, at, _) = state.begin_hold(0, F1, &api, &clock, &open, || Some(req("net_b"))).unwrap();
            assert_eq!(new.as_str(), "net_b");
            let cards = |state: &EgressState| {
                state.held(&open).iter().map(|held| held.request.as_str().to_owned()).collect::<Vec<_>>()
            };
            assert_eq!(cards(&state), ["net_a", "net_b"]);
            if is_allowed {
                // That one is allowed the address, and then nobody has to be asked about it.
                assert!(state.allow(&old, &api, dec("dec_1"), &clock, &open).0);
                assert_eq!(cards(&state), Vec::<String>::new());
            } else {
                state.deny(&old, &clock);
                assert_eq!(cards(&state), ["net_b"]);
            }
            let ended = state.poll_hold(&new, 0, F1, &api, at, &clock, true, &open);
            assert_eq!(ended, is_allowed.then(|| (HeldGateVerdict::Approved, Vec::new())));
        }
    }

    /// The card stays after its connection ran out. Whoever heard then that nobody decided hears what the user says after
    /// all: that a try is worth it again (BR-09, AC-18), or that it is not.
    #[test]
    fn what_the_user_says_is_told_as_he_says_it_also_when_nothing_waits_for_it_any_more() {
        let clock = clock();
        let words = |notices: &[EgressNotice]| notices.iter().map(|notice| notice.word).collect::<Vec<_>>();
        let (open, api) = ([F1], dest("api.example.com", 443));
        for (is_allowed, word) in [(true, EgressWord::Allowed), (false, EgressWord::UserDenied)] {
            // One waits and gets its answer, one gives up as the answer comes, and nothing waits any more.
            for (waits, stays) in [(true, true), (true, false), (false, false)] {
                let mut state = EgressState::default();
                state.register_proxy(F1).unwrap();
                state.hear_on(0, F1.engine_generation);
                state.set_running(F1.engine_generation, vec![work("w1")], &open);
                let (card, first, _) = state.begin_hold(0, F1, &api, &clock, &open, || Some(req("net_1"))).unwrap();
                clock.advance_millis(45_000);
                let (_, second, _) = state.begin_hold(0, F1, &api, &clock, &open, || None).unwrap();
                state.held_for(true, &open);
                // The first runs out while the second still waits for the same answer: nothing is decided yet.
                let (verdict, said) = state.poll_hold(&card, 0, F1, &api, first, &clock, true, &open).unwrap();
                assert_eq!((verdict, words(&said)), (HeldGateVerdict::DenyTimeout, Vec::new()));
                if !waits {
                    let (_, said) = state.poll_hold(&card, 0, F1, &api, second, &clock, false, &open).unwrap();
                    assert_eq!(words(&said), [EgressWord::TimedOut]);
                }
                let said = if is_allowed {
                    state.allow(&card, &api, dec("dec_1"), &clock, &open).1
                } else {
                    state.deny(&card, &clock)
                };
                assert_eq!(words(&said), [word], "waits: {waits}");
                if waits {
                    let (_, said) = state.poll_hold(&card, 0, F1, &api, second, &clock, stays, &open).unwrap();
                    assert_eq!(said, [], "it is no news as the connection ends, and nothing is taken back");
                }
                assert_eq!(state.held(&open), []);
            }
        }
    }

    /// The user cleared his data, or signed in as somebody else, while a connection waited. He refused nothing.
    #[test]
    fn a_connection_whose_question_was_taken_away_is_not_said_to_be_refused_by_the_user() {
        let clock = clock();
        let (open, api) = ([F1], dest("api.example.com", 443));
        let takes_away: [fn(&mut EgressState); 2] =
            [EgressState::clear_this_run, |state| state.account_changed(ACCT2.account_epoch)];
        for take_away in takes_away {
            let mut state = EgressState::default();
            state.register_proxy(F1).unwrap();
            let (card, at, _) = state.begin_hold(0, F1, &api, &clock, &open, || Some(req("net_1"))).unwrap();
            take_away(&mut state);
            assert_eq!(
                state.poll_hold(&card, 0, F1, &api, at, &clock, true, &open),
                Some((HeldGateVerdict::DenyUnavailable, Vec::new()))
            );
        }
    }

    /// What the user allows until the application quits he allows for the address (BR-04), whoever asked: the engine and
    /// the terminals leave through a proxy each.
    #[test]
    fn an_address_allowed_until_quit_is_allowed_on_every_proxy_asked_about_once_and_listed_once() {
        let clock = clock();
        let mut state = EgressState::default();
        assert_eq!((state.register_proxy(F1), state.register_proxy(F1)), (Ok(0), Ok(1)));
        let (open, api) = ([F1, F1], dest("api.example.com", 443));
        let (engine, at, _) = state.begin_hold(0, F1, &api, &clock, &open, || Some(req("net_1"))).unwrap();
        let (terminal, then, _) = state.begin_hold(1, F1, &api, &clock, &open, || Some(req("net_2"))).unwrap();
        assert_eq!(state.held_for(true, &open).len(), 2);

        assert!(state.allow(&engine, &api, dec("dec_1"), &clock, &open).0);
        assert_eq!(state.held(&open), [], "the one answer is the answer to both");
        for (proxy, request, started) in [(0, &engine, at), (1, &terminal, then)] {
            assert_eq!(
                state.poll_hold(request, proxy, F1, &api, started, &clock, true, &open),
                Some((HeldGateVerdict::Approved, Vec::new())),
                "proxy {proxy}"
            );
        }
        assert_eq!(state.register_proxy(F1), Ok(2));
        assert_eq!(state.judge(2, F1, &api, false), HeldGateVerdict::Approved, "one that is served later");

        let open = [F1, F1, F1];
        let [grant] = &state.this_run_grants(&open)[..] else { panic!("the page lists what was allowed, once") };
        let lease = grant.lease;
        state.withdraw_lease(lease);
        for proxy in 0..open.len() {
            let judged = state.judge(proxy, F1, &api, false);
            assert!(matches!(judged, HeldGateVerdict::NeedsApproval { .. }), "taken back on proxy {proxy}: {judged:?}");
        }
    }

    /// What one account allowed never lets a connection of another through, whichever proxy moves on first.
    #[test]
    fn an_allowance_ends_with_its_account_on_the_proxies_that_have_not_moved_yet() {
        let clock = clock();
        let mut state = EgressState::default();
        assert_eq!((state.register_proxy(F1), state.register_proxy(F1)), (Ok(0), Ok(1)));
        let (open, api) = ([F1, F1], dest("api.example.com", 443));
        let (card, _, _) = state.begin_hold(1, F1, &api, &clock, &open, || Some(req("net_1"))).unwrap();
        assert!(state.allow(&card, &api, dec("dec_1"), &clock, &open).0);

        // The engine of the next account asks before the terminals were told of it.
        let next = state.judge(0, ACCT2, &api, false);
        assert!(matches!(next, HeldGateVerdict::NeedsApproval { .. }), "{next:?}");
        let open = [ACCT2, F1];
        let (card, _, _) = state.begin_hold(0, ACCT2, &api, &clock, &open, || Some(req("net_2"))).unwrap();
        assert!(state.allow(&card, &api, dec("dec_2"), &clock, &open).0);
        assert_eq!(state.judge(1, F1, &api, false), HeldGateVerdict::DenyUnregistered, "its account is gone");
        assert_eq!(state.this_run_grants(&open).len(), 1);
    }

    #[test]
    fn deny_refuses_waiting_connection_asks_again_next_time_withdraws_single_lease_and_respects_known_precedence() {
        let clock = clock();
        let mut state = EgressState::default();
        assert_eq!(
            state.judge(0, F1, &dest("models.opencode.ai", 443), true),
            HeldGateVerdict::DenyUnregistered,
            "unregistered proxy refuses even known destinations"
        );
        state.register_proxy(F1).unwrap();
        let open = [F1];
        assert!(state.hear_on(0, F1.engine_generation));
        assert!(state.set_running(F1.engine_generation, vec![work("w1")], &open).is_empty());

        let api = dest("api.example.com", 443);
        let cdn = dest("cdn.example.com", 443);

        // Known destination overrides NeedsApproval on a registered proxy, while stale fences still refuse.
        assert_eq!(state.judge(0, F1, &api, true), HeldGateVerdict::Approved);
        assert!(matches!(state.judge(0, F1, &api, false), HeldGateVerdict::NeedsApproval { .. }));
        assert_eq!(state.judge(0, F2, &api, true), HeldGateVerdict::Approved);
        assert_eq!(state.judge(0, F1, &api, true), HeldGateVerdict::DenyUnregistered);

        // Refusal settles the waiting connection with `DenyUser` (`UserDenied` notice) and is NEVER remembered.
        let open2 = [F2];
        assert!(state.hear_on(0, F2.engine_generation));
        assert!(state.set_running(F2.engine_generation, vec![work("w2")], &open2).is_empty());
        let (r1, t1, _) = state.begin_hold(0, F2, &api, &clock, &open2, || Some(req("net_d1"))).unwrap();
        state.held_for(true, &open2);
        let notices = state.deny(&r1, &clock);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].word, EgressWord::UserDenied);
        let ended = state.poll_hold(&r1, 0, F2, &api, t1, &clock, true, &open2);
        assert_eq!(ended, Some((HeldGateVerdict::DenyUser, Vec::new())));
        assert!(state.held(&open2).is_empty());

        // Next try to the refused destination asks again as a brand-new question.
        assert!(matches!(state.judge(0, F2, &api, false), HeldGateVerdict::NeedsApproval { .. }));
        let (r2, t2, _) = state.begin_hold(0, F2, &api, &clock, &open2, || Some(req("net_d2"))).unwrap();
        assert_eq!(r2.as_str(), "net_d2");
        assert!(state.allow(&r2, &api, dec("dec_a"), &clock, &open2).0);
        assert_eq!(state.poll_hold(&r2, 0, F2, &api, t2, &clock, true, &open2).unwrap().0, HeldGateVerdict::Approved);

        // Second "for this run" lease on `cdn`; withdrawing `api`'s lease revokes ONLY `api` and keeps `cdn`.
        let (r3, t3, _) = state.begin_hold(0, F2, &cdn, &clock, &open2, || Some(req("net_d3"))).unwrap();
        assert!(state.allow(&r3, &cdn, dec("dec_c"), &clock, &open2).0);
        assert_eq!(state.poll_hold(&r3, 0, F2, &cdn, t3, &clock, true, &open2).unwrap().0, HeldGateVerdict::Approved);
        let grants = state.this_run_grants(&open2);
        assert_eq!(grants.len(), 2);
        let api_lease = grants.iter().find(|g| g.destination == api).unwrap().lease;
        state.withdraw_lease(api_lease);
        assert!(matches!(state.judge(0, F2, &api, false), HeldGateVerdict::NeedsApproval { .. }));
        assert_eq!(state.judge(0, F2, &cdn, false), HeldGateVerdict::Approved);
        assert_eq!(state.this_run_grants(&open2).len(), 1);
    }
}
