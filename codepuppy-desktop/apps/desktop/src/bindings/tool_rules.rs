//! The page of the tools ([`feature_settings::tool_rules`]) from what the engine's extension said of them
//! ([`ToolInventory`]): which kinds there are, how a tool is called and why one is off.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{ToolAuthority, ToolOrigin};
use codepuppy_engine::ToolRulesError;
use codepuppy_permissions::tool_inventory::{
    BoundLevel, InventoryService, InventoryTool, ManagedRules, ToolInventory, ToolRuleReason, ToolRulesFile,
};
use codepuppy_permissions::tool_policy::{ToolClass, ToolPolicyRecord, ToolPolicySelector, ToolPolicyState};
use codepuppy_ui::components::SaveStatus;
use codepuppy_ui::{ChoiceLabel, I18nCatalog, IconName, Message, Tone};
use feature_settings::tool_rules::{
    GroupRules, RuleGroup, RuleRow, RulesHeld, ServiceRules, ToolChoice, ToolRules, ToolState,
};

/// The kinds in the order of the page.
const CLASSES: [ToolClass; 5] = [
    ToolClass::Builtin,
    ToolClass::CodepuppyBundled,
    ToolClass::CodepuppyCloud,
    ToolClass::ThirdPartyMcp,
    ToolClass::Plugin,
];

/// What a window has made of the rules besides what the engine said.
#[derive(Clone, Copy)]
pub(crate) struct Turned<'a> {
    pub(crate) query: &'a str,
    /// The services that are not folded as they are at first: only the first of a kind is open then.
    pub(crate) folds: &'a BTreeSet<String>,
    /// What waits to be confirmed.
    pub(crate) asked: Option<&'a str>,
    pub(crate) saving: &'a BTreeSet<String>,
    pub(crate) failed: &'a BTreeMap<String, ToolRulesError>,
    /// The damaged document is being put aside.
    pub(crate) is_resetting: bool,
    /// The last try to put it aside failed.
    pub(crate) is_not_reset: bool,
}

/// What the page calls the rule about `selector`.
pub(crate) fn rule_id(selector: &ToolPolicySelector) -> String {
    match selector {
        ToolPolicySelector::Class { class } => format!("class:{}", class_id(*class)),
        ToolPolicySelector::Service { source, origin } => format!("service:{}:{origin}", source_id(*source)),
        ToolPolicySelector::Tool { canonical } => format!("tool:{canonical}"),
    }
}

/// What the rule the page calls `id` is about.
pub(crate) fn selector_of(id: &str) -> Option<ToolPolicySelector> {
    let (level, of) = id.split_once(':')?;
    match level {
        "class" => {
            CLASSES.into_iter().find(|class| class_id(*class) == of).map(|class| ToolPolicySelector::Class { class })
        }
        "service" => {
            let (source, origin) = of.split_once(':')?;
            let source = SOURCES.into_iter().find(|known| source_id(*known) == source)?;
            Some(ToolPolicySelector::Service { source, origin: origin.to_owned() })
        }
        "tool" => Some(ToolPolicySelector::Tool { canonical: of.to_owned() }),
        _ => None,
    }
}

const SOURCES: [ToolOrigin; 5] =
    [ToolOrigin::Builtin, ToolOrigin::BuiltinV2, ToolOrigin::Plugin, ToolOrigin::Mcp, ToolOrigin::Host];

const fn source_id(source: ToolOrigin) -> &'static str {
    match source {
        ToolOrigin::Builtin => "builtin",
        ToolOrigin::BuiltinV2 => "builtin-v2",
        ToolOrigin::Plugin => "plugin",
        ToolOrigin::Mcp => "mcp",
        ToolOrigin::Host => "host",
    }
}

const fn class_id(class: ToolClass) -> &'static str {
    match class {
        ToolClass::Builtin => "builtin",
        ToolClass::CodepuppyBundled => "codepuppy-bundled",
        ToolClass::CodepuppyCloud => "codepuppy-cloud",
        ToolClass::ThirdPartyMcp => "third-party-mcp",
        ToolClass::Plugin => "plugin",
    }
}

