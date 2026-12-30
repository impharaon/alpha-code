//! The engine's approval replies (design §6.7 `ApprovalReplyPort`) and which answers a card may
//! offer. `codepuppy-engine` implements the port; the composition root injects it. A persistent
//! decision is saved by this domain first, so the port only ever carries `once` or a rejection.

use codepuppy_contracts::entities::{ApprovalRequestId, ApprovalScope, ProjectId};
use codepuppy_contracts::primitives::{EpochFence, MutationFailure, UtcTimestamp};

use crate::DomainError;
use crate::directory_fence::folder_rule;
use crate::egress_documents::EgressSite;
use crate::fingerprint::{ApprovalAction, ApprovalFacts};
use crate::rules::{
    CapabilityRule, CapabilityRulesDocument, EXTERNAL_DIRECTORY_ACTION, EXTERNAL_DIRECTORY_READ_ACTION,
    PolicyPartition, SavedAt, capability_rules_from_save, literal_folder_read_rules, persistable_rules_for_call,
};
use crate::tool_policy::{ToolPolicyRecord, ToolPolicySelector, ToolPolicyState};

/// The engine's approval replies. A persistent scope never reaches the engine as `always`.
pub trait ApprovalReplyPort: Send + Sync {
    /// Whether the engine that asked under `fence` is there to hear an answer. Once it is gone nobody waits for one, and
    /// nothing may be written down for it.
    fn is_there(&self, _fence: &EpochFence) -> bool {
        true
    }
    fn reply_once(&self, request: &ApprovalRequestId, fence: &EpochFence) -> Result<(), MutationFailure<DomainError>>;
    fn reply_reject(&self, request: &ApprovalRequestId, fence: &EpochFence)
    -> Result<(), MutationFailure<DomainError>>;
}

/// How the user answered a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApprovalChoice {
    Once,
    /// Remembered for the project the request came from.
    Always {
        project: ProjectId,
        workspace_key: String,
    },
    /// Remembered for the user, in every project.
    AlwaysEverywhere,
    /// Computer use, until it is stopped or its hour is over. Kept in memory.
    Session,
    /// Not an answer of its own: the user allowed computer use for the session before. It holds only
    /// while that does.
    UnderSession,
    /// Not an answer of its own either: the user allowed this very call for good before.
    UnderRule,
    Deny,
}

impl ApprovalChoice {
    /// How far the answer reaches; `None` when it refuses. One given before lets this call through and adds nothing.
    pub fn allows(&self) -> Option<ApprovalScope> {
        Some(match self {
            Self::Always { project, workspace_key } => {
                ApprovalScope::Project { project_id: project.clone(), workspace_key: workspace_key.clone() }
            }
            Self::AlwaysEverywhere => ApprovalScope::User,
            Self::Session => ApprovalScope::Session,
            Self::Once | Self::UnderSession | Self::UnderRule => ApprovalScope::Once,
            Self::Deny => return None,
        })
    }

    /// "Always" for what `action` asks, where that belongs to no project; `None` where it is remembered for the one
    /// it came from. The site of a held connection is allowed wherever the user works. The computer is never
    /// anybody's for good.
    pub const fn always_for(action: &ApprovalAction) -> Option<Self> {
        match action {
            ApprovalAction::NetworkTunnel { .. } => Some(Self::AlwaysEverywhere),
            ApprovalAction::ComputerUse { .. } => Some(Self::Session),
            _ => None,
        }
    }
}

/// What a tool is to do in a folder outside of the project. The engine says it of each tool, in one place
/// (`packages/ext/engine/file-access-transform.ts`); the card names it, and "always" keeps that and no more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderAccess {
    Read,
    Write,
}

impl FolderAccess {
    /// What the request for `action` states in its `metadata`; `None` where it is about no such folder or does not say.
    pub fn stated(action: &str, metadata: &serde_json::Value) -> Option<Self> {
        let access = metadata.get("directoryAccess").filter(|_| action == EXTERNAL_DIRECTORY_ACTION)?;
        match access.get("access")?.as_str()? {
            "read" => Some(Self::Read),
            "write" => Some(Self::Write),
            _ => None,
        }
    }
}

