//! Extensions from outside the catalog, on the page.

use codepuppy_ui::components::InlineNotice;

use super::*;

const ADD: UiIntent = UiIntent::Command("customization.source.add");

fn shown(sources: SourcesView) -> ViewProps {
    ViewProps { sources, dialog: Some(PageDialog::Source), ..full() }
}

fn address(typed: &str, refused: Option<&str>, is_busy: bool) -> ViewProps {
    shown(SourcesView::Address { typed: typed.to_owned(), refused: refused.map(str::to_owned), is_busy })
}

/// One of a marketplace, which becomes the package `id`.
fn listed(id: &str, name: &str) -> SourceOffer {
    SourceOffer {
        package: id.to_owned(),
        name: name.to_owned(),
        description: format!("{name} 的说明"),
        from: Message::CustomizationSourceClaude,
        refused: None,
        is_busy: false,
    }
}

/// An installed extension from the marketplace of Claude.
fn elsewhere() -> InstalledPackage {
    InstalledPackage {
        is_from_catalog: false,
        origin: Origin { kind: Message::CustomizationSourceClaude, place: String::from("https://github.com/me/kit") },
        not_running: vec![
            NotRunning { name: String::from("TaskCreated"), reason: Message::CustomizationNoTaskEvent },
            NotRunning { name: String::from("theme"), reason: Message::CustomizationNotRunningSetting },
        ],
        ..kit()
    }
}

/// What the card of `package` says under its name.
fn described(package: InstalledPackage, locale: Locale) -> String {
    let key = installed_key(&package.item);
    let page = view(&ViewProps { installed: vec![package], locale, ..on(CustomizationChannel::Packages) });
    let words = page.component::<DirectoryRow>(&key).unwrap().description.clone().unwrap();
    list::said(&I18nCatalog::new(locale), &words)
}

/// The menu of the released client (`extension-hub.tsx`).
#[test]
fn each_channel_adds_what_it_shows_from_the_same_places() {
    let (own, folder) = (FeatureAction::Open(PageDialog::OwnConnector), FeatureAction::ChooseFolder);
    let (git, import) = (FeatureAction::Open(PageDialog::Source), FeatureAction::Open(PageDialog::Import));
    let own = ("自定义连接器", own);
    let from = [("从文件夹导入", folder), ("从 Git 地址导入", git), ("导入外部配置", import)];
    for (channel, entries) in [
        (CustomizationChannel::Connectors, [vec![own], from.to_vec()].concat()),
        (CustomizationChannel::Skills, from.to_vec()),
        (CustomizationChannel::Agents, from[1..].to_vec()),
        (CustomizationChannel::Packages, from.to_vec()),
    ] {
        let mut rt = runtime(on(channel));
        for (at, (_, action)) in entries.iter().enumerate() {
            let words: Vec<_> = entries.iter().map(|(words, _)| *words).collect();
            assert_eq!(opened_menu(&mut rt, ADD_KEY), words, "{channel:?}");
            assert_eq!(press(&mut rt, &menu_item_key(ADD_KEY, at)).as_ref(), Some(action), "{channel:?}");
        }
    }
}

#[test]
fn an_address_is_added_once_and_what_kept_it_from_coming_stands_at_the_field() {
    let mut rt = runtime(address("me/kit", None, false));
    assert_eq!(a11y(&rt, SOURCE_ADDRESS_KEY).value(), Some("me/kit"));
    assert_eq!(press(&mut rt, SOURCE_ADD_KEY), Some(FeatureAction::AddFromAddress));
    assert_eq!(press(&mut rt, "customization/source-cancel"), Some(FeatureAction::CloseDialog));
    for props in [address(" ", None, false), address("me/kit", None, true), full()] {
        assert_eq!(intent_action(&props, ADD), None, "{:?}", props.sources);
    }
    let page = view(&address("me/kit", None, true));
    assert!(!page.component::<Button>(SOURCE_ADD_KEY).unwrap().is_usable());
    assert!(!page.component::<TextField>(SOURCE_ADDRESS_KEY).unwrap().is_enabled, "it is what is being read");
    let page = view(&address("me/kit", Some("网络连接失败，请重试。"), false));
    let error = page.component::<TextField>(SOURCE_ADDRESS_KEY).unwrap().error.clone();
    assert_eq!(error, Some(ChoiceLabel::Text(String::from("网络连接失败，请重试。"))));
    assert_eq!(address("me/kit", None, false).dialog, Some(PageDialog::Source));
    assert_eq!(FeatureAction::AddFromAddress.depends_on(), [DrawnFor::Account]);
}

