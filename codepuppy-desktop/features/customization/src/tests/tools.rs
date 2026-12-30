//! The tab with the tools of the connectors of a package: what each does, and whether the assistant may use it.

use codepuppy_contracts::entities::RiskClassification;
use codepuppy_ui::components::{InlineNotice, SearchField, Select};

use super::*;

const TOOLS: &str = "customization/tools";
const RULES: &str = "customization/tool-rule";
/// The choices of a select in their order.
const CHOICES: [Option<ToolRule>; 4] = [None, Some(ToolRule::Allowed), Some(ToolRule::Asked), Some(ToolRule::Denied)];

/// The rule about `rule`, for which the user chose nothing: it is asked for every use.
fn asks(rule: &str) -> ToolRuleView {
    ToolRuleView {
        rule: rule.to_owned(),
        digest: Some(format!("{rule} as it is")),
        chosen: None,
        otherwise: ToolRule::Asked,
        now: ToolRule::Asked,
        why: None,
        is_locked: false,
        can_allow: true,
        is_changed: false,
        is_saving: false,
        failed: None,
        is_asked: false,
    }
}

fn tool(name: &str, title: &str, description: &str, risk: RiskClassification) -> ToolView {
    let (title, description) = (title.to_owned(), description.to_owned());
    ToolView { name: name.to_owned(), title, description, risk, rule: asks(name) }
}

/// The tools of three connectors, the last of which the engine has none of.
fn connectors() -> Vec<ConnectorTools> {
    let of =
        |name: &str, rule: Option<ToolRuleView>, tools| ConnectorTools { part: format!("mcp:{name}"), rule, tools };
    let database = vec![
        tool("query", "查询", "读出符合条件的行。", RiskClassification::Low),
        tool("drop", "drop", "", RiskClassification::High),
    ];
    let notes = vec![tool("write", "写笔记", "写下一条笔记。", RiskClassification::Mid)];
    vec![
        of("库", Some(asks("all of 库")), database),
        of("笔记", Some(asks("all of 笔记")), notes),
        of("日历", None, Vec::new()),
    ]
}

/// The page of a package with these connectors and a skill, turned to `tools`.
fn page(tools: ToolsView) -> ViewProps {
    let named = |name: &str| part(PartKind::Connector, name);
    let waits = ConnectorView {
        transport: ConnectorTransport::Http,
        status: RuntimeStatus::NeedsAuth,
        needs: Some(ConnectorNeed::SignIn),
        is_signed_in: false,
        is_unconfirmed: false,
        failed_at: None,
    };
    let calendar = PartView { connector: Some(waits), ..named("日历") };
    let parts = vec![named("库"), part(PartKind::Skill, "提交"), named("笔记"), calendar];
    let shown = Shown::Package(item("package:kit"));
    let installed =
        vec![connector("mcp:git", "Git", RuntimeStatus::Enabled), installed("package:kit", "工具箱", parts)];
    ViewProps { shown, installed, tab: PageTab::Tools, tools: Some(tools), ..full() }
}

fn ready(connectors: Vec<ConnectorTools>) -> ToolsView {
    ToolsView { list: ToolList::Ready { held: None, connectors }, ..ToolsView::default() }
}

/// [`connectors`] after `change` of the rule about `rule`.
fn changed(rule: &str, change: impl FnOnce(&mut ToolRuleView)) -> ViewProps {
    let mut connectors = connectors();
    let rules = connectors
        .iter_mut()
        .flat_map(|own| own.rule.iter_mut().chain(own.tools.iter_mut().map(|tool| &mut tool.rule)));
    change(rules.into_iter().find(|own| own.rule == rule).unwrap());
    page(ready(connectors))
}

/// The select that is read as `label`, with its place among those of the page of `props`.
fn control(props: &ViewProps, label: &str) -> Option<(usize, Select)> {
    let page = view(props);
    let at = |at: usize| Some((at, page.component::<Select>(&list_item_key(RULES, at))?.clone()));
    (0..8).filter_map(at).find(|(_, select)| select.label == label.to_owned().into())
}

