//! The Customization Center rendered headlessly: accessibility roles and names from the published
//! accessibility tree, and the page actions real presses produce.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_ui::host::{A11yNode, A11yRole, Cx, El, Env, Runtime};
use codepuppy_ui::{
    DesktopTheme, I18nCatalog, Locale, RenderContext, ThemeChoice, action_list_key, render_node, section_title_key,
};

use super::*;

fn item(id: &str) -> ItemRef {
    ItemRef { id: PackageId::new(id).unwrap(), scope: InstallScope::Global }
}

fn project_item(id: &str) -> ItemRef {
    ItemRef { id: PackageId::new(id).unwrap(), scope: InstallScope::Project { project_id: project() } }
}

fn project() -> ProjectId {
    ProjectId::new("project-7f").unwrap()
}

fn card(id: &str, name: &str, status: RuntimeStatus) -> CatalogItemCard {
    CatalogItemCard { item: item(id), name: name.to_owned(), description: format!("{name} 的说明"), status }
}

fn connector(id: &str, name: &str, transport: ConnectorTransport, status: RuntimeStatus) -> ConnectorRowView {
    ConnectorRowView { item: item(id), name: name.to_owned(), description: String::new(), transport, status }
}

fn skills() -> ViewProps {
    ViewProps {
        channel: CustomizationChannel::Skills,
        installed: vec![
            card("pkg.review", "代码审查", RuntimeStatus::Enabled),
            card("pkg.docs", "文档写作", RuntimeStatus::Disabled),
        ],
        catalog: vec![card("pkg.slides", "幻灯片", RuntimeStatus::Disabled)],
        ..ViewProps::default()
    }
}

fn connectors() -> ViewProps {
    ViewProps {
        channel: CustomizationChannel::Connectors,
        connectors: vec![
            connector("pkg.files", "本地文件", ConnectorTransport::Stdio, RuntimeStatus::Enabled),
            connector("pkg.notion", "Notion", ConnectorTransport::Http, RuntimeStatus::NeedsAuth),
            connector("pkg.figma", "Figma", ConnectorTransport::LocalAppBundle, RuntimeStatus::PendingReload),
            connector("pkg.pg", "Postgres", ConnectorTransport::DockerContainer, RuntimeStatus::Quarantined),
        ],
        selected: Some(item("pkg.notion")),
        quarantine: QuarantineBannerView {
            entries: vec![QuarantinedEntry { item: item("pkg.pg"), name: String::from("Postgres") }],
        },
        project_trust: Some(project()),
        ..ViewProps::default()
    }
}

fn prompt() -> ConsentPrompt {
    ConsentPrompt {
        item: item("pkg.guard"),
        name: String::from("命令守卫"),
        description: String::from("运行命令前先检查"),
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
        }),
        skills: vec![skill("skill://a", "a"), skill("skill://b", "b")],
        unserved_shell: Some(String::from("npm install -g typescript")),
        ..skills()
    }
}

fn option(title: &str, kind: OptionKind, value: OptionValue) -> OptionRow {
    let sensitive = value == OptionValue::Hidden;
    let (key, title) = (format!("option:{title}"), title.to_owned());
    OptionRow { key, title, help: String::new(), kind, value, draft: None, sensitive, required: false }
}

fn with_options(options: Vec<OptionRow>) -> ViewProps {
    ViewProps { selected: Some(item("pkg.review")), options, ..skills() }
}

#[test]
fn the_options_of_the_selected_entry_show_what_they_are_set_to_and_of_a_sensitive_one_only_that_it_is() {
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
    let rt = runtime(props.clone(), Locale::ZhCn);
    let text = |key: &str| a11y(&rt, key).value().or(a11y(&rt, key).label()).unwrap_or_default().to_owned();
    assert_eq!(text("customization/option-00:title"), "地址 *");
    assert_eq!(text("customization/option-00:help"), "服务的地址");
    assert_eq!(text(option_input(0)), "https://a.example");
    assert_eq!((text("customization/option-01:title"), text(option_input(1))), ("令牌".into(), "••••••".into()));
    assert_eq!(a11y(&rt, option_input(2)).value().unwrap_or_default(), "");
    assert_eq!(text(option_input(3)), "20");
    let read_only = a11y(&rt, "customization/option-04:option");
    assert_eq!((read_only.label(), read_only.is_selected()), (Some("只读"), Some(true)));
    for props in [ViewProps { selected: None, ..props.clone() }, with_options(Vec::new())] {
        assert!(absent(&runtime(props, Locale::ZhCn), OPTIONS_SAVE), "nothing selected, or nothing to set");
    }
}