/// Each of the list for itself: one that is on its way, or that did not come, holds none of the others up.
#[test]
fn a_marketplace_is_added_from_one_by_one() {
    let offers = vec![
        listed("git:free", "空闲"),
        SourceOffer { is_busy: true, ..listed("git:busy", "在装") },
        SourceOffer {
            refused: Some(String::from("网络连接失败，请重试。")), ..listed("git:away", "没来")
        },
        listed("package:kit", "已有"),
        listed("package:own", "别处已有"),
    ];
    let props = shown(SourcesView::Market(offers));
    let mut rt = runtime(props.clone());
    let add = |at: usize| format!("{}:add", source_offer_key(at));
    assert_eq!(says(&rt, &add(0)), (A11yRole::Button, String::from("安装 空闲")));
    assert_eq!(says(&rt, &add(1)).1, "正在安装");
    assert_eq!(says(&rt, &format!("{}:from", source_offer_key(0))).1, "Claude 插件市场");
    for (at, action) in [
        (0, Some(FeatureAction::AddFromMarket(0))),
        (1, None),
        (2, Some(FeatureAction::AddFromMarket(2))),
        (4, Some(FeatureAction::AddFromMarket(4))),
        (5, None),
    ] {
        let choose = UiIntent::Choose { listbox: "customization/source-take", index: at };
        assert_eq!(intent_action(&props, choose), action, "{at}");
    }
    assert_eq!(press(&mut rt, &add(2)), Some(FeatureAction::AddFromMarket(2)));
    let page = view(&props);
    let told = |at: usize| {
        let row = page.component::<DirectoryRow>(&source_offer_key(at)).unwrap();
        list::said(&I18nCatalog::new(Locale::ZhCn), &row.description.clone().unwrap())
    };
    assert_eq!((told(0), told(2)), (String::from("空闲 的说明"), String::from("网络连接失败，请重试。")));
    // One that is installed leads to its page. One a project has is not installed for all of them.
    assert!(absent(&rt, &add(3)) && !absent(&rt, &add(4)));
    let kit = FeatureAction::Show(Shown::Package(item("package:kit")));
    assert_eq!(press(&mut rt, &open_key(&source_offer_key(3))), Some(kit));
}

#[test]
fn an_extension_from_elsewhere_says_where_it_is_from_and_what_of_it_does_not_run() {
    assert_eq!(described(kit(), Locale::ZhCn), "工具箱 的说明");
    let of_nowhere = InstalledPackage { is_from_catalog: false, ..kit() };
    assert_eq!(described(of_nowhere, Locale::ZhCn), "工具箱 的说明");
    let quiet = InstalledPackage { not_running: Vec::new(), ..elsewhere() };
    assert_eq!(described(quiet.clone(), Locale::ZhCn), "工具箱 的说明 · Claude 插件市场");
    let not_running = "TaskCreated · 没有带稳定身份的 TaskCreate；theme · 此设置尚不支持";
    assert_eq!(described(elsewhere(), Locale::ZhCn), format!("{not_running} · Claude 插件市场"));
    let services = InstalledPackage { services: Some(String::from("Go 已就绪")), ..elsewhere() };
    assert_eq!(described(services, Locale::ZhCn), format!("{not_running}；Go 已就绪 · Claude 插件市场"));
    assert_eq!(
        described(elsewhere(), Locale::EnUs),
        "TaskCreated · The host has no stable TaskCreate identity; theme · This setting is unsupported · \
         Claude plugin marketplace"
    );

    let page = |package: InstalledPackage| {
        runtime(ViewProps { installed: vec![package], ..showing(Shown::Package(item("package:kit"))) })
    };
    let rt = page(elsewhere());
    assert_eq!(says(&rt, "customization/detail-source").1, "Claude 插件市场 https://github.com/me/kit");
    assert!(absent(&rt, "customization/detail-upstream"));
    let notices = view(&rt.state.props);
    let notice = |at: usize| {
        let notice = notices.component::<InlineNotice>(&format!("customization/detail-not-running{at}")).unwrap();
        list::said(&I18nCatalog::new(Locale::ZhCn), &notice.words)
    };
    assert_eq!(notice(0), "TaskCreated 未能启用：没有带稳定身份的 TaskCreate");
    assert_eq!(notice(1), "theme 未能启用：此设置尚不支持");
    // The catalog names where it has something from beside itself.
    let upstream = Origin { kind: Message::CustomizationSourceNpm, place: String::from("https://npmjs.com/kit") };
    let rt = page(InstalledPackage { origin: upstream, ..kit() });
    assert_eq!(says(&rt, "customization/detail-source").1, "定制中心");
    assert_eq!(says(&rt, "customization/detail-upstream").1, "npm 插件包 https://npmjs.com/kit");
}

#[test]
fn every_state_of_it_validates_and_resolves_in_both_locales() {
    let refused = SourceOffer { refused: Some(String::from("没来")), ..listed("git:away", "没来") };
    let offers =
        vec![refused, SourceOffer { is_busy: true, ..listed("git:busy", "在装") }, listed("package:kit", "已有")];
    let installed = ViewProps { installed: vec![elsewhere()], ..on(CustomizationChannel::Packages) };
    let cases = [
        address("", None, false),
        address("me/kit", Some("没来"), true),
        shown(SourcesView::Market(offers)),
        shown(SourcesView::Market(Vec::new())),
        shown(SourcesView::Nothing),
        ViewProps { shown: Shown::Package(item("package:kit")), ..installed.clone() },
        installed,
    ];
    for props in cases {
        let tree = view(&props);
        assert_eq!(tree.validate(), Ok(()), "{props:?}");
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{props:?} {locale:?}");
        }
    }
}
