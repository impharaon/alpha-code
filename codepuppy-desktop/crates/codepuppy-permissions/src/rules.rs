//! The capability rules document and the single policy evaluator (AC-09).
//!
//! Precedence, strongest first:
//!
//! 1. **Governance** ([`GovernanceMaterialized`]): an unreadable managed layer, the kill switch or
//!    a managed deny ceiling refuses — nothing below, not even [`TierMode::AutoApprove`] or a user
//!    `Allow`, opens it.
//! 2. **Deny ceiling**: a quarantined rule layer, or a `Deny` rule matching at any selector level
//!    in any layer, refuses.
//! 3. **Read-only tier**: anything above low risk is refused.
//! 4. **Allow / Ask rules**, layer by layer (session, then project, then user-global): the first
//!    layer with a matching rule decides with its most specific rule (a tie between `Allow` and
//!    `Ask` asks). A tool- or service-level `Allow` holds only while the subject's binding
//!    evidence equals the one it was saved with; otherwise it asks again.
//! 5. **Tier default**: low risk runs; above it, `RequestApproval` asks and `AutoApprove` runs.
//!
//! An unattended run never produces an interactive ask: a remaining ask follows the unattended
//! connector policy (registered standard runs, MCP connectors, below high risk) or is refused with
//! a structured [`UnattendedDenial`] (#1699).

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use codepuppy_contracts::entities::{
    AccountId, CanonicalDirectory, CanonicalToolId, ProjectId, RiskClassification, ToolOrigin,
};
use codepuppy_contracts::primitives::Sha256Digest;

use crate::egress_cua::normalize_egress_host;
use crate::fingerprint::{ApprovalAction, ApprovalFacts, classify_risk, path_within};

/// The only supported capability rules document version.
pub const CAPABILITY_RULES_VERSION: u32 = 1;

/// The three rule effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleEffect {
    Allow,
    Ask,
    Deny,
}

/// What a rule applies to, from broadest to most specific.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "level", content = "target", rename_all = "kebab-case")]
pub enum PolicySelector {
    Global,
    Origin(ToolOrigin),
    /// The service a tool belongs to (an MCP server name).
    Namespace(String),
    Tool(CanonicalToolId),
    /// A directory and everything below it.
    DirectoryScope(CanonicalDirectory),
    /// An outbound host; `port: None` covers every port.
    EgressHost {
        host: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
    },
}

/// Whether a match is being tested to refuse or to grant. A refusal matches when any target
/// of the call is covered (or cannot be placed); a grant only when every target is covered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchPurpose {
    Refuse,
    Grant,
}

impl PolicySelector {
    /// Larger is more specific.
    pub const fn specificity(&self) -> u8 {
        match self {
            Self::Global => 0,
            Self::Origin(_) => 1,
            Self::Namespace(_) => 2,
            Self::Tool(_) | Self::DirectoryScope(_) | Self::EgressHost { .. } => 3,
        }
    }

    /// Whether an `Allow` at this level is bound to the subject's binding evidence.
    const fn binding_bound(&self) -> bool {
        matches!(self, Self::Tool(_) | Self::Namespace(_))
    }

    pub fn matches(&self, facts: &ApprovalFacts, purpose: MatchPurpose) -> bool {
        match self {
            Self::Global => true,
            Self::Origin(origin) => facts.origin == *origin,
            Self::Namespace(namespace) => facts.namespace.as_deref() == Some(namespace.as_str()),
            Self::Tool(tool) => facts.canonical_tool_id == *tool,
            Self::DirectoryScope(dir) => {
                let targets = directory_targets(facts);
                let covered =
                    |target: &Option<String>| target.as_deref().is_some_and(|path| path_within(path, dir.as_str()));
                match purpose {
                    MatchPurpose::Grant => !targets.is_empty() && targets.iter().all(covered),
                    // A target that cannot be placed cannot be shown to lie outside the scope.
                    MatchPurpose::Refuse => targets.iter().any(|target| target.is_none() || covered(target)),
                }
            }
            Self::EgressHost { host, port } => {
                let destination = match &facts.action {
                    ApprovalAction::Outbound { destination, .. } | ApprovalAction::NetworkTunnel { destination } => {
                        destination
                    }
                    _ => return false,
                };
                normalize_egress_host(host).is_ok_and(|normal| normal == destination.host())
                    && port.is_none_or(|port| port == destination.port())
            }
        }
    }

