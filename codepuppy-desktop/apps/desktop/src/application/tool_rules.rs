//! The rules of the tools: what the page of them shows, and the choices the user makes there (EP-02).
//!
//! The rules are kept by the engine's extension, which has this desktop write them. It reads them for every call
//! of a tool, so a choice counts at once, in a turn that runs too, and it makes one change after the other, so
//! that none of two windows is lost. Nothing is kept here but what a window read last: a choice stands on a row
//! once it was saved and read back, and one that was not is said to be missing, over what still counts.

use codepuppy_contracts::entities::ApprovalScope;
use codepuppy_engine::{EngineConnectionHandle, ToolRulesError, ToolRulesOf};
use codepuppy_permissions::partitions::{partition_of, partitions_of};
use codepuppy_permissions::tool_inventory::ToolInventory;
use codepuppy_permissions::tool_policy::{EVERYWHERE, ToolPolicyRecord, ToolPolicySelector, ToolPolicyState};
use codepuppy_session::projects::folder_name;
use codepuppy_ui::I18nCatalog;
use feature_settings::tool_rules::{ToolChoice, ToolList, ToolsAction, ToolsView};

use super::approvals::ApprovalsEffect;
use super::*;
use crate::bindings::tool_rules::{self as binding, Turned};
use crate::composition::engine::EngineDemand;
use crate::composition::local::EngineProjects;

/// What the rules are for everybody.
#[derive(Default)]
pub(super) struct ToolRulesScope {
    /// They were changed since the windows read them.
    is_changed: bool,
}

/// What a window keeps of the rules of the tools.
#[derive(Default)]
pub(crate) struct ToolRulesWindow {
    /// The user asked for the rules for every place.
    is_everywhere: bool,
    query: String,
    /// The folder that was found to have rules of its own.
    project: Option<WorkspaceId>,
    read: Option<ReadRules>,
    folds: BTreeSet<String>,
    /// What waits to be confirmed.
    asked: Option<ToolPolicyRecord>,
    saving: BTreeSet<String>,
    failed: BTreeMap<String, (RuleChange, ToolRulesError)>,
    reset: Reset,
}

/// How it goes with putting a damaged document aside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Reset {
    #[default]
    Idle,
    Running,
    Failed,
}

/// Whose rules a window shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RulesOf {
    account_epoch: AccountEpoch,
    workspace: Option<WorkspaceId>,
    is_everywhere: bool,
}

struct ReadRules {
    of: RulesOf,
    /// `None` until they were read for the first time.
    found: Option<Result<Arc<ToolInventory>, ToolRulesError>>,
}

/// One change of the rules.
#[derive(Clone, Debug)]
enum RuleChange {
    Set(ToolPolicyRecord),
    /// The user's own choice goes.
    TakeBack(ToolPolicySelector),
}

impl RuleChange {
    fn id(&self) -> String {
        match self {
            Self::Set(record) => record.selector().rule_id(),
            Self::TakeBack(selector) => selector.rule_id(),
        }
    }
}

impl WindowPart for ToolRulesWindow {
    fn take_back(&mut self, left: Self, _: bool) {
        put_back(&mut self.query, left.query);
        self.is_everywhere |= left.is_everywhere;
        self.folds.extend(left.folds);
    }
}

impl ToolRulesWindow {
    pub(crate) fn query(&self) -> &str {
        &self.query
    }

    /// Whose rules it shows, or is reading.
    pub(super) fn of(&self) -> Option<&RulesOf> {
        self.read.as_ref().map(|read| &read.of)
    }

    fn inventory(&self) -> Option<&Arc<ToolInventory>> {
        self.read.as_ref()?.found.as_ref()?.as_ref().ok()
    }

    /// The page is left: nothing that was asked, sent or refused is spoken of any more.
    fn leave(&mut self) {
        let (is_everywhere, query) = (self.is_everywhere, std::mem::take(&mut self.query));
        *self = Self { is_everywhere, query, project: self.project.take(), ..Self::default() };
    }

    /// Goes on with the rules `of`, which are read.
    fn turn_to(&mut self, of: RulesOf) {
        if self.of() != Some(&of) {
            self.leave();
            self.read = Some(ReadRules { of, found: None });
        }
    }
}

/// What the rules do for their own receipts.
pub(super) enum ToolRulesEffect {
    /// They were changed, or may have been: every window that shows them reads them again.
    Changed,
}

/// The rules a window shows are those of its account and of the folder it is in.
const RULES: &[Scope] = &[Scope::Account, Scope::Window, Scope::Workspace];
const DEMAND: EngineDemand = EngineDemand::user("settings.tools");

