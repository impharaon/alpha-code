//! The engine's approval replies (design §6.7 `ApprovalReplyPort`) and which answers a card may
//! offer. `codepuppy-engine` implements the port; the composition root injects it. A persistent
//! decision is saved by this domain first, so the port only ever carries `once` or a rejection.

use codepuppy_contracts::entities::ApprovalRequestId;
use codepuppy_contracts::primitives::{EpochFence, MutationFailure, UtcTimestamp};

use crate::DomainError;
use crate::egress_documents::EgressSite;
use crate::fingerprint::{ApprovalAction, ApprovalFacts};
use crate::rules::{CapabilityRule, SavedAt, capability_rules_from_save, persistable_rules_for_call};
use crate::tool_policy::{ToolPolicyRecord, ToolPolicySelector, ToolPolicyState};

/// The engine's approval replies. A persistent scope never reaches the engine as `always`.
pub trait ApprovalReplyPort: Send + Sync {
    fn reply_once(&self, request: &ApprovalRequestId, fence: &EpochFence) -> Result<(), MutationFailure<DomainError>>;
    fn reply_reject(&self, request: &ApprovalRequestId, fence: &EpochFence)
    -> Result<(), MutationFailure<DomainError>>;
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
}

/// The one plan for what "always allow" saves for an approval card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RememberPlan {
    /// Identity-axis tool policy: enable the exact canonical tool with its `bindingDigest`.
    ToolPolicy { directory: Option<String>, record: ToolPolicyRecord },
    /// Capability-axis rules persisted in `capability-rules.json`.
    CapabilityRules(Vec<CapabilityRule>),
    /// Directory write: fence grant + `external_directory` folder rules.
    DirectoryWrite,
    /// Held network connection: remembered site in `egress-sites.json`.
    EgressSite,
}

/// The one decision of whether and how "always allow" can be remembered for an approval request:
/// matches the released client (`PermissionDialog.tsx` `permissionApprovalOf` + `persistence`).
pub fn remember_plan(
    facts: &ApprovalFacts,
    basis: Option<&RememberBasis>,
    saved_at: SavedAt,
) -> Option<RememberPlan> {
    if let ApprovalAction::NetworkTunnel { destination } = &facts.action {
        return EgressSite::of(destination.host()).is_ok().then_some(RememberPlan::EgressSite);
    }
    if matches!(facts.action, ApprovalAction::ComputerUse { .. } | ApprovalAction::PackageInstall) {
        return None;
    }
    if facts.target_identity.is_some() {
        return Some(RememberPlan::DirectoryWrite);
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
        return capability_rules_from_save(&basis.action, &basis.save, saved_at).map(RememberPlan::CapabilityRules);
    }
    persistable_rules_for_call(facts, saved_at).ok().map(RememberPlan::CapabilityRules)
}

/// Whether "always" can be remembered for `facts` with the request's own `basis` (`save` and
/// `metadata.policy`).
pub fn can_remember_request(facts: &ApprovalFacts, basis: Option<&RememberBasis>) -> bool {
    remember_plan(facts, basis, SavedAt::from_utc(UtcTimestamp::from_epoch_millis(0))).is_some()
}

/// Whether "always" can be remembered from `facts` alone (without `request.save` or `metadata.policy`).
pub fn can_remember(facts: &ApprovalFacts) -> bool {
    can_remember_request(facts, None)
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
        assert_eq!(remember_plan(&mcp_facts(1), Some(&policy("mcp:github:create_issue", false, Some(digest()))), saved()), None);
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

        // Capability-axis: edit, reading outside, webfetch, subagent remember exact request.save.
        for (call_facts, action, save) in [
            (facts(ApprovalAction::Write, &["src/a.rs"]), "edit", vec![String::from("*")]),
            (facts(ApprovalAction::Read, &["/outside/*"]), "external_directory", vec![String::from("/outside/*")]),
            (facts(ApprovalAction::Read, &["/outside/a.txt"]), "read", vec![String::from("*")]),
            (
                facts(ApprovalAction::Tool, &["https://example.com/docs"]),
                "webfetch",
                vec![String::from("https://example.com/*")],
            ),
            (facts(ApprovalAction::Tool, &["reviewer"]), "task", vec![String::from("reviewer")]),
        ] {
            let basis = RememberBasis { action: action.to_owned(), save: save.clone(), policy: None };
            let plan = remember_plan(&call_facts, Some(&basis), saved());
            let expected = vec![CapabilityRule::from(CapabilityGrant {
                action: action.to_owned(),
                resource: save[0].clone(),
                exact: false,
                saved_at: saved(),
            })];
            assert_eq!(plan, Some(RememberPlan::CapabilityRules(expected)), "{action}");
            let empty_save = RememberBasis { action: action.to_owned(), save: Vec::new(), policy: None };
            assert_eq!(remember_plan(&call_facts, Some(&empty_save), saved()), None, "{action} empty save");
        }
        // A shell request whose save is explicitly empty cannot be remembered.
        let shell = facts(ApprovalAction::Shell { program: String::from("ls") }, &["ls"]);
        assert_eq!(
            remember_plan(&shell, Some(&RememberBasis { action: "shell".into(), save: vec![], policy: None }), saved()),
            None
        );
        let shell_with_save = RememberBasis { action: "shell".into(), save: vec!["ls *".into()], policy: None };
        let Some(RememberPlan::CapabilityRules(rules)) = remember_plan(&shell, Some(&shell_with_save), saved()) else {
            panic!("shell with save is rememberable");
        };
        assert_eq!(rules.len(), 1);
        assert!(matches!(&rules[0].selector, PolicySelector::Capability(grant) if grant.exact && grant.resource == "ls"));
    }
}
