//! Account page states rendered headlessly, and their intents.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_contracts::entities::{AccountEpoch, AccountId};
use codepuppy_contracts::primitives::{CurrencyCode, MoneyMinor};
use codepuppy_ui::host::{Cx, El, ElementInfo, Env, Runtime};
use codepuppy_ui::{DesktopTheme, I18nCatalog, Locale, Node, RenderContext, ThemeChoice, UiIntent, render_node};

use super::*;

fn signed_in(balance: Option<MoneyMinor>, reauth_required: bool) -> AccountViewState {
    AccountViewState::SignedIn {
        account_id: AccountId::new("acct_7f3a").unwrap(),
        epoch: AccountEpoch::new(4),
        display_name: String::from("小明"),
        masked_contact: String::from("x***@example.com"),
        edition_label: AccountEditionChoice::Cn,
        route_mode: AccountRouteChoice::PlatformRelay,
        membership: AccountMembershipBadge::Grace,
        balance,
        reauth_required,
    }
}

fn props(state: AccountViewState) -> ViewProps {
    ViewProps {
        state,
        cloud_runs: Vec::new(),
        wallet: None,
        edition: AccountEditionChoice::Intl,
        manual_endpoints: false,
    }
}

fn cny(minor: i64) -> MoneyMinor {
    MoneyMinor::new(minor, CurrencyCode::parse("CNY").unwrap())
}

struct Window {
    node: Node,
    locale: Locale,
    intents: Vec<UiIntent>,
}

fn window_view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), 14);
    let catalog = I18nCatalog::new(window.locale);
    render_node(&window.node, RenderContext { catalog: &catalog, theme: &theme }, |w: &mut Window, intent| {
        w.intents.push(intent);
    })
}

fn runtime(props: &ViewProps, locale: Locale) -> Runtime<Window> {
    let window = Window { node: view(props), locale, intents: Vec::new() };
    let mut rt = Runtime::new(window, window_view, (720.0, 1200.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn element(rt: &Runtime<Window>, key: &str) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|info| info.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no element {key}"))
}

fn press(rt: &mut Runtime<Window>, key: &str) -> Option<UiIntent> {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.state.intents.last().copied()
}

#[test]
fn every_state_validates_and_resolves_in_both_locales() {
    for state in [
        AccountViewState::SignedOut,
        AccountViewState::SigningInPkce { state_hint: String::from("K7QF-2M") },
        AccountViewState::SigningInPkce { state_hint: String::new() },
        signed_in(Some(cny(1234)), true),
        signed_in(None, false),
    ] {
        for manual_endpoints in [false, true] {
            let cloud_runs = if manual_endpoints { runs(25) } else { Vec::new() };
            let tree = view(&ViewProps { manual_endpoints, cloud_runs, ..props(state.clone()) });
            assert_eq!(tree.validate(), Ok(()), "{state:?}");
            for locale in Locale::ALL {
                assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{state:?} {locale:?}");
            }
        }
    }
}

#[test]
fn signed_out_offers_the_region_and_signs_in_with_it() {
    let props = props(AccountViewState::SignedOut);
    let mut rt = runtime(&props, Locale::ZhCn);
    assert_eq!(element(&rt, "account/title").text.as_deref(), Some("Code Puppy 账户"));
    let sign_in = element(&rt, "account/sign-in");
    assert_eq!((sign_in.role, sign_in.label.as_deref()), ("button", Some("登录 Code Puppy")));
    assert_eq!(element(&rt, "account/edition").role, "listbox");
    let intl = element(&rt, "account/edition-intl");
    assert_eq!((intl.role, intl.label.as_deref()), ("option", Some("国际版")));
    assert_eq!(element(&rt, "account/edition-cn").label.as_deref(), Some("中国大陆"));
    let endpoints = element(&rt, "account/endpoints");
    assert_eq!((endpoints.role, endpoints.label.as_deref()), ("status", Some("正在使用默认服务地址")));
    let intent = press(&mut rt, "account/edition-cn").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::ChooseEdition(AccountEditionChoice::Cn)));
    let intent = press(&mut rt, "account/sign-in").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::SignIn(AccountEditionChoice::Intl)));
    let manual = runtime(&ViewProps { manual_endpoints: true, ..props.clone() }, Locale::EnUs);
    let endpoints = element(&manual, "account/endpoints");
    assert_eq!((endpoints.role, endpoints.label.as_deref()), ("alert", Some("Manual endpoints are in use")));
    assert_eq!(element(&manual, "account/sign-in").label.as_deref(), Some("Sign in to Code Puppy"));
}

