//! The tab with the tools of the connectors of an installed package: what a call of each can do, and whether the
//! assistant may use it, chosen for all of a connector or for one (`GroupedToolsTable` of `settings-tools.tsx` in the
//! released client). The rules are those of the settings: the page shows them and hands on what the user chose.

use codepuppy_contracts::entities::RiskClassification;
use codepuppy_ui::Tone;
use codepuppy_ui::components::{
    Button, DataCell, DataColumn, DataTable, InlineNotice, Item, ListKey, RiskTag, SearchField, Select, Skeleton,
    StatusMark, Text, TextSize,
};

use super::*;

/// The field the tools are searched in.
pub const TOOL_SEARCH: &str = "customization/tool-search";
/// The connector whose tools are shown alone.
const CONNECTOR: &str = "customization/tool-connector";
/// The choice about a rule and the buttons beside it. The rules are counted from the top of the page.
const RULE: &str = "customization/tool-rule";
const AGAIN: &str = "customization/tool-again";
const RETRY: &str = "customization/tool-retry";
const CLEAR: &str = "customization.tools.search.clear";
const RELOAD: &str = "customization.tools.reload";
const RESET: &str = "customization.tools.reset";
const CONFIRM: &str = "customization.tools.confirm";
const CANCEL: &str = "customization.tools.cancel";

/// What the user can choose, in the order of the list: at first nothing, and what holds without a choice counts.
const CHOICES: [Option<ToolRule>; 4] = [None, Some(ToolRule::Allowed), Some(ToolRule::Asked), Some(ToolRule::Denied)];

/// What the user chose about a tool, or about all tools of a connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolRuleView {
    /// What it is about, in the words of whoever keeps the rules. It comes back with every choice.
    pub rule: String,
    /// What was there when it was drawn: a choice that lets it through is about exactly this.
    pub digest: Option<String>,
    pub chosen: Option<ToolRule>,
    /// What counts without a choice.
    pub otherwise: ToolRule,
    /// What counts now.
    pub now: ToolRule,
    /// Why nothing can be chosen, or why what the user chose does not count any more.
    pub why: Option<ChoiceLabel>,
    /// Whether nothing the user chooses changes it.
    pub is_locked: bool,
    /// Whether it can be let through.
    pub can_allow: bool,
    /// The user let it through and it has changed since: it can be let through as it is now.
    pub is_changed: bool,
    pub is_saving: bool,
    /// Why the last choice was not saved.
    pub failed: Option<Message>,
    /// It is asked whether all of it is to be let through.
    pub is_asked: bool,
}

/// One tool of a connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolView {
    /// What it is called by.
    pub name: String,
    pub title: String,
    /// What it is for; may be empty.
    pub description: String,
    pub risk: RiskClassification,
    pub rule: ToolRuleView,
}

/// The tools of one connector of the package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorTools {
    /// Its id in the definition of the package.
    pub part: String,
    /// The rule for all of them; `None` while the engine has none of its tools.
    pub rule: Option<ToolRuleView>,
    pub tools: Vec<ToolView>,
}

/// Why nothing can be chosen at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RulesHeld {
    /// The document of the rules is damaged. It can be put aside; the last try may have failed.
    Damaged { is_resetting: bool, failed: Option<Message> },
    /// What an administrator laid down cannot be read.
    ManagedUnread,
}

/// How far the tools are read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ToolList {
    #[default]
    Loading,
    /// They could not be, for this reason.
    Unread(Message),
    Ready {
        held: Option<RulesHeld>,
        connectors: Vec<ConnectorTools>,
    },
}

/// The tools of the package that is shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolsView {
    pub query: String,
    /// The id of the connector whose tools are shown alone.
    pub only: Option<String>,
    pub list: ToolList,
}