/// What a press on the choice `index` of the control `label` of `props` asks for. One that cannot be pressed asks for
/// nothing either when it arrives late.
fn choose(props: &ViewProps, label: &str, index: usize) -> Option<FeatureAction> {
    let (at, select) = control(props, label).unwrap_or_else(|| panic!("{label} has no control"));
    let late = UiIntent::Choose { listbox: RULES, index: at * CHOICES.len() + index };
    if !select.is_usable() {
        return intent_action(props, late);
    }
    let mut rt = runtime(props.clone());
    let key = list_item_key(RULES, at);
    tap(&mut rt, &key);
    rt.frame(1.0);
    let option = list_item_key(&key, index);
    if !a11y(&rt, &option).is_disabled() {
        return press(&mut rt, &option);
    }
    // The list stays open, and the next page that is drawn here would have it open as well.
    tap(&mut rt, &key);
    intent_action(props, late)
}

fn does(press: ToolsPress) -> Option<FeatureAction> {
    Some(FeatureAction::Tools { of: item("package:kit"), press })
}

fn chosen(rule: &str, choice: Option<ToolRule>) -> Option<FeatureAction> {
    does(ToolsPress::Choose { rule: rule.to_owned(), digest: Some(format!("{rule} as it is")), choice })
}

/// The names in the first column, those of the connectors among them, from the top.
fn names(props: &ViewProps) -> Vec<String> {
    let say = I18nCatalog::new(props.locale);
    let page = view(props);
    let table: Node = page.component::<DataTable>(TOOLS).unwrap().clone().into();
    let is_name = |text: &&Text| text.key.starts_with("customization/tool-title:") || text.key.ends_with(":words0");
    let texts = all(&table).into_iter().filter_map(|node| <&Text>::try_from(node).ok());
    texts.filter(is_name).map(|text| list::said(&say, &text.words)).collect()
}

fn footer(props: &ViewProps) -> Option<ChoiceLabel> {
    view(props).component::<DataTable>(TOOLS).unwrap().footer.clone()
}

/// The tab stands after that of the connectors and counts what they have; each tool says what it is for and does.
#[test]
fn the_tools_of_each_connector_stand_together_with_what_they_do() {
    let props = page(ready(connectors()));
    let mut rt = runtime(props.clone());
    let tab = |index| list_item_key(TABS_KEY, index);
    let tabs = |rt: &Runtime<Window>| {
        let tabs = (0..4).map(|index| a11y(rt, &tab(index)));
        tabs.map(|tab| [tab.label(), tab.description()].map(Option::unwrap_or_default).join(" ")).collect::<Vec<_>>()
    };
    assert_eq!(tabs(&rt), ["连接器 3", "工具 3", "技能 1", "调用记录 "]);
    assert_eq!(a11y(&rt, &tab(1)).is_selected(), Some(true));
    for (index, to) in [(0, PageTab::At(0)), (1, PageTab::Tools), (2, PageTab::At(2)), (3, PageTab::Calls)] {
        assert_eq!(press(&mut rt, &tab(index)), Some(FeatureAction::ShowTab(to)), "{index}");
    }

    assert_eq!(names(&props), ["库", "查询", "drop", "笔记", "写笔记", "日历"]);
    assert_eq!(footer(&props), Some(String::from("3 / 3 项").into()));
    let of = |part: &str, tool: &str| format!("customization/tool-{part}:{tool}");
    assert_eq!(says(&rt, &of("name", "query")).1, "query");
    assert_eq!(says(&rt, &of("line0", "query")).1, "读出符合条件的行。");
    assert!(absent(&rt, &of("name", "drop")) && absent(&rt, &of("line0", "drop")), "its title is all there is to say");
    for (tool, word) in [("query", "只读"), ("write", "修改"), ("drop", "高危")] {
        assert_eq!(says(&rt, &of("risk", tool)).1, word);
    }
    assert_eq!(says(&rt, &of("count", "all of 库")).1, "2");
    assert_eq!(says(&rt, &of("whole", "all of 笔记")).1, "整组默认");

    // Before they are asked for, nobody knows how many there are.
    let unasked = ViewProps { tab: PageTab::At(0), tools: None, ..props };
    let rt = runtime(unasked);
    assert_eq!(tabs(&rt), ["连接器 3", "工具 ", "技能 1", "调用记录 "]);
    assert!(absent(&rt, TOOLS));
}