#[test]
fn browser_sign_in_shows_its_code_and_can_be_cancelled() {
    let props = props(AccountViewState::SigningInPkce { state_hint: String::from("K7QF-2M") });
    let mut rt = runtime(&props, Locale::ZhCn);
    assert_eq!(element(&rt, "account/pkce-waiting").role, "status");
    let hint = element(&rt, "account/pkce-hint");
    assert_eq!((hint.role, hint.label.as_deref()), ("textbox", Some("浏览器页面上应显示的代码")));
    assert!(rt.find("account/sign-in").is_none(), "no second sign-in while one is open");
    let intent = press(&mut rt, "account/pkce-cancel").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::CancelSignIn));
    let without_hint =
        view(&ViewProps { state: AccountViewState::SigningInPkce { state_hint: String::from("  ") }, ..props });
    assert!(without_hint.find("account/pkce-hint").is_none());
}

#[test]
fn signed_in_shows_identity_badges_and_an_integer_balance() {
    let props = props(signed_in(Some(cny(1234)), false));
    let rt = runtime(&props, Locale::ZhCn);
    assert_eq!(element(&rt, "account/identity").label.as_deref(), Some("当前账户"));
    assert_eq!(element(&rt, "account/display-name").text.as_deref(), Some("小明"));
    assert_eq!(element(&rt, "account/contact").text.as_deref(), Some("x***@example.com"));
    assert!(
        rt.elements().iter().all(|info| info.text.as_deref() != Some("acct_7f3a")),
        "the raw account id is not shown"
    );
    for (key, label) in [
        ("account/edition-badge", "中国大陆"),
        ("account/route-badge", "平台中继"),
        ("account/membership", "会员宽限期"),
    ] {
        let badge = element(&rt, key);
        assert_eq!((badge.role, badge.label.as_deref()), ("status", Some(label)));
    }
    let balance = element(&rt, "account/balance");
    assert_eq!((balance.role, balance.label.as_deref()), ("textbox", Some("余额")));
    assert_eq!(
        element(&rt, &codepuppy_ui::widgets::preview_text_key("account/balance")).text.as_deref(),
        Some("¥12.34")
    );
    assert!(rt.find("account/reauth-required").is_none());
    let usd = props_with_balance(MoneyMinor::new(5, CurrencyCode::parse("USD").unwrap()));
    let rt = runtime(&usd, Locale::EnUs);
    assert_eq!(
        element(&rt, &codepuppy_ui::widgets::preview_text_key("account/balance")).text.as_deref(),
        Some("$0.05")
    );
    assert_eq!(element(&rt, "account/membership").label.as_deref(), Some("Membership grace period"));
    let unknown = runtime(&props_for(signed_in(None, false)), Locale::ZhCn);
    assert_eq!(
        element(&unknown, &codepuppy_ui::widgets::preview_text_key("account/balance")).text.as_deref(),
        Some("余额暂不可用")
    );
}

fn props_with_balance(balance: MoneyMinor) -> ViewProps {
    props(signed_in(Some(balance), false))
}

fn props_for(state: AccountViewState) -> ViewProps {
    props(state)
}

#[test]
fn signed_in_actions_carry_the_epoch_shown() {
    let props = props(signed_in(Some(cny(0)), true));
    let mut rt = runtime(&props, Locale::ZhCn);
    let alert = element(&rt, "account/reauth-required");
    assert_eq!((alert.role, alert.label.as_deref()), ("alert", Some("登录已失效，请重新登录")));
    let epoch = AccountEpoch::new(4);
    let intent = press(&mut rt, "account/reauth").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::Reauthenticate { epoch }));
    let intent = press(&mut rt, "account/switch").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::SwitchAccount { epoch }));
    let intent = press(&mut rt, "account/refresh").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::RefreshAccount { epoch }));
    let intent = press(&mut rt, "account/wallet").unwrap();
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::OpenWallet { epoch }));
    let intent = press(&mut rt, "account/sign-out").unwrap();
    assert_eq!(intent, UiIntent::Command("account.sign-out"));
    assert_eq!(intent_action(&props, intent), Some(FeatureAction::SignOut { epoch }));
    // Re-sign-in only applies while the sign-in has expired.
    let current = props_for(signed_in(None, false));
    assert_eq!(intent_action(&current, UiIntent::Command(REAUTH_COMMAND)), None);
}