    fn validate(&self) -> Result<(), RulesDocumentError> {
        match self {
            Self::Namespace(namespace) if namespace.is_empty() || namespace.chars().any(char::is_control) => {
                Err(RulesDocumentError::InvalidSelector)
            }
            Self::EgressHost { host, port } => {
                let normalized = normalize_egress_host(host).map_err(|_| RulesDocumentError::InvalidSelector)?;
                if normalized != *host || *port == Some(0) {
                    return Err(RulesDocumentError::InvalidSelector);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// The absolute directory targets of a call: its write target, and for file reads and writes
/// each resource placed against the workspace. `None` is a resource that cannot be placed.
fn directory_targets(facts: &ApprovalFacts) -> Vec<Option<String>> {
    let mut targets: Vec<Option<String>> =
        facts.target_identity.iter().map(|target| Some(target.canonical_dir.as_str().to_owned())).collect();
    if matches!(facts.action, ApprovalAction::Read | ApprovalAction::Write) {
        for resource in &facts.normalized_resources {
            let path = resource.trim().replace('\\', "/");
            let absolute = path.starts_with('/')
                || matches!(path.as_bytes(), [drive, b':', b'/', ..] if drive.is_ascii_alphabetic());
            let placed = if absolute {
                Some(path)
            } else if path.starts_with('~') || path.split('/').any(|segment| segment == "..") {
                None
            } else {
                facts.workspace_directory.as_ref().map(|dir| format!("{}/{path}", dir.as_str().trim_end_matches('/')))
            };
            targets.push(placed);
        }
    }
    targets
}

/// `#[serde(with)]` codec for an optional digest in the `sha256:<hex>` form.
mod optional_prefixed_digest {
    use super::{Deserialize, Deserializer, Serializer, Sha256Digest};

    #[allow(clippy::ref_option, reason = "the serde `with` signature")]
    pub fn serialize<S: Serializer>(digest: &Option<Sha256Digest>, serializer: S) -> Result<S::Ok, S::Error> {
        match digest {
            Some(digest) => serializer.serialize_some(&digest.to_prefixed()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Sha256Digest>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|text| Sha256Digest::parse_prefixed(&text).map_err(serde::de::Error::custom))
            .transpose()
    }
}

/// One persisted rule.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CapabilityRule {
    pub selector: PolicySelector,
    pub effect: RuleEffect,
    /// The binding evidence a tool- or service-level `Allow` was granted for.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "optional_prefixed_digest")]
    pub binding_evidence_digest: Option<Sha256Digest>,
}

/// The account a partition belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum AccountPartition {
    Anonymous,
    Account {
        #[serde(rename = "accountId")]
        account_id: AccountId,
    },
}

/// The workspace a partition belongs to: one project, or the user-global fallback.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum WorkspacePartition {
    UserGlobal,
    Project {
        #[serde(rename = "projectId")]
        project_id: ProjectId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyPartition {
    pub account: AccountPartition,
    pub workspace: WorkspacePartition,
}

/// The rules of one partition; selectors are unique.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartitionRules {
    pub partition: PolicyPartition,
    pub rules: Vec<CapabilityRule>,
}

/// Why a capability rules document cannot be used. The owner of the file treats every one of
/// these as a quarantined layer — a rule that might have been a deny is never silently skipped.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RulesDocumentError {
    #[error("the capability rules document is not valid")]
    Malformed,
    #[error("the capability rules document version {found} is not supported")]
    UnsupportedVersion { found: u32 },
    #[error("two entries describe the same partition")]
    DuplicatePartition,
    #[error("two rules in one partition have the same selector")]
    DuplicateSelector,
    #[error("a rule selector is not in its normalized form")]
    InvalidSelector,
}

/// `version: 1` capability rules, partitioned by account and workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CapabilityRulesDocument {
    pub version: u32,
    pub partitions: Vec<PartitionRules>,
}

impl Default for CapabilityRulesDocument {
    fn default() -> Self {
        Self { version: CAPABILITY_RULES_VERSION, partitions: Vec::new() }
    }
}

impl CapabilityRulesDocument {
    /// Decodes and validates a document's bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, RulesDocumentError> {
        let document: Self = serde_json::from_slice(bytes).map_err(|_| RulesDocumentError::Malformed)?;
        document.validate()?;
        Ok(document)
    }

    pub fn validate(&self) -> Result<(), RulesDocumentError> {
        if self.version != CAPABILITY_RULES_VERSION {
            return Err(RulesDocumentError::UnsupportedVersion { found: self.version });
        }
        for (index, entry) in self.partitions.iter().enumerate() {
            if self.partitions[..index].iter().any(|earlier| earlier.partition == entry.partition) {
                return Err(RulesDocumentError::DuplicatePartition);
            }
            for (position, rule) in entry.rules.iter().enumerate() {
                rule.selector.validate()?;
                if entry.rules[..position].iter().any(|earlier| earlier.selector == rule.selector) {
                    return Err(RulesDocumentError::DuplicateSelector);
                }
            }
        }
        Ok(())
    }

    /// The rules of one partition (none when it has no entry).
    pub fn rules_for(&self, partition: &PolicyPartition) -> &[CapabilityRule] {
        self.partitions.iter().find(|entry| entry.partition == *partition).map_or(&[], |entry| &entry.rules)
    }

    /// Adds a rule, replacing the partition's rule with the same selector.
    pub fn upsert(&mut self, partition: &PolicyPartition, rule: CapabilityRule) -> Result<(), RulesDocumentError> {
        rule.selector.validate()?;
        let index = match self.partitions.iter().position(|entry| entry.partition == *partition) {
            Some(index) => index,
            None => {
                self.partitions.push(PartitionRules { partition: partition.clone(), rules: Vec::new() });
                self.partitions.len().saturating_sub(1)
            }
        };
        if let Some(entry) = self.partitions.get_mut(index) {
            entry.rules.retain(|existing| existing.selector != rule.selector);
            entry.rules.push(rule);
        }
        Ok(())
    }

    /// Removes the partition's rule for a selector; true when one was removed.
    pub fn remove(&mut self, partition: &PolicyPartition, selector: &PolicySelector) -> bool {
        let Some(entry) = self.partitions.iter_mut().find(|entry| entry.partition == *partition) else {
            return false;
        };
        let before = entry.rules.len();
        entry.rules.retain(|rule| rule.selector != *selector);
        entry.rules.len() != before
    }
}

// ── inputs ─────────────────────────────────────────────────────────────────────────────────

/// The managed (enterprise) layer as last materialized.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum GovernanceMaterialized {
    /// No managed policy is installed.
    #[default]
    Unmanaged,
    Managed {
        /// Emergency stop: every capability is refused.
        kill_switch: bool,
        /// Managed deny selectors; a match refuses.
        deny_ceiling: Vec<PolicySelector>,
    },
    /// A managed policy exists but could not be read: every capability is refused.
    Unreadable,
}