const fn class_name(class: ToolClass) -> Message {
    match class {
        ToolClass::Builtin => Message::SettingsToolsClassBuiltin,
        ToolClass::CodepuppyBundled => Message::SettingsToolsClassBundled,
        ToolClass::CodepuppyCloud => Message::SettingsToolsClassCloud,
        ToolClass::ThirdPartyMcp => Message::SettingsToolsClassMcp,
        ToolClass::Plugin => Message::SettingsToolsClassPlugin,
    }
}

/// What a kind goes by before the user chose anything (`default` of `packages/ext/src/policy/resolver.ts`).
fn class_default(class: ToolClass) -> ToolPolicyState {
    if class == ToolClass::Builtin { ToolPolicyState::Enabled } else { ToolPolicyState::Ask }
}

const fn shown(state: ToolPolicyState) -> ToolState {
    match state {
        ToolPolicyState::Enabled => ToolState::Enabled,
        ToolPolicyState::Ask => ToolState::Ask,
        ToolPolicyState::Disabled => ToolState::Disabled,
    }
}

/// The state the user chose with `state`.
pub(crate) const fn chosen(state: ToolState) -> ToolPolicyState {
    match state {
        ToolState::Enabled => ToolPolicyState::Enabled,
        ToolState::Ask => ToolPolicyState::Ask,
        ToolState::Disabled => ToolPolicyState::Disabled,
    }
}

/// What `state` is called where it counts now.
const fn now(state: ToolPolicyState) -> Message {
    match state {
        ToolPolicyState::Enabled => Message::SettingsToolsNowEnabled,
        ToolPolicyState::Ask => Message::SettingsToolsNowAsk,
        ToolPolicyState::Disabled => Message::SettingsToolsNowDisabled,
    }
}

/// Why a tool cannot be set, or does not go by what the user chose. The others say it on their control.
const fn why(reason: &ToolRuleReason) -> Option<Message> {
    Some(match reason {
        ToolRuleReason::InvalidIdentity { .. } => Message::SettingsToolsReasonUnknown,
        ToolRuleReason::CapManaged => Message::SettingsToolsReasonManaged,
        ToolRuleReason::CapManagedUnreadable { .. } => Message::SettingsToolsReasonManagedUnread,
        ToolRuleReason::CapEntitlement { .. } => Message::SettingsToolsReasonPlan,
        ToolRuleReason::CapHardDeny { .. } => Message::SettingsToolsReasonSwitchedOff,
        ToolRuleReason::Quarantine { .. } => Message::SettingsToolsReasonDamaged,
        ToolRuleReason::BindingChanged { .. } => Message::SettingsToolsReasonChanged,
        ToolRuleReason::User { .. } | ToolRuleReason::Default { .. } => return None,
    })
}

/// Why the tools could not be read.
pub(crate) const fn unread(error: ToolRulesError) -> Message {
    match error {
        ToolRulesError::Starting => Message::SettingsToolsEngineNotReady,
        ToolRulesError::NotWired => Message::SettingsToolsNotWired,
        ToolRulesError::Quarantined
        | ToolRulesError::InvalidRule
        | ToolRulesError::NotWritten
        | ToolRulesError::NoAnswer
        | ToolRulesError::Malformed => Message::SettingsToolsUnread,
    }
}

/// Why a choice was not saved.
const fn not_saved(error: ToolRulesError) -> Message {
    match error {
        ToolRulesError::Quarantined => Message::SettingsToolsNotSavedDamaged,
        _ => Message::SettingsToolsNotSaved,
    }
}