/// What a press on the tools asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolsPress {
    ClearSearch,
    /// Shows the tools of this connector alone, or of all.
    Only(Option<String>),
    /// Reads those again that could not be read.
    Again,
    /// The user chose `choice` for `rule`, whose tools were as `digest` says; `None` takes their choice back.
    Choose {
        rule: String,
        digest: Option<String>,
        choice: Option<ToolRule>,
    },
    /// What `rule` is about has changed since the user let it through: it is let through as `digest` says it is now.
    LetThroughAgain {
        rule: String,
        digest: Option<String>,
    },
    /// Sends the choice about `rule` that was not saved once more.
    Retry(String),
    /// Lets everything through that was asked about, or does not.
    Confirm(bool),
    /// Puts the damaged document of the rules aside and begins with none.
    Reset,
}

impl ToolsView {
    fn connectors(&self) -> &[ConnectorTools] {
        match &self.list {
            ToolList::Ready { connectors, .. } => connectors,
            ToolList::Loading | ToolList::Unread(_) => &[],
        }
    }

    const fn held(&self) -> Option<RulesHeld> {
        match self.list {
            ToolList::Ready { held, .. } => held,
            ToolList::Loading | ToolList::Unread(_) => None,
        }
    }

    /// How many tools there are, once that is known.
    pub(crate) fn count(&self) -> Option<usize> {
        let count = || self.connectors().iter().map(|connector| connector.tools.len()).sum();
        matches!(self.list, ToolList::Ready { .. }).then(count)
    }
}

impl ToolRuleView {
    const fn takes_a_choice(&self) -> bool {
        !self.is_locked && !self.is_saving
    }

    const fn can_be_let_through_again(&self) -> bool {
        self.is_changed && self.can_allow && !self.is_saving
    }

    fn key(&self, part: &str) -> String {
        format!("customization/tool-{part}:{}", self.rule)
    }
}

/// A connector the page shows, with the tools the search leaves of it.
struct Group<'a> {
    /// Where the connector stands among the parts of the package.
    at: usize,
    part: &'a PartView,
    rule: Option<&'a ToolRuleView>,
    tools: Vec<&'a ToolView>,
    count: usize,
}

impl<'a> Group<'a> {
    /// Its rules from the top.
    fn rules(&self) -> impl Iterator<Item = &'a ToolRuleView> {
        self.rule.into_iter().chain(self.tools.iter().map(|tool| &tool.rule))
    }
}

/// What the page shows of `view`. A search that finds a connector finds all its tools.
fn groups<'a>(say: &I18nCatalog, package: &'a InstalledPackage, view: &'a ToolsView) -> Vec<Group<'a>> {
    let (needle, connectors) = (view.query.trim().to_lowercase(), view.connectors());
    let has = |text: &str| text.to_lowercase().contains(&needle);
    // One the package lost with an update is not chosen any more.
    let only = view.only.as_ref().filter(|only| connectors.iter().any(|own| own.part == **only));
    let group = |own: &'a ConnectorTools| {
        let (at, part) = package.about.parts.iter().enumerate().find(|(_, part)| part.id == own.part)?;
        let is_found = has(&list::said(say, &part.title));
        let is_it = |tool: &&ToolView| {
            is_found || [&tool.title, &tool.name, &tool.description].into_iter().any(|text| has(text))
        };
        let tools: Vec<_> = own.tools.iter().filter(is_it).collect();
        let (rule, count) = (own.rule.as_ref(), own.tools.len());
        (is_found || !tools.is_empty()).then_some(Group { at, part, rule, tools, count })
    };
    connectors.iter().filter(|own| only.is_none_or(|only| *only == own.part)).filter_map(group).collect()
}

const fn word(rule: ToolRule) -> Message {
    match rule {
        ToolRule::Allowed => Message::CustomizationToolAlways,
        ToolRule::Asked => Message::CustomizationAsked,
        ToolRule::Denied => Message::SettingsToolsStateDisabled,
    }
}

