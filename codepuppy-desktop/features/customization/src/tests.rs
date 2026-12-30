//! The Customization Center rendered headlessly: accessibility roles and names from the published
//! accessibility tree, and the page actions real presses produce.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use codepuppy_ui::components::{
    Button, CodeView, CollapsibleGroup, ConsentDialog, DataTable, Dialog, DirectoryRow, InlineNotice, KeyValueList,
    Segmented, SettingRow, Status, Text, TextArea, TextField, clear_key, fold_key, menu_item_key, open_key,
};
use codepuppy_ui::host::{A11yNode, A11yRole, Cx, El, Env, Runtime};
use codepuppy_ui::{DesktopTheme, RenderContext, ThemeChoice, list_item_key, render_node};

use super::*;

mod outside;
mod sources;
mod tools;

fn item(id: &str) -> ItemRef {
    ItemRef { id: PackageId::new(id).unwrap(), scope: InstallScope::Global }
}

fn project() -> ProjectId {
    ProjectId::new("project-7f").unwrap()
}

fn part(kind: PartKind, name: &str) -> PartView {
    let word = match kind {
        PartKind::Connector => "mcp",
        PartKind::Skill => "skill",
        PartKind::Agent => "agent",
        PartKind::Cloud => "cloud",
        PartKind::Other => "hook",
    };
    PartView {
        id: format!("{word}:{name}"),
        kind,
        name: name.to_owned(),
        title: name.to_owned().into(),
        description: format!("{name} 的用途").into(),
        is_on: true,
        sends: if kind == PartKind::Cloud { vec![String::from("你写的问题")] } else { Vec::new() },
        minutes: (kind == PartKind::Cloud).then_some(10),
        reach: (kind == PartKind::Connector).then(|| Reach::Program(format!("npx {name}"))),
        connector: (kind == PartKind::Connector).then_some(ConnectorView {
            transport: ConnectorTransport::Stdio,
            status: RuntimeStatus::Enabled,
            needs: None,
            is_signed_in: false,
            is_unconfirmed: false,
            failed_at: None,
        }),
    }
}

fn rule(tool: &str, rule: ToolRule) -> RuleView {
    RuleView { tool: tool.to_owned(), pattern: None, rule }
}

fn about(name: &str, category: &str, parts: Vec<PartView>) -> AboutPackage {
    AboutPackage {
        name: name.to_owned(),
        description: format!("{name} 的说明"),
        version: String::from("1.0.0"),
        author: String::from("official"),
        category: category.to_owned(),
        parts,
        ..AboutPackage::default()
    }
}

fn installed(id: &str, name: &str, parts: Vec<PartView>) -> InstalledPackage {
    InstalledPackage {
        item: item(id),
        about: about(name, "dev", parts),
        status: RuntimeStatus::Enabled,
        services: None,
        has_options: false,
        update: None,
        is_checking: false,
        is_from_catalog: true,
        origin: Origin { kind: Message::NavCustomization, place: String::new() },
        not_running: Vec::new(),
        is_withdrawn: false,
        runs_code: false,
        place: None,
        is_busy: false,
    }
}

fn connector(id: &str, name: &str, status: RuntimeStatus) -> InstalledPackage {
    InstalledPackage { status, ..installed(id, name, vec![part(PartKind::Connector, name)]) }
}

fn offer(id: &str, name: &str, category: &str, place: usize, parts: Vec<PartView>) -> Offer {
    Offer { package: PackageId::new(id).unwrap(), about: about(name, category, parts), place, is_busy: false }
}

fn kit() -> InstalledPackage {
    let parts = vec![part(PartKind::Skill, "提交"), part(PartKind::Agent, "审查员"), part(PartKind::Connector, "库")];
    installed("package:kit", "工具箱", parts)
}

/// The abilities of the engine as they come, in their order.
fn builtin() -> Vec<BuiltinView> {
    let agents = ["build", "explore", "general", "plan"].map(|name| Builtin::Agent(name.to_owned()));
    let commands = ["init", "review"].map(|name| Builtin::Command(name.to_owned()));
    let own = |ability| BuiltinView { ability, is_hidden: false, is_disabled: false, text: None };
    agents.into_iter().chain(commands).map(own).collect()
}

/// Everything the page has a place for: installed for every project and for one, and a catalog.
fn full() -> ViewProps {
    let git = InstalledPackage { place: Some(1), ..connector("mcp:git", "Git", RuntimeStatus::Enabled) };
    let own = InstalledPackage {
        item: ItemRef { scope: InstallScope::Project { project_id: project() }, ..item("package:own") },
        ..installed("package:own", "项目规范", vec![part(PartKind::Skill, "规范")])
    };
    let cloud = vec![part(PartKind::Cloud, "code-review"), part(PartKind::Cloud, "research")];
    ViewProps {
        installed: vec![git, connector("mcp:mine", "我的服务", RuntimeStatus::Enabled), kit(), own],
        offers: vec![
            offer("mcp:files", "文件", "dev", 0, vec![part(PartKind::Connector, "files")]),
            offer("mcp:web", "网页", "dev", 2, vec![part(PartKind::Connector, "web")]),
            offer("mcp:odd", "别的", "unheard-of", 3, vec![part(PartKind::Connector, "odd")]),
            offer("skill:build", "构建", "dev", 4, vec![part(PartKind::Skill, "build")]),
            offer("agent:bugs", "缺陷", "dev", 5, vec![part(PartKind::Agent, "bugs")]),
            offer("package:cloud", "云任务", "cloud", 6, cloud),
            offer("package:base", "数据库", "dev", 7, vec![part(PartKind::Skill, "a"), part(PartKind::Connector, "b")]),
        ],
        project: Some(String::from("shop")),
        is_signed_in: true,
        builtin: builtin(),
        ..ViewProps::default()
    }
}

fn on(channel: CustomizationChannel) -> ViewProps {
    ViewProps { channel, ..full() }
}

/// What the user wrote into the configuration themselves, by name.
fn own_entries() -> Vec<WrittenView> {
    let own = |entry: fn(String) -> Written, name: &str, description: &str, status| WrittenView {
        entry: entry(name.to_owned()),
        description: description.to_owned(),
        status,
        failed_at: None,
        start: None,
        wants_sign_in: false,
        is_signed_in: false,
        is_unconfirmed: false,
    };
    vec![
        own(Written::Connector, "docs", "", RuntimeStatus::Ready),
        own(Written::Agent, "reviewer", "出门前再看一遍", RuntimeStatus::Enabled),
        own(Written::Connector, "search", "", RuntimeStatus::Disabled),
        own(Written::Agent, "writer", "", RuntimeStatus::Disabled),
    ]
}

fn with_own(props: ViewProps) -> ViewProps {
    ViewProps { written: own_entries(), ..props }
}

/// The start of the first of them, which is a connector.
fn start_of() -> StartRef {
    let [folder, connector, attempt] = ["/work", "docs", "one"].map(String::from);
    StartRef { folder, connector, attempt }
}

/// What there is about a start that stopped and that `way_on` helps.
fn told_of(way_on: Option<Message>) -> Option<StoppedView> {
    Some(StoppedView { way_on, details: Arc::from("{\n  \"cwd\": \"/work\"\n}\n\nno such package") })
}

/// The first of them starts, and its row says `line` of that: more than there is to say of its status.
fn starting(line: &str, status: RuntimeStatus, stopped: Option<StoppedView>) -> ViewProps {
    let mut props = with_own(full());
    props.written[0].status = status;
    props.written[0].failed_at = Some(Message::CustomizationFailureStart);
    props.written[0].start = Some(StartView { of: start_of(), line: line.to_owned(), stopped });
    props
}

fn showing(shown: Shown) -> ViewProps {
    ViewProps { shown, ..full() }
}

fn part_shown(part: &str, from_package: bool) -> ViewProps {
    showing(Shown::Part { item: item("package:kit"), part: part.to_owned(), from_package })
}

fn offer_shown(package: &str, part: Option<&str>) -> ViewProps {
    showing(Shown::Offer { package: PackageId::new(package).unwrap(), part: part.map(str::to_owned) })
}

fn prompt() -> ConsentPrompt {
    ConsentPrompt {
        item: item("pkg.guard"),
        name: String::from("命令守卫"),
        description: String::from("运行命令前先检查"),
        runs_code: true,
        fields: Vec::new(),
        notes: vec![String::from("commands/a.md: 不支持的字段 model"), String::from("hooks.json: 已忽略")],
    }
}

/// What engines asked for: an install for one project, and two skills of one connector.
fn asked() -> ViewProps {
    let skill = |uri: &str, name: &str| SkillPrompt {
        skill: SkillRef {
            project: Some(project()),
            server: String::from("mcp:docs"),
            uri: uri.to_owned(),
            content: Sha256Digest::hash_bytes(uri.as_bytes()),
            revision: 3,
        },
        name: name.to_owned(),
        server_name: String::from("Docs"),
        description: String::new(),
    };
    ViewProps {
        requested: Some(InstallPrompt {
            request: String::from("install_0001"),
            name: String::from("命令守卫"),
            description: String::from("运行命令前先检查"),
            package: PackageId::new("pkg.guard").unwrap(),
            directory: Some(String::from("/work/repo")),
            runs_code: true,
            notes: Vec::new(),
        }),
        skills: vec![skill("skill://a", "a"), skill("skill://b", "b")],
        ..full()
    }
}

fn option(title: &str, kind: OptionKind, value: OptionValue) -> OptionRow {
    let sensitive = value == OptionValue::Hidden;
    let (key, title) = (format!("option:{title}"), title.to_owned());
    OptionRow { key, title, help: String::new(), kind, value, draft: None, sensitive, required: false }
}

fn with_options(options: Vec<OptionRow>) -> ViewProps {
    let dialog = Some(PageDialog::Options);
    ViewProps { options, dialog, ..showing(Shown::Package(item("package:kit"))) }
}

struct Window {
    props: ViewProps,
    intents: Vec<UiIntent>,
}

fn window_view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(window.props.locale);
    render_node(&view(&window.props), RenderContext { catalog: &catalog, theme: &theme }, |w: &mut Window, intent| {
        w.intents.push(intent);
    })
}

