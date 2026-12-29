//! The page of an installed package, of one skill or agent in it, and of a package of the catalog.

use codepuppy_contracts::entities::PackageId;
use codepuppy_ui::components::{
    Badge, Breadcrumb, Button, CatalogCard, DataCell, DataColumn, DataTable, DirectoryRow, Divider, EmptyState,
    EntityDetailHeader, Glyph, IconButton, InlineNotice, Item, KeyValueList, LogoSize, Markdown, Menu, MenuItem,
    SettingGroup, SettingRow, Status, StatusMark, Switch, Tabs, Text, TextSize,
};
use codepuppy_ui::{IconName, Tone};

use super::*;

const KEY: &str = "customization/detail";

/// A quiet word under the name of what the page is about.
fn meta(part: &str, words: impl Into<ChoiceLabel>) -> Text {
    Text::new(format!("{KEY}-{part}"), words).size(TextSize::Caption).muted()
}

/// What there is to say about a part, when it says anything.
fn told(words: &ChoiceLabel) -> Option<ChoiceLabel> {
    let is_empty = matches!(words, ChoiceLabel::Text(text) if text.is_empty());
    (!is_empty).then(|| words.clone())
}

/// The line that says what the page is about, when there is one, over a line of facts.
fn summary(description: &ChoiceLabel, facts: Vec<Node>) -> Vec<Node> {
    let words = |words| Text::new("customization/detail-description", words).size(TextSize::Small).secondary().into();
    let mut lines: Vec<Node> = told(description).map(words).into_iter().collect();
    lines.push(Stack::row("customization/detail-facts").gap(12).children(facts).into());
    nodes![Stack::column("customization/detail-summary").gap(4).max_width(600).children(lines)]
}

/// How it is with the document runtime of the app, which the package `about` needs.
fn documents(about: &AboutPackage) -> Option<Message> {
    let is_there = about.has_documents?;
    Some(if is_there { Message::CustomizationDocuments } else { Message::CustomizationDocumentsMissing })
}

/// What helps where that is not there.
fn no_documents(about: &AboutPackage) -> Option<Node> {
    let helps = Message::CustomizationDocumentsRepair;
    let is_missing = about.has_documents == Some(false);
    is_missing.then(|| InlineNotice::new("customization/detail-no-documents", Tone::Warning, helps).into())
}

const fn applies(package: &InstalledPackage) -> Message {
    if package.is_of_project() { Message::CustomizationForThis } else { Message::CustomizationForAll }
}

fn support(support: Support) -> Message {
    match support {
        Support::FirstParty => Message::CustomizationFirstParty,
        Support::Curated => Message::CustomizationCurated,
        Support::Community => Message::CustomizationCommunity,
    }
}

/// The tabs `labels` with what the chosen one of them shows.
fn tabs(name: &str, labels: Vec<(Message, Option<usize>, Vec<Node>)>, chosen: usize) -> Vec<Node> {
    let chosen = chosen.min(labels.len().saturating_sub(1));
    let items = labels.iter().map(|(label, count, _)| {
        let item = Item::new(*label);
        if let Some(count) = count { item.count(*count) } else { item }
    });
    let mut children = nodes![Tabs::new(TABS_KEY, name.to_owned(), items, chosen)];
    children.extend(labels.into_iter().nth(chosen).map(|(_, _, panel)| panel).unwrap_or_default());
    children
}

/// How `part`, which is a connector or another part without a page of its own, does in a word.
pub(crate) fn standing(package: &InstalledPackage, part: &PartView) -> (Message, Status) {
    if part.is_on && package.status.switched_on() {
        part.connector.map_or(package.status, |connector| connector.status).word()
    } else {
        (Message::CustomizationWordOff, Status::Idle)
    }
}

