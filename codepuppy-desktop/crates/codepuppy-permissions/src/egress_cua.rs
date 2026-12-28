//! Outbound egress policy and computer-use (`cua-driver`) authorization.
//!
//! **Egress.** Site rules (`Allow` / `Ask` / `Deny` per host, optionally per port) are a typed
//! view of the [`PolicySelector::EgressHost`] rules of a rule list. They are not saved in the
//! capability rules document, whose V1 format holds only `allow` grants of engine permission
//! actions; V1 keeps approved sites in a document of their own. Every admitted tunnel holds an ephemeral
//! [`EgressPass`] bound to a lease, the identity fence and an expiry. Changing or revoking a rule
//! re-checks every open pass against the new rule set, and advancing the fence drops every pass
//! of the old identity; both return the exact leases whose `CONNECT` tunnels the proxy must close.
//!
//! **Computer use.** A grant exists only after an interactive confirmation, is either single-use
//! or a bounded session, lives in memory only (a restart starts with none), and is revoked at once
//! on an emergency stop, an identity change, a locked screen or an occluded window.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{ApprovalRequestId, ApprovalScope, DecisionId, SessionId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{EpochFence, LeaseId, UtcTimestamp};

use crate::public_suffix::registered_domain;
use crate::rules::{CapabilityRule, ExecutionContext, PolicySelector, RuleEffect};

// ── egress ─────────────────────────────────────────────────────────────────────────────────

/// Longest DNS name, in bytes.
const MAX_HOST_BYTES: usize = 253;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EgressError {
    #[error("the host is not a normalizable host name or address")]
    InvalidHost,
    #[error("port 0 is not a destination")]
    InvalidPort,
    #[error("the pass lifetime must be positive")]
    InvalidLifetime,
    #[error("the request belongs to an older account or engine generation")]
    StaleFence,
    #[error("a pass already holds this lease")]
    LeaseInUse,
    #[error("a site rule denies this destination")]
    DeniedByRule,
}

/// Normalizes a host for comparison: ASCII lower case, one trailing dot and IPv6 brackets
/// removed. Wildcards, empty labels and characters outside host names or addresses are refused.
pub fn normalize_egress_host(raw: &str) -> Result<String, EgressError> {
    let trimmed = raw.trim();
    let unbracketed = trimmed.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')).unwrap_or(trimmed);
    let undotted = unbracketed.strip_suffix('.').unwrap_or(unbracketed);
    let host = undotted.to_ascii_lowercase();
    let valid_chars = host.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | ':'));
    let empty_label = !host.contains(':') && host.split('.').any(str::is_empty);
    if host.is_empty() || host.len() > MAX_HOST_BYTES || !valid_chars || empty_label {
        return Err(EgressError::InvalidHost);
    }
    Ok(host)
}

/// One outbound destination: a normalized host and a non-zero port.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EgressDestination {
    host: String,
    port: u16,
}

impl EgressDestination {
    pub fn new(host: &str, port: u16) -> Result<Self, EgressError> {
        if port == 0 {
            return Err(EgressError::InvalidPort);
        }
        Ok(Self { host: normalize_egress_host(host)?, port })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub const fn port(&self) -> u16 {
        self.port
    }
}

/// A persistent site rule. `port: None` covers every port of the host.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EgressSiteRule {
    host: String,
    /// `host` is a registered domain, and the rule covers every name of its owner.
    is_domain: bool,
    port: Option<u16>,
    pub effect: RuleEffect,
}

impl EgressSiteRule {
    pub fn new(host: &str, port: Option<u16>, effect: RuleEffect) -> Result<Self, EgressError> {
        if port == Some(0) {
            return Err(EgressError::InvalidPort);
        }
        Ok(Self { host: normalize_egress_host(host)?, is_domain: false, port, effect })
    }