fn runtime(props: ViewProps) -> Runtime<Window> {
    let window = Window { props, intents: Vec::new() };
    let mut rt = Runtime::new(window, window_view, (900.0, 1600.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn a11y(rt: &Runtime<Window>, key: &str) -> A11yNode {
    rt.accessibility_tree()
        .nodes
        .into_iter()
        .map(|(_, node)| node)
        .find(|node| node.author_id() == Some(key))
        .unwrap_or_else(|| panic!("{key} is not in the accessibility tree"))
}

fn absent(rt: &Runtime<Window>, key: &str) -> bool {
    rt.accessibility_tree().nodes.into_iter().all(|(_, node)| node.author_id() != Some(key))
}

/// What the screen reader says of `key`.
const NOT_LOADED: &str = "引擎无法加载此配置（格式有误）";

fn says(rt: &Runtime<Window>, key: &str) -> (A11yRole, String) {
    let node = a11y(rt, key);
    (node.role(), node.label().or(node.value()).unwrap_or_default().to_owned())
}

fn tap(rt: &mut Runtime<Window>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

/// Presses `key` and returns the page action of the intent it dispatched.
fn press(rt: &mut Runtime<Window>, key: &str) -> Option<FeatureAction> {
    let before = rt.state.intents.len();
    tap(rt, key);
    assert_eq!(rt.state.intents.len(), before + 1, "{key} dispatched one intent");
    let intent = *rt.state.intents.last().unwrap();
    intent_action(&rt.state.props, intent)
}

/// Opens the menu of `key` and returns the words of its entries; a line between groups has none.
fn opened_menu(rt: &mut Runtime<Window>, key: &str) -> Vec<String> {
    tap(rt, key);
    rt.frame(1.0);
    let entries = (0..12).map(|at| menu_item_key(key, at));
    let entries = entries.filter(|key| !absent(rt, key));
    entries.map(|key| says(rt, &key).1).filter(|words| !words.is_empty()).collect()
}

/// `node` and everything in it.
fn all(node: &Node) -> Vec<&Node> {
    std::iter::once(node).chain(node.children().iter().flat_map(all)).collect()
}

/// The groups the list of `props` has, each with the number after its name and the keys of its cards.
fn groups(props: &ViewProps) -> Vec<(String, String, Vec<String>)> {
    let say = I18nCatalog::new(props.locale);
    let words = |words: &ChoiceLabel| list::said(&say, words);
    let mut found = Vec::new();
    let page = view(props);
    for node in all(&page) {
        if let Ok(group) = <&CollapsibleGroup>::try_from(node) {
            let cards = group.places.at(0).iter().flat_map(Node::children).map(|card| card.key().to_owned());
            let count = group.detail.as_ref().map(words).unwrap_or_default();
            found.push((words(&group.title), count, cards.collect()));
        }
    }
    found
}

#[test]
fn every_state_validates_and_resolves_in_both_locales() {
    let mut cases = vec![ViewProps::default(), asked(), offer_shown("package:base", None)];
    cases.extend(CustomizationChannel::ALL.map(on));
    cases.extend(CustomizationChannel::ALL.map(|channel| ViewProps { channel, ..ViewProps::default() }));
    cases.extend([
        ViewProps { search: String::from("i"), ..full() },
        ViewProps { search: String::from("无"), ..full() },
    ]);
    cases.extend([offer_shown("package:cloud", Some("cloud:research")), offer_shown("package:cloud", None)]);
    cases.extend([part_shown("skill:提交", true), part_shown("agent:审查员", false)]);
    let tabs = (0..3).map(PageTab::At).chain([PageTab::Tools, PageTab::Calls]);
    cases.extend(tabs.map(|tab| ViewProps { tab, ..showing(Shown::Package(item("package:kit"))) }));
    cases.extend(tools::states());
    for rows in [Vec::new(), three_calls()] {
        for (is_reading, is_unread) in [(false, false), (true, false), (false, true)] {
            cases.push(calls(CallsView { rows: rows.clone(), has_more: true, is_reading, is_unread }));
        }
    }
    for reading in [Reading::Loading, Reading::Failed] {
        cases.push(ViewProps { ledger: reading, catalog: reading, ..ViewProps::default() });
    }
    for status in [
        RuntimeStatus::Enabled,
        RuntimeStatus::Ready,
        RuntimeStatus::Failed,
        RuntimeStatus::Disabled,
        RuntimeStatus::PendingReload,
        RuntimeStatus::NotLoaded,
        RuntimeStatus::NeedsKey,
        RuntimeStatus::NeedsAuth,
        RuntimeStatus::NeedsConsent,
        RuntimeStatus::NeedsProjectTrust,
        RuntimeStatus::Quarantined,
    ] {
        let package = connector("mcp:git", "Git", status);
        let props = ViewProps { installed: vec![package], ..full() };
        cases.push(ViewProps { shown: Shown::Package(item("mcp:git")), ..props.clone() });
        cases.push(props);
        let mut own = own_entries();
        own[0].status = status;
        cases.push(ViewProps { written: own, ..full() });
    }
    for name in ["reviewer", "writer", "gone"] {
        cases.push(with_own(showing(Shown::Written(name.to_owned()))));
    }
    for stopped in [None, told_of(None), told_of(Some(Message::CustomizationStartInvestigate))] {
        cases.push(starting("正在连接", RuntimeStatus::PendingReload, stopped));
    }
    for is_unknown in [true, false] {
        let written_unread = Some(UnreadView { why: String::from(NOT_LOADED), is_unknown });
        cases.push(ViewProps { written_unread, ..with_own(full()) });
    }
    let long = PartText {
        instruction: String::from("# 做法\n\n先看，再改。"),
        files: vec![(String::from("scripts/run.sh"), 1536)],
        rules: vec![rule("edit", ToolRule::Denied), rule("mcp__git__log", ToolRule::Asked)],
        skills: vec![String::from("提交")],
        ..PartText::default()
    };
    let tabs = (0..4).map(PageTab::At);
    cases.extend(tabs.map(|tab| ViewProps { tab, part: long.clone(), ..part_shown("agent:审查员", true) }));
    for look in [ToastLook::Busy, ToastLook::Success, ToastLook::Error] {
        let notice = Some(NoticeView { look, words: Message::CommonLoading.into() });
        cases.push(ViewProps { notice, consent: Some(prompt()), ..full() });
    }
    let own = [PageDialog::Import, PageDialog::DisableDefault, PageDialog::Defaults, PageDialog::OwnConnector];
    let own = own.into_iter().chain((0..6).map(PageDialog::Rewrite));
    cases.extend(own.map(|dialog| ViewProps { dialog: Some(dialog), ..on(CustomizationChannel::Agents) }));
    for props in cases {
        let tree = view(&props);
        assert_eq!(tree.validate(), Ok(()), "{props:?}");
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{props:?} {locale:?}");
        }
    }
}

/// Each channel has the groups of the released client: what is installed, then what the catalog has. A connector
/// that is installed stays at its place in the catalog.
#[test]
fn each_channel_lists_what_is_installed_and_what_the_catalog_has_in_its_groups() {
    let group = |name: &str, cards: &[&str]| {
        let cards: Vec<_> = cards.iter().map(|key| format!("customization/{key}")).collect();
        (name.to_owned(), cards.len().to_string(), cards)
    };
    assert_eq!(
        groups(&on(CustomizationChannel::Connectors)),
        [
            group("已安装", &["installed/all/mcp:mine", "installed/all/package:kit/mcp:库"]),
            group("研发", &["offer/mcp:files", "installed/all/mcp:git", "offer/mcp:web"]),
            group("其它", &["offer/mcp:odd"]),
            group("Code Puppy 云", &["offer/package:cloud/cloud:code-review", "offer/package:cloud/cloud:research"]),
        ]
    );
    assert_eq!(
        groups(&on(CustomizationChannel::Skills)),
        [
            group(
                "已安装",
                &[
                    "installed/all/package:kit/skill:提交",
                    "installed/project/package:own/skill:规范",
                    "builtin/command:init",
                    "builtin/command:review",
                ]
            ),
            group("推荐技能", &["offer/skill:build"]),
        ]
    );
    assert_eq!(
        groups(&on(CustomizationChannel::Agents)),
        [
            group(
                "已安装",
                &[
                    "installed/all/package:kit/agent:审查员",
                    "builtin/agent:build",
                    "builtin/agent:explore",
                    "builtin/agent:general",
                    "builtin/agent:plan",
                ]
            ),
            group("推荐助手", &["offer/agent:bugs"]),
        ]
    );
    let offers = ["mcp:files", "mcp:web", "mcp:odd", "skill:build", "agent:bugs", "package:base"];
    let offers = offers.map(|id| format!("offer/{id}"));
    assert_eq!(
        groups(&on(CustomizationChannel::Packages)),
        [
            group("已安装", &["installed/all/mcp:git", "installed/all/mcp:mine", "installed/all/package:kit"]),
            group("本项目 · shop", &["installed/project/package:own"]),
            group("推荐扩展包", &offers.each_ref().map(String::as_str)),
        ]
    );
}

#[test]
fn a_package_of_the_catalog_is_opened_by_its_card_and_installed_by_its_button() {
    let mut rt = runtime(full());
    let files = offer_key(&item("mcp:files").id);
    assert_eq!(says(&rt, &format!("{files}:install")), (A11yRole::Button, String::from("安装 文件")));
    assert_eq!(press(&mut rt, &format!("{files}:install")), Some(FeatureAction::Install(item("mcp:files"))));
    let shown = Shown::Offer { package: item("mcp:files").id, part: None };
    assert_eq!(press(&mut rt, &open_key(&files)), Some(FeatureAction::Show(shown)));

    // What is on its way says so in the place of the button, and is not begun a second time.
    let mut busy = full();
    busy.offers[0].is_busy = true;
    let rt = runtime(busy.clone());
    assert_eq!(says(&rt, &format!("{files}:install")).1, "正在安装");
    assert_eq!(intent_action(&busy, UiIntent::Choose { listbox: OFFER_INSTALL, index: 0 }), None);
}

/// A cloud task sends something away, which its page tells before it is enabled.
#[test]
fn a_cloud_task_is_enabled_from_the_page_that_says_what_it_sends() {
    let review = "customization/offer/package:cloud/cloud:code-review";
    let mut rt = runtime(full());
    let shown = Shown::Offer { package: item("package:cloud").id, part: Some(String::from("cloud:code-review")) };
    assert_eq!(press(&mut rt, &format!("{review}:enable")), Some(FeatureAction::Show(shown.clone())));
    assert!(absent(&rt, "customization/cloud-sign-in"), "somebody is signed in");

    let mut rt = runtime(showing(shown));
    assert_eq!(says(&rt, "customization/detail-sends0").1, "你写的问题");
    assert_eq!(says(&rt, "customization/offer-start"), (A11yRole::Button, String::from("启用")));
    assert_eq!(press(&mut rt, "customization/offer-start"), Some(FeatureAction::Install(item("package:cloud"))));

    let mut rt = runtime(ViewProps { is_signed_in: false, ..full() });
    assert_eq!(press(&mut rt, "customization/cloud-sign-in"), Some(FeatureAction::SignIn));
}

#[test]
fn an_installed_package_is_managed_from_its_card() {
    let mut rt = runtime(full());
    let git = installed_key(&item("mcp:git"));
    assert_eq!(press(&mut rt, &open_key(&git)), Some(FeatureAction::Show(Shown::Package(item("mcp:git")))));
    let menu = format!("{git}:menu");
    assert_eq!(says(&rt, &menu), (A11yRole::Button, String::from("管理 Git")));
    assert_eq!(opened_menu(&mut rt, &menu), ["开启", "检查更新", "管理", "连接测试", "移除"]);
    let off = FeatureAction::ToggleEnabled { item: item("mcp:git"), enabled: false };
    assert_eq!(press(&mut rt, &menu_item_key(&menu, 0)), Some(off));
    for (at, action) in [
        (1, FeatureAction::Check(item("mcp:git"))),
        (2, FeatureAction::Show(Shown::Package(item("mcp:git")))),
        (3, FeatureAction::TestConnection { item: item("mcp:git"), part: None }),
        (5, FeatureAction::Uninstall(item("mcp:git"))),
    ] {
        tap(&mut rt, &menu);
        rt.frame(1.0);
        assert_eq!(press(&mut rt, &menu_item_key(&menu, at)), Some(action));
    }
}

/// A card says what is wrong and has the button that helps; one that works says nothing.
/// A package that runs its own code says so wherever it is listed and on its page, and no other does.
#[test]
fn a_package_that_runs_code_without_a_sandbox_is_labelled() {
    let mut props = full();
    props.installed[0].runs_code = true;
    let label = |of: &str| format!("{of}:runs-code");
    let keys: Vec<_> = props.installed.iter().map(|package| installed_key(&package.item)).collect();
    let rt = runtime(props.clone());
    assert_eq!(a11y(&rt, &label(&keys[0])).label(), Some("运行代码 · 无沙盒"));
    assert!(keys[1..].iter().all(|key| absent(&rt, &label(key))));
    for (at, runs) in [(0, true), (1, false)] {
        props.shown = Shown::Package(props.installed[at].item.clone());
        assert_eq!(!absent(&runtime(props.clone()), &label("customization/detail")), runs, "{at}");
    }
}

#[test]
fn a_card_says_what_its_package_waits_for_and_how_to_go_on() {
    let key = installed_key(&item("mcp:git"));
    let shown = |package: InstalledPackage| runtime(ViewProps { installed: vec![package], ..ViewProps::default() });
    let of = |status| connector("mcp:git", "Git", status);
    for status in [RuntimeStatus::Enabled, RuntimeStatus::Ready] {
        assert!(absent(&shown(of(status)), &format!("{key}:status")), "{status:?}");
    }
    for (status, word) in [
        (RuntimeStatus::Failed, "连接失败"),
        (RuntimeStatus::Disabled, "已关闭"),
        (RuntimeStatus::PendingReload, "正在生效"),
        (RuntimeStatus::NotLoaded, "上次未能生效"),
        (RuntimeStatus::NeedsAuth, "需要登录"),
        (RuntimeStatus::NeedsConsent, "需要确认"),
        (RuntimeStatus::NeedsProjectTrust, "需要确认"),
        (RuntimeStatus::Quarantined, "启动异常"),
    ] {
        assert_eq!(says(&shown(of(status)), &format!("{key}:status")).1, word, "{status:?}");
    }
    let mut rt = shown(of(RuntimeStatus::NeedsAuth));
    let sign_in = FeatureAction::AuthorizeConnector(AccountOf::Package { item: item("mcp:git"), part: None });
    assert_eq!(press(&mut rt, &format!("{key}:authorize")), Some(sign_in));
    let mut rt = shown(of(RuntimeStatus::Quarantined));
    assert_eq!(press(&mut rt, &format!("{key}:reset")), Some(FeatureAction::ResetQuarantine(item("mcp:git"))));
    let waits_for_key = InstalledPackage { has_options: true, ..of(RuntimeStatus::NeedsKey) };
    let mut rt = shown(waits_for_key);
    assert_eq!(says(&rt, &format!("{key}:status")).1, "待配置");
    assert_eq!(press(&mut rt, &format!("{key}:fill")), Some(FeatureAction::OpenOptions(item("mcp:git"))));
}

#[test]
fn a_newer_version_is_named_and_brought_and_a_withdrawn_package_is_told() {
    let key = installed_key(&item("mcp:git"));
    let git =
        InstalledPackage { update: Some(String::from("1.1.0")), ..connector("mcp:git", "Git", RuntimeStatus::Enabled) };
    let gone = InstalledPackage { is_withdrawn: true, ..connector("mcp:old", "旧的", RuntimeStatus::Enabled) };
    let props = ViewProps { installed: vec![git, gone], ..ViewProps::default() };
    let mut rt = runtime(props.clone());
    assert_eq!(says(&rt, &format!("{key}:update")), (A11yRole::Button, String::from("更新到 1.1.0")));
    assert_eq!(press(&mut rt, &format!("{key}:update")), Some(FeatureAction::Update(item("mcp:git"))));
    let all = |items: &[&str]| Some(FeatureAction::UpdateAll(items.iter().map(|id| item(id)).collect()));
    assert_eq!(press(&mut rt, "customization/update-all"), all(&["mcp:git"]));
    let old = item("mcp:old");
    assert_eq!(says(&rt, &format!("{}:gone", installed_key(&old))).1, "已下架");
    let shown = runtime(ViewProps { shown: Shown::Package(old), ..props.clone() });
    assert_eq!(says(&shown, "customization/detail-gone").1, "目录里已没有这个包的说明");

    // All of them is what the channel lists: a package by any of its parts, and once for all of these.
    let mut both = props.clone();
    both.installed.push(InstalledPackage { update: Some(String::from("2.0.0")), ..kit() });
    for (channel, items) in [
        (CustomizationChannel::Connectors, ["mcp:git", "package:kit"].as_slice()),
        (CustomizationChannel::Skills, &["package:kit"]),
        (CustomizationChannel::Packages, &["mcp:git", "package:kit"]),
    ] {
        let mut rt = runtime(ViewProps { channel, ..both.clone() });
        assert_eq!(press(&mut rt, "customization/update-all"), all(items), "{channel:?}");
    }
    let rt = runtime(ViewProps { channel: CustomizationChannel::Skills, ..props.clone() });
    assert!(absent(&rt, "customization/update-all"), "it lists none of them");

    let current = ViewProps { installed: vec![connector("mcp:git", "Git", RuntimeStatus::Enabled)], ..props };
    let rt = runtime(current.clone());
    assert!(absent(&rt, "customization/update-all") && absent(&rt, &format!("{key}:update")));
    assert_eq!(intent_action(&current, UiIntent::Choose { listbox: INSTALLED_UPDATE, index: 0 }), None);
}

/// The agents of the engine are hidden, switched off, given other words and brought back from their cards.
#[test]
fn the_agents_of_the_engine_are_changed_from_their_cards() {
    let key = |name: &str| builtin_key(&Builtin::Agent(name.to_owned()));
    let mut rt = runtime(on(CustomizationChannel::Agents));
    let menu = format!("{}:menu", key("plan"));
    assert_eq!(says(&rt, &menu), (A11yRole::Button, String::from("管理 plan")));
    assert_eq!(says(&rt, &format!("{}:from", key("plan"))).1, "系统内置");
    assert_eq!(opened_menu(&mut rt, &menu), ["隐藏", "禁用", "自定义", "恢复默认设置"]);
    let changed = |change| Some(FeatureAction::ChangeBuiltin(change));
    let hide = |is_hidden| changed(BuiltinChange::Hide { agent: String::from("plan"), is_hidden });
    assert_eq!(press(&mut rt, &menu_item_key(&menu, 0)), hide(true));
    let open = |dialog| Some(FeatureAction::Open(dialog));
    let plan = BuiltinChange::Disable { agent: String::from("plan"), is_disabled: true };
    for (at, action) in [(1, changed(plan)), (2, open(PageDialog::Rewrite(3))), (4, open(PageDialog::Defaults))] {
        tap(&mut rt, &menu);
        rt.frame(1.0);
        assert_eq!(press(&mut rt, &menu_item_key(&menu, at)), action);
    }

    // The one the engine works with is not switched off without a word.
    let menu = format!("{}:menu", key("build"));
    opened_menu(&mut rt, &menu);
    assert_eq!(press(&mut rt, &menu_item_key(&menu, 1)), open(PageDialog::DisableDefault));
    let mut rt = runtime(ViewProps { dialog: Some(PageDialog::DisableDefault), ..full() });
    assert_eq!(says(&rt, "customization/builtin-disable-default").1, "禁用 build？");
    let build = BuiltinChange::Disable { agent: String::from("build"), is_disabled: true };
    assert_eq!(press(&mut rt, "customization/builtin-disable-default:confirm"), changed(build));
    let mut rt = runtime(ViewProps { dialog: Some(PageDialog::Defaults), ..full() });
    assert_eq!(press(&mut rt, "customization/builtin-defaults:confirm"), changed(BuiltinChange::Defaults));

    // What was changed stands in the place of what it does, and the same press takes it back.
    let mut props = on(CustomizationChannel::Agents);
    let own = &mut props.builtin[3];
    (own.is_hidden, own.is_disabled, own.text) = (true, true, Some(String::from("先问")));
    let page = view(&props);
    let row = page.component::<DirectoryRow>(&key("plan")).unwrap();
    assert_eq!(
        (row.description.clone(), row.is_dimmed),
        (Some(String::from("已隐藏 · 已禁用 · 已自定义").into()), true)
    );
    let mut rt = runtime(props);
    let menu = format!("{}:menu", key("plan"));
    assert_eq!(opened_menu(&mut rt, &menu), ["取消隐藏", "启用", "自定义", "恢复默认设置"]);
    assert_eq!(press(&mut rt, &menu_item_key(&menu, 0)), hide(false));
}

#[test]
fn a_command_of_the_engine_gets_the_words_of_the_user() {
    let review = Builtin::Command(String::from("review"));
    let menu = format!("{}:menu", builtin_key(&review));
    let mut rt = runtime(on(CustomizationChannel::Skills));
    assert_eq!(opened_menu(&mut rt, &menu), ["自定义"]);
    assert_eq!(press(&mut rt, &menu_item_key(&menu, 0)), Some(FeatureAction::Open(PageDialog::Rewrite(5))));

    let dialog = Some(PageDialog::Rewrite(5));
    let mut props =
        ViewProps { dialog, builtin_text: String::from("只看安全问题"), ..on(CustomizationChannel::Skills) };
    props.builtin[5].text = Some(String::from("旧的"));
    let mut rt = runtime(props.clone());
    assert_eq!(says(&rt, "customization/builtin").1, "自定义 /review");
    assert_eq!(a11y(&rt, BUILTIN_TEXT_KEY).label(), Some("命令模板（留空恢复默认）"));
    let saved = BuiltinChange::Rewrite { ability: review, text: String::from("只看安全问题") };
    assert_eq!(press(&mut rt, BUILTIN_SAVE_KEY), Some(FeatureAction::ChangeBuiltin(saved)));
    let mut rt = runtime(ViewProps { dialog: None, ..props });
    assert_eq!(opened_menu(&mut rt, &menu), ["编辑自定义内容"]);
}

/// What came with no package stands with what is installed, tells how it is, and is switched and removed there.
#[test]
fn what_the_user_wrote_themselves_stands_with_what_is_installed_and_is_switched_and_removed_there() {
    let connector = |name: &str| Written::Connector(name.to_owned());
    let agent = |name: &str| Written::Agent(name.to_owned());
    let installed = |channel| groups(&with_own(on(channel))).swap_remove(0).2;
    let of_packages = ["customization/installed/all/mcp:mine", "customization/installed/all/package:kit/mcp:库"];
    let own = ["docs", "search"].map(|name| written_key(&connector(name)));
    assert_eq!(installed(CustomizationChannel::Connectors), [of_packages.map(String::from), own].concat());
    let agents = installed(CustomizationChannel::Agents);
    assert_eq!(
        agents[1..3],
        ["reviewer", "writer"].map(|name| written_key(&agent(name))),
        "before those of the engine"
    );
    for channel in [CustomizationChannel::Skills, CustomizationChannel::Packages] {
        assert_eq!(groups(&with_own(on(channel))), groups(&on(channel)), "{channel:?} has none of them");
    }

    // How a connector is stands in its line, or in the mark beside its name where something is the matter.
    let row = |status, failed_at| {
        let mut props = with_own(full());
        (props.written[0].status, props.written[0].failed_at) = (status, failed_at);
        let row = view(&props).component::<DirectoryRow>(&written_key(&connector("docs"))).unwrap().clone();
        let rt = runtime(props);
        let mark = format!("{}:status", written_key(&connector("docs")));
        (row.description, if absent(&rt, &mark) { String::new() } else { says(&rt, &mark).1 })
    };
    let line = |message: Message| Some(ChoiceLabel::from(message));
    let quiet = String::new();
    assert_eq!(row(RuntimeStatus::Ready, None), (line(Message::CustomizationWrittenReady), quiet.clone()));
    assert_eq!(row(RuntimeStatus::Enabled, None), (line(Message::CustomizationStatusEnabled), quiet));
    assert_eq!(row(RuntimeStatus::Disabled, None), (None, String::from("已关闭")));
    assert_eq!(row(RuntimeStatus::NeedsAuth, None), (None, String::from("需要登录")));
    let refused = Some(Message::CustomizationFailureAppClosed);
    assert_eq!(row(RuntimeStatus::Failed, refused).0, refused.map(ChoiceLabel::from));
    assert_eq!(row(RuntimeStatus::Failed, None), (None, String::from("连接失败")));

    let mut rt = runtime(with_own(full()));
    assert!(absent(&rt, &open_key(&written_key(&connector("docs")))), "it has no page");
    let menu = |entry: &Written| format!("{}:menu", written_key(entry));
    let docs = menu(&connector("docs"));
    assert_eq!(says(&rt, &docs), (A11yRole::Button, String::from("管理 docs")));
    assert_eq!(opened_menu(&mut rt, &docs), ["开启", "移除"]);
    let switched = |entry: &Written, enabled| Some(FeatureAction::ToggleWritten { entry: entry.clone(), enabled });
    assert_eq!(press(&mut rt, &menu_item_key(&docs, 0)), switched(&connector("docs"), false));
    opened_menu(&mut rt, &docs);
    let removed = |entry: &Written| Some(FeatureAction::RemoveWritten(entry.clone()));
    assert_eq!(press(&mut rt, &menu_item_key(&docs, 2)), removed(&connector("docs")));
    let search = menu(&connector("search"));
    opened_menu(&mut rt, &search);
    assert_eq!(press(&mut rt, &menu_item_key(&search, 0)), switched(&connector("search"), true));

    // An agent says what it is for, and has a page.
    let mut rt = runtime(with_own(on(CustomizationChannel::Agents)));
    let page = view(&rt.state.props);
    let line = |name: &str| page.component::<DirectoryRow>(&written_key(&agent(name))).unwrap().description.clone();
    assert_eq!(line("reviewer"), Some(String::from("出门前再看一遍").into()));
    assert_eq!(line("writer"), Some(Message::CustomizationNoDescription.into()));
    let key = written_key(&agent("reviewer"));
    assert_eq!(says(&rt, &format!("{key}:from")).1, "自建");
    let opened = || Some(FeatureAction::Show(Shown::Written(String::from("reviewer"))));
    assert_eq!(press(&mut rt, &open_key(&key)), opened());
    for (entry, words, is_on) in [("reviewer", "停用", true), ("writer", "启用", false)] {
        let (entry, menu) = (agent(entry), menu(&agent(entry)));
        assert_eq!(opened_menu(&mut rt, &menu), ["查看详情", words, "移除"]);
        assert_eq!(press(&mut rt, &menu_item_key(&menu, 1)), switched(&entry, !is_on));
        opened_menu(&mut rt, &menu);
        assert_eq!(press(&mut rt, &menu_item_key(&menu, 3)), removed(&entry));
    }
    opened_menu(&mut rt, &menu(&agent("reviewer")));
    assert_eq!(press(&mut rt, &menu_item_key(&menu(&agent("reviewer")), 0)), opened());
    let gone = UiIntent::Choose { listbox: WRITTEN_REMOVE, index: 4 };
    assert_eq!(intent_action(&rt.state.props, gone), None);
}

/// A service the user added themselves is signed in to in its row, and its menu has the account they are signed in with.
#[test]
fn whoever_added_a_connector_themselves_signs_in_to_it_in_its_row_and_sees_to_the_account_in_its_menu() {
    let key = written_key(&Written::Connector(String::from("docs")));
    let (menu, authorize) = (format!("{key}:menu"), format!("{key}:authorize"));
    let shown = |status, wants_sign_in, is_signed_in, is_unconfirmed| {
        let mut props = with_own(full());
        let docs = WrittenView { status, wants_sign_in, is_signed_in, is_unconfirmed, ..props.written[0].clone() };
        props.written[0] = docs;
        runtime(props)
    };
    let of = || AccountOf::Written(String::from("docs"));
    let mut rt = shown(RuntimeStatus::NeedsAuth, true, false, false);
    assert_eq!(says(&rt, &format!("{key}:status")).1, "需要登录");
    assert_eq!(says(&rt, &authorize), (A11yRole::Button, String::from("登录")));
    assert_eq!(press(&mut rt, &authorize), Some(FeatureAction::AuthorizeConnector(of())));
    assert_eq!(opened_menu(&mut rt, &menu), ["开启", "移除"]);
    // Which menu is open is remembered beyond the page that is drawn here.
    tap(&mut rt, &menu);

    let mut rt = shown(RuntimeStatus::Ready, false, true, false);
    assert!(absent(&rt, &authorize), "nobody asks for it");
    for (at, action) in [(1, FeatureAction::ChangeConnectorAccount(of())), (2, FeatureAction::SignOutConnector(of()))] {
        assert_eq!(opened_menu(&mut rt, &menu), ["开启", "切换账户", "退出登录", "移除"]);
        assert_eq!(press(&mut rt, &menu_item_key(&menu, at)), Some(action));
    }

    // They signed out, which its service did not confirm.
    let line =
        |rt: &Runtime<Window>| view(&rt.state.props).component::<DirectoryRow>(&key).unwrap().description.clone();
    let left = || Some(ChoiceLabel::from(Message::ConnectorAccountUnconfirmed));
    for (is_unconfirmed, told) in [(true, left()), (false, None)] {
        let rt = shown(RuntimeStatus::NeedsAuth, true, false, is_unconfirmed);
        assert_eq!(line(&rt), told);
        assert!(!absent(&rt, &authorize), "they can sign in again");
    }
    // Or they changed the account. Its row says so however the connector is by then, after what it failed at.
    for status in [RuntimeStatus::Ready, RuntimeStatus::Enabled, RuntimeStatus::PendingReload, RuntimeStatus::Failed] {
        assert_eq!(line(&shown(status, false, true, true)), left(), "{status:?}");
    }
    let mut rt = shown(RuntimeStatus::Failed, false, true, true);
    rt.state.props.written[0].failed_at = Some(Message::CustomizationFailureProgram);
    let both = "缺少启动它需要的程序 · 原来的账户已在本机退出登录，但服务没有确认收回授权，可到该服务的账户里撤销";
    assert_eq!(line(&rt), Some(both.to_owned().into()));
}

/// How the start of a connector goes is said in its row alone. One that stopped is marked as well, has the button that
/// helps, and what is written down of it folded below.
#[test]
fn the_start_of_a_connector_is_told_in_its_row_with_what_helps_once_it_stopped() {
    let key = written_key(&Written::Connector(String::from("docs")));
    // Its line, and whether that says what is wrong.
    let line = |rt: &Runtime<Window>| {
        let page = view(&rt.state.props);
        let row = page.component::<DirectoryRow>(&key).unwrap();
        (row.description.clone(), row.is_in_trouble)
    };
    let [mark, help, details, menu] = ["status", "help", "details", "menu"].map(|part| format!("{key}:{part}"));
    let text = format!("{details}-text");

    let rt = runtime(starting("正在连接", RuntimeStatus::PendingReload, None));
    assert_eq!(line(&rt), (Some(String::from("正在连接").into()), false));
    assert!([&mark, &help, &details].iter().all(|key| absent(&rt, key)), "there is nothing to do but wait");

    let stopped = "下载没有完成，检查网络后重试";
    let mut rt = runtime(starting(stopped, RuntimeStatus::Failed, told_of(Some(Message::CommonRetry))));
    assert_eq!(line(&rt), (Some(stopped.to_owned().into()), true));
    assert!(absent(&rt, &mark), "its line says more than a mark beside its name");
    assert_eq!(says(&rt, &help), (A11yRole::Button, String::from("重试")));
    assert_eq!(press(&mut rt, &help), Some(FeatureAction::HelpStart(start_of())));
    assert_eq!(opened_menu(&mut rt, &menu), ["开启", "移除"], "it is switched and removed as before");

    let rt = runtime(starting("需要填写密钥 · TOKEN", RuntimeStatus::Failed, told_of(None)));
    assert!(absent(&rt, &help), "nothing here helps");
    let pressed = UiIntent::Choose { listbox: start::HELP, index: 0 };
    assert_eq!(intent_action(&rt.state.props, pressed), None);
    assert!(rt.find(&fold_key(&details)).is_some());
    assert_eq!(rt.find(&format!("{text}:line1")), None, "it is folded");
    let page = view(&rt.state.props);
    assert_eq!(
        page.component::<CodeView>(&text).map(|text| Arc::clone(&text.code)),
        told_of(None).map(|at| at.details)
    );
}

/// The page of an agent the user wrote themselves is that of any other agent, with whom it works for.
#[test]
fn the_page_of_an_agent_of_the_users_own_tells_what_it_says_of_itself() {
    let part = PartText {
        instruction: String::from("读两遍。"),
        mode: Some(Message::CustomizationModeSubagent),
        turns: Some(12),
        rules: vec![rule("edit", ToolRule::Denied)],
        ..PartText::default()
    };
    let shown = |name: &str| with_own(showing(Shown::Written(name.to_owned())));
    let mut rt = runtime(ViewProps { part, ..shown("reviewer") });
    for (fact, words) in [
        ("from", "自建"),
        ("status", "已启用"),
        ("mode", "由其它助手调用"),
        ("model", "模型：跟随当前对话"),
        ("turns", "最多 12 轮"),
        ("scope", "生效范围：我的所有项目"),
    ] {
        assert_eq!(says(&rt, &format!("customization/detail-{fact}")).1, words);
    }
    assert!(!absent(&rt, "customization/part-text"));
    let reviewer = Written::Agent(String::from("reviewer"));
    let off = FeatureAction::ToggleWritten { entry: reviewer.clone(), enabled: false };
    assert_eq!(press(&mut rt, "customization/detail-switch"), Some(off));
    assert_eq!(opened_menu(&mut rt, "customization/detail:menu"), ["移除"]);
    let removed = press(&mut rt, &menu_item_key("customization/detail:menu", 0));
    assert_eq!(removed, Some(FeatureAction::RemoveWritten(reviewer)));

    let rt = runtime(shown("writer"));
    assert_eq!(says(&rt, "customization/detail-status").1, "已停用");
    assert_eq!(says(&rt, "customization/part-empty").1, "这个助手没有写角色设定");
    // One that is there no more leaves the list in its place.
    assert!(!absent(&runtime(shown("gone")), SEARCH_KEY));
}

/// The channels that list what the user wrote say why it does not count, with what lets them mend it. That there is
/// nothing of it is said only where that is known.
#[test]
fn a_configuration_that_does_not_count_is_told_where_the_user_looks_for_what_is_in_it() {
    let shown = |channel, is_unknown| {
        let written_unread = Some(UnreadView { why: String::from(NOT_LOADED), is_unknown });
        ViewProps { channel, ledger: Reading::Known, written_unread, ..ViewProps::default() }
    };
    let title = |props: &ViewProps| {
        let page = view(props);
        page.component::<InlineNotice>(UNREAD_KEY).map(|notice| (notice.title.clone(), notice.words.clone()))
    };
    let unknown = Some(ChoiceLabel::from(Message::CustomizationOwnUnread));
    let why = || ChoiceLabel::from(String::from(NOT_LOADED));
    for (channel, is_told) in [
        (CustomizationChannel::Connectors, true),
        (CustomizationChannel::Agents, true),
        (CustomizationChannel::Skills, false),
        (CustomizationChannel::Packages, false),
    ] {
        assert_eq!(title(&shown(channel, true)), is_told.then(|| (unknown.clone(), why())), "{channel:?}");
        assert_eq!(title(&shown(channel, false)), is_told.then(|| (None, why())), "{channel:?}");
        assert_eq!(title(&ViewProps { written_unread: None, ..shown(channel, true) }), None);
    }
    let says_none =
        |is_unknown| !absent(&runtime(shown(CustomizationChannel::Connectors, is_unknown)), "customization/empty");
    assert_eq!([true, false].map(says_none), [false, true]);

    // A search for what cannot be read finds nothing: the page says so there too.
    let mut rt = runtime(ViewProps { search: String::from("docs"), ..shown(CustomizationChannel::Connectors, true) });
    assert_eq!(press(&mut rt, "customization/configuration-open"), Some(FeatureAction::OpenConfiguration));
    let late = UiIntent::Command(written::CONFIGURATION_OPEN);
    assert_eq!(intent_action(&full(), late), None, "it is mended by now");
}

#[test]
fn the_catalog_is_asked_again_from_the_head_of_the_list() {
    let mut rt = runtime(full());
    assert_eq!(says(&rt, "customization/refresh"), (A11yRole::Button, String::from("检查更新")));
    assert_eq!(press(&mut rt, "customization/refresh"), Some(FeatureAction::RefreshCatalog));
    let rt = runtime(ViewProps { is_checking: true, ..full() });
    assert_eq!(says(&rt, "customization/refresh").1, "检查中…");
    assert!(a11y(&rt, "customization/refresh").is_disabled());
    let nothing = runtime(ViewProps { installed: Vec::new(), ..full() });
    assert!(absent(&nothing, "customization/refresh"), "nothing is installed that could be newer");
    let nothing = || ViewProps { installed: Vec::new(), offers: Vec::new(), ..full() };
    assert!(!absent(&runtime(nothing()), "customization/empty"));
    assert!(absent(&runtime(with_own(nothing())), "customization/empty"), "what the user wrote is there");
}

#[test]
fn one_package_is_checked_alone_from_its_menu_and_says_so_where_it_stands() {
    let key = installed_key(&item("mcp:mine"));
    let menu = format!("{key}:menu");
    let of = |change: fn(&mut InstalledPackage), is_checking: bool| {
        let mut props = ViewProps { is_checking, ..full() };
        change(&mut props.installed[1]);
        runtime(props)
    };
    let mut rt = of(|_| {}, false);
    let at = opened_menu(&mut rt, &menu).iter().position(|label| label == "检查更新").unwrap();
    let check = menu_item_key(&menu, at);
    assert_eq!(press(&mut rt, &check), Some(FeatureAction::Check(item("mcp:mine"))));
    let mut rt = of(|package| package.is_checking = true, true);
    assert_eq!(says(&rt, &format!("{key}:status")).1, "正在检查更新");
    opened_menu(&mut rt, &menu);
    assert!(a11y(&rt, &check).is_disabled(), "it is being checked");
    // Which menu is open is remembered beyond the page that is drawn here.
    tap(&mut rt, &menu);
    let mut rt = of(|package| package.is_busy = true, false);
    opened_menu(&mut rt, &menu);
    assert!(a11y(&rt, &check).is_disabled(), "it is being changed");
}

/// What cannot be read is not taken for nothing: it says so and is read again.
#[test]
fn a_list_that_cannot_be_read_says_so_and_is_read_again() {
    let unread = |ledger, catalog| ViewProps { ledger, catalog, ..ViewProps::default() };
    let mut rt = runtime(unread(Reading::Failed, Reading::Known));
    assert_eq!(press(&mut rt, "customization/unread:retry"), Some(FeatureAction::ReadAgain));
    assert!(absent(&rt, "customization/empty"));
    let mut rt = runtime(unread(Reading::Known, Reading::Failed));
    assert_eq!(press(&mut rt, "customization/catalog-unread:retry"), Some(FeatureAction::RefreshCatalog));
    assert_eq!(says(&rt, "customization/empty").1, "你还没有安装扩展");
    let rt = runtime(unread(Reading::Loading, Reading::Loading));
    assert!(absent(&rt, "customization/empty") && absent(&rt, "customization/catalog-unread"));
}

#[test]
fn a_search_finds_names_and_descriptions_wherever_the_package_is_listed() {
    let search = |words: &str| ViewProps { search: words.to_owned(), ..full() };
    let found = |words: &str| -> Vec<String> {
        let page = view(&search(words));
        let list = page.find("customization/found").map(Node::children).unwrap_or_default();
        list.iter().map(|card| card.key().to_owned()).collect()
    };
    assert_eq!(found(" git "), ["customization/installed/all/mcp:git"]);
    assert_eq!(found("网页 的说明"), ["customization/offer/mcp:web"]);
    // The page of the connectors does not list it, and it is installed all the same.
    assert_eq!(found("项目规范"), ["customization/installed/project/package:own"]);
    let skills = ViewProps { search: String::from("/REV"), ..on(CustomizationChannel::Skills) };
    let page = view(&skills);
    let review = page.find("customization/found").unwrap().children();
    assert_eq!(review.iter().map(Node::key).collect::<Vec<_>>(), ["customization/builtin/command:review"]);
    let of_mine = |channel, words: &str| {
        let page = view(&with_own(ViewProps { search: words.to_owned(), ..on(channel) }));
        let found = page.find("customization/found").map(Node::children).unwrap_or_default();
        found.iter().map(|card| card.key().to_owned()).collect::<Vec<_>>()
    };
    let docs = written_key(&Written::Connector(String::from("docs")));
    assert_eq!(of_mine(CustomizationChannel::Connectors, "doc"), [docs]);
    let reviewer = written_key(&Written::Agent(String::from("reviewer")));
    assert_eq!(of_mine(CustomizationChannel::Agents, "再看一遍"), [reviewer]);
    // What another channel lists of the catalog is found from every one of them.
    assert_eq!(found("构建"), ["customization/offer/skill:build"]);
    let tasks = ViewProps { search: String::from("research"), ..on(CustomizationChannel::Skills) };
    let page = view(&tasks);
    let tasks = page.find("customization/found").unwrap().children();
    assert_eq!(tasks.iter().map(Node::key).collect::<Vec<_>>(), ["customization/offer/package:cloud/cloud:research"]);
    let mut rt = runtime(search("没有的东西"));
    assert_eq!(press(&mut rt, &clear_key(SEARCH_KEY)), Some(FeatureAction::ClearSearch));
}

#[test]
fn the_page_of_a_package_switches_updates_and_removes_it_and_leads_back() {
    let mut rt = runtime(showing(Shown::Package(item("package:kit"))));
    assert_eq!(says(&rt, "customization/detail-status").1, "已启用");
    assert_eq!(says(&rt, "customization/detail-scope").1, "生效范围：我的所有项目");
    assert_eq!(says(&rt, "customization/detail-version").1, "v1.0.0");
    let switch = "customization/installed/all/package:kit/mcp:库:switch";
    let node = a11y(&rt, switch);
    assert_eq!((node.role(), node.label()), (A11yRole::Switch, Some("启用 库")));
    assert_eq!(format!("{:?}", node.toggled()), "Some(True)");
    let (kit, part) = (item("package:kit"), String::from("mcp:库"));
    assert_eq!(press(&mut rt, switch), Some(FeatureAction::TogglePart { item: kit.clone(), part, enabled: false }));
    let tested = "customization/installed/all/package:kit/mcp:库:test";
    let test = FeatureAction::TestConnection { item: kit.clone(), part: Some(String::from("mcp:库")) };
    assert_eq!(press(&mut rt, tested), Some(test));
    let menu = "customization/detail:menu";
    assert_eq!(opened_menu(&mut rt, menu), ["开启", "检查更新", "连接测试", "移除"], "it does not lead to itself");
    assert_eq!(press(&mut rt, &menu_item_key(menu, 4)), Some(FeatureAction::Uninstall(kit.clone())));

    let mut rt = runtime(ViewProps { tab: PageTab::At(2), ..showing(Shown::Package(kit.clone())) });
    let skill = "customization/installed/all/package:kit/skill:提交";
    let shown = Shown::Part { item: kit, part: String::from("skill:提交"), from_package: true };
    assert_eq!(press(&mut rt, &open_key(skill)), Some(FeatureAction::Show(shown)));
    let back = UiIntent::Command(BACK);
    assert_eq!(intent_action(&rt.state.props, back), Some(FeatureAction::Show(Shown::List)));

    // One that is gone meanwhile leaves the list.
    let gone = showing(Shown::Package(item("mcp:removed")));
    assert_eq!(groups(&gone), groups(&full()));
}

/// Of several connectors each says how it is itself, and its button is for that one.
#[test]
fn each_connector_of_a_package_says_how_it_is_and_offers_what_gets_it_going() {
    let of = |name: &str, status| {
        let needs = match status {
            RuntimeStatus::NeedsKey => Some(ConnectorNeed::Key),
            RuntimeStatus::NeedsAuth => Some(ConnectorNeed::SignIn),
            _ => None,
        };
        let failed_at = (status == RuntimeStatus::Failed).then_some(Message::CustomizationFailureProgram);
        let transport = ConnectorTransport::Http;
        let connector =
            ConnectorView { transport, status, needs, is_signed_in: false, is_unconfirmed: false, failed_at };
        PartView { connector: Some(connector), ..part(PartKind::Connector, name) }
    };
    let parts = vec![
        of("库", RuntimeStatus::Ready),
        of("新的", RuntimeStatus::Enabled),
        of("笔记", RuntimeStatus::NeedsAuth),
        of("地图", RuntimeStatus::NeedsKey),
        of("视频", RuntimeStatus::Failed),
        PartView { is_on: false, ..of("旧的", RuntimeStatus::Failed) },
    ];
    let shown = |status, parts: &[PartView]| {
        let package =
            InstalledPackage { status, has_options: true, ..installed("package:kit", "工具箱", parts.to_vec()) };
        let shown = Shown::Package(item("package:kit"));
        runtime(ViewProps { shown, installed: vec![package], ..ViewProps::default() })
    };
    let key = |name: &str| format!("customization/installed/all/package:kit/mcp:{name}");
    let mut rt = shown(RuntimeStatus::NeedsAuth, &parts);
    for (name, word) in [
        ("库", "已就绪"),
        ("新的", "已启用"),
        ("笔记", "需要登录"),
        ("地图", "待配置"),
        ("视频", "连接失败"),
        ("旧的", "已关闭"),
    ] {
        assert_eq!(says(&rt, &format!("{}:status", key(name))).1, word, "{name}");
    }
    let (kit, of) = (item("package:kit"), |name: &str| Some(format!("mcp:{name}")));
    let notes = AccountOf::Package { item: kit.clone(), part: of("笔记") };
    for (name, button, action) in [
        ("库", "test", FeatureAction::TestConnection { item: kit.clone(), part: of("库") }),
        ("笔记", "authorize", FeatureAction::AuthorizeConnector(notes)),
        ("地图", "fill", FeatureAction::OpenOptions(kit.clone())),
        ("视频", "test", FeatureAction::TestConnection { item: kit.clone(), part: of("视频") }),
    ] {
        assert_eq!(press(&mut rt, &format!("{}:{button}", key(name))), Some(action), "{name}");
    }
    assert!(absent(&rt, &format!("{}:test", key("旧的"))), "one that is off is not tested");
    let because = "本次测试失败：缺少启动它需要的程序";
    let told = |name: &str| view(&rt.state.props).component::<SettingRow>(&key(name)).unwrap().description.clone();
    assert_eq!(told("视频"), Some(because.to_owned().into()));
    assert_eq!(told("旧的"), Some(String::from("旧的 的用途").into()));

    // The word of the package is its own, whatever its parts say.
    for (status, word) in
        [(RuntimeStatus::Failed, "连接失败"), (RuntimeStatus::Ready, "已就绪"), (RuntimeStatus::Enabled, "已启用")]
    {
        assert_eq!(says(&shown(status, &parts), "customization/detail-status").1, word);
    }
}

/// Before anybody is signed in to a connector, and once its service asks for that again, it is as any other.
#[test]
fn whoever_is_signed_in_to_a_connector_changes_the_account_there_or_leaves_it() {
    let of = |needs, is_signed_in| {
        let (transport, status) = (ConnectorTransport::Http, RuntimeStatus::Ready);
        ConnectorView { transport, status, needs, is_signed_in, is_unconfirmed: false, failed_at: None }
    };
    let page = |connector| {
        let connector = PartView { connector: Some(connector), ..part(PartKind::Connector, "库") };
        let installed = vec![installed("package:kit", "工具箱", vec![connector])];
        runtime(ViewProps { shown: Shown::Package(item("package:kit")), installed, ..ViewProps::default() })
    };
    let shown = |needs, is_signed_in| page(of(needs, is_signed_in));
    let row = "customization/installed/all/package:kit/mcp:库";
    let menu = format!("{row}:account");
    let mut rt = shown(None, true);
    assert_eq!(says(&rt, &menu), (A11yRole::Button, String::from("库账户操作")));
    assert!(absent(&rt, &format!("{row}:test")), "the menu has that");
    let (kit, part) = (item("package:kit"), Some(String::from("mcp:库")));
    let account = AccountOf::Package { item: kit.clone(), part: part.clone() };
    let does = [
        FeatureAction::TestConnection { item: kit, part },
        FeatureAction::ChangeConnectorAccount(account.clone()),
        FeatureAction::SignOutConnector(account),
    ];
    for (at, action) in does.into_iter().enumerate() {
        assert_eq!(opened_menu(&mut rt, &menu), ["连接测试", "切换账户", "退出登录"]);
        assert_eq!(press(&mut rt, &menu_item_key(&menu, at)), Some(action));
    }
    for (needs, is_signed_in, button) in [(None, false, "test"), (Some(ConnectorNeed::SignIn), true, "authorize")] {
        let rt = shown(needs, is_signed_in);
        assert!(absent(&rt, &menu) && !absent(&rt, &format!("{row}:{button}")), "{needs:?}");
    }

    // What a test failed at comes first, which one that is off has not. That its service did not confirm that it took the
    // account back stands there all the same.
    let left = ConnectorView { is_unconfirmed: true, ..of(Some(ConnectorNeed::SignIn), false) };
    let why = Some(Message::CustomizationFailureProgram);
    let text = |words: &str| ChoiceLabel::from(words.to_owned());
    for (connector, words) in [
        (left, Message::ConnectorAccountUnconfirmed.into()),
        (
            ConnectorView { failed_at: why, ..left },
            text(
                "本次测试失败：缺少启动它需要的程序 · 原来的账户已在本机退出登录，但服务没有确认收回授权，可到该服务的账户里撤销",
            ),
        ),
        (of(Some(ConnectorNeed::SignIn), false), text("库 的用途")),
    ] {
        let rt = page(connector);
        let told = view(&rt.state.props).component::<SettingRow>(row).unwrap().description.clone();
        assert_eq!(told, Some(words));
        assert!(!absent(&rt, &format!("{row}:authorize")), "they can sign in again");
    }
}

/// The only part of a package is switched with it: a package that is on and does nothing would say it works.
#[test]
fn the_only_part_of_a_package_is_switched_with_the_package() {
    let mut rt = runtime(showing(Shown::Package(item("mcp:git"))));
    let off = FeatureAction::ToggleEnabled { item: item("mcp:git"), enabled: false };
    assert_eq!(press(&mut rt, "customization/installed/all/mcp:git/mcp:Git:switch"), Some(off));
}

#[test]
fn the_page_of_a_skill_tells_its_text_its_files_and_where_it_is_from() {
    let text = PartText {
        instruction: String::from("# 做法\n\n先看，再改。"),
        files: vec![(String::from("scripts/run.sh"), 1536)],
        ..PartText::default()
    };
    let mut rt = runtime(ViewProps { part: text.clone(), ..part_shown("skill:提交", true) });
    assert_eq!(says(&rt, "customization/detail-from").1, "来自 工具箱");
    assert_eq!(says(&rt, "customization/detail-called").1, "调用方式：/提交 或自动调用");
    assert!(!absent(&rt, "customization/part-text"));
    let (kit, part) = (item("package:kit"), String::from("skill:提交"));
    let off = FeatureAction::TogglePart { item: kit.clone(), part, enabled: false };
    assert_eq!(press(&mut rt, "customization/detail-switch"), Some(off));
    let back = intent_action(&rt.state.props, UiIntent::Command(BACK_TO_PACKAGE));
    assert_eq!(back, Some(FeatureAction::Show(Shown::Package(kit))));
    let page = view(&ViewProps { part: text, tab: PageTab::At(1), ..part_shown("skill:提交", true) });
    let file = page.component::<Text>("customization/part-file0").unwrap();
    assert_eq!(file.words, ChoiceLabel::Text("scripts/run.sh".into()));

    let mut rt = runtime(part_shown("agent:审查员", false));
    assert_eq!(says(&rt, "customization/part-empty").1, "这个助手没有写角色设定");
    assert!(absent(&rt, "customization/detail-called"), "an assistant is not called by a command");
    assert_eq!(opened_menu(&mut rt, "customization/detail:menu"), ["查看所属扩展包"]);
}

/// The rows of the table on the page, as they are read.
fn rows(rt: &Runtime<Window>) -> Vec<String> {
    let nodes = rt.accessibility_tree().nodes;
    let rows = nodes.iter().filter(|(_, node)| node.role() == A11yRole::Row);
    rows.filter_map(|(_, node)| node.label().map(str::to_owned)).collect()
}

#[test]
fn the_page_of_an_agent_says_how_it_runs_and_what_it_may_use() {
    let denied = RuleView { pattern: Some(String::from("rm *")), ..rule("bash", ToolRule::Denied) };
    let part = PartText {
        instruction: String::from("你是审查者。"),
        rules: vec![
            rule("mcp__git__log", ToolRule::Asked),
            rule("Read", ToolRule::Allowed),
            denied,
            rule("mcp__web", ToolRule::Allowed),
        ],
        model: Some(String::from("platform/deepseek-v4-pro")),
        effort: Some(String::from("high")),
        memory: Some(String::from("project")),
        turns: Some(12),
        skills: vec![String::from("提交")],
        ..PartText::default()
    };
    let shown = ViewProps { part, ..part_shown("agent:审查员", false) };
    let mut rt = runtime(shown.clone());
    for (fact, words) in [
        ("model", "模型：platform/deepseek-v4-pro"),
        ("effort", "推理：高"),
        ("memory", "记忆：项目级独立记忆"),
        ("turns", "最多 12 轮"),
        ("scope", "生效范围：我的所有项目"),
    ] {
        assert_eq!(says(&rt, &format!("customization/detail-{fact}")).1, words);
    }
    let its = press(&mut rt, "customization/detail-package");
    assert_eq!(its, Some(FeatureAction::Show(Shown::Package(item("package:kit")))));

    let rt = runtime(ViewProps { tab: PageTab::At(1), ..shown.clone() });
    let expected = [
        "工具 权限",
        "内置工具",
        "读取文件 Read 允许",
        "运行命令 bash(rm *) 禁止",
        "git",
        "log mcp__git__log 每次询问",
        "web",
        "全部工具 mcp__web 允许",
    ];
    assert_eq!(rows(&rt), expected, "the engine's own tools come first");

    let rt = runtime(ViewProps { tab: PageTab::At(2), ..shown });
    assert!(!absent(&rt, "customization/part-skill0"));
    let plain = runtime(part_shown("agent:审查员", false));
    assert_eq!(says(&plain, "customization/detail-model").1, "模型：跟随当前对话");
}

/// What stands under the last tab of the page of the package of [`kit`].
fn calls(view: CallsView) -> ViewProps {
    ViewProps { tab: PageTab::Calls, calls: Some(view), ..showing(Shown::Package(item("package:kit"))) }
}

/// Three calls, one of each end.
fn three_calls() -> Vec<CallView> {
    let call = |at: &str, tool: &str, went, took: &str| CallView {
        at: at.to_owned(),
        tool: tool.to_owned(),
        went,
        took: took.to_owned(),
    };
    vec![
        call("今天 09:30", "search", (Message::CustomizationCallRunning, Status::Running), ""),
        call("昨天 18:02", "read", (Message::CustomizationCallDone, Status::Success), "1.2 秒"),
        call("12-20 08:00", "read", (Message::CustomizationCallFailed, Status::Error), "2 分 5 秒"),
    ]
}

/// The last tab of a package with a connector: which of its tools were called, how that went and how long it took.
#[test]
fn a_package_with_a_connector_has_the_calls_of_its_tools_under_the_last_tab() {
    let tab = |index| list_item_key(TABS_KEY, index);
    let mut rt = runtime(showing(Shown::Package(item("package:kit"))));
    assert_eq!(says(&rt, &tab(4)).1, "调用记录");
    assert_eq!(press(&mut rt, &tab(2)), Some(FeatureAction::ShowTab(PageTab::At(2))));
    assert_eq!(press(&mut rt, &tab(4)), Some(FeatureAction::ShowTab(PageTab::Calls)));
    assert!(absent(&rt, "customization/calls"), "the page is not turned to them");
    // Without a connector there is nothing that could be called.
    let own = ItemRef { scope: InstallScope::Project { project_id: project() }, ..item("package:own") };
    let plain = runtime(showing(Shown::Package(own)));
    assert!(!absent(&plain, &tab(0)) && absent(&plain, &tab(1)));

    let three = CallsView { rows: three_calls(), has_more: true, ..CallsView::default() };
    let mut rt = runtime(calls(three.clone()));
    assert_eq!(a11y(&rt, &tab(4)).is_selected(), Some(true));
    let read = [
        "时间 工具 结果 用时",
        "今天 09:30 search 进行中",
        "昨天 18:02 read 成功 1.2 秒",
        "12-20 08:00 read 失败 2 分 5 秒",
    ];
    assert_eq!(rows(&rt), read);
    let page = view(&rt.state.props);
    assert_eq!(
        page.component::<DataTable>("customization/calls").unwrap().footer,
        Some(String::from("最近 3 次").into())
    );
    assert_eq!(press(&mut rt, CALLS_MORE), Some(FeatureAction::Calls(CallsPress::More)));

    let more = |calls_now: CallsView| view(&calls(calls_now)).component::<Button>(CALLS_MORE).map(|more| more.is_busy);
    assert_eq!(more(three.clone()), Some(false));
    assert_eq!(more(CallsView { is_reading: true, ..three.clone() }), Some(true));
    assert_eq!(more(CallsView { has_more: false, ..three }), None, "these are all");
}

/// What the page says while there is none to show, and that what was read stays when the rest could not be.
#[test]
fn calls_that_are_read_that_there_are_none_of_and_that_cannot_be_read_are_told_apart() {
    let there = |view: &CallsView| {
        let rt = runtime(calls(view.clone()));
        ["reading", "none", "unread", "again", "more"].map(|name| !absent(&rt, &format!("customization/calls-{name}")))
    };
    let [none, some] = [Vec::new(), three_calls()].map(|rows| CallsView { rows, ..CallsView::default() });
    assert_eq!(there(&CallsView { is_reading: true, ..none.clone() }), [true, false, false, false, false]);
    assert_eq!(there(&none), [false, true, false, false, false]);
    let unread = CallsView { is_unread: true, ..none };
    assert_eq!(there(&unread), [false, false, true, true, false]);
    let short = CallsView { is_unread: true, has_more: true, ..some };
    assert_eq!(there(&short), [false, false, true, true, false], "the way on is the button beside the reason");
    let mut rt = runtime(calls(short));
    assert_eq!(rows(&rt).len(), 4, "what was read stays");
    assert_eq!(says(&rt, "customization/calls-unread").1, "没能读取调用记录，请重试。");
    assert_eq!(press(&mut rt, CALLS_AGAIN), Some(FeatureAction::Calls(CallsPress::Again)));
}

/// The connectors say that nothing is installed, the packages only when the catalog has nothing either.
#[test]
fn an_empty_place_is_told_where_the_released_client_tells_it() {
    let none = |channel, offers| ViewProps { channel, offers, installed: Vec::new(), ..full() };
    let says_so = |props: &ViewProps| !absent(&runtime(props.clone()), "customization/empty");
    assert!(says_so(&none(CustomizationChannel::Connectors, full().offers)));
    for channel in [CustomizationChannel::Skills, CustomizationChannel::Agents, CustomizationChannel::Packages] {
        assert!(!says_so(&none(channel, full().offers)), "{channel:?}");
    }
    assert!(says_so(&none(CustomizationChannel::Packages, Vec::new())));
}

#[test]
fn the_page_of_a_package_of_the_catalog_tells_what_it_is_before_it_is_installed() {
    let mut props = offer_shown("package:base", None);
    let about = &mut props.offers[6].about;
    (about.licence, about.programs) = (String::from("MIT"), vec![String::from("node"), String::from("git")]);
    let mut rt = runtime(props);
    assert_eq!(says(&rt, "customization/detail-id").1, "package:base");
    assert_eq!(says(&rt, "customization/detail-version").1, "版本 1.0.0");
    assert_eq!(says(&rt, "customization/detail-author").1, "开发者 official");
    assert_eq!(says(&rt, "customization/detail-category").1, "分类 研发");
    assert!(!absent(&rt, "customization/detail-part0") && !absent(&rt, "customization/detail-part1"));
    assert_eq!(press(&mut rt, "customization/offer-start"), Some(FeatureAction::Install(item("package:base"))));

    let mut props = offer_shown("mcp:files", None);
    let about = &mut props.offers[0].about;
    about.keys = vec![String::from("GitHub 令牌")];
    about.parts[0].reach = Some(Reach::Address(String::from("https://api.example.com/mcp?a=1")));
    let page = view(&props);
    let list = page.component::<KeyValueList>("customization/detail-list").unwrap();
    let values: Vec<_> = list.items.values.iter().flatten().cloned().collect();
    for value in
        ["GitHub 令牌", "https://api.example.com/mcp?a=1", "此功能连接远程服务，数据会发送到 api.example.com。"]
    {
        assert!(values.contains(&ChoiceLabel::from(value.to_owned())), "{value}: {values:?}");
    }
    let task = view(&offer_shown("package:cloud", Some("cloud:research")));
    let list = task.component::<KeyValueList>("customization/detail-list").unwrap();
    assert!(list.items.values.contains(&Some("约 10 分钟".to_owned().into())), "{:?}", list.items.values);
}

/// Installed or not, a package that needs the document runtime of the app says whether that is there, and what helps
/// where it is not. No other package speaks of it.
#[test]
fn a_package_that_needs_the_document_runtime_says_whether_it_is_there() {
    let there = "Code Puppy 自带的文档运行环境 ✓";
    let missing = "Code Puppy 自带的文档运行环境 ✗ 缺失";
    for (has_documents, words) in [(None, None), (Some(true), Some(there)), (Some(false), Some(missing))] {
        let mut installed = showing(Shown::Package(item("package:kit")));
        installed.installed[2].about.has_documents = has_documents;
        let mut offered = offer_shown("package:base", None);
        offered.offers[6].about.has_documents = has_documents;

        let page = runtime(installed.clone());
        assert_eq!(absent(&page, "customization/detail-documents"), words.is_none(), "{has_documents:?}");
        if let Some(words) = words {
            assert_eq!(says(&page, "customization/detail-documents").1, words);
        }
        let page = view(&offered);
        let list = page.component::<KeyValueList>("customization/detail-list").unwrap();
        let values: Vec<_> = list.items.values.iter().flatten().collect();
        let is_told = |words: &str| values.contains(&&ChoiceLabel::from(words.to_owned()));
        assert_eq!([there, missing].map(is_told), [there, missing].map(|own| words == Some(own)), "{values:?}");

        for props in [installed, offered] {
            let page = view(&props);
            let helps =
                page.component::<InlineNotice>("customization/detail-no-documents").map(|own| own.words.clone());
            let expected = (has_documents == Some(false)).then_some(Message::CustomizationDocumentsRepair.into());
            assert_eq!(helps, expected, "{has_documents:?}");
        }
    }
}

#[test]
fn the_options_of_a_package_show_what_they_are_set_to_and_of_a_sensitive_one_only_that_it_is() {
    let shown = |value: &str| OptionValue::Shown(value.to_owned());
    let address = OptionRow {
        required: true,
        help: "服务的地址".into(),
        ..option("地址", OptionKind::Text, shown("https://a.example"))
    };
    let options = vec![
        address,
        option("令牌", OptionKind::Text, OptionValue::Hidden),
        option("工作区", OptionKind::Text, OptionValue::Unset),
        option("行数", OptionKind::Number, shown("20")),
        option("只读", OptionKind::Switch, shown("true")),
    ];
    let props = with_options(options);
    let rt = runtime(props.clone());
    let value = |index: usize| a11y(&rt, option_input(index)).value().unwrap_or_default().to_owned();
    assert_eq!([value(0), value(1), value(2), value(3)], ["https://a.example", "••••••", "", "20"]);
    let name = |index: usize| a11y(&rt, option_input(index)).label().unwrap_or_default().to_owned();
    assert!(name(0).starts_with("地址") && a11y(&rt, option_input(0)).is_required());
    assert_eq!(name(1), "令牌");
    let read_only = a11y(&rt, option_switch(4));
    assert_eq!((read_only.label(), format!("{:?}", read_only.toggled())), (Some("只读"), String::from("Some(True)")));
    for props in [ViewProps { shown: Shown::List, ..props.clone() }, with_options(Vec::new())] {
        assert!(absent(&runtime(props), OPTIONS_SAVE), "no package is shown, or it has nothing to set");
    }
}

#[test]
fn only_a_changed_option_can_be_saved_and_a_switch_turns_from_what_it_shows() {
    let live = option("启用", OptionKind::Switch, OptionValue::Unset);
    let save = |props: &ViewProps| {
        let mut rt = runtime(props.clone());
        let disabled = a11y(&rt, OPTIONS_SAVE).is_disabled();
        assert_eq!(disabled, props.options.iter().all(|row| row.draft.is_none()));
        let switched = press(&mut rt, option_switch(0));
        (switched, (!disabled).then(|| press(&mut rt, OPTIONS_SAVE)).flatten())
    };
    let switched = |on| Some(FeatureAction::SwitchOption { key: "option:启用".into(), on });
    assert_eq!(save(&with_options(vec![live.clone()])), (switched(true), None));
    let changed = with_options(vec![OptionRow { draft: Some("true".into()), ..live }]);
    assert_eq!(save(&changed), (switched(false), Some(FeatureAction::SaveOptions(item("package:kit")))));
    let unchanged = with_options(vec![option("启用", OptionKind::Switch, OptionValue::Unset)]);
    assert_eq!(intent_action(&unchanged, UiIntent::Command("customization.options.save")), None);
}

/// What the form has no field for is on the page all the same, and is not taken for changed.
#[test]
fn the_options_beyond_the_fields_of_the_form_are_named() {
    let numbered = |at: usize| option(&format!("选项 {at}"), OptionKind::Text, OptionValue::Shown(at.to_string()));
    let mut options: Vec<OptionRow> = (0..26).map(numbered).collect();
    options[25].draft = Some("x".into());
    let page = view(&with_options(options));
    let beyond = page.component::<Text>(OPTIONS_BEYOND).unwrap();
    assert_eq!(beyond.words, ChoiceLabel::Text("选项 24: 24\n选项 25: x".into()));
    assert!(!page.component::<Button>(OPTIONS_SAVE).unwrap().is_usable());
}

#[test]
fn a_file_is_imported_once_its_path_was_typed() {
    let typed = |path: &str| ViewProps { import_path: path.to_owned(), dialog: Some(PageDialog::Import), ..full() };
    let mut rt = runtime(typed("/home/me/.mcp.json"));
    assert_eq!(a11y(&rt, IMPORT_INPUT_KEY).value(), Some("/home/me/.mcp.json"));
    assert_eq!(press(&mut rt, IMPORT_KEY), Some(FeatureAction::Import));
    assert!(a11y(&runtime(typed("  ")), IMPORT_KEY).is_disabled());
    assert_eq!(intent_action(&typed("  "), UiIntent::Command(IMPORT)), None);
}

/// The file may come from the window of the system instead, which there is one button for wherever the path can be typed.
#[test]
fn the_file_to_import_can_be_chosen_in_the_window_of_the_system() {
    let with = |phase, rows: Vec<ForeignRowView>| ViewProps {
        dialog: Some(PageDialog::Import),
        foreign: ForeignImportView { phase, rows },
        ..full()
    };
    for phase in [ForeignPhase::Idle, ForeignPhase::Loading, ForeignPhase::Ready] {
        let mut rt = runtime(with(phase, Vec::new()));
        assert_eq!(a11y(&rt, IMPORT_CHOOSE_KEY).label(), Some("选择文件…"));
        assert_eq!(press(&mut rt, IMPORT_CHOOSE_KEY), Some(FeatureAction::ChooseImport), "{phase:?}");
    }
    assert!(a11y(&runtime(with(ForeignPhase::Importing, Vec::new())), IMPORT_CHOOSE_KEY).is_disabled());
    assert_eq!(intent_action(&full(), UiIntent::Command(import::IMPORT_CHOOSE)), None, "nobody imports");
}

/// `importAgentTitle` of the released client: each field with what it is here, before anything is installed.
#[test]
fn what_the_fields_of_a_file_become_is_read_before_it_is_installed() {
    let line = |field: &str, words: &str, is_taken| FieldLine {
        field: field.to_owned(),
        words: ChoiceLabel::Text(words.to_owned()),
        is_taken,
    };
    let fields = vec![line("tools", "可用工具：Read, Grep", true), line("color", "未导入不支持的设置：color", false)];
    let asked = ConsentPrompt { runs_code: false, fields, notes: Vec::new(), ..prompt() };
    let props = ViewProps { consent: Some(asked), ..full() };
    assert_eq!(
        consent_items(view(&props).find(CONSENT_KEY).unwrap()),
        ["命令守卫\n运行命令前先检查", "tools → 可用工具：Read, Grep", "未导入不支持的设置：color"]
    );
}

/// Among the connectors the menu begins with one of the user's own (`extension-hub.tsx` of the released client). The form
/// asks for what that kind has, and says at a field what is wrong with it.
#[test]
fn a_connector_of_the_users_own_is_typed_in_a_form() {
    use OwnConnectorField::{Address, Command, Name, Secrets, Settings};
    let form = OwnConnectorView {
        name: String::from("notes"),
        command: String::from("npx -y notes"),
        address: String::from("https://notes.example/mcp"),
        settings: String::from("REGION=cn\nLIMIT=3"),
        secrets: String::from("TOKEN=•••"),
        ..OwnConnectorView::default()
    };
    let typed = |form: &OwnConnectorView| ViewProps {
        own_connector: form.clone(),
        dialog: Some(PageDialog::OwnConnector),
        ..on(CustomizationChannel::Connectors)
    };
    let shown = |form: &OwnConnectorView| {
        let rt = runtime(typed(form));
        let is_shown = |field: &OwnConnectorField| !absent(&rt, field.key());
        let value = |field| (field, a11y(&rt, OwnConnectorField::key(field)).value().unwrap_or_default().to_owned());
        OwnConnectorField::ALL.into_iter().filter(is_shown).map(value).collect::<Vec<_>>()
    };
    let (name, settings) = ((Name, form.name.clone()), (Settings, form.settings.clone()));
    let secrets = (Secrets, form.secrets.clone());
    let command = (Command, form.command.clone());
    assert_eq!(shown(&form), [name.clone(), command, settings.clone(), secrets.clone()]);
    let remote = OwnConnectorView { is_remote: true, ..form.clone() };
    assert_eq!(shown(&remote), [name, (Address, form.address.clone()), settings, secrets]);

    let mut rt = runtime(typed(&form));
    let kind = view(&typed(&remote)).component::<Segmented>(OWN_CONNECTOR_KIND).unwrap().chosen;
    let choose = press(&mut rt, &list_item_key(OWN_CONNECTOR_KIND, 1));
    assert_eq!((choose, kind), (Some(FeatureAction::ChooseConnectorKind { is_remote: true }), Some(1)));
    assert_eq!(press(&mut rt, OWN_CONNECTOR_ADD), Some(FeatureAction::AddConnector));
    // Without a name there is none, and one that is being added is not added again.
    let nameless = OwnConnectorView { name: String::from(" "), ..form.clone() };
    for form in [nameless, OwnConnectorView { is_busy: true, ..form.clone() }] {
        assert!(!view(&typed(&form)).component::<Button>(OWN_CONNECTOR_ADD).unwrap().is_usable());
        assert_eq!(intent_action(&typed(&form), UiIntent::Command("customization.own.add")), None);
    }
    let closed = ViewProps { dialog: None, ..typed(&form) };
    assert_eq!(intent_action(&closed, UiIntent::Command("customization.own.add")), None);

    for refused in [Name, Command, Settings, Secrets] {
        let form = OwnConnectorView { refused: Some((refused, Message::CustomizationOwnRefused)), ..form.clone() };
        let page = view(&typed(&form));
        let error = |field: OwnConnectorField| {
            let line = page.component::<TextField>(field.key()).and_then(|field| field.error.clone());
            line.or_else(|| page.component::<TextArea>(field.key())?.error.clone())
        };
        let told: Vec<_> = OwnConnectorField::ALL.into_iter().filter(|field| error(*field).is_some()).collect();
        assert_eq!((told, error(refused)), (vec![refused], Some(Message::CustomizationOwnRefused.into())));
    }
    let described = view(&typed(&form)).component::<Dialog>("customization/own").unwrap().description.clone();
    assert_eq!(described, Some(Message::CustomizationOwnHint.into()));
}

#[test]
fn the_project_trust_prompt_grants_trust_for_the_open_project() {
    let props = ViewProps { project_trust: Some(ProjectTrust::Offered(project())), ..full() };
    let mut rt = runtime(props);
    assert_eq!(says(&rt, "customization/project-trust").1, "这个项目自带扩展，你允许后才会加载");
    assert_eq!(press(&mut rt, "customization/project-trust-allow"), Some(FeatureAction::GrantProjectTrust(project())));
    assert!(absent(&runtime(full()), "customization/project-trust-allow"));
    // The page of a package that waits for it has it too.
    let mut props = ViewProps { project_trust: Some(ProjectTrust::Offered(project())), ..full() };
    props.installed[3].status = RuntimeStatus::NeedsProjectTrust;
    props.shown = Shown::Package(props.installed[3].item.clone());
    assert!(!absent(&runtime(props), "customization/project-trust-allow"));
    assert_eq!(intent_action(&full(), UiIntent::Command(GRANT_PROJECT_TRUST)), None);
    // Nobody knows what would be trusted in one that cannot be read.
    let unread = ViewProps { project_trust: Some(ProjectTrust::Unread), ..full() };
    let rt = runtime(unread.clone());
    assert_eq!(says(&rt, "customization/project-unread").1, "没能读取这个目录。");
    assert!(absent(&rt, "customization/project-trust-allow"));
    assert_eq!(intent_action(&unread, UiIntent::Command(GRANT_PROJECT_TRUST)), None);
}

fn consent_items(node: &Node) -> Vec<String> {
    let Ok(dialog) = <&ConsentDialog>::try_from(node) else { panic!("no question") };
    let say = I18nCatalog::new(Locale::ZhCn);
    let described = dialog.description.iter();
    described.chain(dialog.items.iter().map(|item| &item.label)).map(|words| list::said(&say, words)).collect()
}

#[test]
fn what_waits_for_consent_is_shown_in_full_and_allowed_or_dismissed() {
    let props = ViewProps { consent: Some(prompt()), ..full() };
    let mut rt = runtime(props.clone());
    let runs_code = I18nCatalog::new(Locale::ZhCn).text(Message::CustomizationRunsCode).to_owned();
    assert_eq!(
        consent_items(view(&props).find(CONSENT_KEY).unwrap()),
        ["命令守卫\n运行命令前先检查", runs_code.as_str(), "commands/a.md: 不支持的字段 model", "hooks.json: 已忽略"]
    );
    let (allow, deny) = (format!("{CONSENT_KEY}:allow"), format!("{CONSENT_KEY}:deny"));
    assert_eq!(a11y(&rt, &allow).label(), Some("同意并继续安装"));
    let allowed = Some(FeatureAction::AllowConsent(item("pkg.guard")));
    assert_eq!(press(&mut rt, &allow), allowed, "the answer is for the entry the prompt shows");
    assert_eq!(press(&mut rt, &deny), Some(FeatureAction::DismissConsent));

    assert!(absent(&runtime(full()), &allow));
    for command in [CONSENT_ALLOW, CONSENT_DISMISS] {
        assert_eq!(intent_action(&full(), UiIntent::Command(command)), None, "nothing is waiting");
    }
}

#[test]
fn an_install_from_a_chat_names_what_goes_where_and_the_answer_is_for_that_one() {
    let mut rt = runtime(asked());
    let items = consent_items(view(&asked()).find(REQUEST_KEY).unwrap());
    assert_eq!(items[..3], ["命令守卫\n运行命令前先检查", "pkg.guard", "/work/repo"]);
    assert_eq!(items.len(), 4, "it runs its own code");
    let request = String::from("install_0001");
    let (confirm, decline) = (format!("{REQUEST_KEY}:allow"), format!("{REQUEST_KEY}:deny"));
    assert_eq!((says(&rt, &confirm).1, says(&rt, &decline).1), ("确认安装".into(), "拒绝安装".into()));
    assert_eq!(press(&mut rt, &confirm), Some(FeatureAction::ConfirmInstall(request.clone())));
    assert_eq!(press(&mut rt, &decline), Some(FeatureAction::DeclineInstall(request)));

    for command in [REQUEST_CONFIRM, REQUEST_DECLINE] {
        assert_eq!(intent_action(&full(), UiIntent::Command(command)), None, "nobody asked");
    }
    let mut everywhere = asked();
    let prompt = everywhere.requested.as_mut().unwrap();
    (prompt.directory, prompt.runs_code) = (None, false);
    prompt.notes = vec![String::from("notify · 当前没有对应触发时机")];
    let items = consent_items(view(&everywhere).find(REQUEST_KEY).unwrap());
    assert_eq!(items[1..], ["pkg.guard", "生效范围：我的所有项目", "notify · 当前没有对应触发时机"]);
}

#[test]
fn each_skill_that_waits_is_allowed_as_shown_or_put_off() {
    let props = ViewProps { requested: None, ..asked() };
    let mut rt = runtime(props.clone());
    let second = props.skills[1].skill.clone();
    assert_eq!(press(&mut rt, "customization/skill1:allow"), Some(FeatureAction::AllowSkill(second.clone())));
    assert_eq!(press(&mut rt, "customization/skill1:later"), Some(FeatureAction::PutOffSkill(second)));
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: SKILL_ALLOW, index: 4 }), None);
    assert!(view(&full()).find("customization/skill-consents").is_none());
}

