//! The states of the page of the providers and of its dialog rendered headlessly, and what a press asks for.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::primitives::Redacted;
use codepuppy_ui::components::{Checked, menu_item_key, overlay_layer};
use codepuppy_ui::host::{Cx, El, Env, Runtime, col};
use codepuppy_ui::{DesktopTheme, I18nCatalog, Locale, RenderContext, ThemeChoice, list_item_key, render_node};

use super::*;
use crate::form::{CustomProviderField, CustomProviderForm, FormProblem};

const KEY: &str = "sk-typed-0001";

fn id(provider: &str) -> ProviderId {
    ProviderId::new(provider).unwrap()
}

fn direct(key: KeyView, test: Option<TestView>) -> ProviderRow {
    ProviderRow {
        id: id("deepseek"),
        name: String::from("DeepSeek"),
        kind: ProviderKind::Direct { brand: String::from("deepseek") },
        key,
        test,
        more: String::from("DeepSeek 更多操作"),
    }
}

fn own(is_on: bool, test: Option<TestView>) -> ProviderRow {
    ProviderRow {
        id: id("gateway"),
        name: String::from("公司内网网关"),
        kind: ProviderKind::Own { host: String::from("llm.example.com"), is_on },
        key: KeyView::Saved(String::from("0002")),
        test,
        more: String::from("公司内网网关 更多操作"),
    }
}

fn model(name: &str, price: Option<(&str, i64)>, reads_images: bool) -> PlatformModelRow {
    PlatformModelRow {
        id: name.to_lowercase(),
        name: name.to_owned(),
        brand: String::from("deepseek"),
        context: (200_000, String::from("20 万")),
        output: (8_192, String::from("8,192")),
        reads_images,
        price: price.map(|(shown, tenths)| PriceView { shown: shown.to_owned(), tenths }),
        is_basis: price.is_some_and(|(_, tenths)| tenths == 10),
    }
}

fn platform() -> PlatformProps {
    PlatformProps {
        query: String::new(),
        models: Some(vec![
            model("Beta", Some(("×1.0", 10)), false),
            model("Alpha", Some(("×4.4 / ×8.8", 44)), true),
            model("Gamma", None, false),
        ]),
        is_price_split: true,
        trouble: None,
    }
}

fn option(reference: &str, unavailable: Option<SelectedInvalidReason>) -> NewChatOption {
    NewChatOption {
        reference: reference.to_owned(),
        name: reference.to_uppercase(),
        provider: Some(String::from("DeepSeek")),
        brand: Some(String::from("deepseek")),
        unavailable,
    }
}

fn props() -> ProvidersProps {
    ProvidersProps {
        new_chat: NewChatView {
            options: vec![option("codepuppy/beta", None), option("deepseek-byok/chat", None)],
            chosen: String::new(),
            is_usable: true,
            refused: None,
        },
        providers: vec![direct(KeyView::Saved(String::from("0001")), None), own(true, None)],
        platform: platform(),
        ..ProvidersProps::default()
    }
}

fn dialog(form: CustomProviderForm, test: Option<TestView>) -> ProviderDialog {
    let named = |(provider, name): (&str, &str)| ProviderName { id: id(provider), name: name.to_owned() };
    let providers = [("deepseek", "DeepSeek"), ("zhipuai", "智谱 GLM")].map(named).to_vec();
    ProviderDialog { form, title: Message::ProvidersAdd.into(), providers, test, elsewhere: Vec::new() }
}

fn with_dialog(form: CustomProviderForm, test: Option<TestView>) -> ProvidersProps {
    ProvidersProps { dialog: Some(dialog(form, test)), ..props() }
}

/// A whole endpoint, as it is typed.
fn endpoint() -> CustomProviderForm {
    CustomProviderForm {
        is_adding: true,
        name: String::from("公司内网网关"),
        base_url: String::from("https://llm.example.com/v1"),
        model: String::from("gpt-5-mini"),
        api_key: Redacted::new(KEY.to_owned()),
        ..CustomProviderForm::default()
    }
}

