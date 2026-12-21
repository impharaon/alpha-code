//! AC-09 precedence: governance over everything, deny as a ceiling, binding-bound allows,
//! layer order, tier defaults, and unattended runs that never ask.

use codepuppy_contracts::entities::{AccountId, ProjectId, RiskClassification, ToolOrigin};

use super::*;
use crate::egress_cua::EgressDestination;
use crate::fingerprint::{ApprovalAction, ApprovalFacts, OutboundTransport};
use crate::tests::support::{digest, dir, facts, mcp_facts, tool};

const INTERACTIVE: ExecutionContext = ExecutionContext::Interactive;

fn rule(selector: PolicySelector, effect: RuleEffect) -> CapabilityRule {
    CapabilityRule { selector, effect, binding_evidence_digest: None }
}

fn bound(selector: PolicySelector, binding: u8) -> CapabilityRule {
    CapabilityRule { selector, effect: RuleEffect::Allow, binding_evidence_digest: Some(digest(binding)) }
}

fn github() -> PolicySelector {
    PolicySelector::Tool(tool("mcp::github::create_issue"))
}

struct Case<'a> {
    governance: GovernanceMaterialized,
    session: &'a [CapabilityRule],
    project: LayerView<'a>,
    user: LayerView<'a>,
    tier: TierMode,
    context: ExecutionContext,
}

impl<'a> Case<'a> {
    fn new(tier: TierMode) -> Self {
        Self {
            governance: GovernanceMaterialized::Unmanaged,
            session: &[],
            project: LayerView::Absent,
            user: LayerView::Absent,
            tier,
            context: INTERACTIVE,
        }
    }

    fn verdict(&self, facts: &ApprovalFacts) -> PolicyVerdict {
        let inputs = PolicyInputs {
            governance: &self.governance,
            session: self.session,
            project: self.project,
            user: self.user,
            tier: self.tier,
            context: self.context,
        };
        evaluate(facts, &inputs).verdict
    }
}

#[test]
fn governance_refuses_over_auto_approve_and_every_user_allow() {
    let allow = [bound(github(), 1)];
    let mut case = Case::new(TierMode::AutoApprove);
    case.session = &allow;
    case.project = LayerView::Rules(&allow);
    case.user = LayerView::Rules(&allow);
    let call = mcp_facts(1);
    // Control: without governance the saved allow runs the call.
    assert_eq!(
        case.verdict(&call),
        PolicyVerdict::Allow(AllowBasis::Rule { layer: RuleLayer::Session, selector: github() })
    );

    case.governance = GovernanceMaterialized::Managed {
        kill_switch: false,
        deny_ceiling: vec![PolicySelector::Origin(ToolOrigin::Mcp)],
    };
    assert_eq!(
        case.verdict(&call),
        PolicyVerdict::Deny(DenyReason::ManagedDenyCeiling { selector: PolicySelector::Origin(ToolOrigin::Mcp) })
    );
    case.governance = GovernanceMaterialized::Managed { kill_switch: true, deny_ceiling: Vec::new() };
    assert_eq!(case.verdict(&call), PolicyVerdict::Deny(DenyReason::KillSwitch));
    assert_eq!(case.verdict(&facts(ApprovalAction::Read, &[])), PolicyVerdict::Deny(DenyReason::KillSwitch));
    case.governance = GovernanceMaterialized::Unreadable;
    assert_eq!(case.verdict(&call), PolicyVerdict::Deny(DenyReason::GovernanceUnreadable));
    // A ceiling on another tool leaves this one alone.
    case.governance = GovernanceMaterialized::Managed {
        kill_switch: false,
        deny_ceiling: vec![PolicySelector::Tool(tool("mcp::slack::post"))],
    };
    assert!(matches!(case.verdict(&call), PolicyVerdict::Allow(_)));
}

