//! Scenario (`ipc.wallet`): the window of the website's pages about the account over a local website. It is one
//! window for all of them, whatever asked for one; what is in the way of a page is said in it with the way on;
//! it goes with its account and leaves the other windows as they are. The web views of the system are
//! `native_web_view_shell`'s: here nothing draws, and the carrier says which page it was given.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::sync::atomic::Ordering;

use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_desktop::{DesktopHost, Surface, WALLET_SIZE, WalletShell, WindowShell};
use codepuppy_ui::frame::ACCOUNT_KEY;
use codepuppy_ui::host::{Env, Runtime};
use entrypoints::*;
use feature_account::wallet::WALLET_VIEW_KEY;
use production::account_of;
use serde_json::json;
use support::*;

const SESSION: &str = "POST /api/auth/desktop-session";
const RENEWAL: &str = "POST /auth/token";
const AGAIN: &str = "wallet/page:retry";
const SIGN_IN_AGAIN: &str = "wallet/reauth";
const UNREACHABLE: &str = "The account service can’t be reached. Check your connection and try again.";
const SIGN_IN_OVER: &str = "Your sign-in has expired. Sign in again.";

fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// A user with an account who looks at it.
fn start(name: &str) -> (World, DesktopHost, Runtime<WindowShell>) {
    let world = World::new(name);
    // Without a plan the page offers one as well.
    world.platform.state().summary["plan"] = json!({ "id": "none", "status": "none" });
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    (world, host, rt)
}

/// The window of the website's pages, drawn.
fn wallet(host: &DesktopHost) -> Runtime<WalletShell> {
    let mut rt = host.open_wallet().expect("there is a window for the page").headless(Env::new(false, 2.0));
    draw(&mut rt);
    rt
}

fn draw(rt: &mut Runtime<WalletShell>) {
    rt.state.host().flush_background();
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(0.0);
}

/// Presses `key` in the window of the website's pages and waits for what comes of it.
fn press_there(rt: &mut Runtime<WalletShell>, key: &str) {
    press_only(rt, key);
    draw(rt);
}

fn words(rt: &Runtime<WalletShell>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|info| info.text).collect()
}

/// The page the website was given for the account of now, below its address.
fn page(world: &World, host: &DesktopHost) -> Option<String> {
    let address = host.epoch_log().last()?.wiped.wallet.clone()?;
    Some(address.strip_prefix(&world.platform.url).unwrap().to_owned())
}

fn epoch(host: &DesktopHost) -> AccountEpoch {
    host.account_snapshot().unwrap().epoch
}

#[test]
fn every_page_of_the_website_opens_in_one_window_beside_the_others() {
    let (world, host, mut rt) = start("wallet-window");
    assert!(host.open_wallet().is_none());
    press(&mut rt, "account/top-up");
    let mut first = wallet(&host);
    let id = first.state.window();
    assert_eq!(page(&world, &host).as_deref(), Some("/wallet?tab=recharge"));
    let place = element(&first, WALLET_VIEW_KEY).unwrap().rect;
    assert_eq!(place, [0.0, 0.0, WALLET_SIZE.0, WALLET_SIZE.1], "the page has the whole window");
    assert_eq!(words(&first), [] as [&str; 0], "and nothing is said in it");

    // The same window for the next page, whichever window and whatever in it asks.
    press(&mut rt, "account/plans");
    assert_eq!(page(&world, &host).as_deref(), Some("/wallet?tab=subscription"));
    press(&mut rt, "account/manage");
    assert_eq!(page(&world, &host).as_deref(), Some("/account"));
    let mut other = window(&host, Surface::Conversation);
    press(&mut other, ACCOUNT_KEY);
    refresh(&mut other);
    press(&mut other, "account/menu-top-up");
    assert_eq!(page(&world, &host).as_deref(), Some("/wallet?tab=recharge"));
    assert_eq!(host.open_wallet().map(|shell| shell.window()), Some(id));
    assert!(host.shows(id_of(&other), Surface::Conversation), "nobody is taken anywhere else for it");
    assert!(element(&rt, WALLET_VIEW_KEY).is_none(), "no other window has a place for it");

    // It is none of the windows of the host, and stays when they close.
    assert_eq!(host.open_windows().len(), 2);
    host.close_window(id_of(&rt));
    host.close_window(id_of(&other));
    draw(&mut first);
    assert_eq!(host.open_wallet().map(|shell| shell.window()), Some(id));

    // Closed, it is gone, and what the account has now is asked for.
    let before = world.platform.count("GET /v1/account/summary");
    first.request_close();
    host.flush_background();
    assert!(host.open_wallet().is_none());
    assert_eq!(world.platform.count("GET /v1/account/summary"), before + 1);
    draw(&mut first);
    assert!(element(&first, WALLET_VIEW_KEY).is_none(), "a frame that comes late draws nothing");
    world.nothing_left_this_computer();
}