/// Has the engine's extension do `ask`. Without an engine there is nobody to ask.
fn ask<T>(
    engine: Option<&Arc<LazyEngine>>,
    ask: impl FnOnce(&EngineConnectionHandle) -> Result<T, ToolRulesError>,
) -> Result<T, ToolRulesError> {
    engine.and_then(|engine| engine.on_connection(DEMAND, ask)).unwrap_or(Err(ToolRulesError::Starting))
}

/// Whose rules the extension is asked for.
const fn rules_of(is_everywhere: bool) -> ToolRulesOf {
    if is_everywhere { ToolRulesOf::Everywhere } else { ToolRulesOf::Folder }
}

/// Whether the window of `state` shows the page of the tools.
pub(super) fn shows_tools(state: &WindowState) -> bool {
    state.shows(Surface::Settings) && state.parts.settings().section() == SettingsSectionTab::Tools
}

impl HostCore {
    pub(super) fn tool_rules_effect(&mut self, effect: ToolRulesEffect) -> Result<(), HostError> {
        match effect {
            ToolRulesEffect::Changed => self.tool_rules.is_changed = true,
        }
        self.follow_tool_rules();
        Ok(())
    }

    /// Whose rules the window of `state` is to show now.
    fn tool_rules_wanted(&self, state: &WindowState) -> RulesOf {
        let workspace = state.chat.as_ref().map(|chat| chat.workspace.clone());
        // Without a folder there are only those for every place.
        let is_everywhere = state.parts.tool_rules().is_everywhere || workspace.is_none();
        RulesOf { account_epoch: self.fence().account_epoch, workspace, is_everywhere }
    }

    /// The tools with their rules as the page of `state` shows them.
    pub(super) fn tools_view(&self, state: &WindowState) -> ToolsView {
        let part = state.parts.tool_rules();
        let wanted = self.tool_rules_wanted(state);
        let words = I18nCatalog::new(state.summary.locale);
        let read = part.read.as_ref().filter(|read| read.of == wanted);
        let list = match read.and_then(|read| read.found.as_ref()) {
            None => ToolList::Loading,
            Some(Err(why)) => ToolList::Unread(binding::unread(*why)),
            Some(Ok(inventory)) => {
                let asked = part.asked.as_ref().map(|record| record.selector().rule_id());
                let turned = Turned {
                    query: &part.query,
                    folds: &part.folds,
                    asked: asked.as_deref(),
                    saving: &part.saving,
                    failed: &part.failed.iter().map(|(rule, (_, why))| (rule.clone(), *why)).collect(),
                    is_resetting: part.reset == Reset::Running,
                    is_not_reset: part.reset == Reset::Failed,
                };
                ToolList::Ready(binding::rules(inventory, turned, words))
            }
        };
        let project = state.chat.as_ref().filter(|chat| part.project.as_ref() == Some(&chat.workspace));
        ToolsView {
            project: project.map(|chat| folder_name(&chat.directory).to_owned()),
            is_everywhere: wanted.is_everywhere,
            query: part.query.clone(),
            list,
        }
    }

    /// The user opened the page of the tools in `window`.
    pub(super) fn open_tool_rules(&mut self, window: WindowId) {
        if let Some(part) = self.own::<ToolRulesScope>().window(window) {
            part.leave();
        }
        self.follow_tool_rules();
    }

    /// Has every window that shows the tools read them where they are not what it shows any more, and the others
    /// forget what they read: tools come and go with the connectors and the extensions. What a lane cannot take
    /// now is asked for again on the next poll.
    pub(super) fn follow_tool_rules(&mut self) {
        let is_changed = std::mem::take(&mut self.tool_rules.is_changed) | self.cloud.answered().take_tool_rules();
        for window in self.windows.ids() {
            let Some(state) = self.windows.get(&window) else { continue };
            let read = state.parts.tool_rules().of();
            if !shows_tools(state) {
                if read.is_some()
                    && let Some(part) = self.own::<ToolRulesScope>().window(window)
                {
                    part.leave();
                }
            } else if is_changed || read != Some(&self.tool_rules_wanted(state)) {
                let is_taken = self.read_tool_rules(window);
                self.tool_rules.is_changed |= is_changed && !is_taken;
            }
        }
    }

