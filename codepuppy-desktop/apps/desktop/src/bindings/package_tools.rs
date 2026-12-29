//! The tab with the tools of a package ([`feature_customization::ToolsView`]): which its connectors have is what the
//! engine's extension said, and what a tool is called and can do is said by its package too. The rules are the rows of
//! the settings ([`super::tool_rules`]), and what the user chooses is done as there.

use std::sync::Arc;

use codepuppy_contracts::entities::{ToolAuthority, ToolOrigin};
use codepuppy_engine::ToolRulesError;
use codepuppy_extensions::admission::LedgerEntryKind;
use codepuppy_extensions::call_log::ConnectorCall;
use codepuppy_extensions::connector_tools::{OfferedTool, ToolHints, ToolPresentation};
use codepuppy_permissions::tool_inventory::{InventoryService, InventoryTool, RuleOf, ToolInventory};
use codepuppy_storage::packages_db::LedgerPackage;
use codepuppy_ui::components::SaveStatus;
use codepuppy_ui::i18n::I18nCatalog;
use feature_customization::{ConnectorTools, RulesHeld, ToolList, ToolRule, ToolRuleView, ToolView, ToolsPress};
use feature_settings::tool_rules::{RuleRow, RulesHeld as Held, ToolChoice, ToolState, ToolsAction};

use super::tool_rules::{self as rules, Page, Turned};

/// What a window has of the tools of the package it shows.
pub struct KnownTools<'a> {
    /// What the engine's extension said, once it said something.
    pub(crate) found: Option<&'a Result<Arc<ToolInventory>, ToolRulesError>>,
    pub(crate) turned: Turned<'a>,
}

const fn shown(state: ToolState) -> ToolRule {
    match state {
        ToolState::Enabled => ToolRule::Allowed,
        ToolState::Ask => ToolRule::Asked,
        ToolState::Disabled => ToolRule::Denied,
    }
}

const fn chosen(rule: ToolRule) -> ToolState {
    match rule {
        ToolRule::Allowed => ToolState::Enabled,
        ToolRule::Asked => ToolState::Ask,
        ToolRule::Denied => ToolState::Disabled,
    }
}

/// The rule of `row`, which goes by `otherwise` without a choice.
fn rule(row: RuleRow, otherwise: ToolState) -> ToolRuleView {
    ToolRuleView {
        chosen: match row.chosen {
            ToolChoice::State(state) => Some(shown(state)),
            ToolChoice::Inherit => None,
        },
        otherwise: shown(otherwise),
        now: shown(row.shown),
        is_saving: row.saving == SaveStatus::Saving,
        is_asked: row.confirm.is_some(),
        rule: row.rule,
        digest: row.digest,
        why: row.why,
        is_locked: row.is_locked,
        can_allow: row.can_enable,
        is_changed: row.is_changed,
        failed: row.failed,
    }
}

/// What the engine has of the connector `entry` of `package`: nothing of one that is off, whoever else is called so.
fn service<'a>(package: &LedgerPackage, entry: &str, inventory: &'a ToolInventory) -> Option<&'a InventoryService> {
    let own = package.components.iter().find(|own| own.entry_id == entry && own.enabled && package.enabled)?;
    let is_it = |service: &&InventoryService| service.source == ToolOrigin::Mcp && service.origin == own.name;
    inventory.services.iter().find(is_it)
}

/// `tool` as the page in `language` tells of it, which the connector `entry` of `package` has.
fn told(package: &LedgerPackage, entry: &str, tool: &InventoryTool, language: &str) -> ToolPresentation {
    let hints =
        ToolHints { is_read_only: tool.annotations.read_only_hint, is_destructive: tool.annotations.destructive_hint };
    let (name, title) = (tool.identity.name.as_str(), tool.title.as_deref());
    package.facts.tool(entry, &OfferedTool { name, title, hints, authority: &tool.authority }, language)
}

/// The tools of the connectors of `package`, as far as they are `known`.
pub(super) fn list(package: &LedgerPackage, known: &KnownTools<'_>, words: I18nCatalog, language: &str) -> ToolList {
    let inventory = match known.found {
        None => return ToolList::Loading,
        Some(Err(why)) => return ToolList::Unread(rules::unread(*why)),
        Some(Ok(inventory)) => inventory,
    };
    let held = rules::held(inventory, &known.turned).map(|held| match held {
        Held::Damaged { is_resetting, failed } => RulesHeld::Damaged { is_resetting, failed },
        Held::ManagedUnread => RulesHeld::ManagedUnread,
    });
    let page = Page::new(inventory, &known.turned, words);
    let otherwise = |of: RuleOf<'_>| rules::shown(inventory.state_without(of));
    let connector = |entry: &str| {
        let Some(service) = service(package, entry, inventory) else {
            return ConnectorTools { part: entry.to_owned(), rule: None, tools: Vec::new() };
        };
        let of = page.service(service, 0);
        let tools = service.tools.iter().zip(of.tools).map(|(tool, row)| {
            let ToolPresentation { title, description, risk } = told(package, entry, tool, language);
            let rule = rule(row, otherwise(RuleOf::Tool(service, tool)));
            ToolView { name: tool.identity.name.clone(), title, description, risk, rule }
        });
        let of = rule(of.row, otherwise(RuleOf::Service(service)));
        ConnectorTools { part: entry.to_owned(), rule: Some(of), tools: tools.collect() }
    };
    let connectors = package.facts.components.iter().filter(|part| part.kind == LedgerEntryKind::Mcp);
    ToolList::Ready { held, connectors: connectors.map(|part| connector(&part.id)).collect() }
}

/// What the page in `language` calls the tool of `call`, a call of a connector of `package`.
pub(super) fn called(
    package: &LedgerPackage,
    known: Option<&KnownTools<'_>>,
    call: &ConnectorCall,
    language: &str,
) -> String {
    let is_it = |own: &&codepuppy_storage::packages_db::LedgerComponent| {
        own.kind == LedgerEntryKind::Mcp && own.name == call.connector
    };
    let Some(own) = package.components.iter().find(is_it) else { return call.tool.clone() };
    let inventory = known.and_then(|known| known.found?.as_ref().ok());
    let service = inventory.and_then(|inventory| service(package, &own.entry_id, inventory));
    let tool = service.and_then(|service| service.tools.iter().find(|tool| tool.identity.name == call.tool));
    if let Some(tool) = tool {
        return told(package, &own.entry_id, tool, language).title;
    }
    let hints = ToolHints::default();
    let unseen = OfferedTool { name: &call.tool, title: None, hints, authority: &ToolAuthority::NotAsserted };
    package.facts.tool(&own.entry_id, &unseen, language).title
}

/// What `press` has the rules do; `None` for one that is about the page alone.
pub(crate) fn action(press: ToolsPress) -> Option<ToolsAction> {
    Some(match press {
        ToolsPress::ClearSearch | ToolsPress::Only(_) => return None,
        ToolsPress::Again => ToolsAction::Reload,
        ToolsPress::Choose { rule, digest, choice } => {
            let choice = choice.map_or(ToolChoice::Inherit, |rule| ToolChoice::State(chosen(rule)));
            ToolsAction::Choose { rule, digest, choice }
        }
        ToolsPress::LetThroughAgain { rule, digest } => ToolsAction::LetThroughAgain { rule, digest },
        ToolsPress::Retry(rule) => ToolsAction::Retry { rule },
        ToolsPress::Confirm(is_agreed) => ToolsAction::Confirm(is_agreed),
        ToolsPress::Reset => ToolsAction::Reset,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