/// The identity-axis policy facts carried on `metadata.policy` of a request (`PermissionDialog.tsx`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyBasis {
    /// True only when `metadata.policy.askedBy == "policy"`. (`ruleset`, `install`, or unknown is false.)
    pub by_policy: bool,
    /// `metadata.policy.canonical`, when present.
    pub canonical: Option<String>,
    /// `metadata.policy.bindingDigest` (`sha256:<64 hex>`), when present.
    pub binding_digest: Option<String>,
    /// `metadata.policy.directory`, when present.
    pub directory: Option<String>,
}

/// What a request brings along (`save` and `metadata.policy`) so the domain can decide what "always"
/// saves without widening a card beyond what it names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RememberBasis {
    /// Engine permission action (`edit`, `read`, `external_directory`, `webfetch`, `task`, `shell`, …).
    pub action: String,
    /// Exact entries of `request.save`.
    pub save: Vec<String>,
    /// Present for identity-axis requests (`metadata.policy` is an object).
    pub policy: Option<PolicyBasis>,
    /// What it is to do in the folder it asks for. A write request without verified `target_identity` is never
    /// saved as a read grant or through `request.save`.
    pub access: Option<FolderAccess>,
}

/// The one plan for what "always allow" saves for an approval card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RememberPlan {
    /// Identity-axis tool policy: enable the exact canonical tool with its `bindingDigest`.
    ToolPolicy { directory: Option<String>, record: ToolPolicyRecord },
    /// Capability-axis rules persisted in `capability-rules.json`: those of a call, or for a directory write the
    /// `external_directory` rule of each folder, which opens it in the fences to come.
    CapabilityRules(Vec<CapabilityRule>),
    /// Held network connection: remembered site in `egress-sites.json`.
    EgressSite,
}

/// The one decision of whether and how "always allow" can be remembered for an approval request:
/// matches the released client (`PermissionDialog.tsx` `permissionApprovalOf` + `persistence`).
pub fn remember_plan(facts: &ApprovalFacts, basis: Option<&RememberBasis>, saved_at: SavedAt) -> Option<RememberPlan> {
    if let ApprovalAction::NetworkTunnel { destination } = &facts.action {
        return EgressSite::of(destination.host()).is_ok().then_some(RememberPlan::EgressSite);
    }
    if matches!(facts.action, ApprovalAction::ComputerUse { .. } | ApprovalAction::PackageInstall) {
        return None;
    }
    if let Some(targets) = &facts.target_identity {
        let rules = targets.directories().into_iter().map(|directory| folder_rule(&directory, saved_at.clone()));
        return Some(RememberPlan::CapabilityRules(rules.collect()));
    }
    if let Some(basis) = basis {
        if let Some(policy) = &basis.policy {
            if !policy.by_policy {
                return None;
            }
            let canonical = policy.canonical.as_ref()?;
            let binding_digest = policy.binding_digest.as_ref()?;
            let record = ToolPolicyRecord::new(
                ToolPolicySelector::Tool { canonical: canonical.clone() },
                ToolPolicyState::Enabled,
                Some(binding_digest.clone()),
            )
            .ok()?;
            return Some(RememberPlan::ToolPolicy { directory: policy.directory.clone(), record });
        }
        if matches!(facts.action, ApprovalAction::Shell { .. }) {
            if basis.save.is_empty() {
                return None;
            }
            return persistable_rules_for_call(facts, saved_at).ok().map(RememberPlan::CapabilityRules);
        }
        if basis.action == EXTERNAL_DIRECTORY_ACTION {
            if basis.access == Some(FolderAccess::Write) || basis.save.is_empty() {
                return None;
            }
            // Remember only the literal folder(s) the card itself names (`facts.normalized_resources`),
            // never a wider `request.save` root, and under `external_directory_read` (`exact: true`) so
            // `*` and `?` in the folder's name are letters and it never enters write fences.
            return literal_folder_read_rules(&facts.normalized_resources, saved_at).map(RememberPlan::CapabilityRules);
        }
        return capability_rules_from_save(&basis.action, &basis.save, saved_at).map(RememberPlan::CapabilityRules);
    }
    persistable_rules_for_call(facts, saved_at).ok().map(RememberPlan::CapabilityRules)
}

