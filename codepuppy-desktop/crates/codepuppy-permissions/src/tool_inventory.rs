//! Every tool an engine has registered, with the rule it goes by now, as the engine's extension tells it
//! (`packages/schema/src/codepuppy-tool-inventory.ts`, answered by `packages/ext/src/policy/rpc.ts`).
//!
//! The extension judges each tool. What it does not say is what counts for a whole service or kind, and what a tool
//! would go by without a choice of its own: [`ToolInventory::state_of`] and [`ToolInventory::state_without`] do, by the
//! same order as `resolveToolPolicy`, and `testdata/tool-policy.json` holds both to it. An answer with something in it
//! that is not known here is no answer: a page that left out why a tool is off would show it as one that can be
//! switched on.

use codepuppy_contracts::entities::{ToolAuthority, ToolOrigin};
use codepuppy_contracts::ports::MonotonicInstant;
use serde::Deserialize;

use crate::tool_policy::{
    KnownRule, ToolClass, ToolPolicyPartition, ToolPolicyRecord, ToolPolicySelector, ToolPolicyState,
};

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

/// Why no rule of a tool can be set now. All those the user could set are off until then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RulesHeld {
    /// The user's document is damaged. They can have it put aside.
    Damaged,
    /// What an administrator laid down for this computer cannot be read.
    ManagedUnread,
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

/// What its server says that calls of a tool do. Nothing is allowed by it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolHints {
    pub read_only_hint: Option<bool>,
    pub destructive_hint: Option<bool>,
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
    /// Package-declared default state when an imported connector brought `enabled_tools` /
    /// `disabled_tools`; absent means the class default applies.
    #[serde(default)]
    pub default_state: Option<ToolPolicyState>,
    /// It came with a service since the user last chose, and no choice of the user covers it.
    pub newly_discovered: bool,
    /// What its server calls it for people.
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub annotations: ToolHints,
}

/// The driver that operates the computer (`COMPUTER_USE_MCP_NAME` of the extension).
const COMPUTER_USE: &str = "codepuppy-computer-use";

/// What installs an extension for the assistant is asked for in every tier (`resolveHubInstallAsk` in
/// `packages/ext/src/hub-tools.ts`).
const INSTALLS: [&str; 2] = ["codepuppy_hub_install", "codepuppy_hub_create"];

/// What only looks something up for it is asked for in none (`isTierReadOnlyTool` there).
const LOOKUPS: [&str; 6] = [
    "codepuppy_hub_search",
    "codepuppy_hub_status",
    "codepuppy_diagnostics",
    "codepuppy_access",
    "cloud_account_status",
    "cloud_status",
];

/// What the tiers that do not run by themselves make of a tool the user chose nothing for. The other two let it through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByTier {
    Asked,
    /// It is asked for where every action is, and refused in read-only.
    RefusedInReadOnly,
}

impl InventoryTool {
    /// What the tier of a chat decides about this tool, `None` where that is the same in each of them: the user chose
    /// nothing for it, and the tiers that run by themselves let through what its kind asks for (`waived` in
    /// `packages/ext/src/policy/catalog.ts`).
    pub fn by_tier(&self) -> Option<ByTier> {
        let EffectiveToolRule { state, reason } = &self.effective;
        let is_by_default = *state == ToolPolicyState::Ask && matches!(reason, ToolRuleReason::Default { .. });
        let name = self.identity.name.as_str();
        let is_ours = matches!(self.authority, ToolAuthority::CodepuppyBundled { .. });
        let decides = match self.identity.source {
            ToolOrigin::Plugin if INSTALLS.contains(&name) || LOOKUPS.contains(&name) => None,
            // Only our own driver is taken at its word that it just looks at the screen. Whatever else it does is refused in
            // read-only (the rules of that tier in `packages/ext/host/main/codepuppy-config-injection.ts`).
            ToolOrigin::Mcp if is_ours && self.identity.origin == COMPUTER_USE => {
                (self.annotations.read_only_hint != Some(true)).then_some(ByTier::RefusedInReadOnly)
            }
            _ => Some(ByTier::Asked),
        };
        decides.filter(|_| is_by_default)
    }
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