/// What gets the connector `part` going, or tests it: the `index`th part of the package, which is the `at`th. Whoever is
/// signed in to it has the menu of their account there. One that is off has its switch.
pub(crate) fn way_on(
    say: &I18nCatalog,
    package: &InstalledPackage,
    at: usize,
    index: usize,
    part: &PartView,
) -> Option<Node> {
    let connector = part.connector.filter(|_| part.is_on && package.status.switched_on())?;
    let part_at = part_index(at, index);
    let row = part_key(&package.item, &part.id);
    if connector.is_signed_in && connector.needs.is_none() {
        return Some(account::menu(say, &row, &list::said(say, &part.title), part_at, package.is_busy));
    }
    let (name, words, press) = match connector.needs {
        Some(ConnectorNeed::Key) if package.has_options => {
            ("fill", Message::CustomizationFillKey, (INSTALLED_OPTIONS, at))
        }
        Some(ConnectorNeed::Key | ConnectorNeed::SignIn) => {
            ("authorize", Message::CustomizationAuthorize, (PART_AUTHORIZE, part_at))
        }
        None => ("test", Message::CustomizationTestConnection, (PART_TEST, part_at)),
    };
    Some(Button::ghost(format!("{row}:{name}"), words).sm().busy(package.is_busy).press(press).into())
}

/// The connectors of a package: how each is reached and is, what gets it going or tests it, and its switch.
fn connector_rows(props: &ViewProps, at: usize, package: &InstalledPackage) -> Vec<Node> {
    let say = props.catalog_of();
    let row = |index: usize, part: &PartView| {
        let key = part_key(&package.item, &part.id);
        let is_on = part.is_on && package.status.switched_on();
        let name = say.filled(Message::CustomizationEnableNamed, &list::said(&say, &part.title));
        let switch = Switch::bare(format!("{key}:switch"), name, is_on);
        let switch = switch.busy(package.is_busy).press((PART_SWITCH, part_index(at, index)));
        let mut control = nodes![switch];
        if let Some(way_on) = way_on(&say, package, at, index, part) {
            control.insert(0, way_on);
        }
        let mut badge = Vec::new();
        let mut told_first: Option<ChoiceLabel> = None;
        if let Some(ConnectorView { transport, failed_at, is_unconfirmed, .. }) = part.connector {
            badge.push(Badge::new(format!("{key}:transport"), transport.identifier().to_owned()).into());
            // What a test failed at is what the user goes by now.
            let failed_at = failed_at.filter(|_| is_on);
            let because = |at| say.filled(Message::CustomizationTestFailedBecause, say.text(at)).into();
            told_first = account::trouble(&say, failed_at.map(because), is_unconfirmed);
        }
        let (word, status) = standing(package, part);
        badge.push(StatusMark::new(format!("{key}:status"), status).label(word).into());
        let logo = Glyph::new(format!("{key}:logo"), card::page_icon(part.kind)).framed(LogoSize::Medium).quiet();
        let row = SettingRow::new(key, part.title.clone()).description(told_first.or_else(|| told(&part.description)));
        row.lead(nodes![logo]).badge(badge).control(control).into()
    };
    let parts = package.about.parts.iter().enumerate();
    let rows = parts.filter(|(_, part)| part.kind.channel() == CustomizationChannel::Connectors);
    let rows = rows.map(|(index, part)| row(index, part)).collect();
    nodes![SettingGroup::new("customization/detail-connectors", None::<Message>).children(rows)]
}

/// The skills or the agents of a package, each a way to its own page.
fn part_rows(props: &ViewProps, at: usize, package: &InstalledPackage, kind: PartKind, label: Message) -> Vec<Node> {
    let say = props.catalog_of();
    let parts = package.about.parts.iter().enumerate().filter(|(_, part)| part.kind == kind);
    let rows = parts.map(|(index, part)| {
        let key = part_key(&package.item, &part.id);
        let name = list::said(&say, &part.title);
        let row = DirectoryRow::new(key.clone(), part.title.clone()).description(told(&part.description));
        let row = row.lead(nodes![Glyph::new(format!("{key}:logo"), card::page_icon(kind)).size(18)]);
        let row = if part.is_on {
            row
        } else {
            let off = StatusMark::new(format!("{key}:status"), Status::Idle);
            row.badge(nodes![off.label(Message::CustomizationStatusDisabled)])
        };
        let press = UiIntent::from((PART_OPEN, part_index(at, index)));
        let open = say.filled(Message::CustomizationViewNamed, &name);
        let open = IconButton::new(format!("{key}:view"), IconName::ChevronRight, open).sm().press(press);
        row.actions(nodes![open]).open(press).into()
    });
    let list = CatalogCard::new("customization/detail-parts", label, rows.collect()).one_column();
    nodes![SettingGroup::new("customization/detail-parts-card", None::<Message>).padded().children(nodes![list])]
}

