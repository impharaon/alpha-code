//! The states of the account page and of the menu rendered headlessly, and their intents.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_ui::components::{guide_step_key, overlay_layer};
use codepuppy_ui::host::{Cx, El, ElementInfo, Env, Runtime, col};
use codepuppy_ui::{DesktopTheme, I18nCatalog, Locale, RenderContext, ThemeChoice, UiIntent, page_window, render_node};

use super::guide::GuideAction;
use super::menu::{MenuAccount, MenuAction, MenuProps, MenuSummary, TrendView};
use super::wallet::{WALLET_VIEW_KEY, WalletProps, WalletTrouble};
use super::*;

const EPOCH: AccountEpoch = AccountEpoch::new(4);

fn plan() -> PlanView {
    let week = QuotaView { used: 38, limit: 100, left: "剩余 62 额度".into(), reset: "12 月 25 日重置".into() };
    PlanView { name: String::from("专业版"), week }
}

fn found(plan: Option<PlanView>) -> OverviewView {
    OverviewView { balance: String::from("¥1,000.00"), plan }
}

fn bill(at: i64, content: Message, kind: Option<Message>, shown: &str, hundredths: i64) -> BillView {
    BillView {
        at,
        time: format!("12-{at} 09:30"),
        full_time: format!("2026-12-{at} 09:30:05"),
        content,
        kind,
        amount: AmountView {
            shown: shown.to_owned(),
            hundredths,
            unit: String::from("CNY"),
            is_gain: hundredths > 0,
            is_held: false,
        },
    }
}

fn account() -> SignedInView {
    let days = ["12-16", "12-17"].map(|day| ChoiceLabel::Text(day.to_owned()));
    SignedInView {
        epoch: EPOCH,
        name: Some(String::from("w***@example.test")),
        reauth_required: false,
        overview: Loaded::Ready(found(Some(plan()))),
        overview_old: None,
        spend: Loaded::Ready(SpendView {
            days: days.into_iter().chain([Message::AccountToday.into()]).collect(),
            sources: vec![(Message::AccountSpendChat, vec![120, 0, 45]), (Message::AccountSpendWeb, vec![0, 30, 5])],
        }),
        bills: Loaded::Ready(vec![
            bill(22, Message::AccountSpendChat, Some(Message::LedgerUsage), "−¥0.45", -45),
            bill(21, Message::LedgerPayment, None, "+¥1,000.00", 100_000),
        ]),
        ledger_old: None,
    }
}

fn props(state: AccountViewState) -> ViewProps {
    ViewProps { state, edition: AccountEditionChoice::Intl }
}

fn signed_in(account: SignedInView) -> ViewProps {
    props(AccountViewState::SignedIn(Box::new(account)))
}