#[test]
fn a_deny_at_any_selector_level_in_any_layer_beats_allow_and_ask() {
    let session = [bound(github(), 1)];
    let user = [rule(PolicySelector::Origin(ToolOrigin::Mcp), RuleEffect::Deny)];
    let mut case = Case::new(TierMode::AutoApprove);
    case.session = &session;
    case.user = LayerView::Rules(&user);
    assert_eq!(
        case.verdict(&mcp_facts(1)),
        PolicyVerdict::Deny(DenyReason::Rule {
            layer: RuleLayer::User,
            selector: PolicySelector::Origin(ToolOrigin::Mcp)
        })
    );
    let quarantined = Case { project: LayerView::Quarantined, ..Case::new(TierMode::AutoApprove) };
    assert_eq!(
        quarantined.verdict(&facts(ApprovalAction::Read, &[])),
        PolicyVerdict::Deny(DenyReason::QuarantinedRules { layer: RuleLayer::Project })
    );
}

#[test]
fn a_changed_binding_turns_a_saved_allow_back_into_an_ask() {
    let saved = [bound(github(), 1)];
    let case = Case { project: LayerView::Rules(&saved), ..Case::new(TierMode::RequestApproval) };
    assert_eq!(
        case.verdict(&mcp_facts(1)),
        PolicyVerdict::Allow(AllowBasis::Rule { layer: RuleLayer::Project, selector: github() })
    );
    assert_eq!(
        case.verdict(&mcp_facts(2)),
        PolicyVerdict::Ask(AskBasis::BindingChanged { layer: RuleLayer::Project, selector: github() })
    );
    // A service-level allow is bound too; an origin-level one is not.
    let service = [bound(PolicySelector::Namespace(String::from("github")), 1)];
    let case = Case { project: LayerView::Rules(&service), ..Case::new(TierMode::RequestApproval) };
    assert!(matches!(case.verdict(&mcp_facts(2)), PolicyVerdict::Ask(AskBasis::BindingChanged { .. })));
    let class = [rule(PolicySelector::Origin(ToolOrigin::Mcp), RuleEffect::Allow)];
    let case = Case { project: LayerView::Rules(&class), ..Case::new(TierMode::RequestApproval) };
    assert!(matches!(case.verdict(&mcp_facts(2)), PolicyVerdict::Allow(AllowBasis::Rule { .. })));
}

#[test]
fn the_first_layer_with_a_match_decides_with_its_most_specific_rule() {
    // Within a layer the tool-level allow beats the class-level ask.
    let project = [rule(PolicySelector::Origin(ToolOrigin::Mcp), RuleEffect::Ask), bound(github(), 1)];
    let case = Case { project: LayerView::Rules(&project), ..Case::new(TierMode::RequestApproval) };
    assert!(matches!(case.verdict(&mcp_facts(1)), PolicyVerdict::Allow(_)));

    // An equally specific ask and allow: ask.
    let outbound = ApprovalFacts {
        action: ApprovalAction::Outbound {
            destination: EgressDestination::new("api.github.com", 443).unwrap(),
            transport: OutboundTransport::Https,
        },
        ..mcp_facts(1)
    };
    let tied = [
        bound(github(), 1),
        rule(PolicySelector::EgressHost { host: String::from("api.github.com"), port: None }, RuleEffect::Ask),
    ];
    let case = Case { project: LayerView::Rules(&tied), ..Case::new(TierMode::RequestApproval) };
    assert!(matches!(case.verdict(&outbound), PolicyVerdict::Ask(AskBasis::Rule { .. })));

    // Session before project before user.
    let ask = [rule(github(), RuleEffect::Ask)];
    let allow = [bound(github(), 1)];
    let case = Case { session: &ask, project: LayerView::Rules(&allow), ..Case::new(TierMode::RequestApproval) };
    assert_eq!(
        case.verdict(&mcp_facts(1)),
        PolicyVerdict::Ask(AskBasis::Rule { layer: RuleLayer::Session, selector: github() })
    );
    let case = Case { user: LayerView::Rules(&allow), ..Case::new(TierMode::RequestApproval) };
    assert_eq!(
        case.verdict(&mcp_facts(1)),
        PolicyVerdict::Allow(AllowBasis::Rule { layer: RuleLayer::User, selector: github() })
    );
}

