//! Every tool an engine has registered, with the rule it goes by now, as the engine's extension tells it
//! (`packages/schema/src/codepuppy-tool-inventory.ts`, answered by `packages/ext/src/policy/rpc.ts`).
//!
//! The extension judges; this is only what it said. An answer with something in it that is not known here is
//! no answer: a page that left out why a tool is off would show it as one that can be switched on.

use codepuppy_contracts::entities::{ToolAuthority, ToolOrigin};
use serde::Deserialize;

use crate::tool_policy::{ToolClass, ToolPolicyPartition, ToolPolicyRecord, ToolPolicySelector, ToolPolicyState};

/// Whether the user's document can be gone by.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum ToolRulesFile {
    Ok,
    Absent,
    /// It is damaged. Every tool the user could set is off until it is reset.
    Quarantined {
        reason: String,
    },
}

/// Whether what an administrator laid down for this computer can be read.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum ManagedRules {
    Ok,
    /// Every tool the user could set is off while it cannot.
    Unreadable {
        reason: String,
    },
}

/// Which of the user's choices a tool goes by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleLevel {
    Class,
    Service,
    Tool,
}

/// Which of them no longer count, because what they were about has changed since.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BoundLevel {
    Service,
    Tool,
}

/// Why a tool is in the state it is in (`EffectiveToolPolicyReasonV1`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ToolRuleReason {
    InvalidIdentity { detail: String },
    CapManaged,
    CapManagedUnreadable { detail: String },
    CapEntitlement { verdict: Entitlement },
    CapHardDeny { sources: Vec<String> },
    Quarantine { detail: String },
    User { level: RuleLevel },
    BindingChanged { level: BoundLevel },
    Default { class: ToolClass },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Entitlement {
    Deny,
    Missing,
}

impl ToolRuleReason {
    /// Whether nothing the user chooses changes it.
    pub const fn is_locked(&self) -> bool {
        match self {
            Self::InvalidIdentity { .. }
            | Self::CapManaged
            | Self::CapManagedUnreadable { .. }
            | Self::CapEntitlement { .. }
            | Self::CapHardDeny { .. }
            | Self::Quarantine { .. } => true,
            Self::User { .. } | Self::BindingChanged { .. } | Self::Default { .. } => false,
        }
    }
}

/// What a tool goes by now.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct EffectiveToolRule {
    pub state: ToolPolicyState,
    pub reason: ToolRuleReason,
}

/// How a tool is named where it was registered.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize)]
pub struct ToolName {
    pub source: ToolOrigin,
    pub origin: String,
    pub name: String,
}

/// How calls of a tool are billed.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ToolBilling {
    pub class: String,
}

/// One tool (`ToolPolicyInventoryToolV1`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryTool {
    /// The only name a rule about it goes by.
    pub canonical: String,
    pub identity: ToolName,
    pub technical_id: String,
    pub authority: ToolAuthority,
    #[serde(default)]
    pub billing: Option<ToolBilling>,
    /// What a rule that lets it through has to name; without one it cannot be let through.
    #[serde(default)]
    pub binding_digest: Option<String>,
    pub effective: EffectiveToolRule,
    /// The user's own choice for this very tool.
    #[serde(default)]
    pub record: Option<ToolPolicyRecord>,
    /// It came with a service since the user last chose, and no choice of the user covers it.
    pub newly_discovered: bool,
}

/// The tools of one server, plugin or package (`ToolPolicyInventoryServiceV1`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryService {
    pub source: ToolOrigin,
    pub origin: String,
    pub class: ToolClass,
    pub authority: ToolAuthority,
    #[serde(default)]
    pub binding_digest: Option<String>,
    #[serde(default)]
    pub record: Option<ToolPolicyRecord>,
    pub tools: Vec<InventoryTool>,
}

impl InventoryService {
    pub fn selector(&self) -> ToolPolicySelector {
        ToolPolicySelector::Service { source: self.source, origin: self.origin.clone() }
    }

    /// Whether the user let all of it through and it has changed since.
    pub fn has_changed(&self) -> bool {
        let changed = ToolRuleReason::BindingChanged { level: BoundLevel::Service };
        self.tools.iter().any(|tool| tool.effective.reason == changed)
    }
}

/// What was registered under a name nobody can check.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnknownTool {
    pub technical_id: String,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct UnknownTools {
    pub entries: Vec<UnknownTool>,
}

/// Every tool the engine has registered for a folder (`ToolPolicyInventoryV1`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolInventory {
    version: InventoryVersion,
    /// Whose rules these are.
    pub partition: ToolPolicyPartition,
    pub user: ToolRulesFile,
    pub managed: ManagedRules,
    class_records: Vec<ToolPolicyRecord>,
    pub services: Vec<InventoryService>,
    #[serde(rename = "invalid")]
    pub unknown: UnknownTools,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "u32")]
struct InventoryVersion;

impl TryFrom<u32> for InventoryVersion {
    type Error = &'static str;

    fn try_from(version: u32) -> Result<Self, Self::Error> {
        if version == 1 { Ok(Self) } else { Err("another version of the tool inventory") }
    }
}