struct Window {
    node: Node,
    locale: Locale,
    intents: Vec<UiIntent>,
}

fn window_view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(window.locale);
    let context = RenderContext { catalog: &catalog, theme: &theme };
    let shown = render_node(&window.node, context, |w: &mut Window, intent| w.intents.push(intent));
    col().w_full().h_full().child(shown).child(overlay_layer())
}

fn runtime(props: &ProvidersProps) -> Runtime<Window> {
    let window = Window { node: view(props), locale: Locale::ZhCn, intents: Vec::new() };
    let mut rt = Runtime::new(window, window_view, (860.0, 1400.0), Env::new(false, 2.0));
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<Window>) {
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

fn press(rt: &mut Runtime<Window>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

/// What presses on `keys`, one after another, ask for in the end.
fn asks(props: &ProvidersProps, keys: &[&str]) -> Option<ProvidersAction> {
    let mut rt = runtime(props);
    keys.iter().for_each(|key| press(&mut rt, key));
    match intent_action(props, rt.state.intents.last().copied()?)? {
        FeatureAction::Providers(action) => Some(action),
        other => panic!("{other:?} is not of this page"),
    }
}

/// Everything the page says, from top to bottom.
fn says(props: &ProvidersProps) -> String {
    let rt = runtime(props);
    let words = rt.elements().into_iter().filter_map(|element| element.text.or(element.label));
    words.collect::<Vec<_>>().join("\n")
}

#[test]
fn every_state_of_the_page_has_its_words_in_both_languages() {
    let failed = |why: Message| Some(TestView::Failed(why.into()));
    let trouble = |says: Message, is_asking| Some(ListTrouble { says: says.into(), is_asking });
    let problem = |problem| CustomProviderForm { problem: Some(problem), ..endpoint() };
    let states = [
        ProvidersProps { is_reading: true, ..ProvidersProps::default() },
        ProvidersProps::default(),
        ProvidersProps { is_unread: true, ..ProvidersProps::default() },
        ProvidersProps { needs_credit: true, is_damaged: true, is_unread: true, ..props() },
        ProvidersProps {
            providers: [
                direct(KeyView::Environment, Some(TestView::Running)),
                direct(KeyView::Missing, None),
                direct(KeyView::Unread, None),
                own(false, None),
                own(true, Some(TestView::Passed(String::from("可用 · 320 毫秒")))),
                own(true, failed(Message::ProvidersTestTimeout)),
            ]
            .into_iter()
            .enumerate()
            .map(|(at, row)| ProviderRow { id: id(&format!("provider-{at}")), ..row })
            .collect(),
            ..props()
        },
        ProvidersProps {
            platform: PlatformProps {
                models: None,
                trouble: trouble(Message::ProvidersReasonNetwork, false),
                ..platform()
            },
            ..props()
        },
        ProvidersProps {
            platform: PlatformProps { trouble: trouble(Message::ProvidersReasonUpdate, true), ..platform() },
            ..props()
        },
        with_dialog(CustomProviderForm::adding(Some(id("deepseek"))), None),
        with_dialog(endpoint(), failed(Message::ProvidersTestKey)),
        with_dialog(problem(FormProblem::Refused(CustomProviderField::BaseUrl)), None),
        with_dialog(problem(FormProblem::NotSaved(Message::AppOperationFailed)), None),
        with_dialog(problem(FormProblem::Unconfirmed), None),
    ];
    for tree in states.iter().map(view) {
        assert_eq!(tree.validate(), Ok(()));
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{locale:?}");
        }
    }
}

#[test]
fn the_model_of_new_chats_is_chosen_from_what_there_is_and_a_gone_one_stays_the_choice() {
    let key = |index| list_item_key("models/new-chat", index);
    let chosen = |props: &ProvidersProps, index| asks(props, &["models/new-chat", &key(index)]);
    let set = |reference: &str| Some(ProvidersAction::SetNewChatModel(reference.to_owned()));
    let props = props();
    assert_eq!((chosen(&props, 0), chosen(&props, 2)), (set(""), set("deepseek-byok/chat")));

    let mut gone = props.clone();
    gone.new_chat.chosen = String::from("gone-byok/lost-model");
    assert!(says(&gone).contains("lost-model"));
    assert_eq!(chosen(&gone, 1), set("codepuppy/beta"));

    let mut unread = props;
    unread.new_chat.is_usable = false;
    let first = UiIntent::Choose { listbox: NEW_CHAT_KEY, index: 1 };
    assert_eq!(intent_action(&unread, first), None, "settings that cannot be read are not changed");
}

#[test]
fn a_saved_model_that_cannot_be_used_says_why_and_a_missing_balance_leads_to_the_account() {
    let mut props = props();
    props.new_chat.chosen = String::from("codepuppy/beta");
    for reason in
        [SelectedInvalidReason::NeedsLogin, SelectedInvalidReason::NeedsCredit, SelectedInvalidReason::ProviderGone]
    {
        let words = I18nCatalog::new(Locale::ZhCn).text(Message::selected_invalid(reason));
        assert!(!says(&props).contains(words));
        props.new_chat.options[0].unavailable = Some(reason);
        assert!(says(&props).contains(words), "{reason:?}");
        props.new_chat.options[0].unavailable = None;
    }
    assert!(runtime(&props).find("models/open-account").is_none());
    props.needs_credit = true;
    assert_eq!(asks(&props, &["models/open-account"]), Some(ProvidersAction::OpenAccount));
}

#[test]
fn a_provider_shows_the_end_of_its_key_and_only_what_can_be_done_with_it() {
    let row = |provider: &str, part: &str| format!("models/provider/{provider}:{part}");
    let more = |provider: &str| row(provider, "more");
    let entry = |provider: &str, index| menu_item_key(&more(provider), index);
    let props = props();
    let shown = says(&props);
    assert!(shown.contains("••••••••0001") && shown.contains("llm.example.com"));
    assert!(!shown.contains("0002"), "of a service of the user its host is shown");
    assert_eq!(asks(&props, &[&row("deepseek", "test")]), Some(ProvidersAction::Test(id("deepseek"))));
    let menu = |provider: &str, index| asks(&props, &[&more(provider), &entry(provider, index)]);
    assert_eq!(menu("deepseek", 0), Some(ProvidersAction::UpdateKey(id("deepseek"))));
    assert_eq!(menu("deepseek", 1), Some(ProvidersAction::RemoveKey(id("deepseek"))));
    assert_eq!(menu("gateway", 0), Some(ProvidersAction::Edit(id("gateway"))));
    assert_eq!(menu("gateway", 1), Some(ProvidersAction::Switch { id: id("gateway"), is_on: false }));
    assert_eq!(menu("gateway", 2), Some(ProvidersAction::Remove(id("gateway"))));

    // One without a usable key, and one that did not answer, ask for another key instead of a test.
    let failed = TestView::Failed(ChoiceLabel::Text(String::from("HTTP 401 · invalid key")));
    for (key, test, why) in [
        (KeyView::Missing, None, "密钥需要重新输入"),
        (KeyView::Saved(String::from("0001")), Some(failed), "HTTP 401 · invalid key"),
    ] {
        let alert = ProvidersProps { providers: vec![direct(key, test)], ..props.clone() };
        assert!(says(&alert).contains(why), "{why}");
        assert!(runtime(&alert).find(&row("deepseek", "test")).is_none());
        let update = asks(&alert, &[&row("deepseek", "update-key")]);
        assert_eq!(update, Some(ProvidersAction::UpdateKey(id("deepseek"))));
    }
    // A service of the user keeps its key with its address: the same button leads to the dialog that has both.
    let refused = TestView::Failed(ChoiceLabel::Text(String::from("HTTP 401 · invalid key")));
    for (key, test) in [(KeyView::Missing, None), (KeyView::Saved(String::from("0002")), Some(refused))] {
        let alert = ProvidersProps { providers: vec![ProviderRow { key, ..own(true, test) }], ..props.clone() };
        let update = asks(&alert, &[&row("gateway", "update-key")]);
        assert_eq!(update, Some(ProvidersAction::Edit(id("gateway"))));
    }

    let off = ProvidersProps { providers: vec![own(false, None)], ..props };
    let on = asks(&off, &[&more("gateway"), &entry("gateway", 1)]);
    assert_eq!(on, Some(ProvidersAction::Switch { id: id("gateway"), is_on: true }));
}

/// What could not be read is neither missing nor there, and another key can be typed for it.
#[test]
fn what_could_not_be_read_of_a_provider_is_said_and_never_that_it_has_nothing() {
    let unread = ProvidersProps { is_unread: true, ..ProvidersProps::default() };
    let words = says(&unread);
    assert!(words.contains("本地记录读不出来") && !words.contains("还没有接入自己的服务商"), "{words}");
    assert!(says(&ProvidersProps::default()).contains("还没有接入自己的服务商"));

    let keyless = ProvidersProps { providers: vec![direct(KeyView::Unread, None)], is_unread: true, ..props() };
    let words = says(&keyless);
    assert!(words.contains("DeepSeek") && !words.contains("需要密钥") && !words.contains("可用"), "{words}");
    let typed = asks(&keyless, &["models/provider/deepseek:update-key"]);
    assert_eq!(typed, Some(ProvidersAction::UpdateKey(id("deepseek"))));
}

/// A case of its own: Rune gives the first press after it to the menu that was left open here.
#[test]
fn a_key_of_the_environment_is_not_the_applications_to_remove() {
    let more = "models/provider/deepseek:more";
    let environment = ProvidersProps { providers: vec![direct(KeyView::Environment, None)], ..props() };
    let mut rt = runtime(&environment);
    press(&mut rt, more);
    assert!(rt.find(&menu_item_key(more, 0)).is_some() && rt.find(&menu_item_key(more, 1)).is_none());
}

#[test]
fn the_table_of_the_platform_is_searched_and_says_when_its_list_did_not_come() {
    let order = |props: &ProvidersProps| {
        let shown = says(props);
        ["Beta", "Alpha", "Gamma"].into_iter().filter(|name| shown.contains(name)).collect::<Vec<_>>()
    };
    let mut props = props();
    assert_eq!(order(&props), ["Beta", "Alpha", "Gamma"]);
    let shown = says(&props);
    assert!(shown.contains("识图") && shown.contains("价格（输入 / 输出）") && shown.contains("×4.4 / ×8.8"));
    props.platform.query = String::from(" ALP ");
    assert_eq!(order(&props), ["Alpha"]);

    props.platform.query.clear();
    props.platform.models.as_mut().unwrap().retain(|model| !model.reads_images);
    assert!(!says(&props).contains("识图"), "none of them reads images");

    let retry = |props: &ProvidersProps| asks(props, &["models/platform-retry"]);
    assert_eq!(retry_is_there(&props), None);
    let trouble = |is_asking| Some(ListTrouble { says: Message::ProvidersReasonNetwork.into(), is_asking });
    props.platform.trouble = trouble(false);
    assert!(says(&props).contains("平台模型清单暂时取不到") && says(&props).contains("网络连接失败"));
    assert_eq!(retry(&props), Some(ProvidersAction::ReadLists));
    props.platform.trouble = trouble(true);
    assert_eq!(retry(&props), None, "it is being asked for");

    let nothing = ProvidersProps { platform: PlatformProps::default(), ..props };
    assert!(says(&nothing).contains("价格"), "a platform that never said anything has no prices");
}

fn retry_is_there(props: &ProvidersProps) -> Option<(f32, f32)> {
    runtime(props).find("models/platform-retry")
}

#[test]
fn the_dialog_asks_for_what_a_provider_needs_and_goes_on_only_with_all_of_it() {
    let known = CustomProviderForm::adding(Some(id("deepseek")));
    let shown = says(&with_dialog(known.clone(), None));
    assert!(shown.contains("服务商") && !shown.contains("接口类型"), "a known one only needs its key");
    let save = |form: &CustomProviderForm| asks(&with_dialog(form.clone(), None), &["models/provider-save"]);
    let test = |form: &CustomProviderForm| asks(&with_dialog(form.clone(), None), &["models/provider-test"]);
    assert_eq!((save(&known), test(&known)), (None, None));
    assert_eq!(known.missing(), Some(Message::ProvidersFillKey));
    let keyed = CustomProviderForm { api_key: Redacted::new(KEY.to_owned()), ..known };
    assert_eq!(
        (save(&keyed), test(&keyed)),
        (Some(ProvidersAction::Save(keyed.seen)), Some(ProvidersAction::TestTyped(keyed.seen)))
    );
    assert!(!says(&with_dialog(keyed, None)).contains(KEY), "a key is only ever dots");

    let choice = |index| {
        let props = with_dialog(endpoint(), None);
        asks(&props, &["models/provider-choice", &list_item_key("models/provider-choice", index)])
    };
    assert_eq!(choice(1), Some(ProvidersAction::Choose(Some(id("zhipuai")))));

    let mut form = endpoint();
    assert_eq!(form.missing(), None);
    for (field, words) in [
        (CustomProviderField::ApiKey, Message::ProvidersFillKey),
        (CustomProviderField::Model, Message::ProvidersFillModels),
        (CustomProviderField::BaseUrl, Message::ProvidersFillAddress),
        (CustomProviderField::Name, Message::ProvidersFillName),
    ] {
        form.set_text(field, String::from("  "));
        assert_eq!(form.missing(), Some(words), "{field:?}");
        assert_eq!(save(&form), None);
    }
    let edited = CustomProviderForm { editing: Some(id("gateway")), api_key: Redacted::default(), ..endpoint() };
    assert_eq!(edited.missing(), None, "the stored key stays");
}

#[test]
fn the_dialog_says_how_the_provider_answered_and_what_is_wrong_with_a_field() {
    let passed = with_dialog(endpoint(), Some(TestView::Passed(String::from("连通，320 毫秒"))));
    assert!(says(&passed).contains("连通，320 毫秒"));
    let running = with_dialog(endpoint(), Some(TestView::Running));
    assert_eq!(asks(&running, &["models/provider-test"]), None, "one test at a time");
    let refused =
        CustomProviderForm { problem: Some(FormProblem::Refused(CustomProviderField::BaseUrl)), ..endpoint() };
    let words = I18nCatalog::new(Locale::ZhCn).text(Message::SettingsErrorInvalidInput);
    assert!(says(&with_dialog(refused, None)).contains(words));
    let saving = CustomProviderForm { saving: Some(1), ..endpoint() };
    assert_eq!(asks(&with_dialog(saving, None), &["models/provider-save"]), None, "it is being saved");

    let images = |images| {
        let props = with_dialog(CustomProviderForm { images, ..endpoint() }, None);
        asks(&props, &["models/custom-images"])
    };
    assert_eq!(images(Checked::Off), Some(ProvidersAction::SetImages(true)));
    assert_eq!(images(Checked::Mixed), Some(ProvidersAction::SetImages(true)));
    assert_eq!(images(Checked::On), Some(ProvidersAction::SetImages(false)));
}

#[test]
fn a_damaged_list_of_endpoints_is_set_aside_from_here_and_another_provider_drops_the_typed_key() {
    let damaged = ProvidersProps { is_damaged: true, ..props() };
    assert_eq!(asks(&damaged, &["models/custom-repair"]), Some(ProvidersAction::Repair));
    assert_eq!(asks(&props(), &["models/providers-add"]), Some(ProvidersAction::Add));

    let mut form = endpoint();
    form.choose(Some(id("zhipuai")));
    assert_eq!(form.api_key.expose_secret(), "", "it was typed for another provider");
    form.choose(None);
    assert_eq!(form.name, "公司内网网关", "what was typed of the endpoint is still there");
}