#[test]
fn tier_defaults_apply_only_when_no_rule_decides() {
    let read = facts(ApprovalAction::Read, &["src/a.rs"]);
    let write = facts(ApprovalAction::Write, &["src/a.rs"]);
    let tunnel = facts(
        ApprovalAction::NetworkTunnel { destination: EgressDestination::new("db.example.com", 5432).unwrap() },
        &[],
    );
    let read_only = Case::new(TierMode::ReadOnly);
    assert_eq!(read_only.verdict(&read), PolicyVerdict::Allow(AllowBasis::TierDefault));
    assert_eq!(read_only.verdict(&write), PolicyVerdict::Deny(DenyReason::ReadOnlyTier));
    // A saved allow does not lift read-only.
    let allow_writes = [rule(PolicySelector::Global, RuleEffect::Allow)];
    let read_only_allowed = Case { project: LayerView::Rules(&allow_writes), ..Case::new(TierMode::ReadOnly) };
    assert_eq!(read_only_allowed.verdict(&write), PolicyVerdict::Deny(DenyReason::ReadOnlyTier));

    let request = Case::new(TierMode::RequestApproval);
    assert_eq!(request.verdict(&read), PolicyVerdict::Allow(AllowBasis::TierDefault));
    assert_eq!(request.verdict(&write), PolicyVerdict::Ask(AskBasis::TierDefault));

    let auto = Case::new(TierMode::AutoApprove);
    assert_eq!(auto.verdict(&tunnel), PolicyVerdict::Allow(AllowBasis::TierDefault));
    // An explicit ask still asks under auto-approve.
    let ask = [rule(PolicySelector::Global, RuleEffect::Ask)];
    let auto_ask = Case { user: LayerView::Rules(&ask), ..Case::new(TierMode::AutoApprove) };
    assert!(matches!(auto_ask.verdict(&tunnel), PolicyVerdict::Ask(AskBasis::Rule { .. })));
}

#[test]
fn a_directory_scope_grants_only_covered_targets_and_refuses_any_touched_one() {
    let repo = PolicySelector::DirectoryScope(dir("/work/repo"));
    let split = facts(ApprovalAction::Write, &["/work/repo/a.txt", "/other/b.txt"]);
    let inside = facts(ApprovalAction::Write, &["src/a.txt", "/work/repo/b.txt"]);
    assert!(repo.matches(&inside, MatchPurpose::Grant));
    assert!(!repo.matches(&split, MatchPurpose::Grant), "one uncovered target refuses the grant");
    assert!(repo.matches(&split, MatchPurpose::Refuse), "one covered target is enough to refuse");
    let prefix = PolicySelector::DirectoryScope(dir("/work/re"));
    assert!(!prefix.matches(&inside, MatchPurpose::Grant) && !prefix.matches(&inside, MatchPurpose::Refuse));
    // A resource that cannot be placed is refused by any directory deny and granted by none.
    let unplaced = facts(ApprovalAction::Write, &["~/x"]);
    let home = PolicySelector::DirectoryScope(dir("/Users/a"));
    assert!(home.matches(&unplaced, MatchPurpose::Refuse) && !home.matches(&unplaced, MatchPurpose::Grant));
    // Non-file calls carry no directory target.
    assert!(
        !repo.matches(
            &facts(ApprovalAction::Shell { program: String::from("ls") }, &["/work/repo"]),
            MatchPurpose::Refuse
        )
    );

    let grant = [rule(repo.clone(), RuleEffect::Allow)];
    let case = Case { project: LayerView::Rules(&grant), ..Case::new(TierMode::RequestApproval) };
    assert_eq!(case.verdict(&split), PolicyVerdict::Ask(AskBasis::TierDefault));
    let deny = [rule(PolicySelector::DirectoryScope(dir("/other")), RuleEffect::Deny)];
    let case = Case { session: &grant, project: LayerView::Rules(&deny), ..Case::new(TierMode::AutoApprove) };
    assert!(matches!(case.verdict(&split), PolicyVerdict::Deny(DenyReason::Rule { layer: RuleLayer::Project, .. })));
}

fn unattended(
    profile: UnattendedProfile,
    registration: RunRegistration,
    connector_policy: UnattendedConnectorPolicy,
) -> ExecutionContext {
    ExecutionContext::Unattended(UnattendedRun { profile, registration, connector_policy })
}

fn denial(verdict: &PolicyVerdict) -> Option<UnattendedDenialReason> {
    match verdict {
        PolicyVerdict::Deny(DenyReason::Unattended(denial)) => Some(denial.reason),
        _ => None,
    }
}