/// The choice about `rule`, the `at`th on the page, which is read as `label`; without one it is `unchosen`.
fn choice(rule: &ToolRuleView, at: usize, label: String, unchosen: Message, is_held: bool) -> Vec<Node> {
    let items = CHOICES.map(|choice| match choice {
        None => Item::new(unchosen),
        Some(rule_of) => Item::new(word(rule_of)).enabled(rule.can_allow || rule_of != ToolRule::Allowed),
    });
    let chosen = CHOICES.iter().position(|choice| *choice == rule.chosen);
    let select = Select::new(ListKey::from((RULE, at)), label, items, chosen).sm().label_hidden().width(128);
    let select = select.enabled(!is_held && rule.takes_a_choice());
    let select = select.blocked(rule.is_locked.then_some(Message::SettingsToolsLocked));
    // Where the choice of the user does not count, what does is shown.
    let does_not_count = rule.is_locked || rule.is_changed;
    let select = if does_not_count { select.display(word(rule.now)) } else { select };
    let again = rule.is_changed.then(|| {
        let again = Button::new(rule.key("again"), Message::SettingsToolsReenable).xs().press((AGAIN, at));
        again.enabled(!is_held && rule.can_be_let_through_again()).into()
    });
    again.into_iter().chain([select.into()]).collect()
}

/// What is asked about `rule`, the `at`th on the page, or went wrong with it. It is about what is called `name`.
fn notices(rule: &ToolRuleView, at: usize, name: String) -> Vec<Node> {
    let asked = rule.is_asked.then(|| {
        let actions = nodes![
            Button::primary("customization/tool-confirm", Message::SettingsToolsConfirm).sm().press(CONFIRM),
            Button::ghost("customization/tool-cancel", Message::CommonCancel).sm().press(CANCEL),
        ];
        let words = Message::SettingsToolsConfirmServiceDetail;
        let asked = InlineNotice::new("customization/tool-asked", Tone::Warning, words);
        asked.title(Message::SettingsToolsConfirmService).actions(actions).into()
    });
    let failed = rule.failed.map(|why| {
        let retry = Button::new(rule.key("retry"), Message::CommonRetry).sm().press((RETRY, at));
        InlineNotice::new(rule.key("failed"), Tone::Danger, why).title(name).actions(nodes![retry]).into()
    });
    asked.into_iter().chain(failed).collect()
}

/// Why nothing can be chosen, over the tools.
fn held(held: RulesHeld) -> Node {
    let RulesHeld::Damaged { is_resetting, failed } = held else {
        let words = Message::SettingsToolsManagedUnreadDetail;
        let notice = InlineNotice::new("customization/tools-managed-unread", Tone::Warning, words);
        return notice.title(Message::SettingsToolsManagedUnread).into();
    };
    let reset = Button::primary("customization/tools-reset", Message::SettingsToolsReset).sm();
    let note = Text::new("customization/tools-reset-note", Message::SettingsToolsResetNote);
    let mut under = nodes![note.size(TextSize::Caption).muted()];
    let failed = failed.map(|why| Text::new("customization/tools-reset-failed", why).size(TextSize::Caption).into());
    under.extend(failed);
    let notice = InlineNotice::new("customization/tools-damaged", Tone::Danger, Message::SettingsToolsDamagedDetail);
    let notice = notice.title(Message::SettingsToolsDamaged).children(under);
    notice.actions(nodes![reset.press(RESET).busy(is_resetting)]).into()
}

/// The cell of what is called `name`, with `beside` it and the lines under it that there are.
fn named(rule: &ToolRuleView, name: ChoiceLabel, beside: Option<Text>, under: [Option<ChoiceLabel>; 2]) -> DataCell {
    let name = Text::new(rule.key("title"), name).medium().into();
    let head = std::iter::once(name).chain(beside.map(Node::from)).collect();
    let line = |(at, words): (usize, Option<ChoiceLabel>)| {
        let words = Text::new(rule.key(&format!("line{at}")), words?);
        Some(words.size(TextSize::Small).secondary().into())
    };
    let mut lines = nodes![Stack::row(rule.key("head")).gap(8).children(head)];
    lines.extend(under.into_iter().enumerate().filter_map(line));
    DataCell::nodes(nodes![Stack::column(rule.key("row")).gap(2).children(lines)])
}