#[test]
fn only_a_changed_option_can_be_saved_and_a_switch_turns_from_what_it_shows() {
    let live = option("启用", OptionKind::Switch, OptionValue::Unset);
    let save = |props: &ViewProps| {
        let mut rt = runtime(props.clone(), Locale::ZhCn);
        let disabled = a11y(&rt, OPTIONS_SAVE).is_disabled();
        assert_eq!(disabled, props.options.iter().all(|row| row.draft.is_none()));
        let switched = press(&mut rt, "customization/option-00:option");
        (switched, (!disabled).then(|| press(&mut rt, OPTIONS_SAVE)).flatten())
    };
    let switched = |on| Some(FeatureAction::SwitchOption { key: "option:启用".into(), on });
    assert_eq!(save(&with_options(vec![live.clone()])), (switched(true), None));
    let changed = with_options(vec![OptionRow { draft: Some("true".into()), ..live }]);
    assert_eq!(save(&changed), (switched(false), Some(FeatureAction::SaveOptions(item("pkg.review")))));
    let unchanged = with_options(vec![option("启用", OptionKind::Switch, OptionValue::Unset)]);
    assert_eq!(intent_action(&unchanged, UiIntent::Command("customization.options.save")), None);
}

/// What the form has no field for is on the page all the same, and is not taken for changed.
#[test]
fn the_options_beyond_the_fields_of_the_form_are_named() {
    let numbered = |at: usize| option(&format!("选项 {at}"), OptionKind::Text, OptionValue::Shown(at.to_string()));
    let mut options: Vec<OptionRow> = (0..26).map(numbered).collect();
    options[25].draft = Some("x".into());
    let rt = runtime(with_options(options), Locale::ZhCn);
    let beyond = a11y(&rt, OPTIONS_BEYOND);
    assert_eq!(beyond.value().or(beyond.label()), Some("选项 24: 24\n选项 25: x"));
    assert!(a11y(&rt, OPTIONS_SAVE).is_disabled());
}

#[test]
fn a_file_is_imported_once_its_path_was_typed() {
    let typed = |path: &str| ViewProps { import_path: path.to_owned(), ..skills() };
    let mut rt = runtime(typed("/home/me/.mcp.json"), Locale::ZhCn);
    assert_eq!(a11y(&rt, IMPORT_INPUT_KEY).value(), Some("/home/me/.mcp.json"));
    assert_eq!(press(&mut rt, IMPORT_KEY), Some(FeatureAction::Import));
    assert!(a11y(&runtime(typed("  "), Locale::ZhCn), IMPORT_KEY).is_disabled());
    assert_eq!(intent_action(&typed("  "), UiIntent::Command(IMPORT_COMMAND)), None);
}

struct Window {
    props: ViewProps,
    locale: Locale,
    intents: Vec<UiIntent>,
}

fn window_view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(window.locale);
    render_node(&view(&window.props), RenderContext { catalog: &catalog, theme: &theme }, |w: &mut Window, intent| {
        w.intents.push(intent);
    })
}

fn runtime(props: ViewProps, locale: Locale) -> Runtime<Window> {
    let mut rt =
        Runtime::new(Window { props, locale, intents: Vec::new() }, window_view, (900.0, 1600.0), Env::new(false, 2.0));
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

/// Presses `key` and returns the page action of the intent it dispatched.
fn press(rt: &mut Runtime<Window>, key: &str) -> Option<FeatureAction> {
    let before = rt.state.intents.len();
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.intents.len(), before + 1, "{key} dispatched one intent");
    let intent = *rt.state.intents.last().unwrap();
    intent_action(&rt.state.props, intent)
}

