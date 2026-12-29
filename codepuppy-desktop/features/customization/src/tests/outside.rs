//! What a search finds outside the catalog, on the page.

use std::sync::Arc;

use codepuppy_ui::components::InlineNotice;

use super::*;

const SEARCH_AGAIN: UiIntent = UiIntent::Command("customization.found.again");

fn hit(id: &str, name: &str) -> OutsideHit {
    let offer = SourceOffer {
        package: format!("npm:{name}"),
        name: name.to_owned(),
        description: format!("{name} 的说明"),
        from: Message::CustomizationSourceNpm,
        refused: None,
        is_busy: false,
    };
    let publisher = Some(String::from("somebody"));
    OutsideHit {
        id: id.to_owned(),
        offer,
        publisher,
        kind: None,
        is_hosted: None,
        needs_sign_in: false,
        needs_key: false,
    }
}

fn searching(words: &str, outside: OutsideView) -> ViewProps {
    ViewProps { search: words.to_owned(), outside, ..full() }
}

fn failure(is_open: bool, is_copied: bool) -> SourceFailure {
    SourceFailure {
        source: 3,
        from: Message::CustomizationSourceRegistry,
        stage: Message::CustomizationStageConnection,
        why: Message::CustomizationSourceNetwork,
        detail: String::from("the source cannot be reached"),
        at: String::from("2026-12-28T00:00:00.000Z"),
        reference: String::from("req_7"),
        is_open,
        is_copied,
    }
}

/// The keys of what stands between the head of the list and what the app itself has to say, in its order.
fn stands(props: &ViewProps) -> Vec<String> {
    let page = view(props);
    let keys = page.children().iter().skip(2).map(|node| node.key().to_owned());
    keys.filter(|key| key != "customization/notices").collect()
}

fn written(props: &ViewProps, key: &str) -> String {
    let page = view(props);
    let words = page.component::<Text>(key).unwrap_or_else(|| panic!("{key}")).words.clone();
    list::said(&I18nCatalog::new(props.locale), &words)
}

#[test]
fn what_is_found_outside_stands_under_what_the_page_has_and_shows_while_the_rest_is_on_its_way() {
    let asking = OutsideView { is_asking: true, ..OutsideView::default() };
    let props = searching("git", asking.clone());
    let head = ["customization/found", "customization/found-asking", "customization/found-count"];
    assert_eq!(stands(&props), head);
    assert_eq!(written(&props, "customization/found-asking"), "正在查找 git");
    assert_eq!(written(&props, "customization/found-count"), "搜索结果 · 1");

    let refused = Some(String::from("来源内容已变化，请重新选择。"));
    let mut hits =
        vec![hit("npm:git-kit@1.0.0", "git-kit"), hit("npm:busy@2.0.0", "busy"), hit("npm:gone@1.0.0", "gone")];
    hits[1].offer.is_busy = true;
    hits[2].offer.refused = refused;
    let props = searching("git", OutsideView { hits: Arc::from(hits), ..asking });
    let mut rt = runtime(props.clone());
    assert_eq!(stands(&props), [&head[..], &["customization/found-outside"]].concat());
    assert_eq!(written(&props, "customization/found-count"), "搜索结果 · 4");
    let add = |id: &str| format!("{}:add", hit_key(id));
    assert_eq!(says(&rt, &add("npm:git-kit@1.0.0")), (A11yRole::Button, String::from("安装 git-kit")));
    assert_eq!(says(&rt, &add("npm:busy@2.0.0")).1, "正在安装");
    assert_eq!(says(&rt, &format!("{}:from", hit_key("npm:gone@1.0.0"))).1, "npm 插件包");
    assert_eq!(says(&rt, &format!("{}:refused", hit_key("npm:gone@1.0.0"))).1, "读取失败");
    for id in ["npm:git-kit@1.0.0", "npm:gone@1.0.0"] {
        assert_eq!(press(&mut rt, &add(id)), Some(FeatureAction::AddFound(id.to_owned())));
    }
    for (at, action) in [(1, None), (3, None)] {
        let choose = UiIntent::Choose { listbox: "customization/found-take", index: at };
        assert_eq!(intent_action(&props, choose), action, "{at}");
    }
    assert_eq!(FeatureAction::AddFound(String::new()).depends_on(), [DrawnFor::Account]);
}

/// Who it is from comes first and what it is for last. What its source does not say is left out.
#[test]
fn a_hit_says_who_publishes_it_what_it_is_where_that_runs_and_what_it_needs() {
    let bare = hit("npm:git-kit@1.0.0", "git-kit");
    let whole = OutsideHit {
        kind: Some(Message::ContextConnector),
        is_hosted: Some(true),
        needs_sign_in: true,
        needs_key: true,
        ..bare.clone()
    };
    let mut silent = OutsideHit { publisher: None, is_hosted: Some(false), ..bare.clone() };
    silent.offer.description = String::new();
    for (hit, locale, wanted) in [
        (&bare, Locale::ZhCn, "somebody · git-kit 的说明"),
        (&whole, Locale::ZhCn, "somebody · 连接器 · 云端 · 需要登录 · 需要密钥 · git-kit 的说明"),
        (&whole, Locale::EnUs, "somebody · Connector · Cloud · Sign in needed · Needs an API key · git-kit 的说明"),
        (&silent, Locale::ZhCn, "本机"),
    ] {
        assert_eq!(hit.about(&I18nCatalog::new(locale)), wanted);
    }
}