    /// Lets a whole site through, on every port: `domain`, which its owner registered, and every name below it.
    /// Names that others hold below it (`bucket.s3.amazonaws.com` below `amazonaws.com`) are sites of their own.
    pub fn whole_site(domain: &str) -> Result<Self, EgressError> {
        Ok(Self { is_domain: true, ..Self::new(domain, None, RuleEffect::Allow)? })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub const fn port(&self) -> Option<u16> {
        self.port
    }

    /// The site rule an `EgressHost` capability rule states; `None` for any other selector or
    /// a host that does not normalize.
    pub fn from_capability_rule(rule: &CapabilityRule) -> Option<Self> {
        match &rule.selector {
            PolicySelector::EgressHost { host, port } => Self::new(host, *port, rule.effect).ok(),
            _ => None,
        }
    }

    /// The capability rule that persists this site rule. It names one host, so of a whole site the domain alone.
    pub fn to_capability_rule(&self) -> CapabilityRule {
        CapabilityRule {
            selector: PolicySelector::EgressHost { host: self.host.clone(), port: self.port },
            effect: self.effect,
            binding_evidence_digest: None,
        }
    }

    fn covers(&self, destination: &EgressDestination) -> bool {
        let site = if self.is_domain { registered_domain(&destination.host) } else { Some(destination.host()) };
        site == Some(self.host.as_str()) && self.port.is_none_or(|port| port == destination.port)
    }

    fn same_key(&self, other: &Self) -> bool {
        (&self.host, self.is_domain, self.port) == (&other.host, other.is_domain, other.port)
    }
}

/// Why a pass was issued.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PassBasis {
    /// An `Allow` site rule covered the destination.
    SiteRule { host: String, port: Option<u16> },
    /// The user approved this one destination.
    Approval { decision: DecisionId },
}

/// An admitted tunnel.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EgressPass {
    pub lease: LeaseId,
    pub destination: EgressDestination,
    pub basis: PassBasis,
    pub fence: EpochFence,
    pub issued_at: UtcTimestamp,
    pub expires_at: UtcTimestamp,
}

/// The policy's answer for one destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EgressAdmission {
    Admitted(EgressPass),
    /// No rule allows or denies it: hold the connection until the user decides.
    NeedsApproval,
    Denied,
}

/// Site rules and the passes of open tunnels for one identity.
#[derive(Clone, Debug)]
pub struct EgressPolicy {
    fence: EpochFence,
    rules: Vec<EgressSiteRule>,
    passes: BTreeMap<LeaseId, EgressPass>,
    pass_lifetime_millis: u32,
}

impl EgressPolicy {
    pub fn new(
        fence: EpochFence,
        rules: impl IntoIterator<Item = EgressSiteRule>,
        pass_lifetime_millis: u32,
    ) -> Result<Self, EgressError> {
        if pass_lifetime_millis == 0 {
            return Err(EgressError::InvalidLifetime);
        }
        let mut policy = Self { fence, rules: Vec::new(), passes: BTreeMap::new(), pass_lifetime_millis };
        for rule in rules {
            policy.upsert(rule);
        }
        Ok(policy)
    }

    /// The site rules among capability rules (other selectors are ignored).
    pub fn from_capability_rules(
        fence: EpochFence,
        rules: &[CapabilityRule],
        pass_lifetime_millis: u32,
    ) -> Result<Self, EgressError> {
        Self::new(fence, rules.iter().filter_map(EgressSiteRule::from_capability_rule), pass_lifetime_millis)
    }

    pub fn rules(&self) -> &[EgressSiteRule] {
        &self.rules
    }

    pub fn passes(&self) -> impl Iterator<Item = &EgressPass> {
        self.passes.values()
    }

    pub const fn fence(&self) -> &EpochFence {
        &self.fence
    }

    /// The rule that decides a destination: a `Deny` anywhere wins (deny ceiling); otherwise a
    /// port-specific rule beats a host-wide one.
    pub fn effective_effect(&self, destination: &EgressDestination) -> Option<RuleEffect> {
        let covering: Vec<&EgressSiteRule> = self.rules.iter().filter(|rule| rule.covers(destination)).collect();
        if covering.iter().any(|rule| rule.effect == RuleEffect::Deny) {
            return Some(RuleEffect::Deny);
        }
        covering.iter().max_by_key(|rule| rule.port.is_some()).map(|rule| rule.effect)
    }

    fn deciding_allow(&self, destination: &EgressDestination) -> Option<&EgressSiteRule> {
        if self.effective_effect(destination) != Some(RuleEffect::Allow) {
            return None;
        }
        self.rules.iter().filter(|rule| rule.covers(destination)).max_by_key(|rule| rule.port.is_some())
    }