/// The cells of `tool`, whose rule is the `at`th on the page.
fn tool_row(tool: &ToolView, at: usize, is_held: bool) -> [DataCell; 3] {
    let rule = &tool.rule;
    let name = (tool.name != tool.title)
        .then(|| Text::new(rule.key("name"), tool.name.clone()).size(TextSize::Caption).muted().code());
    let description = (!tool.description.is_empty()).then(|| tool.description.clone().into());
    let risk = match tool.risk {
        RiskClassification::Low => Message::CustomizationToolReads,
        RiskClassification::Mid => Message::CustomizationToolChanges,
        RiskClassification::High => Message::CustomizationToolDestroys,
    };
    let unchosen = Message::CustomizationToolFollows;
    [
        named(rule, tool.title.clone().into(), name, [description, rule.why.clone()]),
        DataCell::nodes(nodes![RiskTag::new(rule.key("risk"), tool.risk).label(risk)]),
        DataCell::nodes(choice(rule, at, tool.title.clone(), unchosen, is_held)),
    ]
}

/// The cells of the connector `group`, whose rule is the `row`th on the page. It is a part of `package`, the `at`th
/// that is installed.
fn group_row(
    say: &I18nCatalog,
    (package, at): (&InstalledPackage, usize),
    group: &Group<'_>,
    row: usize,
    is_held: bool,
) -> [DataCell; 3] {
    let title = &group.part.title;
    let Some(rule) = group.rule else {
        // How it is, and what gets it going.
        let (word, status) = detail::standing(package, group.part);
        let word = StatusMark::new(format!("{}:status", part_key(&package.item, &group.part.id)), status).label(word);
        let way_on = detail::way_on(say, package, at, group.at, group.part);
        let permission = nodes![word].into_iter().chain(way_on).collect();
        return [title.clone().into(), DataCell::default(), DataCell::nodes(permission)];
    };
    let label = say.filled(Message::SettingsToolsServiceLabel, &list::said(say, title));
    let unchosen = match rule.otherwise {
        ToolRule::Allowed => Message::CustomizationToolsAllowed,
        ToolRule::Asked => Message::CustomizationToolsAsked,
        ToolRule::Denied => Message::CustomizationToolsDenied,
    };
    let quiet = |part: &str, words: ChoiceLabel| Text::new(rule.key(part), words).size(TextSize::Small).muted();
    let count = quiet("count", group.count.to_string().into()).digits();
    let whole = nodes![quiet("whole", Message::CustomizationToolsWhole.into())];
    let permission = whole.into_iter().chain(choice(rule, row, label, unchosen, is_held)).collect();
    [
        named(rule, title.clone(), Some(count), [rule.why.clone(), None]),
        DataCell::default(),
        DataCell::nodes(permission),
    ]
}

/// What stands under the tab of `package`, the `at`th that is installed.
pub(crate) fn panel(props: &ViewProps, at: usize, package: &InstalledPackage, view: &ToolsView) -> Vec<Node> {
    let say = props.catalog_of();
    match &view.list {
        ToolList::Loading => return nodes![Skeleton::new("customization/tools-reading").lines(4)],
        ToolList::Unread(why) => {
            let again = Button::new("customization/tools-again", Message::CommonRetry).sm().press(RELOAD);
            let words = Message::SettingsToolsUnreadDetail;
            let unread = InlineNotice::new("customization/tools-unread", Tone::Danger, words);
            return nodes![unread.title(*why).actions(nodes![again])];
        }
        ToolList::Ready { .. } => {}
    }
    let (groups, is_held) = (groups(&say, package, view), view.held().is_some());
    let mut children: Vec<Node> = view.held().map(held).into_iter().collect();
    let search = SearchField::new(TOOL_SEARCH, Message::SettingsToolsSearch, view.query.clone());
    let mut title = nodes![search.placeholder(Message::SettingsToolsSearch).clear(CLEAR).width(200)];
    title.extend(filter(package, view));
    let columns = [
        DataColumn::new(Message::CustomizationTool),
        DataColumn::new(Message::CustomizationToolRisk).wide(108),
        DataColumn::new(Message::CustomizationPermission).end().wide(152),
    ];
    let mut table = DataTable::new("customization/tools", Message::CustomizationTools, columns).dense().title(title);
    // The rules are counted from the top, those of a connector and of each of its tools.
    let mut row = 0;
    for group in &groups {
        table = table.group(group_row(&say, (package, at), group, row, is_held));
        if let Some(rule) = group.rule {
            children.extend(notices(rule, row, list::said(&say, &group.part.title)));
            row += 1;
        }
        for tool in &group.tools {
            table = table.row(tool_row(tool, row, is_held));
            children.extend(notices(&tool.rule, row, tool.title.clone()));
            row += 1;
        }
    }
    let found: usize = groups.iter().map(|group| group.tools.len()).sum();
    let all = view.count().unwrap_or_default();
    let count = say.filled(Message::CustomizationToolsFound, &found.to_string()).replacen("{}", &all.to_string(), 1);
    children.push(table.footer(count).into());
    if groups.is_empty() && !view.query.trim().is_empty() {
        let none = say.filled(Message::SettingsToolsNoMatch, view.query.trim());
        children.push(Text::new("customization/tools-none", none).muted().into());
    }
    children
}