#[test]
fn what_a_press_ended_in_is_announced() {
    for (look, message, label) in [
        (ToastLook::Busy, Message::CommonLoading, "正在载入…"),
        (ToastLook::Success, Message::CustomizationConnectorHealthy, "连接正常"),
        (ToastLook::Error, Message::CustomizationConnectorFailed, "连接失败"),
    ] {
        let notice = Some(NoticeView { look, words: message.into() });
        let rt = runtime(ViewProps { notice, ..full() });
        assert_eq!(says(&rt, "customization/notice"), (A11yRole::Status, label.to_owned()));
    }
    assert!(absent(&runtime(full()), "customization/notice"));
}

#[test]
fn intents_only_apply_to_what_is_shown() {
    let props = full();
    for (listbox, index) in [
        ("customization/channels", 4),
        ("settings/followup", 0),
        (INSTALLED_OPEN, 9),
        (OFFER_INSTALL, 9),
        (INSTALLED_AUTHORIZE, 0),
        (INSTALLED_RESET, 0),
        (INSTALLED_OPTIONS, 0),
        (INSTALLED_TEST, 3),
        (PART_OPEN, part_index(0, 5)),
        (CLOUD_OPEN, part_index(9, 0)),
    ] {
        assert_eq!(intent_action(&props, UiIntent::Choose { listbox, index }), None, "{listbox} {index}");
    }
    assert_eq!(intent_action(&props, UiIntent::Command("settings.repair")), None);
    let broken = ViewProps { installed: vec![connector("mcp:git", "Git", RuntimeStatus::Quarantined)], ..full() };
    let switched = intent_action(&broken, UiIntent::Choose { listbox: INSTALLED_SWITCH, index: 0 });
    assert_eq!(switched, None, "what keeps crashing is let back in and not switched");
}