/// A rule layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RuleLayer {
    Session,
    Project,
    User,
}

/// One persisted layer as read for this evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerView<'a> {
    Absent,
    Rules(&'a [CapabilityRule]),
    /// The document could not be used; the layer refuses everything it would have governed.
    Quarantined,
}

impl<'a> LayerView<'a> {
    const fn rules(self) -> &'a [CapabilityRule] {
        match self {
            Self::Rules(rules) => rules,
            Self::Absent | Self::Quarantined => &[],
        }
    }
}

/// The composer tier the call runs under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TierMode {
    /// Only low-risk calls run; an `Allow` rule does not lift this.
    ReadOnly,
    /// Above low risk, a call without an allowing rule asks.
    RequestApproval,
    /// Calls without a rule run (`auto_approve = true`). An explicit `Ask` rule still asks.
    AutoApprove,
}

/// How an unattended run treats the tools it may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnattendedProfile {
    /// The run follows the unattended connector policy for MCP connectors.
    Standard,
    /// The run gets nothing beyond what policy already allows.
    Restricted,
}

/// Whether the run is a registered automation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RunRegistration {
    Registered,
    Unregistered,
}

/// The user's choice for connectors that would ask while nobody is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnattendedConnectorPolicy {
    Allow,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UnattendedRun {
    pub profile: UnattendedProfile,
    pub registration: RunRegistration,
    pub connector_policy: UnattendedConnectorPolicy,
}