/// The name and the icon of a tool of the engine.
fn builtin(name: &str) -> Option<(Message, IconName)> {
    Some(match name {
        "read" => (Message::ToolTitleRead, IconName::FileText),
        "write" => (Message::ToolTitleWrite, IconName::Pencil),
        "edit" => (Message::ToolTitleEdit, IconName::FileCode),
        "patch" | "apply_patch" => (Message::ToolTitlePatch, IconName::GitCompare),
        "glob" => (Message::ToolTitleGlob, IconName::Search),
        "grep" => (Message::ToolTitleGrep, IconName::Search),
        "list" => (Message::ToolTitleList, IconName::Folder),
        "shell" | "bash" => (Message::ToolTitleShell, IconName::Terminal),
        "webfetch" => (Message::ToolTitleWebfetch, IconName::Globe),
        "websearch" => (Message::ToolTitleWebsearch, IconName::Compass),
        "todowrite" => (Message::ToolTitleTodo, IconName::ListTree),
        "question" => (Message::ToolTitleQuestion, IconName::CircleHelp),
        "subagent" | "task" => (Message::ToolTitleSubagent, IconName::Bot),
        "skill" => (Message::ToolTitleSkill, IconName::Wrench),
        "models" => (Message::ToolTitleModels, IconName::Cpu),
        "list_mcp_resources" => (Message::ToolTitleMcpResources, IconName::Layers),
        "read_mcp_resource" => (Message::ToolTitleMcpResource, IconName::Layers),
        _ => return None,
    })
}

/// The name of a tool the engine or Code Puppy brings along that has no icon.
fn own_name(name: &str) -> Option<Message> {
    Some(match name {
        "execute" => Message::ToolTitleExecute,
        "session_rename" => Message::ToolTitleSessionRename,
        "session_move" => Message::ToolTitleSessionMove,
        "worktree_create" => Message::ToolTitleWorktreeCreate,
        "worktree_list" => Message::ToolTitleWorktreeList,
        "worktree_remove" => Message::ToolTitleWorktreeRemove,
        "artifact_create" => Message::ToolTitleArtifactCreate,
        "artifact_read" => Message::ToolTitleArtifactRead,
        "artifact_update" => Message::ToolTitleArtifactUpdate,
        "artifact_delete" => Message::ToolTitleArtifactDelete,
        "schedule" => Message::ToolTitleSchedule,
        "schedule_create" => Message::ToolTitleScheduleCreate,
        "schedule_list" => Message::ToolTitleScheduleList,
        "schedule_pause" => Message::ToolTitleSchedulePause,
        "schedule_resume" => Message::ToolTitleScheduleResume,
        "schedule_delete" => Message::ToolTitleScheduleDelete,
        "experimental_image_generate" => Message::ToolTitleExperimentalImageGenerate,
        "codepuppy_reload" => Message::ToolTitleCodepuppyReload,
        "codepuppy_document" => Message::ToolTitleCodepuppyDocument,
        "codepuppy_access" => Message::ToolTitleCodepuppyAccess,
        "codepuppy_diagnostics" => Message::ToolTitleCodepuppyDiagnostics,
        "codepuppy_hub_search" => Message::ToolTitleCodepuppyHubSearch,
        "codepuppy_hub_install" => Message::ToolTitleCodepuppyHubInstall,
        "codepuppy_hub_create" => Message::ToolTitleCodepuppyHubCreate,
        "codepuppy_hub_status" => Message::ToolTitleCodepuppyHubStatus,
        "cloud_web_search" => Message::ToolTitleCloudWebSearch,
        "cloud_web_fetch" => Message::ToolTitleCloudWebFetch,
        "cloud_vision" => Message::ToolTitleCloudVision,
        "cloud_image_generate" => Message::ToolTitleCloudImageGenerate,
        "cloud_video_understand" => Message::ToolTitleCloudVideoUnderstand,
        "cloud_decide" => Message::ToolTitleCloudDecide,
        "cloud_account_status" => Message::ToolTitleCloudAccountStatus,
        "cloud_dispatch" => Message::ToolTitleCloudDispatch,
        "cloud_status" => Message::ToolTitleCloudStatus,
        "cloud_cancel" => Message::ToolTitleCloudCancel,
        _ => return None,
    })
}