/// The user's own choice stands on each control, and what counts without one is named in the list of a connector.
#[test]
fn what_the_assistant_may_use_is_chosen_for_a_connector_or_for_one_tool() {
    let whole = "库 · 整个服务";
    let props = page(ready(connectors()));
    for (index, choice) in CHOICES.into_iter().enumerate() {
        assert_eq!(choose(&props, whole, index), chosen("all of 库", choice), "{index}");
        assert_eq!(choose(&props, "写笔记", index), chosen("write", choice), "{index}");
    }
    let words = |props: &ViewProps, label: &str| {
        let (_, select) = control(props, label).unwrap();
        (select.items.iter().map(|item| item.label.clone()).collect::<Vec<_>>(), select.chosen, select.display)
    };
    let rest = [Message::CustomizationToolAlways, Message::CustomizationAsked, Message::SettingsToolsStateDisabled];
    let items = |first: Message| [first].into_iter().chain(rest).map(ChoiceLabel::from).collect::<Vec<_>>();
    assert_eq!(words(&props, "写笔记"), (items(Message::CustomizationToolFollows), Some(0), None));
    for (otherwise, first) in [
        (ToolRule::Allowed, Message::CustomizationToolsAllowed),
        (ToolRule::Asked, Message::CustomizationToolsAsked),
        (ToolRule::Denied, Message::CustomizationToolsDenied),
    ] {
        let props = changed("all of 库", |rule| rule.otherwise = otherwise);
        assert_eq!(words(&props, whole), (items(first), Some(0), None));
    }
    let denied = changed("write", |rule| (rule.chosen, rule.now) = (Some(ToolRule::Denied), ToolRule::Denied));
    assert_eq!(words(&denied, "写笔记").1, Some(3));
}

/// What cannot be chosen cannot be pressed either, and says why.
#[test]
fn a_tool_that_is_locked_saved_or_unknown_takes_no_choice_it_could_not_keep() {
    let why = Some(ChoiceLabel::from(Message::SettingsToolsReasonManaged));
    let locked = changed("write", |rule| {
        (rule.is_locked, rule.now, rule.why) = (true, ToolRule::Denied, why.clone());
    });
    let (_, select) = control(&locked, "写笔记").unwrap();
    assert_eq!(select.display, Some(Message::SettingsToolsStateDisabled.into()), "what counts is shown");
    assert_eq!(says(&runtime(locked.clone()), "customization/tool-line1:write").1, "由设备管理策略停用，本机不可更改");
    let saving = changed("write", |rule| rule.is_saving = true);
    for props in [&locked, &saving] {
        assert_eq!((0..4).filter_map(|index| choose(props, "写笔记", index)).count(), 0);
        assert_eq!(choose(props, "查询", 3), chosen("query", Some(ToolRule::Denied)), "the others go on");
    }
    let unknown = changed("write", |rule| rule.can_allow = false);
    assert_eq!(choose(&unknown, "写笔记", 1), None, "nobody can say what would be let through");
    assert_eq!(choose(&unknown, "写笔记", 2), chosen("write", Some(ToolRule::Asked)));
}

/// What the user let through and is another thing now has a button that lets it through as it is.
#[test]
fn what_changed_since_it_was_let_through_is_let_through_again_with_one_press() {
    for rule in ["all of 笔记", "write"] {
        let is_changed = |own: &mut ToolRuleView| {
            (own.is_changed, own.chosen) = (true, Some(ToolRule::Allowed));
        };
        let props = changed(rule, is_changed);
        let mut rt = runtime(props.clone());
        let again = format!("customization/tool-again:{rule}");
        assert_eq!(says(&rt, &again).1, "重新启用");
        let digest = Some(format!("{rule} as it is"));
        assert_eq!(press(&mut rt, &again), does(ToolsPress::LetThroughAgain { rule: rule.to_owned(), digest }));
        let label = if rule == "write" { "写笔记" } else { "笔记 · 整个服务" };
        let (_, select) = control(&props, label).unwrap();
        assert_eq!(select.display, Some(Message::CustomizationAsked.into()), "it is asked for now");
        let refused = changed(rule, |own| {
            is_changed(own);
            own.can_allow = false;
        });
        assert!(a11y(&runtime(refused), &again).is_disabled());
    }
}

