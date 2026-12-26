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

const SAVED: &str = "2023-11-14T22:13:20.000Z";

fn saved() -> SavedAt {
    SavedAt::parse(SAVED).unwrap()
}

fn grant(action: &str, resource: &str, exact: bool) -> CapabilityRule {
    CapabilityRule::from(CapabilityGrant {
        action: action.to_owned(),
        resource: resource.to_owned(),
        exact,
        saved_at: saved(),
    })
}

fn anonymous_user_global() -> PolicyPartition {
    PolicyPartition { account: AccountPartition::Anonymous, workspace: WorkspacePartition::UserGlobal }
}

/// What `JSON.stringify(document, null, 2) + "\n"` writes for [`v1_document`].
const V1_FILE: &str = r#"{
  "version": 1,
  "partitions": {
    "anonymous": {
      "user-global": [
        {
          "action": "shell",
          "resource": "cargo test",
          "effect": "allow",
          "match": "exact",
          "at": "2023-11-14T22:13:20.000Z"
        }
      ]
    },
    "acct:abc": {
      "7": [
        {
          "action": "shell",
          "resource": "npm run build *",
          "effect": "allow",
          "at": "2023-11-14T22:13:20.000Z"
        }
      ],
      "prj_1": [
        {
          "action": "external_directory",
          "resource": "/work/out/*",
          "effect": "allow",
          "at": "2023-11-14T22:13:20.000Z"
        }
      ]
    }
  }
}
"#;

fn v1_document() -> CapabilityRulesDocument {
    let mut document = CapabilityRulesDocument::default();
    document.upsert(&anonymous_user_global(), grant("shell", "cargo test", true)).unwrap();
    document.upsert(&partition("acct:abc", Some("prj_1")), grant("external_directory", "/work/out/*", false)).unwrap();
    // An array-index key goes first, as in the JavaScript object V1 stringifies.
    document.upsert(&partition("acct:abc", Some("7")), grant("shell", "npm run build *", false)).unwrap();
    document
}

/// Prints the encoded [`v1_document`] between `V1-CAPABILITY-RULES` markers (seen with
/// `--nocapture`), for the V1 parser (`parseCapabilityRulesDocument`) to read in a parity check.
#[test]
fn the_rules_document_is_the_v1_file_byte_for_byte() {
    let document = v1_document();
    let bytes = document.encode().unwrap();
    let encoded = String::from_utf8(bytes).unwrap();
    print!("V1-CAPABILITY-RULES\n{encoded}V1-CAPABILITY-RULES\n");
    assert_eq!(encoded, V1_FILE);
    // A V1 file reads back into the same document and encodes to the same bytes.
    assert_eq!(CapabilityRulesDocument::decode(V1_FILE.as_bytes()).unwrap(), document);
    assert_eq!(serde_json::to_vec_pretty(&document).unwrap(), V1_FILE.trim_end().as_bytes());
    let mine = partition("acct:abc", Some("prj_1"));
    assert_eq!(document.grants_for(&mine).len(), 1);
    assert!(document.grants_for(&partition("acct:other", Some("prj_1"))).is_empty(), "accounts are isolated");
    assert!(document.rules_for(&mine).iter().all(|rule| rule.effect == RuleEffect::Allow));

    // Entries are read in any key order and a repeated key keeps its first place with the last
    // value, as `JSON.parse` does; V1 writes them back in its own order.
    let shuffled = r#"{"partitions":{"anonymous":{"user-global":[
        {"at":"2023-11-14T22:13:20.000Z","match":"exact","resource":"cargo test","effect":"allow","action":"shell"}]},
        "acct:abc":{"prj_1":[],"7":[{"resource":"npm run build *","action":"shell","effect":"allow","at":"x"}],
        "prj_1":[{"effect":"allow","action":"external_directory","resource":"/work/out/*","at":"2023-11-14T22:13:20.000Z"}],
        "7":[{"resource":"npm run build *","action":"shell","effect":"allow","at":"2023-11-14T22:13:20.000Z"}]}},
        "version":1.0}"#;
    assert_eq!(CapabilityRulesDocument::decode(shuffled.as_bytes()).unwrap().encode().unwrap(), V1_FILE.as_bytes());

    // Removing the last grant of a workspace drops it, then its account.
    let mut document = v1_document();
    let cargo = PolicySelector::Capability(CapabilityGrant {
        action: String::from("shell"),
        resource: String::from("cargo test"),
        exact: false,
        saved_at: SavedAt::from_utc(UtcTimestamp::UNIX_EPOCH),
    });
    assert!(document.remove(&anonymous_user_global(), &cargo), "a grant is identified by action and resource");
    assert!(!document.remove(&anonymous_user_global(), &cargo));
    assert!(!document.remove(&mine, &github()), "the document holds no tool selectors");
    let encoded = String::from_utf8(document.encode().unwrap()).unwrap();
    assert!(!encoded.contains("anonymous") && encoded.contains("acct:abc"), "{encoded}");
    assert_eq!(
        CapabilityRulesDocument::default().encode().unwrap(),
        b"{\n  \"version\": 1,\n  \"partitions\": {}\n}\n"
    );
}