/// How `tool` is called, and its icon. One of a connector or a plugin that only has the name of ours keeps its own.
fn name_of(tool: &InventoryTool) -> (ChoiceLabel, Option<IconName>) {
    let (source, name) = (tool.identity.source, tool.identity.name.as_str());
    if source == ToolOrigin::Builtin
        && let Some((title, icon)) = builtin(name)
    {
        return (title.into(), Some(icon));
    }
    let is_ours = match source {
        ToolOrigin::Builtin | ToolOrigin::BuiltinV2 | ToolOrigin::Host => true,
        ToolOrigin::Plugin => tool.authority != ToolAuthority::NotAsserted,
        ToolOrigin::Mcp => false,
    };
    let title = own_name(name).filter(|_| is_ours).map_or_else(|| ChoiceLabel::Text(name.to_owned()), Into::into);
    (title, None)
}

/// A line about `tool` for a developer.
fn detail(tool: &InventoryTool, words: I18nCatalog) -> String {
    let digest = match tool.binding_digest.as_deref() {
        // The begin and the end tell two of them apart.
        Some(digest) => format!(
            "{}…{}",
            digest.get(..11).unwrap_or(digest),
            digest.get(digest.len().max(4) - 4..).unwrap_or_default()
        ),
        None => words.text(Message::SettingsToolsNoDigest).to_owned(),
    };
    let digest = words.filled(Message::SettingsToolsDigest, &digest);
    format!("{} · {} · {digest}", tool.canonical, tool.technical_id)
}

/// What the page is made of.
struct Page<'a> {
    inventory: &'a ToolInventory,
    turned: Turned<'a>,
    words: I18nCatalog,
    needle: String,
}

/// The rule a row is about, with what the row shows of it.
struct Rule<'a> {
    selector: ToolPolicySelector,
    record: Option<&'a ToolPolicyRecord>,
    counts: ToolPolicyState,
    digest: Option<&'a String>,
}

impl<'a> Page<'a> {
    fn say(&self, label: &ChoiceLabel) -> String {
        match label {
            ChoiceLabel::Text(text) => text.clone(),
            ChoiceLabel::Message(key) => self.words.text_or_key(key).to_owned(),
        }
    }

    /// The row about `rule`. It would go by what `inherited` says without a choice of its own.
    fn row(&self, rule: Rule<'_>, title: ChoiceLabel, label: ChoiceLabel, inherited: String) -> RuleRow {
        let Rule { selector, record, counts, digest } = rule;
        let id = rule_id(&selector);
        let failed = self.turned.failed.get(&id).map(|error| not_saved(*error));
        let saving = match failed {
            _ if self.turned.saving.contains(&id) => SaveStatus::Saving,
            Some(_) => SaveStatus::Error,
            None => SaveStatus::Idle,
        };
        let is_class = matches!(selector, ToolPolicySelector::Class { .. });
        let asked = if is_class {
            [Message::SettingsToolsConfirmClass, Message::SettingsToolsConfirmClassDetail]
        } else {
            [Message::SettingsToolsConfirmService, Message::SettingsToolsConfirmServiceDetail]
        };
        RuleRow {
            confirm: (self.turned.asked == Some(id.as_str())).then_some(asked),
            rule: id,
            digest: digest.cloned(),
            title,
            label,
            icon: None,
            badges: Vec::new(),
            why: None,
            is_locked: false,
            // A kind names nobody, so there is nothing to check.
            can_enable: is_class || digest.is_some(),
            is_changed: false,
            shown: shown(counts),
            chosen: record.map_or(ToolChoice::Inherit, |record| ToolChoice::State(shown(record.state()))),
            inherited: inherited.into(),
            saving,
            failed,
        }
    }

    /// `message` with what counts above filled in.
    fn follows(&self, message: Message, state: ToolPolicyState) -> String {
        self.words.filled(message, self.words.text(now(state)))
    }