/// The website does not work now, or too much was asked of it: nobody is told to sign in again for that.
#[test]
fn a_page_that_does_not_open_says_so_and_opens_when_it_is_asked_for_again() {
    let (world, host, mut rt) = start("wallet-again");
    let fails = |status: Option<u16>| {
        let mut state = world.platform.state();
        state.account_errors.clear();
        state.account_errors.extend(status.map(|status| (SESSION.to_owned(), status)));
    };
    fails(Some(500));
    press(&mut rt, "account/plans");
    let mut window = wallet(&host);
    assert!(words(&window).iter().any(|said| said == UNREACHABLE), "{:?}", words(&window));
    assert!(element(&window, WALLET_VIEW_KEY).is_none(), "there is no page to leave room for");
    assert_eq!(host.job_error(id_of(&rt)), None, "it is said where the page would be, and nowhere else");
    fails(Some(429));
    press_there(&mut window, AGAIN);
    assert!(words(&window).iter().any(|said| said == UNREACHABLE), "{:?}", words(&window));
    assert_eq!(page(&world, &host), None);

    fails(None);
    press_there(&mut window, AGAIN);
    assert_eq!(page(&world, &host).as_deref(), Some("/wallet?tab=subscription"), "the page that was asked for");
    assert_eq!(words(&window), [] as [&str; 0]);
    assert!(element(&window, WALLET_VIEW_KEY).is_some());
    assert_eq!((world.platform.count(SESSION), world.platform.count(RENEWAL)), (3, 1), "only the sign-in took tokens");
}

/// The website refuses a sign-in that was renewed elsewhere meanwhile: as in the released client it is renewed
/// and shown once more, and nobody hears of it.
#[test]
fn a_sign_in_the_website_refuses_is_renewed_once() {
    let (world, host, mut rt) = start("wallet-renewed");
    let epoch_a = epoch(&host);
    let serial = world.platform.state().issued;
    world.platform.state().expired.insert(format!("refresh.sig:acct_a:{serial}"));
    press(&mut rt, "account/top-up");
    assert_eq!(page(&world, &host).as_deref(), Some("/wallet?tab=recharge"));
    assert_eq!(words(&wallet(&host)), [] as [&str; 0]);
    assert_eq!((world.platform.count(SESSION), world.platform.count(RENEWAL)), (2, 2));
    assert_eq!(epoch(&host), epoch_a, "a renewal is not another account");
}

#[test]
fn a_sign_in_that_is_over_starts_again_from_the_window_and_the_page_comes() {
    let (world, host, mut rt) = start("wallet-reauth");
    let refused = [(SESSION.to_owned(), 401), (RENEWAL.to_owned(), 400)];
    world.platform.state().account_errors.extend(refused);
    press(&mut rt, "account/top-up");
    let mut window = wallet(&host);
    let id = window.state.window();
    assert!(words(&window).iter().any(|said| said == SIGN_IN_OVER), "{:?}", words(&window));
    assert!(element(&window, AGAIN).is_none(), "asking again would not help");
    assert_eq!(world.platform.count(SESSION), 1, "nothing is asked for with what the website refused");

    // The browser does not open: that is said here, and the button begins the sign-in once more.
    let pages = world.browser.opened().len();
    world.browser.1.store(true, Ordering::SeqCst);
    press_there(&mut window, SIGN_IN_AGAIN);
    assert!(element(&window, AGAIN).is_some(), "{:?}", words(&window));
    assert_eq!(host.job_error(id_of(&rt)), None, "it is said where it was asked for");
    world.browser.1.store(false, Ordering::SeqCst);
    press_there(&mut window, AGAIN);
    assert_eq!(world.browser.opened().len(), pages + 1, "the sign-in opens in the browser");

    world.platform.state().account_errors.clear();
    let link = format!("codepuppy://auth/callback?state={}&code=code-acct_a", world.browser.last_state());
    host.ingest_deep_link(&link).unwrap();
    until(&mut rt, "the page", |_| page(&world, &host).is_some());
    assert_eq!(page(&world, &host).as_deref(), Some("/wallet?tab=recharge"), "the page that was asked for");
    draw(&mut window);
    assert_eq!(host.open_wallet().unwrap().window(), id, "in the window that waited for it");
    assert_eq!(words(&window), [] as [&str; 0]);
}

/// The window goes with its account, whether its page was there or on its way.
#[test]
fn signing_out_takes_the_window_with_it() {
    let (world, host, mut rt) = start("wallet-signed-out");
    press(&mut rt, "account/top-up");
    assert!(host.open_wallet().is_some());
    sign_out_by_menu(&mut rt);
    until(&mut rt, "the sign-out", |rt| account_of(host_of(rt)).is_none());
    assert!(host.open_wallet().is_none());
    let closed = host.epoch_log().pop().unwrap().wiped;
    assert_eq!((closed.closed.len(), closed.wallet), (1, None), "its page went at once");
    // Another account finds none and opens its own.
    go(&mut rt, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_b");
    assert!(host.open_wallet().is_none());
    press(&mut rt, "account/top-up");
    assert_eq!(page(&world, &host).as_deref(), Some("/wallet?tab=recharge"));
}