    fn check(&self, lease: LeaseId, fence: &EpochFence) -> Result<(), EgressError> {
        if !fence.admits(&self.fence) {
            return Err(EgressError::StaleFence);
        }
        if self.passes.contains_key(&lease) {
            return Err(EgressError::LeaseInUse);
        }
        Ok(())
    }

    fn expiry(&self, clock: &dyn ClockPort) -> UtcTimestamp {
        let now = clock.now_utc();
        now.checked_add_millis(i64::from(self.pass_lifetime_millis)).unwrap_or(now)
    }

    /// Decides a new tunnel. An `Allow` rule issues a pass at once.
    pub fn admit(
        &mut self,
        lease: LeaseId,
        destination: &EgressDestination,
        fence: &EpochFence,
        clock: &dyn ClockPort,
    ) -> Result<EgressAdmission, EgressError> {
        self.check(lease, fence)?;
        match self.effective_effect(destination) {
            Some(RuleEffect::Deny) => Ok(EgressAdmission::Denied),
            Some(RuleEffect::Ask) | None => Ok(EgressAdmission::NeedsApproval),
            Some(RuleEffect::Allow) => {
                let basis = self
                    .deciding_allow(destination)
                    .map(|rule| PassBasis::SiteRule { host: rule.host.clone(), port: rule.port });
                let Some(basis) = basis else {
                    return Ok(EgressAdmission::NeedsApproval);
                };
                let pass = self.issue(lease, destination, basis, clock);
                Ok(EgressAdmission::Admitted(pass))
            }
        }
    }

    /// Issues a pass after the user approved this destination once. A `Deny` rule still wins.
    pub fn approve_once(
        &mut self,
        lease: LeaseId,
        destination: &EgressDestination,
        decision: DecisionId,
        fence: &EpochFence,
        clock: &dyn ClockPort,
    ) -> Result<EgressPass, EgressError> {
        self.check(lease, fence)?;
        if self.effective_effect(destination) == Some(RuleEffect::Deny) {
            return Err(EgressError::DeniedByRule);
        }
        Ok(self.issue(lease, destination, PassBasis::Approval { decision }, clock))
    }

    fn issue(
        &mut self,
        lease: LeaseId,
        destination: &EgressDestination,
        basis: PassBasis,
        clock: &dyn ClockPort,
    ) -> EgressPass {
        let pass = EgressPass {
            lease,
            destination: destination.clone(),
            basis,
            fence: self.fence.clone(),
            issued_at: clock.now_utc(),
            expires_at: self.expiry(clock),
        };
        self.passes.insert(lease, pass.clone());
        pass
    }

    fn upsert(&mut self, rule: EgressSiteRule) {
        match self.rules.iter_mut().find(|existing| existing.same_key(&rule)) {
            Some(existing) => existing.effect = rule.effect,
            None => self.rules.push(rule),
        }
    }

    /// Drops every pass the current rules no longer support: any pass to a denied destination,
    /// and any rule-based pass whose destination is no longer allowed by a rule.
    fn revalidate(&mut self) -> Vec<LeaseId> {
        let stale: Vec<LeaseId> = self
            .passes
            .values()
            .filter(|pass| match self.effective_effect(&pass.destination) {
                Some(RuleEffect::Deny) => true,
                Some(RuleEffect::Allow) => false,
                Some(RuleEffect::Ask) | None => matches!(pass.basis, PassBasis::SiteRule { .. }),
            })
            .map(|pass| pass.lease)
            .collect();
        for lease in &stale {
            self.passes.remove(lease);
        }
        stale
    }

    /// Adds or changes a site rule; returns the leases whose tunnels must close.
    pub fn set_rule(&mut self, rule: EgressSiteRule) -> Vec<LeaseId> {
        self.upsert(rule);
        self.revalidate()
    }

    /// Removes the rule for what `site` names; returns the leases whose tunnels must close.
    pub fn revoke_rule(&mut self, site: &EgressSiteRule) -> Vec<LeaseId> {
        self.rules.retain(|rule| !rule.same_key(site));
        self.revalidate()
    }

    /// Whether the user approved this destination under the current identity and nothing ended that.
    /// The approval covers the operation, not one connection: a page that opens four connections to
    /// the host asks once.
    pub fn is_approved(&self, destination: &EgressDestination) -> bool {
        self.effective_effect(destination) != Some(RuleEffect::Deny)
            && self
                .passes
                .values()
                .any(|pass| pass.destination == *destination && matches!(pass.basis, PassBasis::Approval { .. }))
    }