/// The question before a whole connector is let through and a choice that was not saved stand over the tools.
#[test]
fn a_question_and_a_choice_that_was_not_saved_stand_over_the_tools() {
    let asked = changed("all of 库", |rule| rule.is_asked = true);
    let mut rt = runtime(asked);
    assert_eq!(press(&mut rt, "customization/tool-confirm"), does(ToolsPress::Confirm(true)));
    assert_eq!(press(&mut rt, "customization/tool-cancel"), does(ToolsPress::Confirm(false)));
    let failed = changed("query", |rule| rule.failed = Some(Message::SettingsToolsNotSaved));
    let mut rt = runtime(failed);
    let title = |props: &ViewProps, key: &str| view(props).component::<InlineNotice>(key).unwrap().title.clone();
    assert_eq!(title(&rt.state.props, "customization/tool-failed:query"), Some(String::from("查询").into()));
    assert_eq!(press(&mut rt, "customization/tool-retry:query"), does(ToolsPress::Retry(String::from("query"))));
    let quiet = page(ready(connectors()));
    for id in ["customization.tools.confirm", "customization.tools.cancel", "customization.tools.reset"] {
        assert_eq!(intent_action(&quiet, UiIntent::Command(id)), None, "{id}: nothing was asked");
    }
    let nothing = UiIntent::Choose { listbox: "customization/tool-retry", index: 1 };
    assert_eq!(intent_action(&quiet, nothing), None, "everything was saved");
}

/// The search finds a tool by what it is called and is for, a connector with all it has, and one can be shown alone.
#[test]
fn a_search_and_one_connector_alone_leave_the_tools_they_name() {
    let of = |query: &str, only: Option<&str>| {
        page(ToolsView { query: query.to_owned(), only: only.map(str::to_owned), ..ready(connectors()) })
    };
    for (query, left, count) in [
        ("QUERY", &["库", "查询"][..], "1 / 3 项"),
        ("写", &["笔记", "写笔记"], "1 / 3 项"),
        ("符合条件", &["库", "查询"], "1 / 3 项"),
        ("库", &["库", "查询", "drop"], "2 / 3 项"),
        ("日历", &["日历"], "0 / 3 项"),
        ("没有这个", &[], "0 / 3 项"),
    ] {
        let props = of(query, None);
        assert_eq!(names(&props), left, "{query}");
        assert_eq!(footer(&props), Some(count.to_owned().into()), "{query}");
        assert_eq!(absent(&runtime(props), "customization/tools-none"), !left.is_empty(), "{query}");
    }
    // A choice is for the tool that stands there, not for the one that did without the search.
    assert_eq!(choose(&of("写", None), "写笔记", 3), chosen("write", Some(ToolRule::Denied)));

    let mut rt = runtime(of("", Some("mcp:笔记")));
    assert_eq!(names(&rt.state.props), ["笔记", "写笔记"]);
    let filter = list_item_key("customization/tool-connector", 0);
    let select = view(&rt.state.props).component::<Select>(&filter).unwrap().clone();
    assert_eq!((select.items.len(), select.chosen), (4, Some(2)), "all of them, and each");
    for (index, only) in [(0, None), (1, Some("mcp:库")), (3, Some("mcp:日历"))] {
        tap(&mut rt, &filter);
        rt.frame(1.0);
        let shown = press(&mut rt, &list_item_key(&filter, index));
        assert_eq!(shown, does(ToolsPress::Only(only.map(str::to_owned))));
        rt.frame(1.0);
    }
    assert_eq!(names(&of("", Some("mcp:走了"))).len(), 6, "one that is gone hides none of the others");
    let one = page(ready(connectors().drain(..1).collect()));
    assert!(absent(&runtime(one), &filter), "there is nothing to choose from");

    let searched = of("写", None);
    let field = view(&searched).component::<SearchField>(TOOL_SEARCH).unwrap().clone();
    assert_eq!(field.value, "写");
    let clear = UiIntent::Command("customization.tools.search.clear");
    assert_eq!(intent_action(&searched, clear), does(ToolsPress::ClearSearch));
}