#[test]
fn the_foreign_import_list_shows_sources_conflicts_reasons_and_toggles_selection() {
    let sample_rows = || {
        vec![
            ForeignRowView {
                name: String::from("github"),
                install_name: String::from("github-claude"),
                tool: Message::CustomizationForeignClaude,
                scope: Message::CustomizationForeignScopeUser,
                kind: Message::CustomizationForeignKindMcp,
                source_file: String::from("/home/u/.claude.json"),
                status: ForeignRowStatus::New,
                selected: true,
                disabled_in_source: false,
                allowed_tools: Vec::new(),
                notes: vec![
                    Message::CustomizationForeignConflictInstalled.into(),
                    ChoiceLabel::Text(String::from("环境变量未设置：ORG_SLUG")),
                ],
                failure: None,
                live_status: None,
            },
            ForeignRowView {
                name: String::from("review"),
                install_name: String::from("review-codex"),
                tool: Message::CustomizationForeignCodex,
                scope: Message::CustomizationForeignScopeProject,
                kind: Message::CustomizationForeignKindCommand,
                source_file: String::from("/work/app/.codex/prompts/review.md"),
                status: ForeignRowStatus::Changed,
                selected: false,
                disabled_in_source: false,
                allowed_tools: vec![String::from("Bash(git:*)"), String::from("Read")],
                notes: vec![Message::CustomizationForeignConflictBuiltin.into()],
                failure: Some(Message::CustomizationForeignFailKeyStore.into()),
                live_status: Some(RuntimeStatus::Enabled),
            },
            ForeignRowView {
                name: String::from("done-agent"),
                install_name: String::from("done-agent"),
                tool: Message::CustomizationForeignClaude,
                scope: Message::CustomizationForeignScopeUser,
                kind: Message::CustomizationForeignKindAgent,
                source_file: String::from("/home/u/.claude/agents/done-agent.md"),
                status: ForeignRowStatus::Imported,
                selected: false,
                disabled_in_source: false,
                allowed_tools: Vec::new(),
                notes: Vec::new(),
                failure: None,
                live_status: Some(RuntimeStatus::Ready),
            },
            ForeignRowView {
                name: String::from("bad-ws"),
                install_name: String::from("bad-ws"),
                tool: Message::CustomizationForeignClaude,
                scope: Message::CustomizationForeignScopeUser,
                kind: Message::CustomizationForeignKindMcp,
                source_file: String::from("/home/u/.claude.json"),
                status: ForeignRowStatus::Unimportable(Message::CustomizationForeignReasonMissingEndpoint.into()),
                selected: false,
                disabled_in_source: true,
                allowed_tools: Vec::new(),
                notes: Vec::new(),
                failure: None,
                live_status: None,
            },
        ]
    };

    for foreign in [
        ForeignImportView { phase: ForeignPhase::Loading, rows: Vec::new() },
        ForeignImportView { phase: ForeignPhase::Ready, rows: Vec::new() },
        ForeignImportView { phase: ForeignPhase::Ready, rows: sample_rows() },
        ForeignImportView { phase: ForeignPhase::Importing, rows: sample_rows() },
    ] {
        let props = ViewProps { dialog: Some(PageDialog::Import), foreign, ..full() };
        let tree = view(&props);
        assert_eq!(tree.validate(), Ok(()), "{props:?}");
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{locale:?}");
        }
    }

    for locale in Locale::ALL {
        let say = I18nCatalog::new(locale);
        let props = ViewProps {
            locale,
            dialog: Some(PageDialog::Import),
            foreign: ForeignImportView { phase: ForeignPhase::Ready, rows: sample_rows() },
            ..full()
        };
        let mut rt = runtime(props.clone());
        assert_eq!(press(&mut rt, &foreign_check_key(0)), Some(FeatureAction::ToggleForeign(0)));
        assert_eq!(press(&mut rt, &foreign_check_key(1)), Some(FeatureAction::ToggleForeign(1)));
        assert_eq!(intent_action(&props, UiIntent::Choose { listbox: FOREIGN_TOGGLE, index: 2 }), None);
        assert_eq!(intent_action(&props, UiIntent::Choose { listbox: FOREIGN_TOGGLE, index: 3 }), None);
        assert_eq!(press(&mut rt, FOREIGN_IMPORT_KEY), Some(FeatureAction::ImportForeign));
        assert_eq!(press(&mut rt, FOREIGN_RESCAN_KEY), Some(FeatureAction::RefreshForeign));
        assert_eq!(
            says(&rt, &format!("{}:rename", foreign_row_key(0))).1,
            say.filled(Message::CustomizationForeignWillInstallAs, "github-claude")
        );
        assert_eq!(says(&rt, &format!("{}:live", foreign_row_key(2))).1, say.text(Message::CustomizationWordReady));
        assert_eq!(
            says(&rt, &format!("{}:status", foreign_row_key(1))).1,
            say.text(Message::CustomizationForeignStatusChanged)
        );
        assert_eq!(
            says(&rt, &format!("{}:allowed", foreign_row_key(1))).1,
            say.filled(Message::CustomizationForeignAllowedTools, "Bash(git:*), Read")
        );
        assert_eq!(says(&rt, &format!("{}:live", foreign_row_key(1))).1, say.text(Message::CustomizationStatusEnabled));
    }

    // While importing, double press and toggle are refused.
    let importing = ViewProps {
        dialog: Some(PageDialog::Import),
        foreign: ForeignImportView { phase: ForeignPhase::Importing, rows: sample_rows() },
        ..full()
    };
    assert_eq!(intent_action(&importing, UiIntent::Command("customization.foreign.import")), None);
    assert_eq!(intent_action(&importing, UiIntent::Choose { listbox: FOREIGN_TOGGLE, index: 0 }), None);
    assert!(a11y(&runtime(importing), FOREIGN_IMPORT_KEY).is_disabled());
}