/// Whether a person can answer an approval card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExecutionContext {
    Interactive,
    Unattended(UnattendedRun),
}

/// Everything one evaluation reads besides the call's facts.
#[derive(Clone, Copy, Debug)]
pub struct PolicyInputs<'a> {
    pub governance: &'a GovernanceMaterialized,
    /// In-memory session grants.
    pub session: &'a [CapabilityRule],
    pub project: LayerView<'a>,
    /// The user-global partition.
    pub user: LayerView<'a>,
    pub tier: TierMode,
    pub context: ExecutionContext,
}

// ── verdicts ───────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AllowBasis {
    Rule { layer: RuleLayer, selector: PolicySelector },
    TierDefault,
    UnattendedConnectorPolicy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AskBasis {
    Rule {
        layer: RuleLayer,
        selector: PolicySelector,
    },
    /// A saved `Allow` no longer matches the subject's binding evidence.
    BindingChanged {
        layer: RuleLayer,
        selector: PolicySelector,
    },
    TierDefault,
}

/// Why an unattended run refused a call that would have asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnattendedDenialReason {
    UnregisteredRun,
    HighRisk,
    /// The saved approval no longer matches the service: a person has to confirm it again.
    NeedsConfirmation,
    ConnectorPolicy,
    /// The call needs an approval and the run has no allowance for it.
    NoApprover,
}