    /// Takes back everything the user allowed for `site`: its rule and the approvals of the destinations
    /// it covers. Returns the leases whose tunnels must close.
    pub fn withdraw_site(&mut self, site: &EgressSiteRule) -> Vec<LeaseId> {
        let mut ended = self.revoke_rule(site);
        let approved = self.passes.values().filter(|pass| site.covers(&pass.destination));
        let approved: Vec<LeaseId> = approved.map(|pass| pass.lease).collect();
        for lease in approved {
            self.passes.remove(&lease);
            ended.push(lease);
        }
        ended
    }

    /// A new identity: every pass of the old one ends; returns their leases.
    pub fn advance_fence(&mut self, fence: EpochFence) -> Vec<LeaseId> {
        if fence == self.fence {
            return Vec::new();
        }
        self.fence = fence;
        std::mem::take(&mut self.passes).into_keys().collect()
    }

    /// Ends every active pass under the current identity (used on an explicit data clear); returns their leases.
    pub fn clear_passes(&mut self) -> Vec<LeaseId> {
        std::mem::take(&mut self.passes).into_keys().collect()
    }

    /// Ends every pass whose expiry has passed; returns their leases.
    pub fn expire(&mut self, clock: &dyn ClockPort) -> Vec<LeaseId> {
        let now = clock.now_utc();
        let expired: Vec<LeaseId> =
            self.passes.values().filter(|pass| pass.expires_at <= now).map(|pass| pass.lease).collect();
        for lease in &expired {
            self.passes.remove(lease);
        }
        expired
    }

    /// The tunnel closed on its own.
    pub fn release(&mut self, lease: LeaseId) -> bool {
        self.passes.remove(&lease).is_some()
    }
}

// ── computer use ───────────────────────────────────────────────────────────────────────────

/// Longest computer-use session a single confirmation can open: one hour.
pub const MAX_COMPUTER_USE_SESSION_MILLIS: u32 = 60 * 60 * 1000;

/// What a computer-use tool does (DESIGN-computer-use §4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComputerUseClass {
    /// Read-only observation and self checks.
    Observe,
    /// Clipboard, input and window actions.
    Act,
    /// Browser page interaction that can reach external pages.
    Page,
}

impl ComputerUseClass {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Observe => "observe",
            Self::Act => "act",
            Self::Page => "page",
        }
    }
}

/// The user's answer on the computer-use card; a grant cannot be made without one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct InteractiveConfirmation {
    pub request: ApprovalRequestId,
    pub decision: DecisionId,
}

/// How long the confirmation reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComputerUseGrantKind {
    /// One authorized call.
    Once,
    /// Every call until the lifetime ends (at most [`MAX_COMPUTER_USE_SESSION_MILLIS`]).
    Session { lifetime_millis: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComputerUseScope {
    Once,
    Session { expires_at: UtcTimestamp },
}

/// An in-memory grant. It has no persisted form.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ComputerUseGrant {
    pub lease: LeaseId,
    pub scope: ComputerUseScope,
    pub fence: EpochFence,
    pub granted_at: UtcTimestamp,
    pub confirmation: InteractiveConfirmation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ComputerUseError {
    #[error("computer use needs a person to confirm it; an unattended run cannot grant it")]
    Unattended,
    #[error("a session grant must last between 1 ms and the session maximum")]
    InvalidLifetime,
    #[error("the grant belongs to an older account, engine generation or workspace")]
    StaleFence,
    #[error("a grant already holds this lease")]
    LeaseInUse,
    #[error("no computer-use grant holds this lease")]
    NoGrant,
    #[error("the computer-use grant expired")]
    Expired,
    #[error("the screen is locked or the window is occluded")]
    ScreenUnavailable,
}

/// A signal about whether the user can see what the driver does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScreenSignal {
    Locked,
    Occluded,
    Visible,
}

/// The single owner of computer-use grants for one application instance.
#[derive(Clone, Debug)]
pub struct ComputerUsePolicy {
    fence: EpochFence,
    screen: ScreenSignal,
    grants: BTreeMap<LeaseId, ComputerUseGrant>,
}

