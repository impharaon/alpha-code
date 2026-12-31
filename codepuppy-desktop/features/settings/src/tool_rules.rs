//! The rules of the tools: every tool the engine has, and whether the assistant may use it.
//!
//! The page shows what the engine said and hands on what the user chose; it judges nothing. A control shows
//! what counts now. In its list the user's own choice is ticked, or that there is none and it goes by what is
//! above it. The rows and their order are those of `settings-tools.tsx` of the released client.

use codepuppy_ui::components::{
    Badge, Button, CollapsibleGroup, IconButton, InlineNotice, Item, ListKey, SaveStatus, SearchField, Segmented,
    Select, SettingGroup, SettingRow, Skeleton, Stack, Text, TextSize,
};
use codepuppy_ui::{ChoiceLabel, IconName, Message, Node, Tone, UiIntent, nodes};

/// The field the tools are searched in.
pub const TOOL_SEARCH: &str = "settings/tool-search";
/// Whose rules are shown: those of every place, or of the project.
const SCOPE: &str = "settings/tool-scope";
/// The choice in a row, `(list, row)`.
const RULE: &str = "settings/tool-rule";
const RETRY: &str = "settings/tool-retry";
const REENABLE: &str = "settings/tool-reenable";
const FOLD: &str = "settings/tool-fold";
const CLEAR_SEARCH: &str = "settings.tools.search.clear";
const RELOAD: &str = "settings.tools.reload";
const RESET: &str = "settings.tools.reset";
const CONFIRM: &str = "settings.tools.confirm";
const CANCEL: &str = "settings.tools.cancel";

/// Whether the assistant may use a tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolState {
    Enabled,
    Ask,
    Disabled,
}

impl ToolState {
    const fn message(self) -> Message {
        match self {
            Self::Enabled => Message::SettingsToolsStateEnabled,
            Self::Ask => Message::SettingsToolsStateAsk,
            Self::Disabled => Message::SettingsToolsStateDisabled,
        }
    }
}

/// What the user can choose for a tool, a service or a kind of tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolChoice {
    State(ToolState),
    /// No choice of its own: what is above it counts.
    Inherit,
}

impl ToolChoice {
    /// In the order of the list.
    const ALL: [ToolChoice; 4] = [
        ToolChoice::State(ToolState::Enabled),
        ToolChoice::State(ToolState::Ask),
        ToolChoice::State(ToolState::Disabled),
        ToolChoice::Inherit,
    ];
}

/// One row with its rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleRow {
    /// What the rule is about, in the words of whoever keeps the rules. It comes back with every choice.
    pub rule: String,
    /// What was there when the row was drawn, as the engine tells one version of it from the next. A choice that
    /// lets something through is about exactly this.
    pub digest: Option<String>,
    pub title: ChoiceLabel,
    /// The name of the control where that is read.
    pub label: ChoiceLabel,
    pub icon: Option<IconName>,
    pub badges: Vec<(ChoiceLabel, Tone)>,
    /// Why nothing can be chosen, why the choice of the user does not count any more, or in which tiers what stands on the
    /// control does not.
    pub why: Option<ChoiceLabel>,
    /// Whether nothing the user chooses changes it.
    pub is_locked: bool,
    /// Whether it can be let through.
    pub can_enable: bool,
    /// The user let it through and it has changed since: it can be let through again as it is now.
    pub is_changed: bool,
    /// What counts now.
    pub shown: ToolState,
    /// What the user chose.
    pub chosen: ToolChoice,
    /// What it would go by without a choice of its own.
    pub inherited: ChoiceLabel,
    pub saving: SaveStatus,
    /// Why the last choice was not saved.
    pub failed: Option<Message>,
    /// What is asked before all of it is let through.
    pub confirm: Option<[Message; 2]>,
}

/// The tools of one server, plugin or package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceRules {
    pub row: RuleRow,
    pub is_open: bool,
    /// What the button before it does, with the name of the service.
    pub fold: ChoiceLabel,
    pub tools: Vec<RuleRow>,
    /// What a developer wants to know of its tools, a line for each.
    pub details: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupRules {
    /// The tools of the application itself.
    Tools {
        tools: Vec<RuleRow>,
        details: Vec<String>,
    },
    Services(Vec<ServiceRules>),
}

/// The tools of one kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleGroup {
    pub kind: Message,
    pub is_billed: bool,
    pub is_verified: bool,
    pub count: usize,
    /// The rule of the whole kind.
    pub row: RuleRow,
    pub rules: GroupRules,
}