/// What can be shown alone: every connector of a package with more than one.
fn filter(package: &InstalledPackage, view: &ToolsView) -> Option<Node> {
    let connectors = view.connectors();
    if connectors.len() < 2 {
        return None;
    }
    let title = |own: &ConnectorTools| {
        let part = package.about.parts.iter().find(|part| part.id == own.part);
        part.map_or_else(|| own.part.clone().into(), |part| part.title.clone())
    };
    let items = [Item::new(Message::CustomizationToolsOfAll)].into_iter();
    let items = items.chain(connectors.iter().map(|own| Item::new(title(own))));
    let chosen = view.only.as_ref().and_then(|only| connectors.iter().position(|own| own.part == *only));
    let chosen = chosen.map_or(0, |at| at + 1);
    let select = Select::new(ListKey::from((CONNECTOR, 0)), Message::CustomizationToolsOf, items, chosen);
    Some(select.sm().label_hidden().into())
}

/// What a press on what stands there asks for, when it is there and can be pressed.
pub(crate) fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let (view, (_, package)) = (props.tools.as_ref()?, props.package()?);
    let say = props.catalog_of();
    let rules = || groups(&say, package, view).into_iter().flat_map(|group| group.rules().collect::<Vec<_>>());
    let is_held = view.held().is_some();
    let press = match intent {
        UiIntent::Command(CLEAR) => ToolsPress::ClearSearch,
        UiIntent::Command(RELOAD) => matches!(view.list, ToolList::Unread(_)).then_some(ToolsPress::Again)?,
        UiIntent::Command(RESET) => {
            let can_be_reset = matches!(view.held(), Some(RulesHeld::Damaged { is_resetting: false, .. }));
            can_be_reset.then_some(ToolsPress::Reset)?
        }
        UiIntent::Command(id @ (CONFIRM | CANCEL)) => {
            rules().any(|rule| rule.is_asked).then_some(ToolsPress::Confirm(id == CONFIRM))?
        }
        UiIntent::Choose { listbox: CONNECTOR, index: 0 } => ToolsPress::Only(None),
        UiIntent::Choose { listbox: CONNECTOR, index } => {
            ToolsPress::Only(Some(view.connectors().get(index - 1)?.part.clone()))
        }
        UiIntent::Choose { listbox: RULE, index } => {
            let choice = CHOICES[index % CHOICES.len()];
            let rule = rules().nth(index / CHOICES.len()).filter(|rule| !is_held && rule.takes_a_choice())?;
            let can_be = rule.can_allow || choice != Some(ToolRule::Allowed);
            let (rule, digest) = (rule.rule.clone(), rule.digest.clone());
            can_be.then_some(ToolsPress::Choose { rule, digest, choice })?
        }
        UiIntent::Choose { listbox: AGAIN, index } => {
            let rule = rules().nth(index).filter(|rule| !is_held && rule.can_be_let_through_again())?;
            ToolsPress::LetThroughAgain { rule: rule.rule.clone(), digest: rule.digest.clone() }
        }
        UiIntent::Choose { listbox: RETRY, index } => {
            ToolsPress::Retry(rules().nth(index).filter(|rule| rule.failed.is_some())?.rule.clone())
        }
        _ => return None,
    };
    Some(FeatureAction::Tools { of: package.item.clone(), press })
}