#[test]
fn changed_row_shows_both_source_status_and_live_status_and_loading_blocks_actions() {
    let changed_live_row = ForeignRowView {
        name: String::from("github"),
        install_name: String::from("github"),
        tool: Message::CustomizationForeignClaude,
        scope: Message::CustomizationForeignScopeUser,
        kind: Message::CustomizationForeignKindMcp,
        source_file: String::from("/home/u/.claude.json"),
        status: ForeignRowStatus::Changed,
        selected: true,
        disabled_in_source: false,
        allowed_tools: Vec::new(),
        notes: Vec::new(),
        failure: None,
        live_status: Some(RuntimeStatus::Ready),
    };

    for locale in Locale::ALL {
        let say = I18nCatalog::new(locale);
        let props = ViewProps {
            locale,
            dialog: Some(PageDialog::Import),
            foreign: ForeignImportView { phase: ForeignPhase::Ready, rows: vec![changed_live_row.clone()] },
            ..full()
        };
        let rt = runtime(props);
        let row_key = foreign_row_key(0);
        assert_eq!(says(&rt, &format!("{row_key}:status")).1, say.text(Message::CustomizationForeignStatusChanged));
        assert_eq!(says(&rt, &format!("{row_key}:live")).1, say.text(Message::CustomizationWordReady));
    }

    // While rescanning (`Loading`) with stale rows present, rows are not shown and import/toggle are blocked.
    let loading = ViewProps {
        dialog: Some(PageDialog::Import),
        foreign: ForeignImportView { phase: ForeignPhase::Loading, rows: vec![changed_live_row] },
        ..full()
    };
    let rt = runtime(loading.clone());
    assert!(absent(&rt, FOREIGN_IMPORT_KEY), "import button must not appear while Loading");
    assert_eq!(intent_action(&loading, UiIntent::Command("customization.foreign.import")), None);
    assert_eq!(intent_action(&loading, UiIntent::Choose { listbox: FOREIGN_TOGGLE, index: 0 }), None);
}