/// Why nothing can be chosen on the whole page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RulesHeld {
    /// The document of the rules is damaged. It can be put aside; the last try may have failed.
    Damaged { is_resetting: bool, failed: Option<Message> },
    /// What an administrator laid down cannot be read.
    ManagedUnread,
}

/// Every tool with its rule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolRules {
    pub held: Option<RulesHeld>,
    pub groups: Vec<RuleGroup>,
    /// Says that the search found nothing.
    pub no_match: Option<String>,
    /// How many tools came under a name nobody can check, and which.
    pub unknown: Option<(String, Vec<String>)>,
}

impl ToolRules {
    /// The rows with a rule as they stand on the page, from the top: a press names its row by its number.
    fn rows(&self) -> impl Iterator<Item = &RuleRow> {
        self.groups.iter().flat_map(|group| {
            let (tools, services): (&[RuleRow], &[ServiceRules]) = match &group.rules {
                GroupRules::Tools { tools, .. } => (tools, &[]),
                GroupRules::Services(services) => (&[], services),
            };
            let services = services.iter().flat_map(|service| {
                std::iter::once(&service.row).chain(service.tools.iter().filter(|_| service.is_open))
            });
            std::iter::once(&group.row).chain(tools).chain(services)
        })
    }
}

/// How far the tools are read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ToolList {
    #[default]
    Loading,
    /// They could not be, for this reason.
    Unread(Message),
    Ready(ToolRules),
}

/// The tools as a window shows them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolsView {
    /// The project that has rules of its own beside those for every place.
    pub project: Option<String>,
    /// Whether those for every place are shown.
    pub is_everywhere: bool,
    pub query: String,
    pub list: ToolList,
}

/// What a press on the rules of the tools asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolsAction {
    /// Show the rules for every place, or those of the project.
    ShowEverywhere(bool),
    ClearSearch,
    /// Read the tools again.
    Reload,
    /// The user chose `choice` in the row about `rule`, whose tools were as `digest` says.
    Choose {
        rule: String,
        digest: Option<String>,
        choice: ToolChoice,
    },
    /// The tools of `rule` have changed since the user let them through: they are let through as `digest` says
    /// they are now.
    LetThroughAgain {
        rule: String,
        digest: Option<String>,
    },
    /// Send the choice about `rule` that was not saved once more.
    Retry {
        rule: String,
    },
    /// Fold the tools of the service `rule` away, or show them.
    Fold {
        rule: String,
    },
    /// Let everything through that was asked about, or do not.
    Confirm(bool),
    /// Put the damaged document aside and begin with none.
    Reset,
}

/// The control of `row`, the `at`th on the page.
fn rule(row: &RuleRow, at: usize, is_held: bool) -> Select {
    let items = ToolChoice::ALL.map(|choice| match choice {
        ToolChoice::State(ToolState::Enabled) => Item::new(ToolState::Enabled.message()).enabled(row.can_enable),
        ToolChoice::State(state) => Item::new(state.message()),
        ToolChoice::Inherit => Item::new(row.inherited.clone()),
    });
    let chosen = ToolChoice::ALL.iter().position(|choice| *choice == row.chosen);
    Select::new(ListKey::from((RULE, at)), row.label.clone(), items, chosen)
        .sm()
        .label_hidden()
        .display(row.shown.message())
        .enabled(!is_held && row.takes_a_choice())
        .blocked(row.is_locked.then_some(Message::SettingsToolsLocked))
}

impl RuleRow {
    fn takes_a_choice(&self) -> bool {
        !self.is_locked && self.saving != SaveStatus::Saving
    }

    /// Whether its button that lets it through again can be pressed.
    fn can_be_let_through_again(&self) -> bool {
        self.is_changed && self.can_enable && self.saving != SaveStatus::Saving
    }

    fn key(&self, part: &str) -> String {
        format!("settings/tool-{part}:{}", self.rule)
    }
}

/// `row` without what only some rows have.
fn drawn(row: &RuleRow, at: usize, is_held: bool) -> SettingRow {
    let badge = |(at, (words, tone)): (usize, &(ChoiceLabel, Tone))| {
        Node::from(Badge::new(row.key(&format!("badge{at}")), words.clone()).tone(*tone))
    };
    let mut control = Vec::new();
    if row.is_changed {
        let again = Button::new(row.key("reenable"), Message::SettingsToolsReenable).sm();
        let press = UiIntent::Choose { listbox: REENABLE, index: at };
        control.push(again.press(press).enabled(!is_held && row.can_be_let_through_again()).into());
    }
    control.push(rule(row, at, is_held).into());
    let shown = SettingRow::new(row.key("row"), row.title.clone())
        .compact()
        .badge(row.badges.iter().enumerate().map(badge).collect())
        .description(row.why.clone())
        .status(row.saving)
        .error(row.failed)
        .retry(UiIntent::Choose { listbox: RETRY, index: at })
        .control(control);
    match row.icon {
        Some(icon) => shown.icon(icon),
        None => shown,
    }
}