#[test]
fn a_document_v1_would_not_read_is_quarantined() {
    let quarantined = |text: &str| CapabilityRulesDocument::decode(text.as_bytes()).unwrap_err();
    let with_entry =
        |entry: &str| format!(r#"{{"version":1,"partitions":{{"anonymous":{{"user-global":[{entry}]}}}}}}"#);
    let entry = |extra: &str| {
        with_entry(&format!(
            r#"{{"action":"shell","resource":"ls","effect":"allow","at":"2023-11-14T22:13:20Z"{extra}}}"#
        ))
    };
    assert!(CapabilityRulesDocument::decode(entry("").as_bytes()).is_ok());
    assert!(CapabilityRulesDocument::decode(entry(r#","match":"exact""#).as_bytes()).is_ok());
    assert!(
        CapabilityRulesDocument::decode(br#"{"version":1,"partitions":{"acct:a":{},"anonymous":{"p":[]}}}"#).is_ok()
    );

    assert_eq!(quarantined(r#"{"version":2,"partitions":{}}"#), RulesDocumentError::UnsupportedVersion { found: 2 });
    for text in [
        "not json",
        "[]",
        r#"{"version":"1","partitions":{}}"#,
        r#"{"version":1,"partitions":{},"extra":true}"#,
        r#"{"version":1}"#,
        r#"{"version":1,"partitions":[]}"#,
        r#"{"version":1,"partitions":{"anonymous":[]}}"#,
        r#"{"version":1,"partitions":{"anonymous":{"user-global":{}}}}"#,
        r#"{"version":1,"partitions":{"":{"user-global":[]}}}"#,
        r#"{"version":1,"partitions":{"anonymous":{"":[]}}}"#,
        // The legacy selector-and-effect shape is not a V1 entry.
        r#"{"version":1,"partitions":{"anonymous":{"user-global":[{"selector":{"level":"global"},"effect":"allow"}]}}}"#,
    ] {
        assert_eq!(quarantined(text), RulesDocumentError::Malformed, "{text}");
    }
    for extra in [r#","match":"prefix""#, r#","match":null"#, r#","binding":"x""#] {
        assert_eq!(quarantined(&entry(extra)), RulesDocumentError::Malformed, "{extra}");
    }
    for bad in [
        r#"{"action":"shell","resource":"ls","effect":"deny","at":"2023-11-14T22:13:20Z"}"#,
        r#"{"action":"","resource":"ls","effect":"allow","at":"2023-11-14T22:13:20Z"}"#,
        r#"{"action":"shell","resource":"","effect":"allow","at":"2023-11-14T22:13:20Z"}"#,
        r#"{"action":"shell","resource":"ls","effect":"allow"}"#,
        r#"{"action":"shell","resource":"ls","effect":"allow","at":"yesterday"}"#,
        r#"{"action":"shell","resource":"ls","effect":"allow","at":42}"#,
        r#"{"action":"shell","resource":7,"effect":"allow","at":"2023-11-14T22:13:20Z"}"#,
    ] {
        assert_eq!(quarantined(&with_entry(bad)), RulesDocumentError::Malformed, "{bad}");
    }
}

#[test]
fn saved_times_are_the_iso_strings_v1_writes_and_reads() {
    assert_eq!(SavedAt::from_utc(UtcTimestamp::from_epoch_millis(1_700_000_000_000)).as_str(), SAVED);
    assert_eq!(SavedAt::from_utc(UtcTimestamp::UNIX_EPOCH).as_str(), "1970-01-01T00:00:00.000Z");
    assert_eq!(SavedAt::from_utc(UtcTimestamp::from_epoch_millis(-1)).as_str(), "1969-12-31T23:59:59.999Z");
    assert_eq!(
        SavedAt::from_utc(UtcTimestamp::from_epoch_millis(951_782_400_123)).as_str(),
        "2000-02-29T00:00:00.123Z"
    );
    assert_eq!(
        SavedAt::from_utc(UtcTimestamp::from_epoch_millis(253_402_300_800_000)).as_str(),
        "+010000-01-01T00:00:00.000Z"
    );
    for text in [
        SAVED,
        "2024-02-29",
        "2023-11-14T22:13",
        "2023-11-14 22:13:20",
        "2023-11-14T22:13:20.5+08:00",
        "2023-11-14T22:13:20-0530",
        "+010000-01-01T00:00:00.000Z",
    ] {
        assert!(SavedAt::parse(text).is_ok(), "{text}");
    }
    for text in [
        "",
        "2023-02-29",
        "2023-13-01",
        "2023-11-14T24:00",
        "2023-11-14T22:13:60",
        "2023-11-14T",
        "-000000-01-01",
        "2023-11-14Z0",
    ] {
        assert!(SavedAt::parse(text).is_err(), "{text}");
    }
}

#[test]
fn wildcards_match_as_v1_matches_them() {
    for (input, pattern) in [
        ("cargo test", "cargo test *"),
        ("cargo test --lib", "cargo test *"),
        ("rm -rf /tmp/x", "rm *"),
        ("/work/repo/a.txt", "/work/repo/*"),
        ("C:\\work\\a.txt", "C:/work/*"),
        ("ls", "l?"),
        ("printf 'a\nb'", "printf *"),
        ("anything", "*"),
    ] {
        assert!(wildcard_match(input, pattern), "{input} ~ {pattern}");
    }
    for (input, pattern) in [
        ("cargo testx", "cargo test *"),
        ("cargo", "cargo test *"),
        ("xcargo test", "cargo test *"),
        ("/work/repo2/a.txt", "/work/repo/*"),
        ("ls", "l??"),
        ("a.b", "a?c"),
    ] {
        assert!(!wildcard_match(input, pattern), "{input} !~ {pattern}");
    }
}

/// The capability rules document refuses everything V1 cannot state, so no rule there can be
/// wider than one command or one action's saved resource.
#[test]
fn only_a_grant_v1_can_state_is_saved() {
    let mut document = v1_document();
    let mine = anonymous_user_global();
    for (rule, error) in [
        // The blanket grant of a whole tool, the old "allow always".
        (rule(PolicySelector::Tool(tool("builtin:shell")), RuleEffect::Allow), RulesDocumentError::NotPersistable),
        (bound(github(), 1), RulesDocumentError::NotPersistable),
        (rule(PolicySelector::Global, RuleEffect::Allow), RulesDocumentError::NotPersistable),
        (rule(PolicySelector::DirectoryScope(dir("/work")), RuleEffect::Allow), RulesDocumentError::NotPersistable),
        (
            CapabilityRule { effect: RuleEffect::Deny, ..grant("shell", "rm *", false) },
            RulesDocumentError::NotPersistable,
        ),
        (
            CapabilityRule { effect: RuleEffect::Ask, ..grant("shell", "rm *", false) },
            RulesDocumentError::NotPersistable,
        ),
        (
            CapabilityRule { binding_evidence_digest: Some(digest(1)), ..grant("shell", "rm *", false) },
            RulesDocumentError::NotPersistable,
        ),
        // A shell pattern made of wildcards would allow every command.
        (grant("shell", "*", false), RulesDocumentError::NotPersistable),
        (grant("shell", " * ? ", false), RulesDocumentError::NotPersistable),
        (grant("shell", "", true), RulesDocumentError::InvalidSelector),
        (grant("", "ls", true), RulesDocumentError::InvalidSelector),
    ] {
        assert_eq!(document.upsert(&mine, rule.clone()), Err(error), "{rule:?}");
    }
    let aliases = [
        PolicyPartition {
            account: AccountPartition::Account { account_id: AccountId::new("anonymous").unwrap() },
            workspace: WorkspacePartition::UserGlobal,
        },
        partition("acct:abc", Some("user-global")),
    ];
    for partition in aliases {
        assert_eq!(document.upsert(&partition, grant("shell", "ls", true)), Err(RulesDocumentError::InvalidPartition));
    }
    assert_eq!(document, v1_document(), "a refused rule leaves the document as it was");
    // A `*` command is fine once it is read literally.
    assert_eq!(document.upsert(&mine, grant("shell", "*", true)), Ok(()));
}

/// A shell call as the engine states it: one resource for each command of the line.
fn shell(commands: &[&str]) -> ApprovalFacts {
    ApprovalFacts {
        canonical_tool_id: tool("builtin:shell"),
        ..facts(ApprovalAction::Shell { program: commands.first().copied().unwrap_or_default().to_owned() }, commands)
    }
}

#[test]
fn allowing_a_command_always_allows_that_command_and_nothing_else() {
    let cargo_test = shell(&["cargo test"]);
    let rules = persistable_rules_for_call(&cargo_test, saved()).unwrap();
    assert_eq!(rules, [grant("shell", "cargo test", true)]);

    // The rule round-trips through the document the next evaluation reads.
    let mine = partition("acct:abc", Some("prj_1"));
    let mut document = CapabilityRulesDocument::default();
    for rule in rules {
        document.upsert(&mine, rule).unwrap();
    }
    let document = CapabilityRulesDocument::decode(&document.encode().unwrap()).unwrap();
    let saved_rules = document.rules_for(&mine);
    let case = Case { project: LayerView::Rules(&saved_rules), ..Case::new(TierMode::RequestApproval) };
    assert!(matches!(
        case.verdict(&cargo_test),
        PolicyVerdict::Allow(AllowBasis::Rule { layer: RuleLayer::Project, selector: PolicySelector::Capability(_) })
    ));
    for other in
        [shell(&["rm -rf /"]), shell(&["cargo test", "rm -rf /"]), shell(&["cargo test --lib"]), shell(&["cargo"])]
    {
        assert_eq!(case.verdict(&other), PolicyVerdict::Ask(AskBasis::TierDefault), "{other:?}");
    }
    // A call that is not a command reaches no grant of `shell`, and has no grant of its own.
    assert_eq!(case.verdict(&mcp_facts(1)), PolicyVerdict::Ask(AskBasis::TierDefault));
    for call in [mcp_facts(1), facts(ApprovalAction::Write, &["a.txt"]), shell(&[])] {
        assert_eq!(persistable_rules_for_call(&call, saved()), Err(RulesDocumentError::NotPersistable), "{call:?}");
    }
    // The saved command is read literally: a `*` in it is not a wildcard.
    let glob_command = shell(&["rm *.log"]);
    let literal = persistable_rules_for_call(&glob_command, saved()).unwrap();
    let case = Case { project: LayerView::Rules(&literal), ..Case::new(TierMode::RequestApproval) };
    assert!(matches!(case.verdict(&glob_command), PolicyVerdict::Allow(AllowBasis::Rule { .. })));
    assert_eq!(case.verdict(&shell(&["rm important.log"])), PolicyVerdict::Ask(AskBasis::TierDefault));
    // A user's deny of the command still outranks the saved grant.
    let deny = [CapabilityRule { effect: RuleEffect::Deny, ..grant("shell", "cargo *", false) }];
    let case = Case { session: &deny, project: LayerView::Rules(&saved_rules), ..Case::new(TierMode::RequestApproval) };
    assert!(matches!(
        case.verdict(&cargo_test),
        PolicyVerdict::Deny(DenyReason::Rule { layer: RuleLayer::Session, .. })
    ));
}

/// The first two are what `ShellParse.scan` of the pinned engine makes of `echo hello pwd` and of
/// `echo hello && pwd`. Joined with a space they are the same text. Saving per command keeps each
/// command boundary distinct while matching `ext`'s per-resource `capabilityRulesAllow`.
#[test]
fn a_call_allowed_for_good_allows_no_other_split_or_order_of_the_same_words() {
    let calls: [&[&str]; 9] = [
        &["echo hello pwd"],
        &["echo hello", "pwd"],
        &["echo", "hello pwd"],
        &["pwd", "echo hello"],
        &["echo hello", "pwd", "pwd"],
        &["echo hello"],
        // One command each, whose text reads like a list of commands.
        &[r#"["echo hello","pwd"]"#],
        &[r#"["echo hello pwd"]"#],
        &[r#"[ "echo hello", "pwd" ]"#],
    ];
    let mine = partition("acct:abc", Some("prj_1"));
    for saved_call in calls {
        let mut document = CapabilityRulesDocument::default();
        for rule in persistable_rules_for_call(&shell(saved_call), saved()).unwrap() {
            document.upsert(&mine, rule).unwrap();
        }
        let document = CapabilityRulesDocument::decode(&document.encode().unwrap()).unwrap();
        let rules = document.rules_for(&mine);
        let case = Case { project: LayerView::Rules(&rules), ..Case::new(TierMode::RequestApproval) };
        for asked in calls {
            let covered = asked.iter().all(|command| saved_call.contains(command));
            assert_eq!(document.remembers(&mine, &shell(asked)), covered, "saved {saved_call:?}, asked {asked:?}");
            let allowed = matches!(case.verdict(&shell(asked)), PolicyVerdict::Allow(AllowBasis::Rule { .. }));
            assert_eq!(allowed, covered, "the evaluator: saved {saved_call:?}, asked {asked:?}");
        }
    }
}

#[test]
fn compound_shell_command_saves_one_exact_rule_per_command_matching_ext_store() {
    let compound = shell(&["npm i -g cp-third", "cp-third"]);
    let rules = persistable_rules_for_call(&compound, saved()).unwrap();
    assert_eq!(
        rules,
        [grant("shell", "npm i -g cp-third", true), grant("shell", "cp-third", true)],
        "compound shell commands must save one exact rule per command, never a JSON array string"
    );

    let mine = partition("acct:abc", Some("prj_1"));
    let mut document = CapabilityRulesDocument::default();
    for rule in &rules {
        document.upsert(&mine, rule.clone()).unwrap();
    }
    let decoded = CapabilityRulesDocument::decode(&document.encode().unwrap()).unwrap();
    assert!(decoded.remembers(&mine, &compound));
    let saved_rules = decoded.rules_for(&mine);
    let case = Case { project: LayerView::Rules(&saved_rules), ..Case::new(TierMode::RequestApproval) };
    assert!(matches!(case.verdict(&compound), PolicyVerdict::Allow(AllowBasis::Rule { .. })));

    // Different split or extra unapproved command must still ask.
    for other in [
        shell(&["npm i -g cp-third cp-third"]),
        shell(&["npm i -g cp-third", "rm -rf /"]),
        shell(&["cp-third", "rm -rf /"]),
    ] {
        assert!(!decoded.remembers(&mine, &other), "must not remember {other:?}");
        assert_eq!(case.verdict(&other), PolicyVerdict::Ask(AskBasis::TierDefault), "{other:?}");
    }

    // Revoking the install rule stops covering the compound call immediately.
    let mut revoked = decoded;
    assert!(revoked.take_back(std::slice::from_ref(&mine), "shell", "npm i -g cp-third"));
    assert!(!revoked.remembers(&mine, &compound));
    let left_rules = revoked.rules_for(&mine);
    let case = Case { project: LayerView::Rules(&left_rules), ..Case::new(TierMode::RequestApproval) };
    assert_eq!(case.verdict(&compound), PolicyVerdict::Ask(AskBasis::TierDefault));
}

/// A line may reach the policy whole, or with a redirection in one of its commands. The `*` of a
/// pattern stands for the arguments of the command it names, never for an operator and what follows.
#[test]
fn a_pattern_allows_no_second_command_redirection_or_substitution() {
    let decide = |effect: RuleEffect, pattern: &str, line: &str| {
        let rules = [CapabilityRule { effect, ..grant("shell", pattern, false) }];
        Case { session: &rules, ..Case::new(TierMode::RequestApproval) }.verdict(&shell(&[line]))
    };
    let allows =
        |pattern: &str, line: &str| matches!(decide(RuleEffect::Allow, pattern, line), PolicyVerdict::Allow(_));
    for simple in [
        "git status",
        "git status --short",
        "git status 'a && b; c | d > e $(f)'",
        "git status \"a && b; c | d > e\"",
        "git status a\\ b",
        "git status $HOME",
    ] {
        assert!(allows("git status *", simple), "{simple}");
    }
    for operator in ["&&", "||", "|", ";", "&", "|&", "\n", "\r\n", ">", ">>", "<", "<<<", "2>&1 |", "&>"] {
        for spaced in [format!(" {operator} "), operator.to_owned()] {
            let line = format!("git status{spaced}rm -rf /tmp/x");
            assert!(!allows("git status*", &line), "{line:?}");
            assert!(!allows("git status *", &format!("git status x{spaced}sh")), "{line:?}");
            assert!(matches!(decide(RuleEffect::Deny, "*rm -rf*", &line), PolicyVerdict::Deny(_)), "{line:?}");
        }
    }
    for hidden in [
        "ls $(rm -rf x)",
        "ls `rm -rf x`",
        "ls \"$(rm -rf x)\"",
        "ls \"`rm -rf x`\"",
        "ls <(rm -rf x)",
        "ls ${x:-$(rm -rf x)}",
        "ls (rm)",
        "ls $'\\'' ; rm -rf '$x'",
        "ls 'a'\\'' ; rm -rf x '",
        "ls \\& rm -rf x",
        "ls 'never closed ; rm -rf x",
        "ls \"never closed ; rm -rf x",
    ] {
        assert!(!allows("ls *", hidden), "{hidden}");
        assert!(!allows("ls*", hidden), "{hidden}");
    }
    assert!(!allows("ls", "ls | sh") && !allows("ls *", "ls | sh") && !allows("git status", "git status && rm -rf x"));
    // Named whole, a line is allowed as it stands.
    assert!(allows("cargo test && cargo fmt", "cargo test && cargo fmt"));
    assert!(!allows("cargo test && *", "cargo test && rm -rf x"));
}

/// The engine hands a line over as its commands, whatever joined them. What is allowed for each of them
/// is not allowed for all of them together; a line saved as it stands still is, and a refusal of one
/// command refuses the line. `capabilityRulesAllow` of `packages/ext/src/policy/store.ts` still allows
/// each command by itself: "always" saves one pattern for each there.
#[test]
fn a_pattern_allows_one_command_and_no_line_of_several() {
    let decide = |rule: CapabilityRule, commands: &[&str]| {
        Case { project: LayerView::Rules(&[rule]), ..Case::new(TierMode::RequestApproval) }.verdict(&shell(commands))
    };
    let allow = |pattern: &str, commands: &[&str]| decide(grant("shell", pattern, false), commands);
    let asked = PolicyVerdict::Ask(AskBasis::TierDefault);
    assert!(matches!(allow("cargo *", &["cargo test"]), PolicyVerdict::Allow(_)));
    for operator in [" && ", " || ", " | ", " ; "] {
        let line = ["cargo test", "cargo fmt"].join(operator);
        let commands: Vec<&str> = line.split(operator).collect();
        assert_eq!(commands.len(), 2);
        assert_eq!(allow("cargo *", &commands), asked, "{line}");
        assert_eq!(allow("cargo *", &[&line]), asked, "{line}");
        for refused in ["cargo fmt", "cargo *"] {
            let deny = CapabilityRule { effect: RuleEffect::Deny, ..grant("shell", refused, false) };
            assert!(matches!(decide(deny, &commands), PolicyVerdict::Deny(_)), "{refused} in {line}");
        }
        let legacy_json = grant("shell", r#"["cargo test","cargo fmt"]"#, true);
        assert_eq!(decide(legacy_json, &commands), asked, "legacy JSON array must not match {line}");
        let exact_pair = [grant("shell", "cargo test", true), grant("shell", "cargo fmt", true)];
        let pair_case = Case { project: LayerView::Rules(&exact_pair), ..Case::new(TierMode::RequestApproval) };
        assert!(matches!(pair_case.verdict(&shell(&commands)), PolicyVerdict::Allow(_)), "{line}");
    }
}