#[test]
fn every_state_validates_and_resolves_in_both_locales() {
    let mut cases = vec![ViewProps::default(), skills(), connectors(), asked()];
    for channel in CustomizationChannel::ALL {
        cases.push(ViewProps { channel, selected: Some(item("pkg.review")), ..skills() });
    }
    for status in [
        RuntimeStatus::Enabled,
        RuntimeStatus::Disabled,
        RuntimeStatus::PendingReload,
        RuntimeStatus::NeedsAuth,
        RuntimeStatus::NeedsConsent,
        RuntimeStatus::NeedsProjectTrust,
        RuntimeStatus::Quarantined,
    ] {
        cases.push(ViewProps {
            installed: vec![card("pkg.review", "代码审查", status)],
            selected: Some(item("pkg.review")),
            ..skills()
        });
    }
    for notice in [
        Message::CommonLoading,
        Message::CustomizationNeedsAuth,
        Message::CustomizationConnectorHealthy,
        Message::CustomizationConnectorFailed,
    ] {
        cases.push(ViewProps { notice: Some(notice), consent: Some(prompt()), ..skills() });
    }
    for props in cases {
        let tree = view(&props);
        assert_eq!(tree.validate(), Ok(()), "{props:?}");
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{props:?} {locale:?}");
        }
    }
}

#[test]
fn the_four_channel_tabs_are_a_tab_list_and_pick_their_channel() {
    let mut rt = runtime(skills(), Locale::ZhCn);
    let list = a11y(&rt, "customization/channels");
    assert_eq!((list.role(), list.label()), (A11yRole::TabList, Some("扩展类型")));
    for (key, label, selected) in [
        ("customization/tab-skills", "技能", true),
        ("customization/tab-agents", "助手", false),
        ("customization/tab-connectors", "连接器", false),
        ("customization/tab-packages", "扩展包", false),
    ] {
        let tab = a11y(&rt, key);
        assert_eq!((tab.role(), tab.label(), tab.is_selected()), (A11yRole::Tab, Some(label), Some(selected)), "{key}");
    }
    assert_eq!(
        press(&mut rt, "customization/tab-connectors"),
        Some(FeatureAction::SelectChannel(CustomizationChannel::Connectors))
    );
    assert_eq!(
        press(&mut rt, "customization/tab-packages"),
        Some(FeatureAction::SelectChannel(CustomizationChannel::Packages))
    );
    let english = runtime(skills(), Locale::EnUs);
    assert_eq!(a11y(&english, "customization/tab-agents").label(), Some("Agents"));
    assert_eq!(a11y(&english, "customization/channels").label(), Some("Extension types"));
}

#[test]
fn the_installed_list_selects_an_entry_and_the_catalog_installs_one() {
    let mut rt = runtime(skills(), Locale::ZhCn);
    let section = a11y(&rt, "customization/installed");
    assert_eq!((section.role(), section.label()), (A11yRole::Group, Some("已安装的扩展")));
    assert_eq!(a11y(&rt, &section_title_key("customization/installed")).role(), A11yRole::Heading);
    let list = a11y(&rt, "customization/installed-list");
    assert_eq!(list.role(), A11yRole::ListBox);
    let first = a11y(&rt, "customization/installed-item#0");
    assert_eq!(
        (first.role(), first.label(), first.is_selected()),
        (A11yRole::ListBoxOption, Some("代码审查"), Some(false))
    );
    assert!(absent(&rt, "customization/detail"), "nothing is selected yet");
    assert_eq!(press(&mut rt, "customization/installed-item#1"), Some(FeatureAction::Select(item("pkg.docs"))));

    let catalog = a11y(&rt, "customization/catalog");
    assert_eq!((catalog.role(), catalog.label()), (A11yRole::List, Some("可安装的扩展")));
    let catalog_section = a11y(&rt, "customization/catalog-section");
    assert_eq!((catalog_section.role(), catalog_section.label()), (A11yRole::Group, Some("可安装的扩展")));
    let entry = a11y(&rt, "customization/catalog#0");
    assert_eq!((entry.role(), entry.label()), (A11yRole::ListItem, Some("幻灯片")));
    let install = action_list_key("customization/catalog", 0, "install");
    assert_eq!((a11y(&rt, &install).role(), a11y(&rt, &install).label()), (A11yRole::Button, Some("安装")));
    assert_eq!(press(&mut rt, &install), Some(FeatureAction::Install(item("pkg.slides"))));
    assert_eq!(press(&mut rt, "customization/refresh"), Some(FeatureAction::RefreshCatalog));
}