/// What is installed, or in the catalog, is not offered a second time: its own card stands in its place.
#[test]
fn what_was_found_and_is_here_already_shows_as_what_it_is() {
    let outside = OutsideView { is_whole: true, installed: vec![2], offered: vec![6], ..OutsideView::default() };
    let props = searching("a word only the source has", outside);
    let page = view(&props);
    let own: Vec<_> = page.find("customization/found").unwrap().children().iter().map(Node::key).collect();
    assert_eq!(own, ["customization/installed/all/package:kit", "customization/offer/package:base"]);
    assert_eq!(written(&props, "customization/found-count"), "搜索结果 · 2");
    // One that fits by its own words as well is there once.
    let props = ViewProps { search: String::from("工具箱"), ..props };
    let page = view(&props);
    assert_eq!(page.find("customization/found").unwrap().children().len(), 2);
}

#[test]
fn that_nothing_fits_is_only_said_when_all_of_them_answered() {
    let none = "customization/found-none";
    let whole = OutsideView { is_whole: true, ..OutsideView::default() };
    let props = searching("没有的东西", whole.clone());
    assert_eq!(stands(&props), ["customization/found-count", none]);
    assert_eq!(written(&props, none), "本次查询没有匹配条目。");
    assert_eq!(written(&props, "customization/found-count"), "搜索结果 · 0");
    assert_eq!(stands(&searching("git", whole)), ["customization/found", "customization/found-count"]);
    let failed = OutsideView { failed: vec![failure(false, false)], ..OutsideView::default() };
    assert_eq!(stands(&searching("没有的东西", failed)), [&*source_failure_key(3), "customization/found-count"]);
}

#[test]
fn a_source_that_did_not_answer_says_so_and_is_asked_again_with_the_same_words() {
    let failed = |failure: SourceFailure, is_asking: bool| {
        searching(
            "figma",
            OutsideView { failed: vec![failure], is_asking, is_again: is_asking, ..OutsideView::default() },
        )
    };
    let key = source_failure_key(3);
    let part = |part: &str| format!("{key}:{part}");
    let props = failed(failure(false, false), false);
    let mut rt = runtime(props.clone());
    assert_eq!(says(&rt, &key).1, "官方 MCP");
    let notice = view(&props).component::<InlineNotice>(&key).unwrap().words.clone();
    assert_eq!(list::said(&I18nCatalog::new(Locale::ZhCn), &notice), "网络连接失败，请重试。");
    assert_eq!(says(&rt, &part("diagnose")).1, "诊断");
    assert!(absent(&rt, &part("copy")));
    assert_eq!(press(&mut rt, &part("diagnose")), Some(FeatureAction::Diagnose(3)));
    assert_eq!(says(&rt, &part("again")).1, "按原词重试");
    assert_eq!(press(&mut rt, &part("again")), Some(FeatureAction::SearchAgain));

    // What is known of it is taken along as it is read.
    let diagnosis = "来源 官方 MCP，阶段 连接来源，原因 the source cannot be reached，记录时刻 \
                     2026-12-28T00:00:00.000Z，参考号 req_7";
    let props = failed(failure(true, false), false);
    let mut rt = runtime(props.clone());
    assert_eq!(written(&props, &part("diagnosis")), diagnosis);
    assert_eq!(
        (says(&rt, &part("diagnose")).1, says(&rt, &part("copy")).1),
        ("收起诊断".into(), "复制脱敏诊断".into())
    );
    let copy = FeatureAction::CopyDiagnosis { source: 3, text: diagnosis.to_owned() };
    assert_eq!(press(&mut rt, &part("copy")), Some(copy));
    assert_eq!(says(&runtime(failed(failure(true, true), false)), &part("copy")).1, "已复制脱敏诊断");

    // Once is enough.
    let props = failed(failure(false, false), true);
    assert_eq!(written(&props, "customization/found-asking"), "正在按原词重试，其余来源已显示的结果保留。");
    assert!(!view(&props).component::<Button>(&part("again")).unwrap().is_usable());
    assert_eq!(intent_action(&props, SEARCH_AGAIN), None);
    let nobody = searching("figma", OutsideView::default());
    assert_eq!(intent_action(&nobody, SEARCH_AGAIN), None);
    for listbox in ["customization/found-diagnose", "customization/found-copy"] {
        assert_eq!(intent_action(&props, UiIntent::Choose { listbox, index: 0 }), None);
    }
}