/// A connector the engine has nothing of says how it is, and its button gets it going.
#[test]
fn a_connector_without_tools_says_how_it_is_and_has_what_gets_it_going() {
    let mut rt = runtime(page(ready(connectors())));
    let key = "customization/installed/all/package:kit/mcp:日历";
    assert_eq!(says(&rt, &format!("{key}:status")).1, "需要登录");
    let of = AccountOf::Package { item: item("package:kit"), part: Some(String::from("mcp:日历")) };
    let sign_in = FeatureAction::AuthorizeConnector(of);
    assert_eq!(press(&mut rt, &format!("{key}:authorize")), Some(sign_in));
    assert!(control(&rt.state.props, "日历 · 整个服务").is_none());
}

/// Tools that are read, that could not be, and that nothing can be chosen of are told apart.
#[test]
fn tools_that_cannot_be_read_and_rules_that_are_damaged_say_so_and_what_helps() {
    let loading = runtime(page(ToolsView::default()));
    assert!(absent(&loading, TOOLS) && absent(&loading, "customization/tools-again"));
    let unread = ToolsView { list: ToolList::Unread(Message::SettingsToolsEngineNotReady), ..ToolsView::default() };
    let mut rt = runtime(page(unread));
    assert_eq!(press(&mut rt, "customization/tools-again"), does(ToolsPress::Again));
    let again = UiIntent::Command("customization.tools.reload");
    assert_eq!(intent_action(&loading.state.props, again), None);

    let held = |held| {
        let list = ToolList::Ready { held: Some(held), connectors: connectors() };
        page(ToolsView { list, ..ToolsView::default() })
    };
    let damaged = |is_resetting, failed| held(RulesHeld::Damaged { is_resetting, failed });
    for (props, can_reset) in [
        (damaged(false, None), true),
        (damaged(true, None), false),
        (damaged(false, Some(Message::SettingsToolsNotSaved)), true),
        (held(RulesHeld::ManagedUnread), false),
    ] {
        assert_eq!(choose(&props, "写笔记", 2), None, "nothing is chosen");
        assert_eq!(names(&props).len(), 6, "what there is stays");
        let reset = intent_action(&props, UiIntent::Command("customization.tools.reset"));
        assert_eq!(reset, can_reset.then(|| does(ToolsPress::Reset)).flatten());
    }
    let mut rt = runtime(damaged(false, None));
    assert_eq!(press(&mut rt, "customization/tools-reset"), does(ToolsPress::Reset));
    assert!(!absent(&runtime(held(RulesHeld::ManagedUnread)), "customization/tools-managed-unread"));
}

/// Every state of the tab, for the case that validates all of the page.
pub(super) fn states() -> Vec<ViewProps> {
    let list = |list| page(ToolsView { list, ..ToolsView::default() });
    let held = |held| list(ToolList::Ready { held: Some(held), connectors: connectors() });
    vec![
        page(ready(connectors())),
        page(ready(Vec::new())),
        page(ToolsView { query: String::from("无"), ..ready(connectors()) }),
        list(ToolList::Loading),
        list(ToolList::Unread(Message::SettingsToolsEngineNotReady)),
        held(RulesHeld::Damaged { is_resetting: false, failed: Some(Message::SettingsToolsNotSaved) }),
        held(RulesHeld::ManagedUnread),
        changed("write", |rule| {
            (rule.is_changed, rule.failed) = (true, Some(Message::SettingsToolsNotSaved));
            rule.why = Some(Message::SettingsToolsReasonChanged.into());
        }),
        changed("all of 库", |rule| {
            (rule.is_asked, rule.is_changed) = (true, true);
            rule.why = Some(Message::SettingsToolsChangedDetail.into());
        }),
    ]
}