/// The parts of a package without anything to press.
fn listed_parts(props: &ViewProps, about: &AboutPackage) -> Node {
    let say = props.catalog_of();
    let rows = about.parts.iter().enumerate().map(|(index, part)| {
        let key = format!("customization/detail-part{index}");
        let logo = card::part_logo(&key, part, &list::said(&say, &part.title), LogoSize::Medium);
        let row = DirectoryRow::new(key.clone(), part.title.clone()).description(part.description.clone());
        row.lead(nodes![logo]).into()
    });
    CatalogCard::new("customization/detail-parts", Message::CustomizationParts, rows.collect()).one_column().into()
}

/// What `parts` send to the cloud, one under another.
fn sent<'a>(parts: impl Iterator<Item = &'a PartView>) -> Option<Node> {
    let mut lines: Vec<&String> = Vec::new();
    for line in parts.flat_map(|part| &part.sends) {
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    let lines = lines.into_iter().enumerate();
    let lines: Vec<Node> =
        lines.map(|(at, line)| Text::new(format!("customization/detail-sends{at}"), line.clone()).into()).collect();
    let group = SettingGroup::new("customization/detail-sends", Message::CustomizationCloudSends);
    (!lines.is_empty()).then(|| group.bare().children(lines).into())
}

/// The page of the installed package that is shown.
pub(crate) fn package(props: &ViewProps) -> Option<Vec<Node>> {
    let (at, package) = props.package()?;
    let about = &package.about;
    let say = props.catalog_of();
    let crumbs = Breadcrumb::new(CRUMBS_KEY).to(props.channel.message(), BACK).here(about.name.clone());
    let (word, status) = package.status.word();
    let version = format!("v{}", about.version);
    let origins = sources::origins(props, package).into_iter();
    let mut facts: Vec<Node> = origins.map(|(part, words)| meta(part, words).into()).collect();
    facts.extend((!about.version.is_empty()).then(|| meta("version", version).into()));
    facts.extend((!about.licence.is_empty()).then(|| meta("licence", about.licence.clone()).into()));
    facts.push(meta("scope", applies(package)).into());
    facts.extend(documents(about).map(|words| meta("documents", words).into()));
    let options = package.has_options.then(|| {
        let options = Button::ghost("customization/detail-options", Message::CustomizationOptionsOpen).sm();
        options.press((INSTALLED_OPTIONS, at)).into()
    });
    let actions = options.into_iter().chain(card::update_button(props, package, KEY, at));
    let actions = actions.chain(card::way_on(package, KEY, at)).chain([card::package_menu(props, package, KEY, at)]);
    let logo = card::logo(KEY, package.item.id.as_str(), &about.name, LogoSize::Large);
    let mut badge = nodes![StatusMark::new("customization/detail-status", status).label(word).pill()];
    badge.extend(package.runs_code.then(|| card::runs_code(KEY)));
    let head = EntityDetailHeader::new(KEY, about.name.clone())
        .lead(nodes![logo])
        .badge(badge)
        .meta(summary(&about.description.clone().into(), facts))
        .actions(actions.collect());
    let mut children = nodes![crumbs, head];
    if package.is_withdrawn {
        children.push(InlineNotice::new("customization/detail-gone", Tone::Warning, Message::CustomizationGone).into());
    }
    children.extend(no_documents(about));
    children.extend(sources::not_running(props, package));
    if package.status == RuntimeStatus::NotLoaded {
        children.push(prompt::not_loaded());
    }
    if package.status == RuntimeStatus::NeedsProjectTrust {
        children.extend(props.project_trust.as_ref().map(prompt::project_trust));
    }
    if package.status == RuntimeStatus::Quarantined {
        let crashed =
            InlineNotice::new("customization/detail-crashed", Tone::Danger, Message::CustomizationQuarantined);
        children.push(crashed.into());
    }
    if about.is_cloud() {
        children.push(listed_parts(props, about));
        // A form says itself what it sends.
        let has_forms = props.cloud_tasks.iter().filter(|t| !t.is_entry_only).count() >= about.parts.len();
        children.extend(sent(about.parts.iter()).filter(|_| !has_forms));
        children.extend(cloud_task::forms(&props.cloud_tasks));
        return Some(children);
    }
    let labels = package_tabs(package).into_iter().map(|tab| match tab {
        PackageTab::Of(channel, count) => {
            let label = channel.message();
            let rows = match channel {
                CustomizationChannel::Skills => part_rows(props, at, package, PartKind::Skill, label),
                CustomizationChannel::Agents => part_rows(props, at, package, PartKind::Agent, label),
                CustomizationChannel::Connectors | CustomizationChannel::Packages => connector_rows(props, at, package)
                    .into_iter()
                    .chain(cloud_task::forms(&props.cloud_tasks))
                    .collect(),
            };
            (label, Some(count), rows)
        }
        PackageTab::Tools => {
            let tools = props.tools.as_ref();
            let shown = tools.map(|tools| tools::panel(props, at, package, tools)).unwrap_or_default();
            (Message::CustomizationTools, tools.and_then(ToolsView::count), shown)
        }
        PackageTab::Calls => {
            let shown = props.calls.as_ref().map(|calls| calls::panel(&say, calls)).unwrap_or_default();
            (Message::CustomizationCalls, None, shown)
        }
    });
    let labels: Vec<_> = labels.collect();
    if !labels.is_empty() {
        let mut places = package_tabs(package).into_iter().enumerate();
        let chosen = places.find(|(place, tab)| tab.turned_to(*place) == props.tab).map_or(0, |(place, _)| place);
        children.extend(tabs(&say.filled(Message::CustomizationManageNamed, &about.name), labels, chosen));
    }
    Some(children)
}

/// A tab of the page of an installed package.
enum PackageTab {
    /// What of it this channel lists, and how many that are.
    Of(CustomizationChannel, usize),
    /// The tools of its connectors.
    Tools,
    /// Their calls.
    Calls,
}

impl PackageTab {
    /// What the page is turned to with it, where it stands at `place`.
    const fn turned_to(&self, place: usize) -> PageTab {
        match self {
            Self::Of(..) => PageTab::At(place),
            Self::Tools => PageTab::Tools,
            Self::Calls => PageTab::Calls,
        }
    }
}

/// The tabs of the page of `package` in their order.
fn package_tabs(package: &InstalledPackage) -> Vec<PackageTab> {
    let count = |channel| package.about.parts.iter().filter(|part| part.kind.channel() == channel).count();
    let of = |channel| (count(channel) > 0).then(|| PackageTab::Of(channel, count(channel)));
    let has_connector = package.has_connector();
    let tabs = [
        of(CustomizationChannel::Connectors),
        has_connector.then_some(PackageTab::Tools),
        of(CustomizationChannel::Skills),
        of(CustomizationChannel::Agents),
        has_connector.then_some(PackageTab::Calls),
    ];
    tabs.into_iter().flatten().collect()
}

/// What the tab at `place` of the page that is shown turns it to.
pub(crate) fn tab_at(props: &ViewProps, place: usize) -> PageTab {
    let package = props.package().filter(|_| matches!(props.shown, Shown::Package(_)));
    let tab = package.and_then(|(_, package)| package_tabs(package).into_iter().nth(place));
    tab.map_or(PageTab::At(place), |tab| tab.turned_to(place))
}

/// What the released client calls the built-in tool `name` (`builtinToolTitle`).
fn tool_name(name: &str) -> Option<Message> {
    Some(match name.to_ascii_lowercase().as_str() {
        "read" => Message::CustomizationToolRead,
        "write" => Message::CustomizationToolWrite,
        "edit" => Message::CustomizationToolEdit,
        "patch" | "apply_patch" => Message::CustomizationToolPatch,
        "glob" => Message::CustomizationToolGlob,
        "grep" => Message::CustomizationToolGrep,
        "list" => Message::CustomizationToolList,
        "shell" | "bash" => Message::CustomizationToolShell,
        "webfetch" => Message::CustomizationToolFetch,
        "websearch" => Message::CustomizationToolSearch,
        "todowrite" => Message::CustomizationToolTodo,
        "question" => Message::CustomizationToolQuestion,
        "subagent" | "task" => Message::CustomizationToolAgent,
        "skill" => Message::CustomizationToolSkill,
        _ => return None,
    })
}

/// The rules about tools: those of the engine first, then those of each connector under its name.
fn rule_rows(rules: &[RuleView], label: Message) -> Vec<Node> {
    let columns =
        vec![DataColumn::new(Message::CustomizationTool), DataColumn::new(Message::CustomizationPermission).end()];
    let mut table = DataTable::new("customization/part-tools", label, columns).dense();
    let server = |rule: &RuleView| {
        let of = rule.tool.strip_prefix("mcp__").map(|of| of.split_once("__").map_or(of, |(server, _)| server));
        of.map(str::to_owned)
    };
    let mut groups: Vec<Option<String>> = Vec::new();
    for of in rules.iter().map(server) {
        if !groups.contains(&of) {
            groups.push(of);
        }
    }
    groups.sort_by_key(Option::is_some);
    let mut at = 0;
    for group in groups {
        let name = group.clone().map_or_else(|| ChoiceLabel::from(Message::ToolProvenanceBuiltin), ChoiceLabel::from);
        table = table.group([DataCell::new(name)]);
        for rule in rules.iter().filter(|rule| server(rule) == group) {
            let bare = group.as_ref().map(|group| rule.tool.trim_start_matches(&format!("mcp__{group}")));
            let title = match bare.map(|bare| bare.trim_start_matches('_')) {
                Some("") => ChoiceLabel::from(Message::CustomizationEveryTool),
                Some(tool) => ChoiceLabel::from(tool.to_owned()),
                None => tool_name(&rule.tool).map_or_else(|| rule.tool.clone().into(), ChoiceLabel::from),
            };
            let id = rule.pattern.as_ref().map_or_else(|| rule.tool.clone(), |of| format!("{}({of})", rule.tool));
            let id = Text::new(format!("customization/part-tool{at}:id"), id).size(TextSize::Caption).muted().code();
            let (word, status) = match rule.rule {
                ToolRule::Allowed => (Message::CommonAllow, Status::Success),
                ToolRule::Asked => (Message::CustomizationAsked, Status::Pending),
                ToolRule::Denied => (Message::CustomizationDenied, Status::Cancelled),
            };
            let mark = StatusMark::new(format!("customization/part-tool{at}:rule"), status).label(word);
            table = table.row([DataCell::new(title).then(nodes![id]), DataCell::nodes(nodes![mark])]);
            at += 1;
        }
    }
    nodes![table]
}

/// `bytes` as the released client writes them.
#[expect(clippy::cast_precision_loss, reason = "the size of a file in a package")]
fn size(bytes: u64) -> String {
    match bytes {
        ..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// How much an agent thinks.
pub fn effort_words(say: &I18nCatalog, effort: &str) -> ChoiceLabel {
    let word = match effort {
        "minimal" => Some(Message::CustomizationEffortMinimal),
        "low" => Some(Message::CustomizationEffortLow),
        "medium" => Some(Message::CustomizationEffortMedium),
        "high" => Some(Message::CustomizationEffortHigh),
        "xhigh" => Some(Message::CustomizationEffortXhigh),
        "max" => Some(Message::CustomizationEffortMax),
        _ => None,
    };
    say.filled(Message::CustomizationEffort, word.map_or(effort, |word| say.text(word))).into()
}

/// Where an agent keeps what it remembers.
pub fn memory_words(memory: &str) -> Option<ChoiceLabel> {
    match memory {
        "user" => Some(Message::CustomizationMemoryUser.into()),
        "project" => Some(Message::CustomizationMemoryProject.into()),
        "local" => Some(Message::CustomizationMemoryLocal.into()),
        _ => None,
    }
}

/// How the agent `text` is about runs, one line for each thing it says.
fn agent_facts(say: &I18nCatalog, text: &PartText) -> Vec<Node> {
    let of = |message, words: &str| say.filled(message, words);
    let model = text.model.as_ref().map_or_else(
        || ChoiceLabel::from(Message::CustomizationModelOfChat),
        |model| of(Message::CustomizationModel, model).into(),
    );
    let effort = text.effort.as_ref().map(|effort| effort_words(say, effort));
    let memory = text.memory.as_deref().and_then(memory_words);
    let turns = text.turns.map(|turns| of(Message::CustomizationTurns, &turns.to_string()).into());
    let mode = text.mode.map(ChoiceLabel::from);
    let facts = [("mode", mode), ("model", Some(model)), ("effort", effort), ("memory", memory), ("turns", turns)];
    facts.into_iter().filter_map(|(part, words)| Some(meta(part, words?).into())).collect()
}

/// The page of the skill or the agent with the id `part` in the package that is shown.
pub(crate) fn part(props: &ViewProps, part: &str) -> Option<Vec<Node>> {
    let (at, package) = props.package()?;
    let (index, part) = package.about.parts.iter().enumerate().find(|(_, own)| own.id == part)?;
    let say = props.catalog_of();
    let from_package = matches!(props.shown, Shown::Part { from_package: true, .. });
    let crumbs = Breadcrumb::new(CRUMBS_KEY).to(props.channel.message(), BACK);
    let crumbs = if from_package { crumbs.to(package.about.name.clone(), BACK_TO_PACKAGE) } else { crumbs };
    let its = Button::ghost("customization/detail-package", package.about.name.clone()).xs();
    let of = nodes![meta("of-package", Message::CustomizationOfPackage), its.press((INSTALLED_OPEN, at))];
    let mut facts = nodes![Stack::row("customization/detail-of").children(of)];
    if part.kind == PartKind::Agent {
        facts.extend(agent_facts(&say, &props.part));
    } else {
        facts.push(meta("called", say.filled(Message::CustomizationCalledBy, &part.name)).into());
    }
    facts.push(meta("scope", applies(package)).into());
    let head = TextHead {
        title: part.title.clone(),
        description: part.description.clone(),
        kind: part.kind,
        from: card::source(FROM.to_owned(), say.filled(Message::CustomizationFrom, &package.about.name)),
        facts,
        is_on: part.is_on && package.status.switched_on(),
        is_busy: package.is_busy,
        switch: (PART_SWITCH, part_index(at, index)).into(),
        more: MenuItem::new(Message::CustomizationShowPackage).press((INSTALLED_OPEN, at)),
    };
    Some(text_page(props, crumbs, head))
}

/// The page of the agent called `name` the user wrote into the configuration themselves.
pub(crate) fn written(props: &ViewProps, name: &str) -> Option<Vec<Node>> {
    let is_shown = |own: &&WrittenView| matches!(&own.entry, Written::Agent(agent) if agent == name);
    let at = props.written.iter().position(|own| is_shown(&own))?;
    let own = &props.written[at];
    let mut facts = agent_facts(&props.catalog_of(), &props.part);
    facts.push(meta("scope", Message::CustomizationForAll).into());
    let head = TextHead {
        title: name.to_owned().into(),
        description: written::description(own),
        kind: PartKind::Agent,
        from: card::source(FROM.to_owned(), Message::CustomizationSelfMade),
        facts,
        is_on: own.status.switched_on(),
        is_busy: false,
        switch: (WRITTEN_SWITCH, at).into(),
        more: MenuItem::new(Message::CustomizationRemove).danger().press((WRITTEN_REMOVE, at)),
    };
    Some(text_page(props, Breadcrumb::new(CRUMBS_KEY).to(props.channel.message(), BACK), head))
}

/// The word that says where a skill or an agent is from, on its page.
const FROM: &str = "customization/detail-from";

/// What the page of a skill or an agent has over its text.
struct TextHead {
    title: ChoiceLabel,
    description: ChoiceLabel,
    kind: PartKind,
    from: Node,
    facts: Vec<Node>,
    is_on: bool,
    is_busy: bool,
    switch: UiIntent,
    /// What stands behind 「⋯」.
    more: MenuItem,
}

/// The page of a skill or an agent, at the end of `crumbs`.
fn text_page(props: &ViewProps, crumbs: Breadcrumb, head: TextHead) -> Vec<Node> {
    let say = props.catalog_of();
    let name = list::said(&say, &head.title);
    let is_agent = head.kind == PartKind::Agent;
    let (word, status) = if head.is_on {
        (Message::CustomizationStatusEnabled, Status::Success)
    } else {
        (Message::CustomizationStatusDisabled, Status::Idle)
    };
    let switch = say.filled(Message::CustomizationEnableNamed, &name);
    let switch = Switch::bare("customization/detail-switch", switch, head.is_on).busy(head.is_busy);
    let more = say.filled(Message::CustomizationManageNamed, &name);
    let more = Menu::new(IconButton::new("customization/detail:menu", IconName::More, more).sm()).item(head.more);
    let title = head.title;
    let head = EntityDetailHeader::new(KEY, title.clone())
        .lead(nodes![Glyph::new(format!("{KEY}:logo"), card::page_icon(head.kind)).framed(LogoSize::Large).quiet()])
        .badge(nodes![head.from, StatusMark::new("customization/detail-status", status).label(word).pill()])
        .meta(summary(&head.description, head.facts))
        .actions(nodes![switch.press(head.switch), more]);
    let PartText { instruction, files, rules, skills, .. } = &props.part;
    let nothing = if is_agent { Message::CustomizationNoRole } else { Message::CustomizationNoInstructions };
    let text = if instruction.trim().is_empty() {
        nodes![EmptyState::new("customization/part-empty", nothing).icon(IconName::FileText)]
    } else {
        nodes![Markdown::new("customization/part-text", instruction.clone())]
    };
    let first = if is_agent { Message::CustomizationRole } else { Message::CustomizationInstructions };
    let mut labels = vec![(first, None, text)];
    if !rules.is_empty() {
        let label = if is_agent { Message::CustomizationRules } else { Message::CustomizationNeeds };
        labels.push((label, Some(rules.len()), rule_rows(rules, label)));
    }
    if !files.is_empty() {
        let columns =
            vec![DataColumn::new(Message::CustomizationFile), DataColumn::new(Message::CustomizationSize).end()];
        let mut table = DataTable::new("customization/part-files", Message::CustomizationFiles, columns).dense();
        for (at, (path, bytes)) in files.iter().enumerate() {
            let path = Text::new(format!("customization/part-file{at}"), path.clone()).code();
            table = table.row([DataCell::nodes(nodes![path]), DataCell::new(size(*bytes))]);
        }
        labels.push((Message::CustomizationFiles, Some(files.len()), nodes![table]));
    }
    if !skills.is_empty() {
        let rows = skills.iter().enumerate().map(|(at, name)| {
            let key = format!("customization/part-skill{at}");
            let logo = Glyph::new(format!("{key}:logo"), IconName::Book).framed(LogoSize::Medium).quiet();
            DirectoryRow::new(key, name.clone()).lead(nodes![logo]).into()
        });
        let label = Message::CustomizationPreloaded;
        let rows = CatalogCard::new("customization/part-skills", label, rows.collect()).one_column();
        labels.push((label, Some(skills.len()), nodes![rows]));
    }
    let mut children = nodes![crumbs.here(title), head];
    let place = if let PageTab::At(place) = props.tab { place } else { 0 };
    children.extend(tabs(&name, labels, place));
    children
}

/// The page of a package of the catalog, or of its cloud task `task`.
pub(crate) fn offer(props: &ViewProps, package: &PackageId, task: Option<&str>) -> Option<Vec<Node>> {
    let (at, offer) = props.offers.iter().enumerate().find(|(_, offer)| offer.package == *package)?;
    let about = &offer.about;
    let say = props.catalog_of();
    let task = task.and_then(|task| about.parts.iter().find(|part| part.id == task));
    let title = task.map_or_else(|| ChoiceLabel::from(about.name.clone()), |task| task.title.clone());
    let description = task.map_or_else(|| about.description.clone().into(), |task| task.description.clone());
    let logo = match task {
        Some(task) => card::part_logo(KEY, task, &list::said(&say, &title), LogoSize::Large),
        None => card::logo(KEY, package.as_str(), &about.name, LogoSize::Large),
    };
    let only = about.only_part().map(|part| part.kind);
    let kind = match only.or(task.map(|task| task.kind)) {
        Some(PartKind::Cloud) => Message::CustomizationShelfCloud,
        Some(PartKind::Skill) => Message::CustomizationSkills,
        Some(PartKind::Agent) => Message::CustomizationAgents,
        Some(PartKind::Connector | PartKind::Other) => Message::CustomizationConnectors,
        None => Message::CustomizationPackages,
    };
    let of = |label, value: &str| format!("{} {value}", say.text(label));
    let mut facts = vec![meta("id", task.map_or(package.as_str(), |task| &task.id).to_owned()).code()];
    facts.push(meta("version", of(Message::CustomizationVersion, &about.version)));
    facts
        .extend((!about.author.is_empty()).then(|| meta("author", of(Message::CustomizationDeveloper, &about.author))));
    let shelf = (!about.category.is_empty() && !about.is_cloud()).then(|| list::shelf_name(about));
    facts.extend(shelf.map(|shelf| meta("category", of(Message::CustomizationCategory, say.text(shelf)))));
    let head = EntityDetailHeader::new(KEY, title.clone())
        .lead(nodes![logo])
        .badge(nodes![
            card::source(String::from("customization/detail-support"), support(about.support)),
            Badge::new("customization/detail-kind", kind),
        ])
        .meta(vec![Stack::row("customization/detail-facts").gap(12).children(nodes_of(facts)).into()])
        .actions(vec![card::install_button(offer, at)]);
    let crumbs = Breadcrumb::new(CRUMBS_KEY).to(props.channel.message(), BACK).here(title);
    let words = Text::new("customization/detail-description", description).secondary();
    let about_it = SettingGroup::new("customization/detail-about", Message::CustomizationAbout).bare();
    let mut lines = nodes![words];
    lines.extend(offer_list(&say, about, task));
    let line = |of: &str| Divider::new(format!("customization/detail-line-{of}"));
    let mut children = nodes![crumbs, head];
    children.extend(no_documents(about));
    children.extend(nodes![line("about"), about_it.children(lines)]);
    let parts = match task {
        Some(task) => std::slice::from_ref(task),
        None => about.parts.as_slice(),
    };
    if parts.len() > 1 {
        let includes = SettingGroup::new("customization/detail-includes", Message::CustomizationParts).bare();
        children.extend(nodes![line("parts"), includes.children(vec![listed_parts(props, about)])]);
    }
    if let Some(sent) = sent(parts.iter()) {
        children.extend(nodes![line("sends"), sent]);
    }
    if !props.cloud_tasks.is_empty() {
        children.push(line("tasks").into());
        children.extend(cloud_task::forms(&props.cloud_tasks));
    }
    Some(children)
}

/// What is known of a package of the catalog before it is installed: where it is from and what it takes.
fn offer_list(say: &I18nCatalog, about: &AboutPackage, task: Option<&PartView>) -> Option<Node> {
    let mut rows: Vec<(Message, ChoiceLabel)> = Vec::new();
    let mut tell = |label, value: String| {
        if !value.is_empty() {
            rows.push((label, value.into()));
        }
    };
    let list = |own: &[String]| own.join(", ");
    tell(Message::CustomizationLicence, about.licence.clone());
    if !about.author.is_empty() {
        let mut from = vec![about.author.as_str(), say.text(support(about.support))];
        from.extend(about.is_reviewed.then(|| say.text(Message::CustomizationReviewed)));
        tell(Message::CustomizationSupport, from.join(" · "));
    }
    let reach = about.only_part().and_then(|part| part.reach.as_ref());
    if let Some(reach) = reach {
        let (transport, label, of) = match reach {
            Reach::Program(command) => (Message::CustomizationTransportProgram, Message::CustomizationCommand, command),
            Reach::Address(address) => (Message::CustomizationTransportRemote, Message::CustomizationAddress, address),
        };
        tell(Message::CustomizationTransport, say.text(transport).to_owned());
        tell(label, of.clone());
    }
    let documents = documents(about).map(|words| say.text(words).to_owned());
    tell(Message::CustomizationPrograms, documents.unwrap_or_else(|| list(&about.programs)));
    tell(Message::CustomizationKeys, list(&about.keys));
    tell(Message::CustomizationTools, list(&about.tools));
    match reach {
        Some(Reach::Program(_)) => {
            tell(Message::CustomizationBoundary, say.text(Message::CustomizationBoundaryProgram).to_owned());
        }
        Some(Reach::Address(address)) => {
            let host = address.split_once("://").map_or(address.as_str(), |(_, rest)| rest);
            let host = host.split(['/', '?']).next().unwrap_or_default();
            tell(Message::CustomizationBoundary, say.filled(Message::CustomizationBoundaryRemote, host));
        }
        None => {}
    }
    if about.is_cloud() {
        let longest =
            task.map_or_else(|| about.parts.iter().filter_map(|part| part.minutes).max(), |task| task.minutes);
        let longest = longest.map(|minutes| say.filled(Message::CustomizationMinutes, &minutes.to_string()));
        tell(Message::CustomizationCloudLongest, longest.unwrap_or_default());
        tell(Message::CustomizationCloudResult, say.text(Message::CustomizationCloudResultPlace).to_owned());
        tell(Message::CustomizationCloudCost, say.text(Message::CustomizationCloudCostByUse).to_owned());
    }
    if rows.is_empty() {
        return None;
    }
    let list = KeyValueList::new("customization/detail-list");
    Some(rows.into_iter().fold(list, |list, (label, value)| list.item(label, value)).into())
}

fn nodes_of(texts: Vec<Text>) -> Vec<Node> {
    texts.into_iter().map(Node::from).collect()
}