    fn matches(&self, tool: &InventoryTool) -> bool {
        let title = self.say(&name_of(tool).0).to_lowercase();
        title.contains(&self.needle) || tool.identity.name.to_lowercase().contains(&self.needle)
    }

    /// The tools of `service` the search leaves: all of them where it found the service itself.
    fn tools(&self, service: &'a InventoryService) -> Vec<&'a InventoryTool> {
        let is_found = service.origin.to_lowercase().contains(&self.needle);
        service.tools.iter().filter(|tool| is_found || self.matches(tool)).collect()
    }

    /// The row of `tool` of `service`, `above` being what counts for the service.
    fn tool(&self, service: &InventoryService, tool: &InventoryTool, above: ToolPolicyState) -> RuleRow {
        let is_nested = service.class != ToolClass::Builtin;
        let inherited = if is_nested {
            let text = self.words.text(Message::SettingsToolsFollowService);
            let (before, after) = text.split_once("{}").unwrap_or((text, ""));
            format!("{before}{}{}", service.origin, after.replacen("{}", self.words.text(now(above)), 1))
        } else {
            self.follows(Message::SettingsToolsFollowClass, above)
        };
        let (title, icon) = name_of(tool);
        let rule = Rule {
            selector: ToolPolicySelector::Tool { canonical: tool.canonical.clone() },
            record: tool.record.as_ref(),
            counts: tool.effective.state,
            digest: tool.binding_digest.as_ref(),
        };
        let mut row = self.row(rule, title.clone(), title, inherited);
        let reason = &tool.effective.reason;
        row.icon = icon;
        row.why = why(reason).map(Into::into);
        row.is_locked = reason.is_locked();
        row.is_changed = *reason == ToolRuleReason::BindingChanged { level: BoundLevel::Tool };
        if tool.newly_discovered {
            row.badges.push((Message::SettingsToolsNew.into(), Tone::Info));
        }
        let is_billed = matches!(service.class, ToolClass::CodepuppyCloud | ToolClass::ThirdPartyMcp);
        if let Some(billing) = tool.billing.as_ref().filter(|_| is_billed) {
            let words = self.words.filled(Message::SettingsToolsBilling, &billing.class);
            row.badges.push((words.into(), Tone::Neutral));
        }
        row
    }

    /// `service`, the `at`th of its kind, which goes by `above`.
    fn service(&self, service: &'a InventoryService, at: usize, above: ToolPolicyState) -> ServiceRules {
        let counts = service.record.as_ref().map_or(above, ToolPolicyRecord::state);
        let label = self.words.filled(Message::SettingsToolsServiceLabel, &service.origin);
        let rule = Rule {
            selector: service.selector(),
            record: service.record.as_ref(),
            counts,
            digest: service.binding_digest.as_ref(),
        };
        let inherited = self.follows(Message::SettingsToolsFollowClass, above);
        let mut row = self.row(rule, service.origin.clone().into(), label.into(), inherited);
        if matches!(service.authority, ToolAuthority::CodepuppyCloud { .. }) {
            row.badges.push((Message::SettingsToolsVerified.into(), Tone::Info));
        }
        row.is_changed = service.has_changed();
        if row.is_changed {
            row.badges.push((Message::SettingsToolsChanged.into(), Tone::Warning));
            row.why = Some(Message::SettingsToolsChangedDetail.into());
        }
        let new = service.tools.iter().filter(|tool| tool.newly_discovered).count();
        if new > 0 {
            row.badges.push((self.words.filled(Message::SettingsToolsNewCount, &new.to_string()).into(), Tone::Info));
        }
        // What a search found is shown.
        let is_open = !self.needle.is_empty() || (at == 0) != self.turned.folds.contains(&row.rule);
        let fold = if is_open { Message::SettingsToolsCollapse } else { Message::SettingsToolsExpand };
        ServiceRules {
            is_open,
            fold: self.words.filled(fold, &service.origin).into(),
            tools: self.tools(service).into_iter().map(|tool| self.tool(service, tool, counts)).collect(),
            details: service.tools.iter().map(|tool| detail(tool, self.words)).collect(),
            row,
        }
    }

    /// The tools of the kind `class`; `None` when there are none, or the search found none of them.
    fn group(&self, class: ToolClass) -> Option<RuleGroup> {
        let services: Vec<_> = self.inventory.services.iter().filter(|service| service.class == class).collect();
        let shown: Vec<_> = services.iter().copied().filter(|service| !self.tools(service).is_empty()).collect();
        if services.is_empty() || (shown.is_empty() && !self.needle.is_empty()) {
            return None;
        }
        let (kind, record) = (class_name(class), self.inventory.class_record(class));
        let counts = record.map_or(class_default(class), ToolPolicyRecord::state);
        let name = self.words.text(kind);
        let title = self.words.filled(Message::SettingsToolsClassRow, name);
        let label = self.words.filled(Message::SettingsToolsGroupLabel, name);
        let rule = Rule { selector: ToolPolicySelector::Class { class }, record, counts, digest: None };
        let inherited = self.follows(Message::SettingsToolsClassDefault, class_default(class));
        let row = self.row(rule, title.into(), label.into(), inherited);
        let above = |service: &InventoryService| service.record.as_ref().map_or(counts, ToolPolicyRecord::state);
        let rules = if class == ToolClass::Builtin {
            let of = |service: &&'a InventoryService| {
                let service = *service;
                self.tools(service).into_iter().map(move |tool| self.tool(service, tool, above(service)))
            };
            let details = services.iter().flat_map(|service| &service.tools).map(|tool| detail(tool, self.words));
            GroupRules::Tools { tools: shown.iter().flat_map(of).collect(), details: details.collect() }
        } else {
            let services = shown.into_iter().enumerate();
            GroupRules::Services(services.map(|(at, service)| self.service(service, at, counts)).collect())
        };
        let is_verified =
            |service: &&InventoryService| matches!(service.authority, ToolAuthority::CodepuppyCloud { .. });
        Some(RuleGroup {
            kind,
            is_billed: class == ToolClass::CodepuppyCloud,
            is_verified: services.iter().all(is_verified),
            count: services.iter().map(|service| service.tools.len()).sum(),
            row,
            rules,
        })
    }
}