#[test]
fn the_selected_entry_switches_and_uninstalls_in_its_own_scope() {
    let selected = ViewProps {
        installed: vec![CatalogItemCard {
            item: project_item("pkg.review"),
            name: String::from("代码审查"),
            description: String::from("审查当前改动"),
            status: RuntimeStatus::Enabled,
        }],
        selected: Some(project_item("pkg.review")),
        ..skills()
    };
    let mut rt = runtime(selected, Locale::ZhCn);
    let detail = a11y(&rt, "customization/detail");
    assert_eq!((detail.role(), detail.label()), (A11yRole::Group, Some("技能")));
    assert!(a11y(&rt, "customization/installed-item").is_selected() == Some(true));
    let switch = a11y(&rt, "customization/detail-enabled");
    assert_eq!((switch.role(), switch.label()), (A11yRole::Switch, Some("启用")));
    assert_eq!(format!("{:?}", switch.toggled()), "Some(True)");
    assert_eq!(a11y(&rt, "customization/detail-status").label(), Some("已启用"));
    assert_eq!(a11y(&rt, "customization/detail-scope").label(), Some("当前项目"));
    assert_eq!(
        press(&mut rt, "customization/detail-enabled"),
        Some(FeatureAction::ToggleEnabled { item: project_item("pkg.review"), enabled: false })
    );
    assert_eq!(
        press(&mut rt, "customization/detail-uninstall"),
        Some(FeatureAction::Uninstall(project_item("pkg.review")))
    );
    assert!(absent(&rt, "customization/detail-authorize"));
    assert!(absent(&rt, "customization/detail-transport"), "only connectors carry a transport");

    let off = ViewProps {
        installed: vec![card("pkg.docs", "文档写作", RuntimeStatus::Disabled)],
        selected: Some(item("pkg.docs")),
        ..skills()
    };
    let mut rt = runtime(off, Locale::ZhCn);
    assert_eq!(format!("{:?}", a11y(&rt, "customization/detail-enabled").toggled()), "Some(False)");
    assert_eq!(a11y(&rt, "customization/detail-status").label(), Some("已停用"));
    assert_eq!(a11y(&rt, "customization/detail-scope").label(), Some("全局"));
    assert_eq!(
        press(&mut rt, "customization/detail-enabled"),
        Some(FeatureAction::ToggleEnabled { item: item("pkg.docs"), enabled: true })
    );
}