/// Whether "always" can be remembered for `facts` with the request's own `basis` (`save` and
/// `metadata.policy`).
pub fn can_remember_request(facts: &ApprovalFacts, basis: Option<&RememberBasis>) -> bool {
    remember_plan(facts, basis, SavedAt::from_utc(UtcTimestamp::from_epoch_millis(0))).is_some()
}

/// Whether a card for `facts` offers "always": where it can be remembered without widening it, and for the computer, which
/// it allows for the session at most.
pub fn offers_always(facts: &ApprovalFacts, basis: Option<&RememberBasis>) -> bool {
    ApprovalChoice::always_for(&facts.action) == Some(ApprovalChoice::Session) || can_remember_request(facts, basis)
}

/// Whether "always" can be remembered from `facts` alone (without `request.save` or `metadata.policy`).
pub fn can_remember(facts: &ApprovalFacts) -> bool {
    can_remember_request(facts, None)
}

/// True when remembering `facts` persistently grants `edit` across all files of the project (`*`),
/// wider than the individual file(s) named on the card.
pub fn remembers_all_project_edits(facts: &ApprovalFacts, basis: Option<&RememberBasis>) -> bool {
    facts.target_identity.is_none()
        && matches!(facts.action, ApprovalAction::Write)
        && facts.normalized_resources.iter().any(|res| res != "*")
        && basis.is_some_and(|basis| {
            basis.policy.is_none() && basis.action == "edit" && basis.save.iter().any(|pat| pat == "*")
        })
}