/// The structured refusal an unattended run records instead of an approval card.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct UnattendedDenial {
    pub reason: UnattendedDenialReason,
    pub tool: CanonicalToolId,
    pub risk: RiskClassification,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DenyReason {
    KillSwitch,
    GovernanceUnreadable,
    ManagedDenyCeiling { selector: PolicySelector },
    QuarantinedRules { layer: RuleLayer },
    Rule { layer: RuleLayer, selector: PolicySelector },
    ReadOnlyTier,
    Unattended(UnattendedDenial),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyVerdict {
    Allow(AllowBasis),
    Ask(AskBasis),
    Deny(DenyReason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyEvaluation {
    pub verdict: PolicyVerdict,
    pub risk: RiskClassification,
}

// ── evaluation ─────────────────────────────────────────────────────────────────────────────

fn layers<'a>(inputs: &PolicyInputs<'a>) -> [(RuleLayer, &'a [CapabilityRule]); 3] {
    [
        (RuleLayer::Session, inputs.session),
        (RuleLayer::Project, inputs.project.rules()),
        (RuleLayer::User, inputs.user.rules()),
    ]
}

fn governance_verdict(governance: &GovernanceMaterialized, facts: &ApprovalFacts) -> Option<DenyReason> {
    match governance {
        GovernanceMaterialized::Unmanaged => None,
        GovernanceMaterialized::Unreadable => Some(DenyReason::GovernanceUnreadable),
        GovernanceMaterialized::Managed { kill_switch: true, .. } => Some(DenyReason::KillSwitch),
        GovernanceMaterialized::Managed { kill_switch: false, deny_ceiling } => deny_ceiling
            .iter()
            .find(|selector| selector.matches(facts, MatchPurpose::Refuse))
            .map(|selector| DenyReason::ManagedDenyCeiling { selector: selector.clone() }),
    }
}

/// The deciding `Allow` / `Ask` rule of one layer, if any rule there matches.
fn layer_verdict(layer: RuleLayer, rules: &[CapabilityRule], facts: &ApprovalFacts) -> Option<PolicyVerdict> {
    let matching: Vec<&CapabilityRule> = rules
        .iter()
        .filter(|rule| rule.effect != RuleEffect::Deny && rule.selector.matches(facts, MatchPurpose::Grant))
        .collect();
    let best = matching.iter().map(|rule| rule.selector.specificity()).max()?;
    let chosen: Vec<&&CapabilityRule> = matching.iter().filter(|rule| rule.selector.specificity() == best).collect();
    if let Some(ask) = chosen.iter().find(|rule| rule.effect == RuleEffect::Ask) {
        return Some(PolicyVerdict::Ask(AskBasis::Rule { layer, selector: ask.selector.clone() }));
    }
    let allow = chosen.first()?;
    let selector = allow.selector.clone();
    if allow.selector.binding_bound() && allow.binding_evidence_digest != facts.binding_evidence_digest {
        return Some(PolicyVerdict::Ask(AskBasis::BindingChanged { layer, selector }));
    }
    Some(PolicyVerdict::Allow(AllowBasis::Rule { layer, selector }))
}

fn interactive_verdict(facts: &ApprovalFacts, inputs: &PolicyInputs<'_>, risk: RiskClassification) -> PolicyVerdict {
    if let Some(reason) = governance_verdict(inputs.governance, facts) {
        return PolicyVerdict::Deny(reason);
    }
    for (layer, view) in [(RuleLayer::Project, inputs.project), (RuleLayer::User, inputs.user)] {
        if view == LayerView::Quarantined {
            return PolicyVerdict::Deny(DenyReason::QuarantinedRules { layer });
        }
    }
    for (layer, rules) in layers(inputs) {
        if let Some(rule) = rules
            .iter()
            .find(|rule| rule.effect == RuleEffect::Deny && rule.selector.matches(facts, MatchPurpose::Refuse))
        {
            return PolicyVerdict::Deny(DenyReason::Rule { layer, selector: rule.selector.clone() });
        }
    }
    if inputs.tier == TierMode::ReadOnly && risk > RiskClassification::Low {
        return PolicyVerdict::Deny(DenyReason::ReadOnlyTier);
    }
    for (layer, rules) in layers(inputs) {
        if let Some(verdict) = layer_verdict(layer, rules, facts) {
            return verdict;
        }
    }
    match inputs.tier {
        TierMode::AutoApprove => PolicyVerdict::Allow(AllowBasis::TierDefault),
        TierMode::ReadOnly | TierMode::RequestApproval if risk == RiskClassification::Low => {
            PolicyVerdict::Allow(AllowBasis::TierDefault)
        }
        TierMode::ReadOnly | TierMode::RequestApproval => PolicyVerdict::Ask(AskBasis::TierDefault),
    }
}

/// Replaces an ask with what an unattended run does instead; never returns `Ask`.
fn unattended_verdict(
    run: UnattendedRun,
    facts: &ApprovalFacts,
    risk: RiskClassification,
    basis: AskBasis,
) -> PolicyVerdict {
    let deny = |reason| {
        PolicyVerdict::Deny(DenyReason::Unattended(UnattendedDenial {
            reason,
            tool: facts.canonical_tool_id.clone(),
            risk,
        }))
    };
    if run.registration == RunRegistration::Unregistered {
        return deny(UnattendedDenialReason::UnregisteredRun);
    }
    if risk == RiskClassification::High {
        return deny(UnattendedDenialReason::HighRisk);
    }
    if matches!(basis, AskBasis::BindingChanged { .. }) {
        return deny(UnattendedDenialReason::NeedsConfirmation);
    }
    if run.profile == UnattendedProfile::Standard && facts.origin == ToolOrigin::Mcp {
        return match run.connector_policy {
            UnattendedConnectorPolicy::Allow => PolicyVerdict::Allow(AllowBasis::UnattendedConnectorPolicy),
            UnattendedConnectorPolicy::Deny => deny(UnattendedDenialReason::ConnectorPolicy),
        };
    }
    deny(UnattendedDenialReason::NoApprover)
}

/// Evaluates one call against governance, the rule layers, the tier and the execution context.
pub fn evaluate(facts: &ApprovalFacts, inputs: &PolicyInputs<'_>) -> PolicyEvaluation {
    let risk = classify_risk(facts);
    let verdict = match (interactive_verdict(facts, inputs, risk), inputs.context) {
        (PolicyVerdict::Ask(basis), ExecutionContext::Unattended(run)) => unattended_verdict(run, facts, risk, basis),
        (verdict, _) => verdict,
    };
    PolicyEvaluation { verdict, risk }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