#[test]
fn connector_rows_show_transport_and_authorization() {
    let mut rt = runtime(connectors(), Locale::ZhCn);
    for (index, name) in ["本地文件", "Notion", "Figma", "Postgres"].into_iter().enumerate() {
        assert_eq!(a11y(&rt, &format!("customization/installed-item#{index}")).label(), Some(name));
    }
    assert_eq!(a11y(&rt, "customization/installed-item#1").is_selected(), Some(true));
    let status = a11y(&rt, "customization/detail-status");
    assert_eq!((status.role(), status.label()), (A11yRole::Status, Some("需要授权后才能使用")));
    let transport = a11y(&rt, "customization/detail-transport");
    assert_eq!((transport.role(), transport.label()), (A11yRole::Status, Some("HTTP")));
    let authorize = a11y(&rt, "customization/detail-authorize");
    assert_eq!((authorize.role(), authorize.label()), (A11yRole::Button, Some("去授权")));
    assert_eq!(
        press(&mut rt, "customization/detail-authorize"),
        Some(FeatureAction::AuthorizeConnector(item("pkg.notion")))
    );
    let test = a11y(&rt, "customization/detail-test");
    assert_eq!((test.role(), test.label()), (A11yRole::Button, Some("连接测试")));
    assert_eq!(press(&mut rt, "customization/detail-test"), Some(FeatureAction::TestConnection(item("pkg.notion"))));
    assert_eq!(press(&mut rt, "customization/installed-item#3"), Some(FeatureAction::Select(item("pkg.pg"))));

    let props = connectors();
    assert_eq!(
        intent_action(&props, UiIntent::Command(TEST_CONNECTION_COMMAND)),
        Some(FeatureAction::TestConnection(item("pkg.notion")))
    );
    for (id, expected) in [("pkg.files", "stdio"), ("pkg.figma", "App"), ("pkg.pg", "Docker")] {
        let rt = runtime(ViewProps { selected: Some(item(id)), ..connectors() }, Locale::EnUs);
        assert_eq!(a11y(&rt, "customization/detail-transport").label(), Some(expected), "{id}");
    }
    let skills_props = ViewProps { selected: Some(item("pkg.review")), ..skills() };
    assert_eq!(intent_action(&skills_props, UiIntent::Command(TEST_CONNECTION_COMMAND)), None, "skills are not tested");
}

#[test]
fn consent_authorization_and_project_trust_are_told_apart_by_their_badge() {
    for (status, chinese, english) in [
        (RuntimeStatus::NeedsAuth, "需要授权后才能使用", "Needs authorization before use"),
        (RuntimeStatus::NeedsConsent, "需要确认权限后才能使用", "Needs permission confirmation before use"),
        (
            RuntimeStatus::NeedsProjectTrust,
            "这个项目自带扩展，你允许后才会加载",
            "This project includes its own extensions. They load only after you allow them.",
        ),
    ] {
        for (locale, label) in [(Locale::ZhCn, chinese), (Locale::EnUs, english)] {
            let props = ViewProps {
                installed: vec![card("pkg.guard", "守护", status)],
                selected: Some(item("pkg.guard")),
                ..skills()
            };
            let rt = runtime(props, locale);
            let badge = a11y(&rt, "customization/detail-status");
            assert_eq!((badge.role(), badge.label()), (A11yRole::Status, Some(label)), "{status:?}");
            assert_eq!(format!("{:?}", a11y(&rt, "customization/detail-enabled").toggled()), "Some(True)");
            assert_eq!(absent(&rt, "customization/detail-authorize"), status != RuntimeStatus::NeedsAuth);
        }
    }
}

#[test]
fn the_quarantine_banner_announces_and_resets_each_entry() {
    let mut rt = runtime(connectors(), Locale::ZhCn);
    let alert = a11y(&rt, "customization/quarantined");
    assert_eq!((alert.role(), alert.label()), (A11yRole::Alert, Some("有扩展多次崩溃，已暂时停用")));
    let list = a11y(&rt, "customization/quarantine");
    assert_eq!(list.role(), A11yRole::List);
    assert_eq!(a11y(&rt, "customization/quarantine#0").label(), Some("Postgres"));
    let reset = action_list_key("customization/quarantine", 0, "reset");
    assert_eq!((a11y(&rt, &reset).role(), a11y(&rt, &reset).label()), (A11yRole::Button, Some("重新启用")));
    assert_eq!(press(&mut rt, &reset), Some(FeatureAction::ResetQuarantine(item("pkg.pg"))));

    // A selected quarantined entry offers re-enabling instead of the switch.
    let mut rt = runtime(ViewProps { selected: Some(item("pkg.pg")), ..connectors() }, Locale::ZhCn);
    assert!(absent(&rt, "customization/detail-enabled"));
    assert_eq!(a11y(&rt, "customization/detail-status").label(), Some("有扩展多次崩溃，已暂时停用"));
    assert_eq!(press(&mut rt, "customization/detail-reset"), Some(FeatureAction::ResetQuarantine(item("pkg.pg"))));
    let quiet = runtime(ViewProps { quarantine: QuarantineBannerView::default(), ..connectors() }, Locale::ZhCn);
    assert!(absent(&quiet, "customization/quarantined") && absent(&quiet, "customization/quarantine"));
}