impl CapabilityRulesDocument {
    /// The single domain decision of whether saved capability rules in `partitions` already cover a
    /// pending approval request (`facts` + `basis`), matching `packages/ext/src/policy/index.ts`.
    pub fn remembers_request_in(
        &self,
        partitions: &[PolicyPartition],
        facts: &ApprovalFacts,
        basis: Option<&RememberBasis>,
    ) -> bool {
        if facts.target_identity.is_none()
            && !matches!(facts.action, ApprovalAction::Shell { .. })
            && let Some(basis) = basis.filter(|basis| basis.policy.is_none())
        {
            if basis.action == EXTERNAL_DIRECTORY_ACTION {
                basis.access != Some(FolderAccess::Write)
                    && (self.remembers_action_in(
                        partitions,
                        EXTERNAL_DIRECTORY_READ_ACTION,
                        &facts.normalized_resources,
                    ) || self.remembers_action_in(
                        partitions,
                        EXTERNAL_DIRECTORY_ACTION,
                        &facts.normalized_resources,
                    ))
            } else {
                self.remembers_action_in(partitions, &basis.action, &facts.normalized_resources)
            }
        } else {
            self.remembers_in(partitions, facts)
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::egress_cua::ComputerUseClass;
    use crate::fingerprint::ApprovalAction;
    use crate::rules::{CapabilityGrant, PolicySelector};
    use crate::tests::support::{facts, mcp_facts, target, write_facts};

    fn digest() -> String {
        format!("sha256:{}", "a".repeat(64))
    }

    fn saved() -> SavedAt {
        SavedAt::from_utc(UtcTimestamp::from_epoch_millis(0))
    }

    #[test]
    fn always_is_for_the_project_except_for_a_site_and_the_computer_and_an_answer_given_before_adds_nothing() {
        let always = |action: ApprovalAction| ApprovalChoice::always_for(&action).and_then(|choice| choice.allows());
        let destination = crate::egress_cua::EgressDestination::new("db.example.com", 5432).unwrap();
        assert_eq!(always(ApprovalAction::NetworkTunnel { destination }), Some(ApprovalScope::User));
        let computer = ApprovalAction::ComputerUse { class: ComputerUseClass::Act };
        assert_eq!(always(computer), Some(ApprovalScope::Session));
        for of_a_project in [ApprovalAction::Write, ApprovalAction::Shell { program: String::from("git") }] {
            assert_eq!(always(of_a_project), None);
        }
        let project = ProjectId::new("prj_1").unwrap();
        let in_project = ApprovalChoice::Always { project: project.clone(), workspace_key: String::from("ws") };
        let scope = ApprovalScope::Project { project_id: project, workspace_key: String::from("ws") };
        assert_eq!((in_project.allows(), ApprovalChoice::Deny.allows()), (Some(scope), None));
        for this_call in [ApprovalChoice::Once, ApprovalChoice::UnderSession, ApprovalChoice::UnderRule] {
            assert_eq!(this_call.allows(), Some(ApprovalScope::Once), "{this_call:?}");
        }
    }

    #[test]
    fn always_is_offered_where_it_can_be_remembered_and_for_the_computer_that_never_is() {
        let offered = |action| {
            let facts = facts(action, &["*"]);
            (can_remember(&facts), offers_always(&facts, None))
        };
        assert_eq!(offered(ApprovalAction::Shell { program: String::from("git") }), (true, true));
        assert_eq!(offered(ApprovalAction::ComputerUse { class: ComputerUseClass::Act }), (false, true));
        for never in [ApprovalAction::Tool, ApprovalAction::PackageInstall] {
            assert_eq!(offered(never.clone()), (false, false), "{never:?}");
        }
    }

    #[test]
    fn only_an_exact_command_line_or_a_directory_write_can_be_remembered_without_request_basis() {
        let shell = facts(ApprovalAction::Shell { program: String::from("git status") }, &["git", "status"]);
        assert!(can_remember(&shell), "a shell command is saved as its exact command line");
        assert!(can_remember(&write_facts(target("src", "/work/repo/src", 1, 2))), "saved as its folder");
        assert!(!can_remember(&facts(ApprovalAction::Read, &["src/main.rs"])), "without save, never widened");
        assert!(!can_remember(&mcp_facts(3)), "without metadata.policy, never widened");
        let empty = facts(ApprovalAction::Shell { program: String::from("  ") }, &[]);
        assert!(!can_remember(&empty), "no command line, nothing to save");
        let tunnel = |host| {
            let destination = crate::egress_cua::EgressDestination::new(host, 443).unwrap();
            facts(ApprovalAction::NetworkTunnel { destination }, &[])
        };
        assert!(can_remember(&tunnel("example.com")), "saved as its site");
        assert!(!can_remember(&tunnel("2606:4700::1111")), "the sites document has no spelling for it");
    }

    #[test]
    fn request_save_and_policy_metadata_determine_always_allow_for_every_card_kind() {
        let policy = |canonical: &str, by_policy: bool, binding_digest: Option<String>| RememberBasis {
            action: canonical.to_owned(),
            save: Vec::new(),
            policy: Some(PolicyBasis {
                by_policy,
                canonical: Some(canonical.to_owned()),
                binding_digest,
                directory: Some(String::from("/work/repo")),
            }),
            access: None,
        };

        // Identity-axis: local/remote MCP connector and cloud tool with policy + bindingDigest.
        for canonical in ["mcp:github:create_issue", "plugin:codepuppy-cloud:cloud_dispatch"] {
            let basis = policy(canonical, true, Some(digest()));
            let plan = remember_plan(&mcp_facts(1), Some(&basis), saved());
            assert_eq!(
                plan,
                Some(RememberPlan::ToolPolicy {
                    directory: Some(String::from("/work/repo")),
                    record: ToolPolicyRecord::new(
                        ToolPolicySelector::Tool { canonical: canonical.to_owned() },
                        ToolPolicyState::Enabled,
                        Some(digest()),
                    )
                    .unwrap(),
                }),
                "{canonical}"
            );
        }

        // Identity-axis refusals: ruleset ask, install ask, missing bindingDigest, computer-use MCP.
        assert_eq!(
            remember_plan(&mcp_facts(1), Some(&policy("mcp:github:create_issue", false, Some(digest()))), saved()),
            None
        );
        assert_eq!(remember_plan(&mcp_facts(1), Some(&policy("mcp:github:create_issue", true, None)), saved()), None);
        assert_eq!(
            remember_plan(
                &facts(ApprovalAction::PackageInstall, &["call:1"]),
                Some(&policy("plugin::hub_install", true, Some(digest()))),
                saved(),
            ),
            None
        );
        assert_eq!(
            remember_plan(
                &facts(ApprovalAction::ComputerUse { class: ComputerUseClass::Act }, &["call:1"]),
                Some(&policy("mcp:codepuppy-computer-use:click", true, Some(digest()))),
                saved(),
            ),
            None
        );

        // Capability-axis: edit, reading outside, webfetch, subagent remember what the card names.
        for (call_facts, action, save, expected_action, expected_resource, expected_exact) in [
            (facts(ApprovalAction::Write, &["src/a.rs"]), "edit", vec![String::from("*")], "edit", "*", false),
            (
                facts(ApprovalAction::Read, &["/outside/sub/*"]),
                "external_directory",
                vec![String::from("/outside/*")],
                "external_directory_read",
                "/outside/sub",
                true,
            ),
            (facts(ApprovalAction::Read, &["/outside/a.txt"]), "read", vec![String::from("*")], "read", "*", false),
            (
                facts(ApprovalAction::Tool, &["https://example.com/docs"]),
                "webfetch",
                vec![String::from("https://example.com/*")],
                "webfetch",
                "https://example.com/*",
                false,
            ),
            (
                facts(ApprovalAction::Tool, &["reviewer"]),
                "task",
                vec![String::from("reviewer")],
                "task",
                "reviewer",
                false,
            ),
        ] {
            let basis = RememberBasis { action: action.to_owned(), save: save.clone(), policy: None, access: None };
            let plan = remember_plan(&call_facts, Some(&basis), saved());
            let expected = vec![CapabilityRule::from(CapabilityGrant {
                action: expected_action.to_owned(),
                resource: expected_resource.to_owned(),
                exact: expected_exact,
                saved_at: saved(),
            })];
            assert_eq!(plan, Some(RememberPlan::CapabilityRules(expected)), "{action}");
            let empty_save = RememberBasis { action: action.to_owned(), save: Vec::new(), policy: None, access: None };
            assert_eq!(remember_plan(&call_facts, Some(&empty_save), saved()), None, "{action} empty save");
        }
        // A directory write without `target_identity` is unverified and must never save as read.
        let unverified_write = RememberBasis {
            action: String::from("external_directory"),
            save: vec![String::from("/outside/*")],
            policy: None,
            access: Some(FolderAccess::Write),
        };
        assert_eq!(
            remember_plan(&facts(ApprovalAction::Tool, &["/outside/*"]), Some(&unverified_write), saved()),
            None
        );
        // A shell request whose save is explicitly empty cannot be remembered.
        let shell = facts(ApprovalAction::Shell { program: String::from("ls") }, &["ls"]);
        assert_eq!(
            remember_plan(
                &shell,
                Some(&RememberBasis { action: "shell".into(), save: vec![], policy: None, access: None }),
                saved()
            ),
            None
        );
        let shell_with_save =
            RememberBasis { action: "shell".into(), save: vec!["ls *".into()], policy: None, access: None };
        let Some(RememberPlan::CapabilityRules(rules)) = remember_plan(&shell, Some(&shell_with_save), saved()) else {
            panic!("shell with save is rememberable");
        };
        assert_eq!(rules.len(), 1);
        assert!(
            matches!(&rules[0].selector, PolicySelector::Capability(grant) if grant.exact && grant.resource == "ls")
        );
    }

    #[test]
    fn what_is_to_be_done_in_a_folder_is_what_the_request_for_it_states() {
        let states = |action: &str, access: &str| {
            FolderAccess::stated(action, &serde_json::json!({ "directoryAccess": { "access": access, "targets": [] } }))
        };
        let folder = EXTERNAL_DIRECTORY_ACTION;
        assert_eq!(states(folder, "read"), Some(FolderAccess::Read));
        assert_eq!(states(folder, "write"), Some(FolderAccess::Write));
        assert_eq!([states(folder, "later"), states("edit", "write")], [None; 2]);
        assert_eq!(FolderAccess::stated(folder, &serde_json::Value::Null), None);
    }

    #[test]
    fn read_outside_always_allow_keeps_read_only_and_never_widens_to_save_root_or_fence() {
        use crate::rules::{
            AccountPartition, CapabilityRulesDocument, ExecutionContext, GovernanceMaterialized, LayerView,
            PolicyInputs, PolicyPartition, PolicyVerdict, TierMode, WorkspacePartition, evaluate,
        };
        use codepuppy_contracts::entities::ProjectId;

        // `file-access.ts:325-334` shows `/outside/sub/*` on the card, while widening `save` to the project root `/outside/*`.
        let read_facts = facts(ApprovalAction::Read, &["/outside/sub/*"]);
        let basis = RememberBasis {
            action: String::from("external_directory"),
            save: vec![String::from("/outside/*")],
            policy: None,
            access: None,
        };
        let Some(RememberPlan::CapabilityRules(rules)) = remember_plan(&read_facts, Some(&basis), saved()) else {
            panic!("external read with save must be rememberable");
        };
        assert_eq!(rules.len(), 1);
        let PolicySelector::Capability(grant) = &rules[0].selector else {
            panic!("expected capability grant");
        };
        assert_eq!(
            (grant.action.as_str(), grant.resource.as_str(), grant.exact),
            ("external_directory_read", "/outside/sub", true),
            "read-always must keep read-only action and exact literal folder path, never wider save root"
        );

        let project_a = PolicyPartition {
            account: AccountPartition::Anonymous,
            workspace: WorkspacePartition::Project { project_id: ProjectId::new("prj_a").unwrap() },
        };
        let mut doc = CapabilityRulesDocument::default();
        doc.save(std::slice::from_ref(&project_a), &rules).unwrap();
        assert!(doc.folders_of(&AccountPartition::Anonymous).is_empty(), "read grant must never enter engine fence");
        assert!(
            doc.folders_in(std::slice::from_ref(&project_a)).is_empty(),
            "read grant must never enter terminal fence"
        );

        // Writing to the same folder must still ask, never be allowed by a read-always grant.
        let project_rules = doc.rules_for(&project_a);
        let inputs = PolicyInputs {
            governance: &GovernanceMaterialized::Unmanaged,
            session: &[],
            project: LayerView::Rules(&project_rules),
            user: LayerView::Absent,
            tier: TierMode::RequestApproval,
            context: ExecutionContext::Interactive,
        };
        let write = write_facts(target("/outside/sub", "/outside/sub", 1, 2));
        assert!(
            matches!(evaluate(&write, &inputs).verdict, PolicyVerdict::Ask(_)),
            "write after read-always must still ask"
        );

        // Item 3: a folder literally named `QA?` (or `*` or `one`) opens itself and sub-folders below it, never sibling `QA1` / `one-more`.
        for (saved_card, checks) in [
            (
                "/outside/one/*",
                [
                    ("/outside/one/*", true),
                    ("/outside/one/within/*", true),
                    ("/outside/one/within/notes.md", true),
                    ("/outside/one-more/*", false),
                ],
            ),
            (
                "/outside/QA?/*",
                [
                    ("/outside/QA?/*", true),
                    ("/outside/QA?/within/*", true),
                    ("/outside/QA1/*", false),
                    ("/outside/QA1/within/*", false),
                ],
            ),
            (
                "/outside/*/*",
                [
                    ("/outside/*/*", true),
                    ("/outside/*/within/*", true),
                    ("/outside/other/*", false),
                    ("/outside/*/../other/*", false),
                ],
            ),
        ] {
            let card_facts = facts(ApprovalAction::Read, &[saved_card]);
            let Some(RememberPlan::CapabilityRules(card_rules)) = remember_plan(&card_facts, Some(&basis), saved())
            else {
                panic!("{saved_card} folder read must be rememberable");
            };
            let mut literal_doc = CapabilityRulesDocument::default();
            literal_doc.save(std::slice::from_ref(&project_a), &card_rules).unwrap();
            for (probe, expected) in checks {
                assert_eq!(
                    literal_doc.remembers_action_in(
                        std::slice::from_ref(&project_a),
                        EXTERNAL_DIRECTORY_READ_ACTION,
                        &[probe.to_owned()],
                    ),
                    expected,
                    "saved={saved_card} probe={probe}"
                );
            }
        }
    }
}