    /// Reads the rules `window` is to show. Whether a lane took that.
    fn read_tool_rules(&mut self, window: WindowId) -> bool {
        let Some(state) = self.windows.get(&window) else { return true };
        let of = self.tool_rules_wanted(state);
        let directory = state.chat.as_ref().map(|chat| chat.directory.clone());
        let engine = self.server.engine().cloned();
        let read_for = of.clone();
        let read = move || -> Settle<ToolRulesScope> {
            let whose = rules_of(read_for.is_everywhere);
            let found = ask(engine.as_ref(), |engine| {
                let found = engine.tool_inventory(directory.as_ref(), whose)?;
                if read_for.is_everywhere || !found.is_of_a_project() {
                    return Ok(found);
                }
                // What a project leaves open is decided by the rules of every place.
                Ok(found.before(engine.tool_inventory(directory.as_ref(), rules_of(true))?))
            });
            Box::new(move |own, standing, _| {
                if standing.is_current()
                    && let Some(part) = own.window(window)
                    && part.of() == Some(&read_for)
                {
                    if let (Ok(inventory), false) = (&found, read_for.is_everywhere) {
                        part.project = read_for.workspace.clone().filter(|_| inventory.is_of_a_project());
                    }
                    part.read = Some(ReadRules { of: read_for, found: Some(found.map(Arc::new)) });
                }
                None
            })
        };
        let lost = of.clone();
        let read = Job::on(LaneName::Engine, read).asked_in(window).within(RULES).the_latest("tool-rules");
        let read = read.lost_untold().if_lost(move |own, standing, _| {
            // Nobody heard anything, and the page says so. What it shows already stays.
            if standing.is_current()
                && let Some(read) = own.window(window).and_then(|part| part.read.as_mut())
                && read.of == lost
                && read.found.is_none()
            {
                read.found = Some(Err(ToolRulesError::NoAnswer));
            }
        });
        let is_taken = self.submit(read).is_ok();
        if is_taken && let Some(part) = self.own::<ToolRulesScope>().window(window) {
            part.turn_to(of);
        }
        is_taken
    }

    /// A press on the tools of `window`, which were drawn for the rules `drawn`.
    pub(super) fn tools_action(
        &mut self,
        window: WindowId,
        action: ToolsAction,
        drawn: Option<&RulesOf>,
    ) -> Result<(), HostError> {
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let is_same = drawn.is_none_or(|drawn| *drawn == self.tool_rules_wanted(state));
        let mut own = self.own::<ToolRulesScope>();
        let part = own.window(window).ok_or(HostError::UnknownWindow)?;
        let change = match action {
            ToolsAction::ShowEverywhere(is_everywhere) => {
                part.is_everywhere = is_everywhere;
                self.follow_tool_rules();
                None
            }
            ToolsAction::ClearSearch => {
                part.query.clear();
                None
            }
            ToolsAction::Reload => {
                if let Some(read) = &mut part.read {
                    read.found = None;
                }
                self.read_tool_rules(window);
                None
            }
            // What the row was about has gone from the page since, with its account or its folder.
            _ if !is_same => None,
            ToolsAction::Fold { rule } => {
                if !part.folds.remove(&rule) {
                    part.folds.insert(rule);
                }
                None
            }
            ToolsAction::Confirm(is_agreed) => part.asked.take().filter(|_| is_agreed).map(RuleChange::Set),
            ToolsAction::LetThroughAgain { rule, digest } => {
                part.asked = None;
                let selector = ToolPolicySelector::of_rule(&rule);
                let again = |selector| ToolPolicyRecord::new(selector, ToolPolicyState::Enabled, digest).ok();
                selector.and_then(again).map(RuleChange::Set)
            }
            ToolsAction::Retry { rule } => part.failed.remove(&rule).map(|(change, _)| change),
            ToolsAction::Choose { rule, digest, choice } => {
                part.asked = None;
                part.choose(&rule, digest, choice)
            }
            ToolsAction::Reset => {
                self.reset_tool_rules(window)?;
                None
            }
        };
        let done = change.map_or(Ok(()), |change| self.change_tool_rule(window, change));
        self.windows.redraw(window);
        done
    }

    /// `window` typed `query` into the search of the tools.
    pub(super) fn type_tool_search(&mut self, window: WindowId, query: String) {
        if let Some(part) = self.own::<ToolRulesScope>().window(window) {
            part.query = query;
        }
    }

    /// Has `change` made for the rules `window` shows.
    fn change_tool_rule(&mut self, window: WindowId, change: RuleChange) -> Result<(), HostError> {
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let directory = state.chat.as_ref().map(|chat| chat.directory.clone());
        let of = self.tool_rules_wanted(state);
        let engine = self.server.engine().cloned();
        let (rule, whose) = (change.id(), rules_of(of.is_everywhere));
        let (id, lost, sent) = (rule.clone(), (rule.clone(), of.clone(), change.clone()), change.clone());
        let work = move || -> Settle<ToolRulesScope> {
            let directory = directory.as_ref();
            let done = ask(engine.as_ref(), |engine| match &sent {
                RuleChange::Set(record) => engine.set_tool_rule(directory, whose, record),
                RuleChange::TakeBack(selector) => engine.remove_tool_rule(directory, whose, selector),
            });
            Box::new(move |own, _, effects| {
                own.change_ended(window, &of, id, sent, done);
                effects.look_again(ToolRulesEffect::Changed);
                None
            })
        };
        // It may have been made: the page reads what counts, and says that it does not know.
        let work = Job::on(LaneName::Engine, work).asked_in(window).within(RULES).lost_untold();
        let work = work.if_lost(move |own, _, effects| {
            let (rule, of, change) = lost;
            own.change_ended(window, &of, rule, change, Err(ToolRulesError::NoAnswer));
            effects.look_again(ToolRulesEffect::Changed);
        });
        self.submit(work)?;
        if let Some(part) = self.own::<ToolRulesScope>().window(window) {
            part.failed.remove(&rule);
            part.saving.insert(rule);
        }
        Ok(())
    }