/// What is asked under `row` before all of it is let through.
fn confirm(row: &RuleRow) -> Option<Node> {
    let [title, detail] = row.confirm?;
    let actions = nodes![
        Button::primary("settings/tool-confirm", Message::SettingsToolsConfirm).sm().press(CONFIRM),
        Button::ghost("settings/tool-cancel", Message::CommonCancel).sm().press(CANCEL),
    ];
    let asked = InlineNotice::new("settings/tool-asked", Tone::Warning, detail).title(title).actions(actions);
    Some(Stack::column("settings/tool-asked-row").padding([8, 12, 8, 12]).child(asked).into())
}

/// `lines` for a developer, folded away under `key`.
fn details(key: String, lines: &[String]) -> Node {
    let line = |(at, line): (usize, &String)| {
        Text::new(format!("{key}:{at}"), line.clone()).size(TextSize::Caption).muted().code().into()
    };
    let children = lines.iter().enumerate().map(line).collect();
    CollapsibleGroup::new(key, Message::SettingsToolsDetails).children(children).into()
}

/// The card of `group`. `at` counts the rows with a rule.
fn card(group: &RuleGroup, at: &mut usize, is_held: bool) -> Node {
    let mut next = || {
        let row = *at;
        *at += 1;
        row
    };
    let of = &group.row.rule;
    let mut rows: Vec<Node> = vec![drawn(&group.row, next(), is_held).into()];
    rows.extend(confirm(&group.row));
    match &group.rules {
        GroupRules::Tools { tools, details: lines } => {
            rows.extend(tools.iter().map(|tool| Node::from(drawn(tool, next(), is_held))));
            rows.push(details(group.row.key("details"), lines));
        }
        GroupRules::Services(services) => {
            for service in services {
                let at = next();
                let icon = if service.is_open { IconName::ChevronDown } else { IconName::ChevronRight };
                let fold = IconButton::new(service.row.key("fold"), icon, service.fold.clone()).sm();
                let fold = fold.press(UiIntent::Choose { listbox: FOLD, index: at });
                rows.push(drawn(&service.row, at, is_held).lead(nodes![fold]).into());
                rows.extend(confirm(&service.row));
                if service.is_open {
                    rows.extend(service.tools.iter().map(|tool| drawn(tool, next(), is_held).nested().into()));
                    rows.push(details(service.row.key("details"), &service.details));
                }
            }
        }
    }
    let mut actions = Vec::new();
    if group.is_billed {
        actions.push(Badge::new(format!("settings/tools-billed:{of}"), Message::SettingsToolsBilledPerCall).into());
    }
    if group.is_verified {
        let verified = Badge::new(format!("settings/tools-verified:{of}"), Message::SettingsToolsVerified);
        actions.push(verified.tone(Tone::Info).into());
    }
    let count = Text::new(format!("settings/tools-count:{of}"), group.count.to_string());
    actions.push(count.size(TextSize::Small).muted().digits().into());
    SettingGroup::new(format!("settings/tools:{of}"), group.kind).actions(actions).children(rows).into()
}

/// Why nothing can be chosen, over the tools.
fn held(held: RulesHeld) -> Vec<Node> {
    let RulesHeld::Damaged { is_resetting, failed } = held else {
        let words = Message::SettingsToolsManagedUnreadDetail;
        let notice = InlineNotice::new("settings/tools-managed-unread", Tone::Warning, words);
        return nodes![notice.title(Message::SettingsToolsManagedUnread)];
    };
    let reset = Button::primary("settings/tools-reset", Message::SettingsToolsReset).sm();
    let note = Text::new("settings/tools-reset-note", Message::SettingsToolsResetNote).size(TextSize::Caption).muted();
    let mut under = Stack::row("settings/tools-reset-row").padding([8, 0, 0, 0]);
    under = under.child(reset.press(RESET).busy(is_resetting)).child(note);
    let mut children = nodes![under];
    if let Some(why) = failed {
        let retry = Button::new("settings/tools-reset-retry", Message::CommonRetry).sm().press(RESET);
        let failed = InlineNotice::new("settings/tools-reset-failed", Tone::Danger, why).actions(nodes![retry]);
        children.push(failed.into());
    }
    let notice = InlineNotice::new("settings/tools-damaged", Tone::Danger, Message::SettingsToolsDamagedDetail);
    nodes![notice.title(Message::SettingsToolsDamaged).children(children)]
}