impl ComputerUsePolicy {
    /// A fresh policy (also the state after a restart): no grants.
    pub const fn new(fence: EpochFence) -> Self {
        Self { fence, screen: ScreenSignal::Visible, grants: BTreeMap::new() }
    }

    pub fn grants(&self) -> impl Iterator<Item = &ComputerUseGrant> {
        self.grants.values()
    }

    /// Grants computer use after an interactive confirmation.
    pub fn grant(
        &mut self,
        lease: LeaseId,
        kind: ComputerUseGrantKind,
        confirmation: InteractiveConfirmation,
        context: &ExecutionContext,
        fence: &EpochFence,
        clock: &dyn ClockPort,
    ) -> Result<ComputerUseGrant, ComputerUseError> {
        if !matches!(context, ExecutionContext::Interactive) {
            return Err(ComputerUseError::Unattended);
        }
        if !fence.admits(&self.fence) {
            return Err(ComputerUseError::StaleFence);
        }
        if self.screen != ScreenSignal::Visible {
            return Err(ComputerUseError::ScreenUnavailable);
        }
        if self.grants.contains_key(&lease) {
            return Err(ComputerUseError::LeaseInUse);
        }
        let now = clock.now_utc();
        let scope = match kind {
            ComputerUseGrantKind::Once => ComputerUseScope::Once,
            ComputerUseGrantKind::Session { lifetime_millis } => {
                if lifetime_millis == 0 || lifetime_millis > MAX_COMPUTER_USE_SESSION_MILLIS {
                    return Err(ComputerUseError::InvalidLifetime);
                }
                let expires_at =
                    now.checked_add_millis(i64::from(lifetime_millis)).ok_or(ComputerUseError::InvalidLifetime)?;
                ComputerUseScope::Session { expires_at }
            }
        };
        let grant = ComputerUseGrant { lease, scope, fence: self.fence.clone(), granted_at: now, confirmation };
        self.grants.insert(lease, grant.clone());
        Ok(grant)
    }

    /// Authorizes one driver call. A single-use grant is consumed; an expired session ends.
    pub fn authorize(
        &mut self,
        lease: LeaseId,
        fence: &EpochFence,
        clock: &dyn ClockPort,
    ) -> Result<(), ComputerUseError> {
        if self.screen != ScreenSignal::Visible {
            return Err(ComputerUseError::ScreenUnavailable);
        }
        let Some(grant) = self.grants.get(&lease) else {
            return Err(ComputerUseError::NoGrant);
        };
        if !fence.admits(&self.fence) || !grant.fence.admits(&self.fence) {
            return Err(ComputerUseError::StaleFence);
        }
        match grant.scope {
            ComputerUseScope::Once => {
                self.grants.remove(&lease);
                Ok(())
            }
            ComputerUseScope::Session { expires_at } => {
                if clock.now_utc() >= expires_at {
                    self.grants.remove(&lease);
                    return Err(ComputerUseError::Expired);
                }
                Ok(())
            }
        }
    }

    /// Ends one grant. Returns whether it was held.
    pub fn revoke(&mut self, lease: LeaseId) -> bool {
        self.grants.remove(&lease).is_some()
    }

    /// Emergency stop: every grant ends at once; returns their leases.
    pub fn revoke_all_computer_use(&mut self) -> Vec<LeaseId> {
        std::mem::take(&mut self.grants).into_keys().collect()
    }

    /// The account, workspace or engine generation changed: every grant ends.
    pub fn on_fence_changed(&mut self, fence: EpochFence) -> Vec<LeaseId> {
        if fence == self.fence {
            return Vec::new();
        }
        self.fence = fence;
        self.revoke_all_computer_use()
    }

    /// A locked screen or occluded window ends every grant; becoming visible restores none.
    pub fn on_screen_signal(&mut self, signal: ScreenSignal) -> Vec<LeaseId> {
        self.screen = signal;
        match signal {
            ScreenSignal::Locked | ScreenSignal::Occluded => self.revoke_all_computer_use(),
            ScreenSignal::Visible => Vec::new(),
        }
    }