#[test]
fn an_unattended_run_never_asks() {
    let standard =
        unattended(UnattendedProfile::Standard, RunRegistration::Registered, UnattendedConnectorPolicy::Allow);
    let connector = mcp_facts(1);
    let explicit = [rule(github(), RuleEffect::Ask)];
    let stale = [bound(github(), 9)];

    // Control: the same connector call asks a person.
    assert_eq!(Case::new(TierMode::RequestApproval).verdict(&connector), PolicyVerdict::Ask(AskBasis::TierDefault));

    // Registered standard runs: default-ask and explicit-ask connectors follow the connector policy.
    let run = Case { context: standard, ..Case::new(TierMode::RequestApproval) };
    assert_eq!(run.verdict(&connector), PolicyVerdict::Allow(AllowBasis::UnattendedConnectorPolicy));
    let run = Case { context: standard, project: LayerView::Rules(&explicit), ..Case::new(TierMode::RequestApproval) };
    assert_eq!(run.verdict(&connector), PolicyVerdict::Allow(AllowBasis::UnattendedConnectorPolicy));
    let refusing =
        unattended(UnattendedProfile::Standard, RunRegistration::Registered, UnattendedConnectorPolicy::Deny);
    let run = Case { context: refusing, ..Case::new(TierMode::RequestApproval) };
    assert_eq!(denial(&run.verdict(&connector)), Some(UnattendedDenialReason::ConnectorPolicy));

    let high = facts(ApprovalAction::ComputerUse { class: crate::egress_cua::ComputerUseClass::Act }, &[]);
    let high_connector = ApprovalFacts { action: high.action.clone(), ..mcp_facts(1) };
    let run = Case { context: standard, ..Case::new(TierMode::RequestApproval) };
    assert_eq!(denial(&run.verdict(&high_connector)), Some(UnattendedDenialReason::HighRisk));
    let run = Case { context: standard, project: LayerView::Rules(&stale), ..Case::new(TierMode::RequestApproval) };
    assert_eq!(denial(&run.verdict(&connector)), Some(UnattendedDenialReason::NeedsConfirmation));
    let unregistered =
        unattended(UnattendedProfile::Standard, RunRegistration::Unregistered, UnattendedConnectorPolicy::Allow);
    let run = Case { context: unregistered, ..Case::new(TierMode::RequestApproval) };
    assert_eq!(denial(&run.verdict(&connector)), Some(UnattendedDenialReason::UnregisteredRun));
    let restricted =
        unattended(UnattendedProfile::Restricted, RunRegistration::Registered, UnattendedConnectorPolicy::Allow);
    let run = Case { context: restricted, ..Case::new(TierMode::RequestApproval) };
    assert_eq!(denial(&run.verdict(&connector)), Some(UnattendedDenialReason::NoApprover));
    let run = Case { context: standard, ..Case::new(TierMode::RequestApproval) };
    assert_eq!(
        denial(&run.verdict(&facts(ApprovalAction::Write, &["a.txt"]))),
        Some(UnattendedDenialReason::NoApprover)
    );
    let PolicyVerdict::Deny(DenyReason::Unattended(record)) = run.verdict(&high_connector) else {
        panic!("high-risk connector must be refused");
    };
    assert_eq!((record.tool, record.risk), (tool("mcp::github::create_issue"), RiskClassification::High));

    // Exhaustively: no combination produces an ask.
    let calls = [
        connector.clone(),
        high_connector.clone(),
        mcp_facts(2),
        facts(ApprovalAction::Read, &["src/a.rs"]),
        facts(ApprovalAction::Write, &["/tmp/x"]),
        facts(ApprovalAction::HostCode { verified: false }, &[]),
    ];
    let layers: [&[CapabilityRule]; 3] = [&[], &explicit, &stale];
    for tier in [TierMode::ReadOnly, TierMode::RequestApproval, TierMode::AutoApprove] {
        for profile in [UnattendedProfile::Standard, UnattendedProfile::Restricted] {
            for registration in [RunRegistration::Registered, RunRegistration::Unregistered] {
                for policy in [UnattendedConnectorPolicy::Allow, UnattendedConnectorPolicy::Deny] {
                    for rules in layers {
                        let case = Case {
                            context: unattended(profile, registration, policy),
                            project: LayerView::Rules(rules),
                            ..Case::new(tier)
                        };
                        for call in &calls {
                            let verdict = case.verdict(call);
                            assert!(
                                !matches!(verdict, PolicyVerdict::Ask(_)),
                                "{tier:?} {profile:?} {registration:?} {policy:?}: {verdict:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

fn partition(account: &str, project: Option<&str>) -> PolicyPartition {
    PolicyPartition {
        account: AccountPartition::Account { account_id: AccountId::new(account).unwrap() },
        workspace: project.map_or(WorkspacePartition::UserGlobal, |id| WorkspacePartition::Project {
            project_id: ProjectId::new(id).unwrap(),
        }),
    }
}

#[test]
fn the_rules_document_round_trips_and_quarantines_bad_input() {
    let mut document = CapabilityRulesDocument::default();
    let mine = partition("acct_a", Some("prj_1"));
    document.upsert(&mine, bound(github(), 1)).unwrap();
    document
        .upsert(
            &mine,
            rule(
                PolicySelector::EgressHost { host: String::from("api.github.com"), port: Some(443) },
                RuleEffect::Deny,
            ),
        )
        .unwrap();
    document.upsert(&partition("acct_a", None), rule(PolicySelector::Global, RuleEffect::Ask)).unwrap();
    // Upserting the same selector replaces the rule.
    document.upsert(&mine, bound(github(), 2)).unwrap();
    assert_eq!(document.rules_for(&mine).len(), 2);
    assert_eq!(document.rules_for(&mine)[1].binding_evidence_digest, Some(digest(2)));
    assert!(document.rules_for(&partition("acct_b", Some("prj_1"))).is_empty(), "accounts are isolated");

    let bytes = serde_json::to_vec(&document).unwrap();
    assert_eq!(CapabilityRulesDocument::decode(&bytes).unwrap(), document);
    let wire = String::from_utf8(bytes).unwrap();
    assert!(wire.contains(r#"{"level":"tool","target":"mcp::github::create_issue"}"#), "{wire}");
    assert!(wire.contains(&format!(r#""bindingEvidenceDigest":"sha256:{}""#, "02".repeat(32))), "{wire}");
    assert!(wire.contains(r#"{"level":"global"}"#), "{wire}");

    assert!(document.remove(&mine, &github()));
    assert!(!document.remove(&mine, &github()));

    let quarantined = |text: &str| CapabilityRulesDocument::decode(text.as_bytes()).unwrap_err();
    assert_eq!(quarantined(r#"{"version":2,"partitions":[]}"#), RulesDocumentError::UnsupportedVersion { found: 2 });
    assert_eq!(quarantined(r#"{"version":1,"partitions":[],"extra":true}"#), RulesDocumentError::Malformed);
    assert_eq!(quarantined("not json"), RulesDocumentError::Malformed);
    let anon = r#"{"account":{"kind":"anonymous"},"workspace":{"kind":"user-global"}}"#;
    let global = r#"{"selector":{"level":"global"},"effect":"allow"}"#;
    assert_eq!(
        quarantined(&format!(r#"{{"version":1,"partitions":[{{"partition":{anon},"rules":[{global},{global}]}}]}}"#)),
        RulesDocumentError::DuplicateSelector
    );
    assert_eq!(
        quarantined(&format!(
            r#"{{"version":1,"partitions":[{{"partition":{anon},"rules":[]}},{{"partition":{anon},"rules":[]}}]}}"#
        )),
        RulesDocumentError::DuplicatePartition
    );
    let upper = r#"{"selector":{"level":"egress-host","target":{"host":"API.github.com"}},"effect":"deny"}"#;
    assert_eq!(
        quarantined(&format!(r#"{{"version":1,"partitions":[{{"partition":{anon},"rules":[{upper}]}}]}}"#)),
        RulesDocumentError::InvalidSelector
    );
    assert_eq!(
        document.upsert(&mine, rule(PolicySelector::Namespace(String::new()), RuleEffect::Deny)),
        Err(RulesDocumentError::InvalidSelector)
    );
}