/// The tools of the page `view`.
pub(crate) fn cards(view: &ToolsView) -> Vec<Node> {
    let rules = match &view.list {
        ToolList::Loading => {
            let reading = SettingGroup::new("settings/tools-reading", Message::SettingsToolsClassBuiltin).padded();
            return nodes![reading.children(nodes![Skeleton::new("settings/tools-lines").lines(4)])];
        }
        ToolList::Unread(why) => {
            let retry = Button::new("settings/tools-reload", Message::CommonRetry).sm().press(RELOAD);
            let notice = InlineNotice::new("settings/tools-unread", Tone::Danger, Message::SettingsToolsUnreadDetail);
            return nodes![notice.title(*why).actions(nodes![retry])];
        }
        ToolList::Ready(rules) => rules,
    };
    let mut parts = rules.held.map(held).unwrap_or_default();
    let mut at = 0;
    parts.extend(rules.groups.iter().map(|group| card(group, &mut at, rules.held.is_some())));
    parts.extend(rules.no_match.clone().map(|none| Text::new("settings/tools-none", none).muted().into()));
    if let Some((words, lines)) = &rules.unknown {
        let notice = InlineNotice::new("settings/tools-unknown", Tone::Neutral, words.clone());
        parts.push(notice.children(nodes![details("settings/tools-unknown-details".to_owned(), lines)]).into());
    }
    parts
}

/// Whose rules are shown, and the search.
pub(crate) fn head(view: &ToolsView) -> Vec<Node> {
    let search = SearchField::new(TOOL_SEARCH, Message::SettingsToolsSearch, view.query.clone())
        .placeholder(Message::SettingsToolsSearchPlaceholder)
        .clear(CLEAR_SEARCH);
    let scope = view.project.as_ref().map(|project| {
        let items = [Item::new(Message::SettingsScopeEverywhere), Item::new(project.clone())];
        let shown = usize::from(!view.is_everywhere);
        Segmented::new(SCOPE, Message::SettingsScopeLabel, items, shown).sm().into()
    });
    let search = Stack::column("settings/tool-search-place").width(180).child(search);
    scope.into_iter().chain([search.into()]).collect()
}

/// What a press on the button with the command `id` asks for, when it is on the page and can be pressed.
pub(crate) fn command(view: &ToolsView, id: &str) -> Option<ToolsAction> {
    let rules = match &view.list {
        ToolList::Ready(rules) => Some(rules),
        ToolList::Loading | ToolList::Unread(_) => None,
    };
    match id {
        CLEAR_SEARCH => Some(ToolsAction::ClearSearch),
        RELOAD => matches!(view.list, ToolList::Unread(_)).then_some(ToolsAction::Reload),
        RESET => {
            matches!(rules?.held, Some(RulesHeld::Damaged { is_resetting: false, .. })).then_some(ToolsAction::Reset)
        }
        CONFIRM | CANCEL => {
            let is_asked = rules?.rows().any(|row| row.confirm.is_some());
            is_asked.then_some(ToolsAction::Confirm(id == CONFIRM))
        }
        _ => None,
    }
}

/// What the choice at `index` of `list` asks for, when it is on the page and can be chosen.
pub(crate) fn choose(view: &ToolsView, list: &str, index: usize) -> Option<ToolsAction> {
    if list == SCOPE {
        return (view.project.is_some() && index < 2).then_some(ToolsAction::ShowEverywhere(index == 0));
    }
    let ToolList::Ready(rules) = &view.list else { return None };
    let row = |at: usize| rules.rows().nth(at);
    let is_held = rules.held.is_some();
    match list {
        RULE => {
            let choice = ToolChoice::ALL[index % ToolChoice::ALL.len()];
            let row = row(index / ToolChoice::ALL.len()).filter(|row| !is_held && row.takes_a_choice())?;
            let can_be = row.can_enable || choice != ToolChoice::State(ToolState::Enabled);
            can_be.then(|| ToolsAction::Choose { rule: row.rule.clone(), digest: row.digest.clone(), choice })
        }
        REENABLE => {
            let row = row(index).filter(|row| !is_held && row.can_be_let_through_again())?;
            Some(ToolsAction::LetThroughAgain { rule: row.rule.clone(), digest: row.digest.clone() })
        }
        RETRY => {
            let row = row(index).filter(|row| row.saving == SaveStatus::Error)?;
            Some(ToolsAction::Retry { rule: row.rule.clone() })
        }
        FOLD => row(index).map(|row| ToolsAction::Fold { rule: row.rule.clone() }),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests;