    /// Whether the user let all of it through and it has changed since. Tools with a choice of their own do not say so.
    pub fn has_changed(&self) -> bool {
        let changed = ToolRuleReason::BindingChanged { level: BoundLevel::Service };
        self.tools.iter().any(|tool| tool.effective.reason == changed)
            || self.record.as_ref().is_some_and(|record| record.is_outdated(self.binding_digest.as_deref()))
    }
}

/// What a rule of the user is about, as an engine has it now.
#[derive(Clone, Copy, Debug)]
pub enum RuleOf<'a> {
    Class(ToolClass),
    Service(&'a InventoryService),
    /// A tool and the service it belongs to.
    Tool(&'a InventoryService, &'a InventoryTool),
}

impl<'a> RuleOf<'a> {
    pub fn selector(self) -> ToolPolicySelector {
        match self {
            Self::Class(class) => ToolPolicySelector::Class { class },
            Self::Service(service) => service.selector(),
            Self::Tool(_, tool) => ToolPolicySelector::Tool { canonical: tool.canonical.clone() },
        }
    }

    /// What it is now, which a rule that lets it through names. A kind is nobody's.
    pub fn digest(self) -> Option<&'a str> {
        match self {
            Self::Class(_) => None,
            Self::Service(service) => service.binding_digest.as_deref(),
            Self::Tool(_, tool) => tool.binding_digest.as_deref(),
        }
    }

    const fn class(self) -> ToolClass {
        match self {
            Self::Class(class) => class,
            Self::Service(service) | Self::Tool(service, _) => service.class,
        }
    }

    const fn default_state(self) -> ToolPolicyState {
        match self {
            Self::Tool(_, tool) => match tool.default_state {
                Some(state) => state,
                None => self.class().default_state(),
            },
            Self::Class(_) | Self::Service(_) => self.class().default_state(),
        }
    }

    /// The rule that counts where there is none about it.
    const fn above(self) -> Option<Self> {
        match self {
            Self::Class(_) => None,
            Self::Service(service) => Some(Self::Class(service.class)),
            Self::Tool(service, _) => Some(Self::Service(service)),
        }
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
    /// The rules that count where the project these are of has none.
    #[serde(skip)]
    everywhere: Option<Box<Self>>,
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
    /// These rules of a project, and `everywhere` where it has none.
    #[must_use]
    pub fn before(self, everywhere: Self) -> Self {
        Self { everywhere: Some(Box::new(everywhere)), ..self }
    }

    /// What counts for `of`: for a service or a kind, what its tools go by that have no choice of their own.
    pub fn state_of(&self, of: RuleOf<'_>) -> ToolPolicyState {
        match of {
            RuleOf::Tool(_, tool) => tool.effective.state,
            RuleOf::Class(_) | RuleOf::Service(_) => self.state_from(Some(of), of),
        }
    }

    /// What would count for `of` without the choice these rules have for it.
    pub fn state_without(&self, of: RuleOf<'_>) -> ToolPolicyState {
        self.state_from(of.above(), of)
    }

    /// What `of` goes by, where these rules are asked from `first` on, and what counts in every place from `of` on.
    fn state_from(&self, first: Option<RuleOf<'_>>, of: RuleOf<'_>) -> ToolPolicyState {
        let own = self.decided(first);
        let everywhere = || self.everywhere.as_deref().and_then(|everywhere| everywhere.decided(Some(of)));
        own.or_else(everywhere).unwrap_or_else(|| of.default_state())
    }

    /// What these rules say from `first` on: the nearest one counts. None can be trusted in a damaged document.
    fn decided(&self, first: Option<RuleOf<'_>>) -> Option<ToolPolicyState> {
        if matches!(self.user, ToolRulesFile::Quarantined { .. }) {
            return Some(ToolPolicyState::Disabled);
        }
        std::iter::successors(first, |of| of.above())
            .find_map(|of| Some(self.record_of(&of.selector())?.state_for(of.digest())))
    }

    /// The user's choice for all of `class`.
    pub fn class_record(&self, class: ToolClass) -> Option<&ToolPolicyRecord> {
        let of_it = |record: &&ToolPolicyRecord| *record.selector() == ToolPolicySelector::Class { class };
        self.class_records.iter().find(of_it)
    }

    /// The user's own choice about `selector`, if there is one.
    pub fn record_of(&self, selector: &ToolPolicySelector) -> Option<&ToolPolicyRecord> {
        self.listed(selector).flatten()
    }

    /// The same, or `None` around it for a tool or a service that is not there now, which may have one that nobody lists.
    fn listed(&self, selector: &ToolPolicySelector) -> Option<Option<&ToolPolicyRecord>> {
        let record = match selector {
            ToolPolicySelector::Class { class } => self.class_record(*class),
            ToolPolicySelector::Service { .. } => {
                self.services.iter().find(|service| service.selector() == *selector)?.record.as_ref()
            }
            ToolPolicySelector::Tool { canonical } => {
                let mut tools = self.services.iter().flat_map(|service| &service.tools);
                tools.find(|tool| tool.canonical == *canonical)?.record.as_ref()
            }
        };
        Some(record)
    }

    /// What can be said of the user's own choice about `selector`. In a damaged document it is nothing.
    pub fn known_rule(&self, selector: &ToolPolicySelector) -> KnownRule {
        let is_damaged = matches!(self.user, ToolRulesFile::Quarantined { .. });
        match self.listed(selector).filter(|_| !is_damaged) {
            Some(Some(rule)) => KnownRule::Is(rule.clone()),
            Some(None) => KnownRule::Nothing,
            None => KnownRule::Unlisted,
        }
    }

    /// Why nothing can be chosen now. What the user can do something about is said first.
    pub const fn held(&self) -> Option<RulesHeld> {
        match (&self.user, &self.managed) {
            (ToolRulesFile::Quarantined { .. }, _) => Some(RulesHeld::Damaged),
            (ToolRulesFile::Ok | ToolRulesFile::Absent, ManagedRules::Unreadable { .. }) => {
                Some(RulesHeld::ManagedUnread)
            }
            (ToolRulesFile::Ok | ToolRulesFile::Absent, ManagedRules::Ok) => None,
        }
    }

    /// Whether anything can be chosen now.
    pub const fn can_be_set(&self) -> bool {
        self.held().is_none()
    }

    /// Whether the folder it was asked for has rules of its own beside those for every place.
    pub fn is_of_a_project(&self) -> bool {
        self.partition.workspace() != crate::tool_policy::EVERYWHERE
    }

    /// Decides what choosing `desired` (`None` = inherit what is above it) for `rule` at `digest`
    /// does against this inventory. Enabling an entire class or service requires user confirmation.
    pub fn decide_choice(
        &self,
        rule: &str,
        digest: Option<String>,
        desired: Option<ToolPolicyState>,
    ) -> ToolRuleDecision {
        let Some(selector) = ToolPolicySelector::of_rule(rule) else {
            return ToolRuleDecision::NoChange;
        };
        let record = self.record_of(&selector);
        let Some(state) = desired else {
            return record.map_or(ToolRuleDecision::NoChange, |_| ToolRuleDecision::TakeBack(selector));
        };
        if record.is_some_and(|record| record.state() == state) {
            return ToolRuleDecision::NoChange;
        }
        let is_all = !matches!(selector, ToolPolicySelector::Tool { .. });
        let Ok(record) = ToolPolicyRecord::new(selector, state, digest) else {
            return ToolRuleDecision::NoChange;
        };
        if is_all && state == ToolPolicyState::Enabled {
            ToolRuleDecision::ConfirmAll(record)
        } else {
            ToolRuleDecision::Set(record)
        }
    }
}