impl ToolInventory {
    /// The user's choice for all of `class`.
    pub fn class_record(&self, class: ToolClass) -> Option<&ToolPolicyRecord> {
        let of_it = |record: &&ToolPolicyRecord| *record.selector() == ToolPolicySelector::Class { class };
        self.class_records.iter().find(of_it)
    }

    /// The user's own choice about `selector`, if there is one.
    pub fn record_of(&self, selector: &ToolPolicySelector) -> Option<&ToolPolicyRecord> {
        match selector {
            ToolPolicySelector::Class { class } => self.class_record(*class),
            ToolPolicySelector::Service { .. } => {
                self.services.iter().find(|service| service.selector() == *selector)?.record.as_ref()
            }
            ToolPolicySelector::Tool { canonical } => {
                let mut tools = self.services.iter().flat_map(|service| &service.tools);
                tools.find(|tool| tool.canonical == *canonical)?.record.as_ref()
            }
        }
    }

    /// Whether anything can be chosen now.
    pub const fn can_be_set(&self) -> bool {
        matches!((&self.user, &self.managed), (ToolRulesFile::Ok | ToolRulesFile::Absent, ManagedRules::Ok))
    }

    /// Whether the folder it was asked for has rules of its own beside those for every place.
    pub fn is_of_a_project(&self) -> bool {
        self.partition.workspace() != crate::tool_policy::EVERYWHERE
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// An answer as `buildInventory` of `packages/ext/src/policy/rpc.ts` puts it together.
    fn answer(change: impl FnOnce(&mut Value)) -> Result<ToolInventory, serde_json::Error> {
        let digest = format!("sha256:{}", "ab".repeat(32));
        let mut answer = json!({
            "version": 1,
            "partition": { "account": "anonymous", "workspace": "prj_1" },
            "user": { "status": "ok" },
            "managed": { "status": "ok" },
            "classRecords": [{ "selector": { "level": "class", "class": "plugin" }, "state": "ask" }],
            "services": [{
                "source": "mcp", "origin": "notes", "class": "third-party-mcp",
                "authority": { "kind": "not-asserted" }, "bindingDigest": digest,
                "tools": [{
                    "canonical": "mcp:notes:read", "identity": { "source": "mcp", "origin": "notes", "name": "read" },
                    "technicalId": "notes_read", "authority": { "kind": "not-asserted" },
                    "billing": { "class": "usage", "evidenceId": "e" }, "bindingDigest": digest,
                    "effective": { "state": "ask", "action": "ask", "reason": { "kind": "binding-changed", "level": "service" } },
                    "newlyDiscovered": true, "annotations": { "readOnlyHint": true }, "title": "Read",
                }],
            }],
            "invalid": { "count": 1, "entries": [{ "technicalId": "x", "detail": "no name" }] },
        });
        change(&mut answer);
        serde_json::from_value(answer)
    }

    #[test]
    fn an_answer_says_every_tool_and_what_it_goes_by() {
        let inventory = answer(|_| {}).unwrap();
        let [notes] = inventory.services.as_slice() else { panic!("{inventory:?}") };
        assert!(notes.has_changed() && inventory.can_be_set() && inventory.is_of_a_project());
        assert_eq!(notes.tools[0].billing.as_ref().map(|billing| billing.class.as_str()), Some("usage"));
        assert_eq!(inventory.class_record(ToolClass::Plugin).map(ToolPolicyRecord::state), Some(ToolPolicyState::Ask));
        assert_eq!(inventory.class_record(ToolClass::Builtin), None);
        assert_eq!(inventory.unknown.entries[0].technical_id, "x");
        assert!(!answer(|answer| answer["partition"]["workspace"] = json!("user-global")).unwrap().is_of_a_project());
        for (part, status) in [("user", "quarantined"), ("managed", "unreadable")] {
            let held = answer(|answer| answer[part] = json!({ "status": status, "reason": "damaged" })).unwrap();
            assert!(!held.can_be_set(), "{part}");
        }
    }

    #[test]
    fn every_reason_the_extension_has_is_known_and_no_other() {
        let of = |reason: Value| {
            let read = answer(|answer| answer["services"][0]["tools"][0]["effective"]["reason"] = reason);
            read.map(|inventory| inventory.services[0].tools[0].effective.reason.is_locked())
        };
        for (reason, is_locked) in [
            (json!({ "kind": "invalid-identity", "detail": "d" }), true),
            (json!({ "kind": "cap-managed" }), true),
            (json!({ "kind": "cap-managed-unreadable", "detail": "d" }), true),
            (json!({ "kind": "cap-entitlement", "verdict": "missing" }), true),
            (json!({ "kind": "cap-hard-deny", "sources": ["s"] }), true),
            (json!({ "kind": "quarantine", "detail": "d" }), true),
            (json!({ "kind": "user", "level": "class" }), false),
            (json!({ "kind": "binding-changed", "level": "tool" }), false),
            (json!({ "kind": "default", "class": "builtin" }), false),
        ] {
            assert_eq!(of(reason.clone()).unwrap(), is_locked, "{reason}");
        }
        assert!(of(json!({ "kind": "cap-later" })).is_err());
        assert!(of(json!({ "kind": "binding-changed", "level": "class" })).is_err());
        assert!(answer(|answer| answer["version"] = json!(2)).is_err());
        assert!(answer(|answer| drop(answer.as_object_mut().unwrap().remove("managed"))).is_err());
    }
}