fn menu(account: MenuAccount, plan: Option<PlanView>) -> MenuProps {
    let trend =
        TrendView { label: "近 3 天".into(), read: "近 3 天用量:1、2、3".into(), tokens: vec![1, 2, 3] };
    let is_signed_in = account == MenuAccount::SignedIn;
    MenuProps {
        is_open: true,
        account,
        epoch: AccountEpoch::new(3),
        edition: AccountEditionChoice::default(),
        name: is_signed_in.then(|| String::from("w***@example.test")),
        summary: is_signed_in.then(|| MenuSummary {
            overview: found(plan),
            today: String::from("190.0 万"),
            trend: Some(trend),
        }),
        scheme: ThemeChoice::System,
        version: String::from("版本 0.4.0"),
        is_copied: false,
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

fn runtime(node: Node, locale: Locale) -> Runtime<Window> {
    let window = Window { node, locale, intents: Vec::new() };
    let mut rt = Runtime::new(window, window_view, (720.0, 1200.0), Env::new(false, 2.0));
    settle(&mut rt);
    rt
}

/// The menu where a window has it: beside the page, no wider than its picture.
fn foot(props: &MenuProps) -> Node {
    Stack::row("test/foot").child(menu::view(props)).into()
}

fn settle(rt: &mut Runtime<Window>) {
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

fn element(rt: &Runtime<Window>, key: &str) -> ElementInfo {
    rt.elements()
        .into_iter()
        .find(|info| info.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no element {key}"))
}

fn label(rt: &Runtime<Window>, key: &str) -> String {
    let element = element(rt, key);
    element.label.or(element.text).unwrap_or_default()
}

fn press(rt: &mut Runtime<Window>, key: &str) -> UiIntent {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not drawn"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.state.intents.last().copied().unwrap_or_else(|| panic!("{key} does nothing"))
}

/// What a press on `key` of the page asks for.
fn asks(props: &ViewProps, key: &str) -> Option<FeatureAction> {
    let mut rt = runtime(view(props), Locale::ZhCn);
    intent_action(props, press(&mut rt, key))
}

fn menu_asks(props: &MenuProps, key: &str) -> Option<MenuAction> {
    let mut rt = runtime(foot(props), Locale::ZhCn);
    menu::intent_action(props, press(&mut rt, key))
}

fn is_drawn(props: &ViewProps, key: &str) -> bool {
    runtime(view(props), Locale::ZhCn).find(key).is_some()
}

/// What each state of the sign-in makes of the guide: how far its steps are, and what its button does next. It can
/// always be left.
#[test]
fn the_guide_says_how_far_it_is_and_its_button_does_what_comes_next() {
    let waits = AccountViewState::SigningInPkce { state_hint: String::from("K7QF-2M") };
    let here = AccountViewState::SignedIn(Box::new(account()));
    let (due, later) = (["登录账号 进行中", "选择模型"], ["登录账号 已完成", "选择模型 进行中"]);
    let sign_in = FeatureAction::SignIn(AccountEditionChoice::Intl);
    let cases = [
        (AccountViewState::SignedOut, due, guide::SIGN_IN, "登录", GuideAction::Account(sign_in)),
        (AccountViewState::Unread, due, guide::SIGN_IN, "登录", GuideAction::Account(sign_in)),
        (waits, due, guide::CANCEL, "取消登录", GuideAction::Account(FeatureAction::CancelSignIn)),
        (here, later, guide::GO_ON, "继续", GuideAction::GoOn),
    ];
    for (state, [first, second], button, words, action) in cases {
        let account = props(state);
        let mut rt = runtime(guide::view(&account, None).unwrap(), Locale::ZhCn);
        let steps = [0, 1, 2].map(|index| label(&rt, &guide_step_key(guide::GUIDE, index)));
        assert_eq!(steps, [first, second, "打开第一个项目"], "{account:?}");
        assert_eq!(label(&rt, button), words);
        assert_eq!(guide::intent_action(&account, press(&mut rt, button)), Some(action));
        assert_eq!(guide::intent_action(&account, press(&mut rt, guide::SKIP)), Some(GuideAction::Skip));
        let is_waiting = matches!(account.state, AccountViewState::SigningInPkce { .. });
        assert_eq!(rt.find("guide/pkce-hint").is_some(), is_waiting, "the code of the browser: {account:?}");
        assert!(rt.find(guide::FAILED).is_none());
        let failed = guide::view(&account, Some(Message::AccountServiceUnreachable.into())).unwrap();
        assert!(runtime(failed, Locale::ZhCn).find(guide::FAILED).is_some(), "{account:?}");
    }
    // A press that comes when the account is another one already does nothing.
    let late = props(AccountViewState::SignedIn(Box::new(account())));
    assert_eq!(guide::intent_action(&late, Command::AccountSignIn.into()), None);
}

#[test]
fn every_state_of_the_page_and_the_menu_has_its_words_in_both_languages() {
    let failed = SignedInView {
        overview: Loaded::Failed(Message::AccountServiceUnreachable.into()),
        spend: Loaded::Failed(Message::AccountServiceUnreachable.into()),
        bills: Loaded::Failed(Message::AccountServiceUnreachable.into()),
        ..account()
    };
    let loading =
        SignedInView { overview: Loaded::Loading, spend: Loaded::Loading, bills: Loaded::Loading, ..account() };
    let states = [
        AccountViewState::Reading,
        AccountViewState::SignedOut,
        AccountViewState::Unread,
        AccountViewState::SigningInPkce { state_hint: String::from("K7QF-2M") },
        AccountViewState::SigningInPkce { state_hint: String::new() },
        AccountViewState::SignedIn(Box::new(account())),
        AccountViewState::SignedIn(Box::new(SignedInView { name: None, bills: Loaded::Ready(vec![]), ..account() })),
        AccountViewState::SignedIn(Box::new(SignedInView { reauth_required: true, ..failed.clone() })),
        AccountViewState::SignedIn(Box::new(failed)),
        AccountViewState::SignedIn(Box::new(loading)),
        AccountViewState::SignedIn(Box::new(SignedInView {
            overview_old: Some(Message::AccountServiceUnreachable.into()),
            ledger_old: Some(Message::AccountServiceUnreachable.into()),
            ..account()
        })),
    ];
    let why = || Some(Message::AccountServiceUnreachable.into());
    let guides: Vec<Node> = states.iter().filter_map(|state| guide::view(&props(state.clone()), why())).collect();
    assert_eq!(guides.len(), states.len() - 1, "there is none while nobody knows who is signed in");
    let pages = states.map(|state| view(&props(state)));
    let trouble = [None, Some(WalletTrouble::SignInOver), Some(WalletTrouble::Failed(Message::AccountUnreachable))];
    let (page, epoch) = (WebPage::TopUp, AccountEpoch::new(1));
    let shown = WalletProps { page, epoch, trouble: None, has_page: true, needs_sign_in: false };
    let wallets = trouble.map(|trouble| wallet::view(&WalletProps { trouble, ..shown }));
    let menus = [
        menu(MenuAccount::Reading, None),
        menu(MenuAccount::SignedOut, None),
        menu(MenuAccount::Unread, None),
        menu(MenuAccount::SignedIn, None),
        menu(MenuAccount::SignedIn, Some(plan())),
        MenuProps { is_open: false, summary: None, is_copied: true, ..menu(MenuAccount::SignedIn, None) },
    ];
    for tree in pages.into_iter().chain(guides).chain(wallets).chain(menus.map(|props| menu::view(&props))) {
        assert_eq!(tree.validate(), Ok(()));
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&tree), Vec::<&str>::new(), "{locale:?}");
        }
    }
}

#[test]
fn whoever_is_signed_out_gets_one_way_in() {
    let props = props(AccountViewState::SignedOut);
    let rt = runtime(view(&props), Locale::ZhCn);
    assert_eq!(label(&rt, "account/signed-out"), "登录后可以查看账户与用量");
    assert_eq!(label(&rt, "account/sign-in"), "登录");
    assert_eq!(asks(&props, "account/sign-in"), Some(FeatureAction::SignIn(AccountEditionChoice::Intl)));
}

/// What is stored of the sign-in could not be read: that is said where the way in is, on the page and in the menu.
#[test]
fn a_sign_in_that_cannot_be_read_is_said_beside_the_way_in() {
    let props = props(AccountViewState::Unread);
    let rt = runtime(view(&props), Locale::ZhCn);
    assert!(rt.find("account/unread").is_some());
    assert_eq!(asks(&props, "account/sign-in"), Some(FeatureAction::SignIn(AccountEditionChoice::Intl)));
    let menu = menu(MenuAccount::Unread, None);
    let sign_in = MenuAction::Account(FeatureAction::SignIn(menu.edition));
    assert_eq!(menu_asks(&menu, "account/menu-sign-in"), Some(sign_in));
    let rt = runtime(foot(&menu), Locale::ZhCn);
    assert!(rt.find("account/sign-out").is_none(), "nobody is signed in");
}

#[test]
fn a_sign_in_in_the_browser_shows_its_code_and_can_be_left() {
    let props = props(AccountViewState::SigningInPkce { state_hint: String::from("K7QF-2M") });
    let rt = runtime(view(&props), Locale::ZhCn);
    assert_eq!(label(&rt, "account/pkce-hint"), "K7QF-2M");
    assert!(rt.find("account/sign-in").is_none(), "no second sign-in while one is open");
    assert_eq!(asks(&props, "account/pkce-cancel"), Some(FeatureAction::CancelSignIn));
    let state = AccountViewState::SigningInPkce { state_hint: String::from("  ") };
    assert!(!is_drawn(&ViewProps { state, ..props }, "account/pkce-hint"));
}

#[test]
fn a_member_sees_the_plan_what_is_left_of_the_week_and_the_balance() {
    let props = signed_in(account());
    let rt = runtime(view(&props), Locale::ZhCn);
    assert_eq!(label(&rt, "account/picture"), "w***@example.test");
    assert_eq!(label(&rt, "account/plan"), "专业版");
    let texts: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
    for words in ["余额", "¥1,000.00", "7 天额度", "38%", "· 12 月 25 日重置", "剩余 62 额度", "最近 7 日花费", "账单"]
    {
        assert!(texts.iter().any(|text| text == words), "{words} in {texts:?}");
    }
    assert!(rt.find("account/plans").is_none(), "a member has a plan already");
    for (key, page) in [("account/manage", WebPage::Account), ("account/top-up", WebPage::TopUp)] {
        assert_eq!(asks(&props, key), Some(FeatureAction::OpenWeb { page, epoch: EPOCH }));
    }
}

#[test]
fn whoever_has_no_plan_is_shown_the_way_to_one_and_no_week() {
    let props = signed_in(SignedInView { name: None, overview: Loaded::Ready(found(None)), ..account() });
    let rt = runtime(view(&props), Locale::ZhCn);
    assert_eq!(label(&rt, "account/plan"), "未开通会员");
    assert_eq!(label(&rt, "account/picture"), "我的账户");
    assert!(rt.find("account/week").is_none());
    let open = FeatureAction::OpenWeb { page: WebPage::Plans, epoch: EPOCH };
    assert_eq!(asks(&props, "account/plans"), Some(open));
}

#[test]
fn what_failed_says_why_and_is_asked_for_again_beside_what_is_there() {
    let why = || Loaded::Failed(ChoiceLabel::Text(String::from("账户服务返回了错误(http-5xx)")));
    let no_overview = signed_in(SignedInView { overview: why(), ..account() });
    let rt = runtime(view(&no_overview), Locale::ZhCn);
    assert!(rt.find("account/identity").is_none() && rt.find("account/spend-chart").is_some());
    let again = |what| Some(FeatureAction::Read { what, epoch: EPOCH });
    assert_eq!(asks(&no_overview, "account/overview:retry"), again(AccountRead::Overview));

    let no_bills =
        signed_in(SignedInView { bills: Loaded::Failed(Message::AccountServiceUnreachable.into()), ..account() });
    let rt = runtime(view(&no_bills), Locale::ZhCn);
    assert!(rt.find("account/identity").is_some() && rt.find("account/bills-export").is_none());
    assert_eq!(asks(&no_bills, "account/bills:retry"), again(AccountRead::Ledger));

    // What was read before stays, and says that it is not new.
    let why = || Some(ChoiceLabel::Text(String::from("刷新失败：暂时连不上账户服务")));
    let old = SignedInView { overview_old: why(), ledger_old: why(), ..account() };
    let props = signed_in(old.clone());
    let rt = runtime(view(&props), Locale::ZhCn);
    assert!(rt.find("account/identity").is_some() && rt.find("account/bills-export").is_some());
    assert_eq!(asks(&props, "account/overview-old:retry"), again(AccountRead::Overview));
    assert_eq!(asks(&props, "account/ledger-old:retry"), again(AccountRead::Ledger));
    // Only one thing is to be done once the sign-in is over.
    let over = signed_in(SignedInView { reauth_required: true, ..old });
    assert!(!is_drawn(&over, "account/overview-old:retry") && !is_drawn(&over, "account/ledger-old:retry"));
}

#[test]
fn a_sign_in_that_is_over_is_said_once_and_can_be_renewed() {
    let over = || Loaded::Failed(Message::AccountReauthRequired.into());
    let props = signed_in(SignedInView {
        reauth_required: true,
        overview: over(),
        spend: Loaded::Loading,
        bills: Loaded::Loading,
        ..account()
    });
    let drawn = view(&props);
    for part in ["account/overview", "account/spend-card", "account/bills"] {
        assert!(drawn.find(part).is_none(), "{part} has nothing to show");
    }
    assert_eq!(asks(&props, "account/reauth"), Some(FeatureAction::Reauthenticate { epoch: EPOCH }));
    // What was read before stays.
    let props = signed_in(SignedInView { reauth_required: true, ..account() });
    assert!(is_drawn(&props, "account/reauth-required") && is_drawn(&props, "account/identity"));
}

#[test]
fn bills_are_sorted_by_when_they_were_and_by_what_they_came_to() {
    let props = signed_in(SignedInView {
        bills: Loaded::Ready(vec![
            bill(22, Message::AccountSpendChat, Some(Message::LedgerUsage), "−¥9.00", -900),
            bill(21, Message::LedgerPayment, None, "+¥1,000.00", 100_000),
            bill(20, Message::AccountSpendWeb, Some(Message::LedgerUsage), "−¥0.45", -45),
        ]),
        ..account()
    });
    let mut rt = runtime(view(&props), Locale::ZhCn);
    let order = |rt: &Runtime<Window>| {
        let mut rows: Vec<(f32, String)> = (0..3)
            .map(|row| element(rt, &format!("account/bill-{row}-amount")))
            .map(|info| (info.rect[1], info.text.unwrap_or_default()))
            .collect();
        rows.sort_by(|(one, _), (other, _)| one.total_cmp(other));
        rows.into_iter().map(|(_, text)| text).collect::<Vec<_>>()
    };
    assert_eq!(order(&rt), ["−¥9.00", "+¥1,000.00", "−¥0.45"], "as the account service gave them");
    let head = rt
        .elements()
        .into_iter()
        .filter(|info| info.label.as_deref().is_some_and(|label| label.contains("金额")))
        .find_map(|info| info.key)
        .expect("the amounts can be sorted by");
    let (x, y) = rt.find(&head).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    let up = order(&rt);
    assert!(up == ["−¥9.00", "−¥0.45", "+¥1,000.00"] || up == ["+¥1,000.00", "−¥0.45", "−¥9.00"], "{up:?}");
}

#[test]
fn bills_are_saved_as_numbers_and_never_as_a_formula() {
    let props = signed_in(account());
    assert_eq!(asks(&props, "account/bills-export"), Some(FeatureAction::ExportBills { epoch: EPOCH }));
    let AccountViewState::SignedIn(shown) = &props.state else { panic!("signed in") };
    let Loaded::Ready(bills) = &shown.bills else { panic!("there are bills") };
    let mut held = bill(22, Message::AccountSpendChat, Some(Message::LedgerHeld), "¥0.40", 40);
    held.amount.is_held = true;
    held.amount.is_gain = false;
    let mut allowance = bill(22, Message::AccountSpendChat, Some(Message::LedgerAllowanceUsed), "−8 额度", -800);
    allowance.amount.unit = String::from("额度");
    let mixed = [held, bills[0].clone(), allowance, bills[1].clone()];
    let file = bills_file(&mixed, &I18nCatalog::new(Locale::ZhCn));
    let lines: Vec<&str> = file.trim_start_matches('\u{feff}').lines().collect();
    let expected = [
        "时间,内容,类型,金额,单位",
        "2026-12-22 09:30:05,对话,预扣冻结 (¥0.40),,CNY",
        "2026-12-22 09:30:05,对话,用量结算,-0.45,CNY",
        "2026-12-22 09:30:05,对话,额度使用,-8,额度",
        "2026-12-21 09:30:05,充值,—,1000,CNY",
    ];
    assert_eq!(lines, expected);
    // Nothing to save, nothing to press.
    let nothing = signed_in(SignedInView { bills: Loaded::Ready(Vec::new()), ..account() });
    assert!(!is_drawn(&nothing, "account/bills-export") && is_drawn(&nothing, "account/bills-empty"));
    assert_eq!(intent_action(&nothing, UiIntent::Command(EXPORT_BILLS_COMMAND)), None);
}

/// The window of the website's pages is all theirs until one does not come. Then it says so and has the way on,
/// and a page that was there stays below that.
#[test]
fn the_window_of_the_website_says_when_a_page_did_not_come_and_what_to_do() {
    const WINDOW: (f32, f32) = (440.0, 728.0);
    fn drawn(window: &Window, _: &mut Cx<Window>) -> El {
        let theme = DesktopTheme::resolve(ThemeChoice::Light, false, 14);
        let context = RenderContext { catalog: &I18nCatalog::new(window.locale), theme: &theme };
        page_window(render_node(&window.node, context, |window: &mut Window, press| window.intents.push(press)), &theme)
    }
    let (page, epoch) = (WebPage::Plans, AccountEpoch::new(7));
    let shown = WalletProps { page, epoch, trouble: None, has_page: false, needs_sign_in: false };
    let (again, sign_in) = (FeatureAction::OpenWeb { page, epoch }, FeatureAction::Reauthenticate { epoch });
    let failed = Some(WalletTrouble::Failed(Message::AccountUnreachable));
    let over = Some(WalletTrouble::SignInOver);
    let cases = [
        (shown, None),
        (WalletProps { trouble: failed, ..shown }, Some(("wallet/page:retry", again))),
        (WalletProps { trouble: failed, has_page: true, ..shown }, Some(("wallet/page:retry", again))),
        (WalletProps { trouble: over, needs_sign_in: true, ..shown }, Some(("wallet/reauth", sign_in))),
        // The sign-in itself did not work: that is what is tried again.
        (WalletProps { trouble: failed, needs_sign_in: true, ..shown }, Some(("wallet/page:retry", sign_in))),
    ];
    for (props, asks) in cases {
        let WalletProps { trouble, has_page, .. } = props;
        let window = Window { node: wallet::view(&props), locale: Locale::ZhCn, intents: Vec::new() };
        let mut rt = Runtime::new(window, drawn, WINDOW, Env::new(false, 2.0));
        settle(&mut rt);
        let rect =
            |key: &str| rt.elements().iter().find(|drawn| drawn.key.as_deref() == Some(key)).map(|drawn| drawn.rect);
        let place = rect(WALLET_VIEW_KEY);
        match (trouble, has_page) {
            (None, _) => assert_eq!(place, Some([0.0, 0.0, WINDOW.0, WINDOW.1]), "the page has the whole window"),
            (Some(_), false) => assert_eq!(place, None, "nothing is there"),
            (Some(_), true) => {
                let [x, y, width, height] = place.unwrap();
                let below = rect("wallet/trouble").unwrap();
                assert_eq!((x, y, width, y + height), (0.0, below[1] + below[3], WINDOW.0, WINDOW.1));
            }
        }
        let Some((button, asked)) = asks else { continue };
        let pressed = press(&mut rt, button);
        assert_eq!(wallet::intent_action(&props, pressed), Some(asked));
        assert_eq!(wallet::intent_action(&shown, pressed), None, "it is not shown any more");
    }
}

#[test]
fn the_picture_is_named_after_its_menu_and_opens_it() {
    let props = MenuProps { is_open: false, ..menu(MenuAccount::SignedIn, Some(plan())) };
    let rt = runtime(foot(&props), Locale::ZhCn);
    assert_eq!(label(&rt, "app/account"), "账户与偏好");
    assert!(rt.find("account/sign-out").is_none(), "the menu is closed");
    assert_eq!(menu_asks(&props, "app/account"), Some(MenuAction::Toggle));
}

#[test]
fn the_menu_of_a_member_ends_with_the_way_out() {
    let props = menu(MenuAccount::SignedIn, Some(plan()));
    let rt = runtime(foot(&props), Locale::ZhCn);
    let texts: Vec<String> = rt.elements().into_iter().filter_map(|info| info.text).collect();
    for words in
        ["w***@example.test", "平台计费", "专业版", "剩余 62 额度", "余额", "¥1,000.00", "今日用量", "190.0 万"]
    {
        assert!(texts.iter().any(|text| text == words), "{words} in {texts:?}");
    }
    let top = |key: &str| element(&rt, key).rect[1];
    let order =
        ["account/menu-page", "account/menu-settings", "account/menu-help", "account/sign-out", "account/menu-version"];
    assert!(order.windows(2).all(|pair| top(pair[0]) < top(pair[1])), "{:?}", order.map(top));
    let epoch = props.epoch;
    let web = |page| MenuAction::Account(FeatureAction::OpenWeb { page, epoch });
    for (key, asked) in [
        ("account/menu-top-up", web(WebPage::TopUp)),
        ("account/menu-plans", web(WebPage::Plans)),
        ("account/menu-page", MenuAction::ShowPage),
        ("account/menu-settings", MenuAction::ShowSettings),
        ("account/menu-help", MenuAction::Help),
        ("account/sign-out", MenuAction::Account(FeatureAction::SignOut { epoch })),
        ("account/menu-version", MenuAction::CopyVersion),
    ] {
        assert_eq!(menu_asks(&props, key), Some(asked), "{key}");
    }
    let dark = UiIntent::Choose { listbox: "account/menu-scheme", index: 1 };
    assert_eq!(menu::intent_action(&props, dark), Some(MenuAction::Scheme(ThemeChoice::Dark)));
}

#[test]
fn the_menu_offers_nobody_but_a_signed_in_account_what_is_the_accounts() {
    let nobody = menu(MenuAccount::SignedOut, None);
    let rt = runtime(foot(&nobody), Locale::ZhCn);
    for key in ["account/sign-out", "account/menu-page", "account/menu-top-up", "account/menu-card"] {
        assert!(rt.find(key).is_none(), "{key} is for a signed-in account");
    }
    assert_eq!(label(&rt, "account/menu-sign-in"), "登录 / 注册");
    let sign_in = MenuAction::Account(FeatureAction::SignIn(nobody.edition));
    assert_eq!(menu_asks(&nobody, "account/menu-sign-in"), Some(sign_in));
    // Who it is is not read yet: that is no reason to sign in.
    let reading = menu(MenuAccount::Reading, None);
    let rt = runtime(foot(&reading), Locale::ZhCn);
    assert!(rt.find("account/menu-sign-in").is_none() && rt.find("account/sign-out").is_none());
    for props in [nobody, reading] {
        let out = UiIntent::from(Command::AccountSignOut);
        assert_eq!(menu::intent_action(&props, out), None);
    }
}

#[test]
fn a_press_that_is_not_for_what_is_shown_does_nothing() {
    let out = props(AccountViewState::SignedOut);
    let within = signed_in(account());
    for id in [READ_OVERVIEW_COMMAND, READ_LEDGER_COMMAND, EXPORT_BILLS_COMMAND, REAUTH_COMMAND, "account.web.top-up"] {
        assert_eq!(intent_action(&out, UiIntent::Command(id)), None, "{id}");
        assert_eq!(intent_action(&props(AccountViewState::Reading), UiIntent::Command(id)), None, "{id}");
    }
    assert_eq!(intent_action(&within, UiIntent::Command(REAUTH_COMMAND)), None, "the sign-in is good");
    assert_eq!(intent_action(&within, UiIntent::Command("settings.save")), None);
}