/// How long after a connector is another one its tools are there: the engine registers those of a burst together, a
/// tenth of a second after the last (`packages/core/src/tool/mcp.ts`).
const REGISTERED_NANOS: u64 = 1_000_000_000;

/// Whether what the pages read of the tools is still what the engine has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InventoryNews {
    is_changed: bool,
    /// When the tools of a connector that changed are there.
    registered_at: Option<MonotonicInstant>,
}

impl InventoryNews {
    /// The rules were changed, or may have been.
    pub const fn rules_changed(&mut self) {
        self.is_changed = true;
    }

    /// A connector came, went or ended at `now`, and its tools with it.
    pub const fn connectors_changed(&mut self, now: MonotonicInstant) {
        self.registered_at = Some(MonotonicInstant::from_nanos(now.nanos().saturating_add(REGISTERED_NANOS)));
    }

    /// Whether the pages read once more at `now`. It is said once.
    pub fn take(&mut self, now: MonotonicInstant) -> bool {
        let is_registered = self.registered_at.take_if(|at| *at <= now).is_some();
        std::mem::take(&mut self.is_changed) | is_registered
    }
}

/// Domain outcome of a user's rule choice on a tool, service or class row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolRuleDecision {
    NoChange,
    /// Enabling all tools of a class or service requires confirmation first.
    ConfirmAll(ToolPolicyRecord),
    Set(ToolPolicyRecord),
    TakeBack(ToolPolicySelector),
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// The rules and the cases `packages/ext/src/policy/tool-policy-wire.test.ts` is held to as well.
    fn sample() -> Value {
        serde_json::from_str(include_str!("../testdata/tool-policy.json")).unwrap()
    }

    /// What the extension says of `tool` where `rules` are what the user chose.
    fn with_rules(tool: &Value, rules: &Value) -> ToolInventory {
        let at = |level: &str| {
            let records = rules.as_array().into_iter().flatten();
            records.filter(|record| record["selector"]["level"] == level).cloned().collect::<Vec<_>>()
        };
        let one = |level: &str, is_it: &dyn Fn(&Value) -> bool| {
            at(level).into_iter().find(|record| is_it(&record["selector"]))
        };
        let mut of_it = json!({
            "canonical": tool["canonical"], "identity": tool["identity"], "technicalId": "x", "newlyDiscovered": false,
            "authority": tool["authority"], "bindingDigest": tool["bindingDigest"],
            "effective": { "state": "ask", "reason": { "kind": "default", "class": tool["class"] } },
        });
        of_it["record"] = json!(one("tool", &|selector| selector["canonical"] == tool["canonical"]));
        let identity = &tool["identity"];
        let is_service =
            |selector: &Value| selector["source"] == identity["source"] && selector["origin"] == identity["origin"];
        let user = if rules == "damaged" {
            json!({ "status": "quarantined", "reason": "r" })
        } else {
            json!({ "status": "ok" })
        };
        serde_json::from_value(json!({
            "version": 1, "partition": { "account": "a", "workspace": "w" }, "user": user,
            "managed": { "status": "ok" }, "classRecords": at("class"), "invalid": { "count": 0, "entries": [] },
            "services": [{
                "source": identity["source"], "origin": identity["origin"], "class": tool["class"],
                "authority": tool["authority"], "bindingDigest": tool["bindingDigest"],
                "record": one("service", &is_service), "tools": [of_it],
            }],
        }))
        .unwrap()
    }

    /// The page says what the engine goes by. Whatever is chosen above a tool shows on the rows above it.
    #[test]
    fn what_tools_go_by_is_what_the_extension_makes_of_the_same_rules() {
        let sample = sample();
        let mut classes = Vec::new();
        for case in sample["cases"].as_array().unwrap() {
            let (name, tool) = (&case["case"], &sample["tools"][case["tool"].as_str().unwrap()]);
            let rules = with_rules(tool, &case["project"]).before(with_rules(tool, &case["everywhere"]));
            let service = &rules.services[0];
            let of = RuleOf::Tool(service, &service.tools[0]);
            let state: ToolPolicyState = serde_json::from_value(case["state"].clone()).unwrap();
            assert_eq!(rules.state_from(Some(of), of), state, "{name}");
            let has_choice = |rules: &ToolInventory| rules.record_of(&of.selector()).is_some();
            if !has_choice(&rules) {
                assert_eq!(rules.state_without(of), state, "{name}, which has no choice of its own");
            }
            if !has_choice(&rules) && !rules.everywhere.as_deref().is_some_and(has_choice) {
                assert_eq!(rules.state_of(RuleOf::Service(service)), state, "{name}, as its service says");
            }
            classes.push(service.class);
        }
        assert!(ToolClass::ALL.iter().all(|class| classes.contains(class)), "each kind has its default");
    }

    #[test]
    fn a_rule_has_one_name_that_says_what_it_is_about() {
        let sample = sample();
        let mut ids = std::collections::BTreeSet::new();
        for rule in sample["rules"].as_array().unwrap() {
            let selector: ToolPolicySelector = serde_json::from_value(rule["selector"].clone()).unwrap();
            assert_eq!(selector.rule_id(), rule["id"]);
            assert_eq!(ToolPolicySelector::of_rule(&selector.rule_id()), Some(selector));
            assert!(ids.insert(rule["id"].to_string()));
        }
        for unknown in ["", "class:", "class:later", "service:mcp", "service:later:notes", "other:notes"] {
            assert_eq!(ToolPolicySelector::of_rule(unknown), None, "{unknown}");
        }
    }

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

    /// The page says of a tool in which tiers it does not ask. Of an install, which asks in each of them, and of a look
    /// at something, which asks in none, that would be wrong. What our own driver does to the computer is not asked for in
    /// read-only but refused. Red before: the page promised a question there that never comes.
    #[test]
    fn a_tier_decides_whether_a_tool_asks_but_not_of_an_install_nor_of_a_look() {
        let by_tier = |(source, origin, name): (&str, &str, &str), is_ours: bool, reads: bool| {
            let digest = format!("sha256:{}", "ab".repeat(32));
            let ours = json!({ "kind": "codepuppy-bundled", "bindingId": "b", "evidenceDigest": digest });
            let inventory = answer(|answer| {
                let tool = &mut answer["services"][0]["tools"][0];
                tool["identity"] = json!({ "source": source, "origin": origin, "name": name });
                tool["authority"] = if is_ours { ours } else { json!({ "kind": "not-asserted" }) };
                tool["effective"]["reason"] = json!({ "kind": "default", "class": "plugin" });
                tool["annotations"]["readOnlyHint"] = json!(reads);
            });
            inventory.unwrap().services[0].tools[0].by_tier()
        };
        for name in INSTALLS.iter().chain(&LOOKUPS) {
            assert_eq!(by_tier(("plugin", "", name), true, false), None, "{name}");
        }
        let (click, look) = (("mcp", COMPUTER_USE, "click"), ("mcp", COMPUTER_USE, "list_windows"));
        assert_eq!((by_tier(click, true, false), by_tier(look, true, true)), (Some(ByTier::RefusedInReadOnly), None));
        for (tool, is_ours, reads) in [
            // Another server by that name is one like any other.
            (click, false, false),
            (look, false, true),
            (("mcp", "notes", "read"), false, true),
            (("plugin", "", "codepuppy_document"), true, false),
        ] {
            assert_eq!(by_tier(tool, is_ours, reads), Some(ByTier::Asked), "{tool:?}");
        }
        let changed = answer(|_| {}).unwrap().services[0].tools[0].by_tier();
        assert_eq!(changed, None, "one that has changed asks everywhere");

        // The names are those of the extension, all of them.
        let hub = include_str!("../../../../packages/ext/src/hub-tools.ts");
        let of =
            |action: &str| hub.split_once(&format!("export const {action} = \"")).unwrap().1.split('"').next().unwrap();
        assert_eq!(["HUB_INSTALL_ACTION", "HUB_CREATE_ACTION"].map(of), INSTALLS);
        assert!(hub.contains("call.tool !== HUB_INSTALL_ACTION && call.tool !== HUB_CREATE_ACTION) return"));
        assert!(
            hub.contains("HUB_READ_ACTIONS = [HUB_SEARCH_ACTION, HUB_STATUS_ACTION, HUB_DIAGNOSTICS_ACTION] as const")
        );
        let looks = ["HUB_SEARCH_ACTION", "HUB_STATUS_ACTION", "HUB_DIAGNOSTICS_ACTION", "ACCESS_READ_ACTION"];
        assert_eq!(looks.map(of), LOOKUPS[..4]);
        let cloud = include_str!("../../../../packages/schema/src/codepuppy-cloud-tools.ts");
        assert!(cloud.contains(&format!("CLOUD_READ_ONLY_TOOLS = [\"{}\", \"{}\"] as const", LOOKUPS[4], LOOKUPS[5])));
        let driver = include_str!("../../../../packages/ext/host/shared/computer-use-service.ts");
        assert!(driver.contains("if (spec.class === \"observe\") return { readOnlyHint: true,"));
        assert!(driver.contains(&format!("COMPUTER_USE_MCP_NAME = \"{COMPUTER_USE}\"")));
        // And the tier that refuses is that one alone.
        let tiers = include_str!("../../../../packages/ext/host/main/codepuppy-config-injection.ts");
        let refused = "[`mcp:${COMPUTER_USE_MCP_NAME}:*`, \"deny\"],";
        let read_only = tiers.split_once("[READONLY_AGENT]: {").unwrap().1.split_once("...readOnlyAllow,").unwrap().0;
        assert!(read_only.contains(refused) && tiers.matches("${COMPUTER_USE_MCP_NAME}").count() == 1);
    }

    #[test]
    fn an_answer_says_every_tool_and_what_it_goes_by() {
        let inventory = answer(|_| {}).unwrap();
        let [notes] = inventory.services.as_slice() else { panic!("{inventory:?}") };
        assert!(notes.has_changed() && inventory.can_be_set() && inventory.is_of_a_project());
        assert_eq!(notes.tools[0].billing.as_ref().map(|billing| billing.class.as_str()), Some("usage"));
        let ToolHints { read_only_hint, destructive_hint } = notes.tools[0].annotations;
        assert_eq!(
            (notes.tools[0].title.as_deref(), read_only_hint, destructive_hint),
            (Some("Read"), Some(true), None)
        );
        let without = |answer: &mut Value| {
            let tool = answer["services"][0]["tools"][0].as_object_mut().unwrap();
            assert!(["annotations", "title"].iter().all(|field| tool.remove(*field).is_some()));
        };
        let bare = answer(without).unwrap().services[0].tools[0].clone();
        assert_eq!((bare.title, bare.annotations), (None, ToolHints::default()), "a server need not say either");
        assert_eq!(inventory.class_record(ToolClass::Plugin).map(ToolPolicyRecord::state), Some(ToolPolicyState::Ask));
        assert_eq!(inventory.class_record(ToolClass::Builtin), None);
        assert_eq!(inventory.unknown.entries[0].technical_id, "x");
        assert!(!answer(|answer| answer["partition"]["workspace"] = json!("user-global")).unwrap().is_of_a_project());
        assert_eq!(inventory.held(), None);
        let is = |status: &str| json!({ "status": status, "reason": "damaged" });
        for (user, managed, held) in [
            (is("quarantined"), is("ok"), RulesHeld::Damaged),
            (is("absent"), is("unreadable"), RulesHeld::ManagedUnread),
            (is("quarantined"), is("unreadable"), RulesHeld::Damaged),
        ] {
            let of = |answer: &mut Value| {
                answer["user"] = user.clone();
                answer["managed"] = managed.clone();
            };
            let inventory = answer(of).unwrap();
            assert_eq!((inventory.held(), inventory.can_be_set()), (Some(held), false), "{user} {managed}");
        }
    }

    /// Only of what is there can be said that the user chose nothing: the extension names a tool while it is registered,
    /// and keeps the choice about it all the same.
    #[test]
    fn of_a_tool_that_is_not_there_nobody_can_say_whether_there_is_a_rule() {
        let known = |rule: &str, change: fn(&mut Value)| {
            answer(change).unwrap().known_rule(&ToolPolicySelector::of_rule(rule).unwrap())
        };
        let ask = |rule: &str| {
            let about = ToolPolicySelector::of_rule(rule).unwrap();
            KnownRule::Is(ToolPolicyRecord::new(about, ToolPolicyState::Ask, None).unwrap())
        };
        let (tool, service, class) = ("tool:mcp:notes:read", "service:mcp:notes", "class:plugin");
        let chosen: fn(&mut Value) = |answer| {
            let notes = &mut answer["services"][0];
            notes["record"] =
                json!({ "selector": { "level": "service", "source": "mcp", "origin": "notes" }, "state": "ask" });
            notes["tools"][0]["record"] =
                json!({ "selector": { "level": "tool", "canonical": "mcp:notes:read" }, "state": "ask" });
        };
        let gone: fn(&mut Value) = |answer| answer["services"] = json!([]);
        let damaged: fn(&mut Value) = |answer| answer["user"] = json!({ "status": "quarantined", "reason": "damaged" });
        for (rule, change, said) in [
            (tool, chosen, ask(tool)),
            (service, chosen, ask(service)),
            (class, chosen, ask(class)),
            (tool, |_| {}, KnownRule::Nothing),
            (service, |_| {}, KnownRule::Nothing),
            ("class:builtin", |_| {}, KnownRule::Nothing),
            (tool, gone, KnownRule::Unlisted),
            (service, gone, KnownRule::Unlisted),
            (class, gone, ask(class)),
            (tool, damaged, KnownRule::Unlisted),
            (class, damaged, KnownRule::Unlisted),
        ] {
            assert_eq!(known(rule, change), said, "{rule}");
        }
    }

    /// The engine says that a connector runs before it has registered the tools of it.
    #[test]
    fn the_tools_are_read_again_when_those_of_a_connector_are_there() {
        let at = |millis: u64| MonotonicInstant::from_nanos(millis * 1_000_000);
        let mut news = InventoryNews::default();
        assert!(!news.take(at(0)));
        news.rules_changed();
        assert_eq!([news.take(at(1)), news.take(at(2))], [true, false], "a rule counts at once, and is told once");

        news.connectors_changed(at(100));
        news.connectors_changed(at(600));
        assert_eq!(
            [1_100, 1_599, 1_600, 1_601, 60_000].map(|now| news.take(at(now))),
            [false, false, true, false, false],
            "once for both, after the last of them"
        );
        news.connectors_changed(at(70_000));
        news.rules_changed();
        assert_eq!([news.take(at(70_001)), news.take(at(71_000))], [true, true], "neither keeps the other");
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

    #[test]
    fn decide_choice_deduplicates_current_state_inherits_when_cleared_and_requires_confirmation_for_class_or_service_enable()
     {
        let digest = Some(format!("sha256:{}", "ab".repeat(32)));
        let inv = answer(|_| {}).unwrap();
        // Inherit with no own record is a no-op; setting Disabled on a tool applies immediately.
        assert_eq!(inv.decide_choice("tool:mcp:notes:read", digest.clone(), None), ToolRuleDecision::NoChange);
        assert!(matches!(
            inv.decide_choice("tool:mcp:notes:read", digest.clone(), Some(ToolPolicyState::Disabled)),
            ToolRuleDecision::Set(r) if r.state() == ToolPolicyState::Disabled
        ));
        // Plugin class already has `Ask` -> choosing `Ask` again is a no-op; `Inherit` takes it back; `Enabled` asks confirmation.
        assert_eq!(inv.decide_choice("class:plugin", None, Some(ToolPolicyState::Ask)), ToolRuleDecision::NoChange);
        assert_eq!(
            inv.decide_choice("class:plugin", None, None),
            ToolRuleDecision::TakeBack(ToolPolicySelector::Class { class: ToolClass::Plugin })
        );
        assert!(matches!(
            inv.decide_choice("class:plugin", None, Some(ToolPolicyState::Enabled)),
            ToolRuleDecision::ConfirmAll(_)
        ));
        assert!(matches!(
            inv.decide_choice("service:mcp:notes", digest, Some(ToolPolicyState::Enabled)),
            ToolRuleDecision::ConfirmAll(_)
        ));
    }
}