#[test]
fn intents_only_apply_to_the_state_shown() {
    let signed_out = props(AccountViewState::SignedOut);
    let signing_in = props(AccountViewState::SigningInPkce { state_hint: String::new() });
    let signed_in = props(signed_in(None, false));
    assert_eq!(intent_action(&signed_out, UiIntent::Command("account.sign-out")), None);
    assert_eq!(intent_action(&signed_out, UiIntent::Command(CANCEL_SIGN_IN_COMMAND)), None);
    assert_eq!(intent_action(&signing_in, UiIntent::Command("account.sign-in")), None);
    assert_eq!(intent_action(&signed_in, UiIntent::Command("account.sign-in")), None);
    assert_eq!(intent_action(&signed_in, UiIntent::Choose { listbox: "account/edition", index: 0 }), None);
    assert_eq!(intent_action(&signed_out, UiIntent::Choose { listbox: "account/edition", index: 2 }), None);
    assert_eq!(intent_action(&signed_out, UiIntent::Choose { listbox: "settings/followup", index: 0 }), None);
    assert_eq!(intent_action(&signed_in, UiIntent::Command("settings.repair")), None);
    for command in [REFRESH_COMMAND, OPEN_WALLET_COMMAND] {
        assert_eq!(intent_action(&signed_out, UiIntent::Command(command)), None);
        assert_eq!(intent_action(&signing_in, UiIntent::Command(command)), None);
    }
}

fn runs(count: usize) -> Vec<CloudRunSummary> {
    use CloudRunBadge::{Cancelled, Failed, Pending, Running, Succeeded};
    let badges = [Pending, Running, Succeeded, Failed, Cancelled].into_iter().cycle();
    badges.take(count).enumerate().map(|(n, badge)| CloudRunSummary { reference: format!("job_{n}"), badge }).collect()
}

#[test]
fn a_signed_in_account_lists_its_cloud_tasks_with_their_state() {
    let mut props = props(signed_in(None, false));
    let rt = runtime(&props, Locale::ZhCn);
    assert_eq!(element(&rt, "account/cloud").label.as_deref(), Some("云端任务"));
    assert_eq!(element(&rt, "account/cloud-empty").label.as_deref(), Some("暂无运行中的云端任务"));
    props.cloud_runs = runs(25);
    let rt = runtime(&props, Locale::ZhCn);
    assert!(rt.find("account/cloud-empty").is_none());
    for (row, label) in [(0, "等待运行"), (1, "运行中"), (2, "已完成"), (3, "失败"), (4, "已取消")] {
        let reference = element(&rt, &format!("account/cloud-run-{row}-reference"));
        assert_eq!(reference.text, Some(format!("job_{row}")));
        assert_eq!(element(&rt, &format!("account/cloud-run-{row}-status")).label.as_deref(), Some(label));
    }
    let tree = view(&props);
    let Some(Node::VirtualList { total_count, items, .. }) = tree.find("account/cloud-runs") else { panic!() };
    assert_eq!((*total_count, items.len()), (25, 20), "the list says how many there are");
    let signed_out = ViewProps { state: AccountViewState::SignedOut, ..props };
    assert!(view(&signed_out).find("account/cloud").is_none(), "nobody's tasks are shown signed out");
}

#[test]
fn an_open_wallet_says_where_it_is_and_only_while_its_account_is_shown() {
    let address = "https://wallet.example.com/wallet";
    let open = ViewProps { wallet: Some(address.to_owned()), ..props(signed_in(None, false)) };
    let drawn = runtime(&open, Locale::ZhCn);
    assert_eq!(element(&drawn, "account/wallet-address").text.as_deref(), Some(address));
    assert!(drawn.find(WALLET_VIEW_KEY).is_some(), "its page has a place");
    let close = UiIntent::Command(CLOSE_WALLET_COMMAND);
    assert_eq!(intent_action(&open, close), Some(FeatureAction::CloseWallet));
    let gone = ViewProps { state: AccountViewState::SignedOut, ..open };
    assert!(runtime(&gone, Locale::ZhCn).find("account/wallet-address").is_none());
    let closed = props(signed_in(None, false));
    assert!(runtime(&closed, Locale::ZhCn).find("account/wallet-address").is_none());
    assert_eq!(intent_action(&closed, close), None);
}