/// `inventory` as a window shows it that has `turned` this and that.
pub(crate) fn rules(inventory: &ToolInventory, turned: Turned<'_>, words: I18nCatalog) -> ToolRules {
    let page = Page { inventory, turned, words, needle: turned.query.trim().to_lowercase() };
    let groups: Vec<_> = CLASSES.into_iter().filter_map(|class| page.group(class)).collect();
    let held = match (&inventory.user, &inventory.managed) {
        (ToolRulesFile::Quarantined { .. }, _) => {
            let failed = turned.is_not_reset.then_some(Message::SettingsToolsNotSaved);
            Some(RulesHeld::Damaged { is_resetting: turned.is_resetting, failed })
        }
        (_, ManagedRules::Unreadable { .. }) => Some(RulesHeld::ManagedUnread),
        (ToolRulesFile::Ok | ToolRulesFile::Absent, ManagedRules::Ok) => None,
    };
    let is_nothing_found = groups.is_empty() && !page.needle.is_empty();
    let unknown = &inventory.unknown.entries;
    let entry =
        |tool: &codepuppy_permissions::tool_inventory::UnknownTool| format!("{} · {}", tool.technical_id, tool.detail);
    ToolRules {
        held,
        groups,
        no_match: is_nothing_found.then(|| words.filled(Message::SettingsToolsNoMatch, turned.query.trim())),
        unknown: (!unknown.is_empty()).then(|| {
            let count = words.filled(Message::SettingsToolsUnknown, &unknown.len().to_string());
            (count, unknown.iter().map(entry).collect())
        }),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests;