#[test]
fn the_project_trust_prompt_grants_trust_for_the_open_project() {
    let mut rt = runtime(connectors(), Locale::ZhCn);
    let notice = a11y(&rt, "customization/project-trust");
    assert_eq!((notice.role(), notice.label()), (A11yRole::Status, Some("这个项目自带扩展，你允许后才会加载")));
    assert_eq!(press(&mut rt, "customization/project-trust-allow"), Some(FeatureAction::GrantProjectTrust(project())));
    let trusted = runtime(ViewProps { project_trust: None, ..connectors() }, Locale::ZhCn);
    assert!(absent(&trusted, "customization/project-trust-allow"));
    let props = ViewProps { project_trust: None, ..connectors() };
    assert_eq!(intent_action(&props, UiIntent::Command(GRANT_PROJECT_TRUST_COMMAND)), None);
}

#[test]
fn what_waits_for_consent_is_shown_in_full_and_allowed_or_dismissed() {
    let props = ViewProps { consent: Some(prompt()), ..skills() };
    let mut rt = runtime(props.clone(), Locale::ZhCn);
    let Some(Node::Section { children, .. }) = view(&props).find("customization/consent").cloned() else {
        panic!("no consent prompt");
    };
    let texts: Vec<String> = children
        .iter()
        .filter_map(|node| match node {
            Node::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["命令守卫", "运行命令前先检查", "commands/a.md: 不支持的字段 model\nhooks.json: 已忽略"]);
    assert_eq!(a11y(&rt, "customization/consent-allow").label(), Some("同意并继续安装"));
    assert_eq!(
        press(&mut rt, "customization/consent-allow"),
        Some(FeatureAction::AllowConsent(item("pkg.guard"))),
        "the answer is for the entry the prompt shows"
    );
    assert_eq!(press(&mut rt, "customization/consent-dismiss"), Some(FeatureAction::DismissConsent));

    let unasked = runtime(skills(), Locale::ZhCn);
    assert!(absent(&unasked, "customization/consent-allow"));
    for command in [ALLOW_CONSENT_COMMAND, DISMISS_CONSENT_COMMAND] {
        assert_eq!(intent_action(&skills(), UiIntent::Command(command)), None, "nothing is waiting");
    }
}

#[test]
fn an_install_from_a_chat_names_what_goes_where_and_the_answer_is_for_that_one() {
    let mut rt = runtime(asked(), Locale::ZhCn);
    let tree = view(&asked());
    for (key, shown) in [
        ("customization/request-name", "命令守卫"),
        ("customization/request-description", "运行命令前先检查"),
        ("customization/request-package", "pkg.guard"),
        ("customization/request-directory", "/work/repo"),
    ] {
        assert!(matches!(tree.find(key), Some(Node::Text { text, .. }) if text == shown), "{key}");
    }
    assert!(tree.find("customization/request-code").is_some(), "it runs its own code");
    let request = String::from("install_0001");
    assert_eq!(a11y(&rt, "customization/request-confirm").label(), Some("确认安装"));
    assert_eq!(a11y(&rt, "customization/request-decline").label(), Some("拒绝安装"));
    assert_eq!(press(&mut rt, "customization/request-confirm"), Some(FeatureAction::ConfirmInstall(request.clone())));
    assert_eq!(press(&mut rt, "customization/request-decline"), Some(FeatureAction::DeclineInstall(request)));

    for command in [CONFIRM_INSTALL_COMMAND, DECLINE_INSTALL_COMMAND] {
        assert_eq!(intent_action(&skills(), UiIntent::Command(command)), None, "nobody asked");
    }
    let mut everywhere = asked();
    let prompt = everywhere.requested.as_mut().unwrap();
    (prompt.directory, prompt.runs_code) = (None, false);
    let tree = view(&everywhere);
    assert!(
        tree.find("customization/request-directory").is_none() && tree.find("customization/request-code").is_none()
    );
}

#[test]
fn each_skill_that_waits_is_allowed_as_shown_or_put_off() {
    let props = asked();
    let mut rt = runtime(props.clone(), Locale::ZhCn);
    let second = props.skills[1].skill.clone();
    let key = |part| action_list_key("customization/skill-consents", 1, part);
    assert_eq!(press(&mut rt, &key("allow")), Some(FeatureAction::AllowSkill(second.clone())));
    assert_eq!(press(&mut rt, &key("later")), Some(FeatureAction::PutOffSkill(second)));
    let past = UiIntent::Choose { listbox: "customization/skill-consents", index: 4 };
    assert_eq!(intent_action(&props, past), None);
    assert!(view(&skills()).find("customization/skill-consent").is_none());
}

#[test]
fn a_command_that_was_approved_and_not_run_as_approved_is_named_in_an_alert() {
    let mut rt = runtime(asked(), Locale::ZhCn);
    assert_eq!(a11y(&rt, "customization/unserved-notice").role(), A11yRole::Alert);
    let tree = view(&asked());
    let command = tree.find("customization/unserved-command");
    assert!(matches!(command, Some(Node::Text { text, .. }) if text == "npm install -g typescript"));
    assert_eq!(press(&mut rt, "customization/unserved-dismiss"), Some(FeatureAction::DismissUnserved));
    assert!(view(&skills()).find("customization/unserved").is_none());
    assert_eq!(intent_action(&skills(), UiIntent::Command(DISMISS_UNSERVED_COMMAND)), None);
}

#[test]
fn a_finished_test_is_announced_and_a_failed_one_as_an_alert() {
    for (message, role, label) in [
        (Message::CommonLoading, A11yRole::Status, "正在载入…"),
        (Message::CustomizationConnectorHealthy, A11yRole::Status, "连接正常"),
        (Message::CustomizationConnectorFailed, A11yRole::Alert, "连接失败"),
    ] {
        let rt = runtime(ViewProps { notice: Some(message), ..connectors() }, Locale::ZhCn);
        let notice = a11y(&rt, "customization/notice");
        assert_eq!((notice.role(), notice.label()), (role, Some(label)));
    }
    assert!(absent(&runtime(connectors(), Locale::ZhCn), "customization/notice"));
}

#[test]
fn an_empty_channel_says_so_and_intents_only_apply_to_what_is_shown() {
    let rt = runtime(ViewProps::default(), Locale::ZhCn);
    let empty = a11y(&rt, "customization/empty");
    assert_eq!((empty.role(), empty.label()), (A11yRole::Status, Some("还没有安装扩展")));
    assert!(absent(&rt, "customization/catalog"));

    let props = skills();
    assert_eq!(intent_action(&props, UiIntent::Command(TOGGLE_COMMAND)), None, "nothing selected");
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: "customization/channels", index: 4 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: "customization/catalog", index: 1 }), None);
    assert_eq!(intent_action(&props, UiIntent::Choose { listbox: "settings/followup", index: 0 }), None);
    let enabled = ViewProps { selected: Some(item("pkg.review")), ..skills() };
    assert_eq!(intent_action(&enabled, UiIntent::Command(AUTHORIZE_COMMAND)), None, "it needs no authorization");
    assert_eq!(intent_action(&enabled, UiIntent::Command(RESET_QUARANTINE_COMMAND)), None, "it is not quarantined");
    assert_eq!(intent_action(&enabled, UiIntent::Command("settings.repair")), None);
    let gone = ViewProps { selected: Some(item("pkg.removed")), ..skills() };
    assert!(view(&gone).find("customization/detail").is_none(), "a stale selection shows no detail");
    assert_eq!(intent_action(&gone, UiIntent::Command(UNINSTALL_COMMAND)), None);
    // The connectors channel reads connectors, not the other channels' installed entries.
    let mixed = ViewProps { connectors: Vec::new(), selected: None, ..connectors() };
    let mixed = ViewProps { installed: skills().installed, ..mixed };
    assert!(view(&mixed).find("customization/empty").is_some());
}
