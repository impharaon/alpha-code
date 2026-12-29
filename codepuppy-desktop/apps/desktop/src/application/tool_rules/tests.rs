use super::*;
use crate::bindings::tool_rules::tests::inventory;

fn of(workspace: &str, is_everywhere: bool) -> RulesOf {
    let workspace = Some(WorkspaceId::new(workspace).unwrap());
    RulesOf { account_epoch: AccountEpoch::new(1), workspace, is_everywhere, package: None }
}

/// Whose rules the window of `state` reads or shows: whether those for every place, and of which package.
pub(in crate::application) fn read_in(state: &WindowState) -> Option<(bool, Option<ItemRef>)> {
    state.parts.tool_rules().of().map(|of| (of.is_everywhere, of.package.clone()))
}

/// A window that read `inventory` as the rules of the project `one`.
fn window(inventory: ToolInventory) -> ToolRulesWindow {
    let read = ReadRules { of: of("one", false), found: Some(Ok(Arc::new(inventory))) };
    ToolRulesWindow { read: Some(read), ..ToolRulesWindow::default() }
}

const fn state(state: feature_settings::tool_rules::ToolState) -> ToolChoice {
    ToolChoice::State(state)
}

use feature_settings::tool_rules::ToolState::{Ask, Disabled, Enabled};

const SHELL: &str = "tool:builtin::shell";
const NOTES: &str = "service:mcp:notes";

fn digest() -> Option<String> {
    Some(format!("sha256:{}", "ab".repeat(32)))
}

/// The state that is sent for the choice, or that the rule goes.
fn sent(change: Option<RuleChange>) -> Option<Option<ToolPolicyState>> {
    change.map(|change| match change {
        RuleChange::Set(record) => Some(record.state()),
        RuleChange::TakeBack(_) => None,
    })
}

#[test]
fn a_choice_is_sent_once_and_a_tool_goes_back_to_what_is_above_it() {
    let mut part = window(inventory(|_| {}));
    assert_eq!(sent(part.choose(SHELL, digest(), state(Disabled))), Some(Some(ToolPolicyState::Disabled)));
    assert_eq!(sent(part.choose(SHELL, digest(), ToolChoice::Inherit)), None, "it goes by what is above it");
    let record = serde_json::json!({ "selector": { "level": "tool", "canonical": "builtin::shell" }, "state": "ask" });
    let mut part = window(inventory(|answer| answer["services"][1]["tools"][1]["record"] = record));
    assert_eq!(sent(part.choose(SHELL, digest(), state(Ask))), None, "it is what counts already");
    assert_eq!(sent(part.choose(SHELL, digest(), ToolChoice::Inherit)), Some(None));
    assert_eq!(sent(part.choose(SHELL, digest(), state(Enabled))), Some(Some(ToolPolicyState::Enabled)));
}

#[test]
fn all_tools_of_a_service_or_a_kind_are_let_through_only_after_a_question() {
    // A kind has no version of its own.
    for (rule, digest) in [(NOTES, digest()), ("class:third-party-mcp", None)] {
        let mut part = window(inventory(|_| {}));
        assert_eq!(sent(part.choose(rule, digest.clone(), state(Enabled))), None);
        assert_eq!(part.asked.as_ref().map(|record| record.selector().rule_id()).as_deref(), Some(rule));
        assert_eq!(sent(part.choose(rule, digest, state(Disabled))), Some(Some(ToolPolicyState::Disabled)));
    }
}

#[test]
fn a_window_takes_nothing_of_other_rules_for_its_own() {
    let mut part = window(inventory(|_| {}));
    part.project = Some(WorkspaceId::new("one").unwrap());
    part.query = "sh".to_owned();
    part.saving.insert(SHELL.to_owned());
    part.failed.insert(
        NOTES.to_owned(),
        (RuleChange::TakeBack(ToolPolicySelector::of_rule(NOTES).unwrap()), ToolRulesError::NoAnswer),
    );
    part.turn_to(of("one", false));
    assert!(part.inventory().is_some() && !part.failed.is_empty(), "they are only read once more");
    part.turn_to(of("one", true));
    assert!(part.inventory().is_none() && part.failed.is_empty() && part.saving.is_empty());
    assert_eq!((part.query(), part.project.is_some()), ("sh", true));

    // The page of a package is another one, though the same rules count there.
    let mut part = window(inventory(|_| {}));
    let kit = ItemRef { id: PackageId::new("package:kit").unwrap(), scope: InstallScope::Global };
    let on_its_page = RulesOf { package: Some(kit), ..of("one", false) };
    assert!(part.found(&of("one", false)).is_some() && part.found(&on_its_page).is_none());
    part.turn_to(on_its_page.clone());
    assert!(part.inventory().is_none() && part.of() == Some(&on_its_page));
}