    /// Has the damaged document of the rules `window` shows put aside, and with it what the user allowed for
    /// good in the same place: nothing is let through any more that was not asked about since.
    fn reset_tool_rules(&mut self, window: WindowId) -> Result<(), HostError> {
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let directory = state.chat.as_ref().map(|chat| chat.directory.clone());
        let is_everywhere = self.tool_rules_wanted(state).is_everywhere;
        let (account, project) = (self.account.signed_in(), self.chat_project(window));
        let (policy, engine) = (self.approvals.policy().clone(), self.server.engine().cloned());
        let projects = EngineProjects::new(engine.clone());
        let work = move || -> Settle<ToolRulesScope> {
            let whose = rules_of(is_everywhere);
            let put_aside = ask(engine.as_ref(), |engine| engine.reset_tool_rules(directory.as_ref(), whose));
            let done = put_aside.and_then(|of| {
                let user = || partition_of(&ApprovalScope::User, account.as_ref()).into_iter().collect();
                let partitions = match project.filter(|_| of != EVERYWHERE) {
                    Some((project_id, workspace, directory)) => {
                        let scope = ApprovalScope::Project { project_id, workspace_key: workspace.as_str().to_owned() };
                        partitions_of(&scope, account.as_ref(), projects.name(&directory))
                    }
                    None => user(),
                };
                let cleared = policy.clear_rules(&partitions);
                if let Some(engine) = engine {
                    engine.folder_taken_back();
                }
                cleared.map_err(|_| ToolRulesError::NotWritten)
            });
            Box::new(move |own, _, effects| {
                own.reset_ended(window, done.is_ok());
                effects.look_again(ToolRulesEffect::Changed);
                effects.look_again(ApprovalsEffect::RulesChanged);
                effects.look_again(ApprovalsEffect::FolderTakenBack);
                None
            })
        };
        let work = Job::on(LaneName::Engine, work).asked_in(window).within(RULES).lost_untold();
        self.submit(work.if_lost(move |own, _, effects| {
            own.reset_ended(window, false);
            effects.look_again(ToolRulesEffect::Changed);
        }))?;
        if let Some(part) = self.own::<ToolRulesScope>().window(window) {
            part.reset = Reset::Running;
        }
        Ok(())
    }
}

impl ToolRulesWindow {
    /// What the user chose in the row about `rule`, which showed the tools as `digest` says. All of a kind or of
    /// a service is let through only after the user was asked.
    fn choose(&mut self, rule: &str, digest: Option<String>, choice: ToolChoice) -> Option<RuleChange> {
        let selector = ToolPolicySelector::of_rule(rule)?;
        let record = self.inventory()?.record_of(&selector);
        let ToolChoice::State(state) = choice else {
            return record.map(|_| RuleChange::TakeBack(selector));
        };
        let state = binding::chosen(state);
        if record.is_some_and(|record| record.state() == state) {
            return None;
        }
        let is_all = !matches!(selector, ToolPolicySelector::Tool { .. });
        let record = ToolPolicyRecord::new(selector, state, digest).ok()?;
        if is_all && state == ToolPolicyState::Enabled {
            self.asked = Some(record);
            return None;
        }
        Some(RuleChange::Set(record))
    }
}

impl Own<'_, ToolRulesScope> {
    /// The change `change` of the rule `rule`, one of the rules `of`, ended as `done` says.
    fn change_ended(
        &mut self,
        window: WindowId,
        of: &RulesOf,
        rule: String,
        change: RuleChange,
        done: Result<(), ToolRulesError>,
    ) {
        let Some(part) = self.window(window).filter(|part| part.of() == Some(of)) else { return };
        part.saving.remove(&rule);
        if let Err(why) = done {
            part.failed.insert(rule, (change, why));
        }
    }

    fn reset_ended(&mut self, window: WindowId, is_done: bool) {
        if let Some(part) = self.window(window).filter(|part| part.reset == Reset::Running) {
            part.reset = if is_done { Reset::Idle } else { Reset::Failed };
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