    /// Ends every expired session grant; returns their leases.
    pub fn expire(&mut self, clock: &dyn ClockPort) -> Vec<LeaseId> {
        let now = clock.now_utc();
        let expired: Vec<LeaseId> = self
            .grants
            .values()
            .filter(|grant| matches!(grant.scope, ComputerUseScope::Session { expires_at } if expires_at <= now))
            .map(|grant| grant.lease)
            .collect();
        for lease in &expired {
            self.grants.remove(lease);
        }
        expired
    }
}

/// Session-indexed in-memory computer-use grants over [`ComputerUsePolicy`].
///
/// Tracks which chat session holds each lease, prefers a session-wide grant over a single-use
/// grant, and revokes all grants on emergency stop, screen occlusion/lock, or fence change.
#[derive(Clone, Debug)]
pub struct ComputerUseGrants {
    policy: ComputerUsePolicy,
    sessions: BTreeMap<LeaseId, SessionId>,
    next: u64,
}

impl ComputerUseGrants {
    pub const fn new(fence: EpochFence) -> Self {
        Self { policy: ComputerUsePolicy::new(fence), sessions: BTreeMap::new(), next: 0 }
    }

    /// The approval of `session` its next call is made under: one for the session before a single one.
    fn of(&mut self, session: &SessionId, clock: &dyn ClockPort) -> Option<(LeaseId, EpochFence)> {
        self.policy.expire(clock);
        let held: BTreeSet<LeaseId> = self.policy.grants().map(|grant| grant.lease).collect();
        self.sessions.retain(|lease, _| held.contains(lease));
        let own = self.policy.grants().filter(|grant| self.sessions.get(&grant.lease) == Some(session));
        own.min_by_key(|grant| grant.scope == ComputerUseScope::Once).map(|grant| (grant.lease, grant.fence.clone()))
    }

    /// Authorizes one driver call for `session`. A single-use grant is consumed.
    pub fn authorize(&mut self, session: &SessionId, clock: &dyn ClockPort) -> Result<(), ComputerUseError> {
        let (lease, fence) = self.of(session, clock).ok_or(ComputerUseError::NoGrant)?;
        self.policy.authorize(lease, &fence, clock)
    }

    /// Emergency stop: revokes every active grant across all sessions and returns how many ended.
    pub fn stop(&mut self) -> usize {
        let ended = self.policy.revoke_all_computer_use().len();
        self.sessions.clear();
        ended
    }

    /// Screen visibility signal: out of sight revokes every grant and returns how many ended.
    pub fn screen(&mut self, signal: ScreenSignal) -> usize {
        self.policy.on_screen_signal(signal).len()
    }

    /// Fence change: revokes grants of the previous account, workspace or engine generation.
    pub fn fence_changed(&mut self, fence: &EpochFence) -> usize {
        self.policy.on_fence_changed(fence.clone()).len()
    }

    /// Whether `session` currently holds an unexpired session-scoped computer-use grant.
    pub fn session_allowed(&mut self, session: &SessionId, clock: &dyn ClockPort) -> bool {
        let lease = self.of(session, clock).map(|(lease, _)| lease);
        self.policy.grants().any(|grant| Some(grant.lease) == lease && grant.scope != ComputerUseScope::Once)
    }

    /// Grants `session` computer use for `scope`; returns `Ok(None)` when `session` already has a session grant.
    pub fn grant(
        &mut self,
        session: &SessionId,
        scope: &ApprovalScope,
        confirmation: InteractiveConfirmation,
        fence: &EpochFence,
        clock: &dyn ClockPort,
    ) -> Result<Option<LeaseId>, ComputerUseError> {
        if self.session_allowed(session, clock) {
            return Ok(None);
        }
        let kind = match scope {
            ApprovalScope::Session => {
                ComputerUseGrantKind::Session { lifetime_millis: MAX_COMPUTER_USE_SESSION_MILLIS }
            }
            _ => ComputerUseGrantKind::Once,
        };
        self.next += 1;
        let lease = LeaseId::new(self.next);
        self.policy.grant(lease, kind, confirmation, &ExecutionContext::Interactive, fence, clock)?;
        self.sessions.insert(lease, session.clone());
        Ok(Some(lease))
    }

    /// Revokes one minted lease (e.g. when replying to the engine failed).
    pub fn revoke(&mut self, lease: LeaseId) -> bool {
        self.sessions.remove(&lease);
        self.policy.revoke(lease)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
