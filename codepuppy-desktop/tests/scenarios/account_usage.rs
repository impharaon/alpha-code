//! Scenario (`ipc.account`): the page of the account and the menu of its picture over a local account
//! service that answers with the samples of the released client: what the account has and what it paid for,
//! the bills as a file, what is not answered and how it is asked for again, and when the account is asked
//! for anew. Nothing here reaches the real service, a browser or a keychain.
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

use std::path::Path;
use std::sync::atomic::Ordering;

use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::{DesktopHost, HostError, Surface, WindowShell};
use codepuppy_ui::frame::ACCOUNT_KEY;
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{I18nCatalog, Locale, Message};
use entrypoints::*;
use serde_json::{Value, json};
use support::*;

const SUMMARY: &str = "GET /v1/account/summary";
const LEDGER: &str = "GET /v1/billing/transactions";
const DAY_MS: i64 = 86_400_000;

fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// A line of the ledger in the shape of the sample.
fn line(seq: u64, kind: &str, (domain, amount): (&str, i64), days_ago: i64, action: Option<&str>) -> Value {
    let mut line = sample(LEDGER_PAGE)["transactions"][0].take();
    line["seq"] = json!(seq);
    line["op_id"] = json!(format!("op_{seq}"));
    line["kind"] = json!(kind);
    line["domain"] = json!(domain);
    line["amount"] = json!(amount);
    line["reservation_id"] = json!(format!("rsv_{seq}"));
    line["created_at"] = json!(NOW - days_ago * DAY_MS);
    match action {
        Some(action) => line["action_id"] = json!(action),
        None => drop(line.as_object_mut().unwrap().remove("action_id")),
    }
    line
}

/// A world eight hours ahead of UTC whose account talked, looked at a page and paid.
fn world(name: &str) -> World {
    let world = World::new(name);
    world.clock.move_to_offset(480);
    world.platform.state().ledger["transactions"] = json!([
        line(9, "usage_settled", ("wallet", -1250), 0, Some("model.invoke.chat")),
        line(8, "allowance_consumed", ("allowance", -8), 0, Some("model.invoke.chat")),
        line(7, "usage_settled", ("wallet", -30), 3, Some("tool.web_fetch")),
        line(6, "payment_credited", ("wallet", 20_000), 4, None),
    ]);
    world
}

fn says(rt: &Runtime<WindowShell>, words: &str) -> bool {
    rt.elements().iter().any(|info| [&info.text, &info.label].into_iter().flatten().any(|said| said == words))
}

fn error(rt: &Runtime<WindowShell>) -> Option<HostError> {
    host_of(rt).job_error(id_of(rt))
}

#[test]
fn the_page_shows_what_the_account_has_and_paid_for_and_saves_the_bills() {
    let world = world("account-page");
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    assert_eq!((world.platform.count(SUMMARY), world.platform.count(LEDGER)), (0, 0), "nobody is signed in");
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");

    assert_eq!(balance(&rt), "¥1,000.00");
    assert_eq!(label_of(&rt, "account/picture").as_deref(), Some("acct_a@example.test"));
    // The sample: 10,400 of 16,000 used, and 5,520 minutes to go from noon of 22 December.
    for words in ["Pro", "65%", "5,600 left", "· resets on 12-26"] {
        assert!(says(&rt, words), "{words} in {:?}", drawn(&rt));
    }
    // The last seven days of UTC, today last.
    for words in [
        "12-16",
        "12-21",
        "Today",
        "Total",
        "¥12.80",
        "Today:¥12.50(Chat ¥12.50)",
        "12-19:¥0.30(Web search and pages ¥0.30)",
    ] {
        assert!(says(&rt, words), "{words} in {:?}", drawn(&rt));
    }
    for words in ["12-22 12:00", "−¥12.50", "−8 allowance", "12-18 12:00", "+¥200.00"] {
        assert!(says(&rt, words), "{words} in {:?}", drawn(&rt));
    }

    // Closing the dialog saves nothing; the first press is what an open one answers.
    let place = world.folder.path.join("账单.csv");
    press(&mut rt, "account/bills-export");
    refresh(&mut rt);
    press(&mut rt, "account/bills-export");
    refresh(&mut rt);
    let (_, options) = rt.file_dialog().expect("the user says where it goes");
    assert_eq!(options.file_name.as_deref(), Some("Bills.csv"));
    rt.resolve_file_dialog(None).unwrap();
    refresh(&mut rt);
    assert!(rt.file_dialog().is_none() && !place.exists());

    // Where nothing can be written is said, and another place takes it.
    let save = |rt: &mut Runtime<WindowShell>, place: &Path| {
        press(rt, "account/bills-export");
        refresh(rt);
        rt.resolve_file_dialog(Some(place.to_owned())).unwrap();
        refresh(rt);
    };
    let refused = HostError::OperationRefused(Message::AccountBillsNotExported);
    save(&mut rt, &world.folder.path.join("no such folder").join("bills.csv"));
    until(&mut rt, "the refusal", |rt| error(rt) == Some(refused.clone()));
    assert!(element(&rt, WINDOW_ERROR_KEY).is_some());
    save(&mut rt, &place);
    until(&mut rt, "the file", |_| place.exists());
    assert_eq!(error(&rt), None);
    let saved = std::fs::read_to_string(&place).unwrap();
    let lines: Vec<&str> = saved.trim_start_matches('\u{feff}').lines().collect();
    // An amount is a number that can be summed up, and what it counts stands beside it.
    assert_eq!(lines[0], "Time,What for,Kind,Amount,Unit");
    assert_eq!(lines[1], "2026-12-22 12:00:00,Chat,Usage,-12.5,CNY");
    assert_eq!(lines[2], "2026-12-22 12:00:00,Chat,Allowance used,-8,allowance");
    assert_eq!(lines[4], "2026-12-18 12:00:00,Top-up,—,200,CNY");
    world.nothing_left_this_computer();
}

/// An amount held back while a chat runs is not money spent: it stays out of the summed column of the exported
/// bills file, while its row says what it is.
#[test]
fn a_held_amount_is_not_in_the_summed_column_of_the_bills_file() {
    let world = world("account-held-csv");
    world.platform.state().ledger["transactions"]
        .as_array_mut()
        .unwrap()
        .insert(0, line(10, "reservation_created", ("wallet", 40), 0, Some("model.invoke.chat")));
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");

    let place = world.folder.path.join("held.csv");
    press(&mut rt, "account/bills-export");
    refresh(&mut rt);
    rt.resolve_file_dialog(Some(place.clone())).unwrap();
    refresh(&mut rt);
    until(&mut rt, "the file", |_| place.exists());
    let saved = std::fs::read_to_string(&place).unwrap();
    let lines: Vec<&str> = saved.trim_start_matches('\u{feff}').lines().collect();
    assert_eq!(lines[0], "Time,What for,Kind,Amount,Unit");
    assert_eq!(lines[1], "2026-12-22 12:00:00,Chat,Held (¥0.40),,CNY");
    assert_eq!(lines[2], "2026-12-22 12:00:00,Chat,Usage,-12.5,CNY");
    let cny_sum: f64 = lines[1..]
        .iter()
        .filter_map(|row| {
            let cols: Vec<&str> = row.split(',').collect();
            (cols[4] == "CNY" && !cols[3].is_empty()).then(|| cols[3].parse::<f64>().unwrap())
        })
        .sum();
    assert_eq!(cny_sum, 187.2, "only settled/credited CNY rows sum up, never the held amount");
}

/// The page has room for some of them, the file for all that were said.
#[test]
fn every_bill_that_was_said_is_in_the_saved_file() {
    let world = world("account-many-bills");
    let used = |seq| line(seq, "usage_settled", ("wallet", -100), 0, Some("model.invoke.chat"));
    world.platform.state().ledger["transactions"] = (1..=61).rev().map(used).collect();
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    let shown = drawn(&rt).iter().filter(|(key, _)| key.ends_with("-amount")).count();

    let place = world.folder.path.join("many.csv");
    press(&mut rt, "account/bills-export");
    refresh(&mut rt);
    rt.resolve_file_dialog(Some(place.clone())).unwrap();
    refresh(&mut rt);
    until(&mut rt, "the file", |_| place.exists());
    let saved = std::fs::read_to_string(&place).unwrap();
    assert_eq!((shown, saved.lines().count()), (50, 1 + 61));
}

/// More lines than one page of the ledger holds: the costs of the seven days are the sum of all of them, however many
/// pages they are on, and what lies before those days is not read. When the third (last) page is refused, no partial
/// sum is shown on initial load, and a later refresh keeps the complete sum with an incomplete notice.
#[test]
fn the_costs_of_the_days_are_those_of_every_page_of_the_ledger() {
    let world = world("account-pages");
    let used = |seq: u64, days_ago| line(seq, "usage_settled", ("wallet", -100), days_ago, Some("model.invoke.chat"));
    // ¥1 a line: 101 today, 300 on the first of the seven days, and three more pages before those days.
    let lines = |newest: u64| -> Vec<Value> {
        let day = |seq| [7, 6, 0][usize::from(seq > 600) + usize::from(seq > 900)];
        (1..=newest).rev().map(|seq| used(seq, day(seq))).collect()
    };
    world.platform.state().ledger["transactions"] = json!(lines(1_001));
    // Initial load: pages 1 (1001..=802) and 2 (801..=602) succeed, page 3 (before=602) is refused.
    world.platform.state().account_errors.insert(format!("{LEDGER}?before=602"), 503);
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    assert_eq!(world.platform.count(LEDGER), 3, "two pages succeeded and the third was refused");
    assert!(element(&rt, "account/spend-chart").is_none(), "no partial sum is shown when a page is missing");
    assert!(says(&rt, "The account service answered with an error (http-5xx)"), "{:?}", drawn(&rt));

    // Retrying once the third page answers reads all three pages and stops past the first of the seven days.
    world.platform.state().account_errors.clear();
    press(&mut rt, "account/bills:retry");
    refresh(&mut rt);
    for words in ["¥401.00", "12-16:¥300.00", "Today:¥101.00"] {
        assert!(says(&rt, words), "{words} in {:?}", drawn(&rt));
    }
    assert_eq!(world.platform.count(LEDGER), 6, "the third page reaches past the first of the days");

    // Refresh with the third page (before=603) refused: what is shown is not a partial sum, and says it is not new.
    world.platform.state().ledger["transactions"] = json!(lines(1_002));
    world.platform.state().account_errors.insert(format!("{LEDGER}?before=603"), 503);
    look_at_account_again(&mut rt);
    let refused = "Not refreshed: The account service answered with an error (http-5xx)";
    assert!(says(&rt, "¥401.00") && says(&rt, refused), "{:?}", drawn(&rt));
    assert_eq!(world.platform.count(LEDGER), 9, "the refresh also reached the third page before failing");
    world.platform.state().account_errors.clear();
    press(&mut rt, "account/ledger-old:retry");
    refresh(&mut rt);
    assert!(says(&rt, "¥402.00") && !says(&rt, refused), "{:?}", drawn(&rt));
}

/// The costs of today are those of the day the answer came on, and what is shown of a moment is what the clock
/// on the wall showed then, on whichever side of a day it is turned on.
#[test]
fn the_day_is_that_of_the_answer_and_every_moment_has_the_clock_of_its_own() {
    let world = world("account-midnight");
    let midnight = (NOW / DAY_MS + 1) * DAY_MS;
    let moment = |at: i64| UtcTimestamp::from_epoch_millis(at);
    world.clock.move_to_offset(420);
    world.clock.turn_at(moment(midnight - 2 * DAY_MS), 480);
    world.clock.turn_at(moment(midnight + 2 * DAY_MS), 180);
    world.clock.advance_millis(u32::try_from(midnight - NOW - 1_000).unwrap());
    let mut late = line(10, "usage_settled", ("wallet", -700), 0, Some("model.invoke.chat"));
    late["created_at"] = json!(midnight + 1_000);
    world.platform.state().ledger["transactions"].as_array_mut().unwrap().insert(0, late);
    world.platform.state().account_errors.insert(LEDGER.to_owned(), 403);
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    // 5,520 minutes from now the clock has been turned back.
    assert!(says(&rt, "· resets on 12-26"), "{:?}", drawn(&rt));

    // The day ends while the question is on its way.
    let gate = std::sync::Arc::new(StepGate::default());
    world.platform.state().account_errors.clear();
    world.platform.state().account_reads = Some(gate.clone());
    press_only(&mut rt, "account/bills:retry");
    until(&mut rt, "the question", |_| gate.entered() == 1);
    world.clock.advance_millis(2_000);
    gate.open();
    refresh(&mut rt);
    for words in ["Today:¥7.00(Chat ¥7.00)", "12-22:¥12.50(Chat ¥12.50)", "12-23 08:00", "12-22 12:00", "12-18 11:00"]
    {
        assert!(says(&rt, words), "{words} in {:?}", drawn(&rt));
    }
    assert_eq!(gate.overstayed(), 0);
}

#[test]
fn whoever_has_no_plan_and_no_bills_sees_a_way_to_a_plan() {
    let world = world("account-empty");
    world.platform.state().without_credit.insert("acct_n".into());
    world.platform.state().ledger["transactions"] = json!([]);
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_n");
    assert_eq!(balance(&rt), "−¥0.01");
    assert!(says(&rt, "No membership") && says(&rt, "No bills yet"), "{:?}", drawn(&rt));
    assert!(element(&rt, "account/week").is_none() && element(&rt, "account/bills-export").is_none());
    press(&mut rt, "account/plans");
    let plans = format!("{}/wallet?tab=subscription", world.platform.url);
    assert_eq!(host.epoch_log().pop().unwrap().wiped.wallet, Some(plans));
}

#[test]
fn what_is_not_answered_is_said_where_it_belongs_and_can_be_asked_for_again() {
    let world = world("account-failed");
    let refuse = |line: &str, status: u16| {
        world.platform.state().account_errors.insert(line.to_owned(), status);
    };
    refuse(SUMMARY, 500);
    refuse(LEDGER, 403);
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    assert!(says(&rt, "The account service answered with an error (http-5xx)"), "{:?}", drawn(&rt));
    assert!(element(&rt, "account/identity").is_none() && error(&rt).is_none());
    // What the money went to is a question of its own.
    let shown = |rt: &Runtime<WindowShell>, key: &str| element(rt, key).is_some();
    assert!(["account/spend:retry", "account/bills:retry"].iter().all(|key| shown(&rt, key)), "{:?}", drawn(&rt));
    world.platform.state().account_errors.remove(LEDGER);
    press(&mut rt, "account/bills:retry");
    refresh(&mut rt);
    assert!(["account/spend-chart", "account/bills-export"].iter().all(|key| shown(&rt, key)), "{:?}", drawn(&rt));
    press(&mut rt, "account/overview:retry");
    refresh(&mut rt);
    assert!(shown(&rt, "account/overview:retry"), "it still does not answer");
    world.platform.state().account_errors.clear();
    press(&mut rt, "account/overview:retry");
    refresh(&mut rt);
    assert_eq!(balance(&rt), "¥1,000.00");

    // What was read stays when a later question is not answered. A line says that it is not new, where it
    // stands, and its button asks once more.
    let old = |rt: &Runtime<WindowShell>| {
        ["account/overview-old:retry", "account/ledger-old:retry"].map(|again| element(rt, again).is_some())
    };
    let not_new = "Not refreshed: The account service answered with an error (http-5xx)";
    assert_eq!(old(&rt), [false, false]);
    refuse(SUMMARY, 503);
    refuse(LEDGER, 503);
    let before = world.platform.count(SUMMARY);
    look_at_account_again(&mut rt);
    assert!(world.platform.count(SUMMARY) > before);
    assert_eq!(balance(&rt), "¥1,000.00");
    assert!(element(&rt, "account/bills-export").is_some() && error(&rt).is_none());
    assert_eq!(old(&rt), [true, true], "{:?}", drawn(&rt));
    assert!(says(&rt, not_new), "{:?}", drawn(&rt));
    world.platform.state().wallets.insert("acct_a".into(), 90_000);
    world.platform.state().account_errors.remove(SUMMARY);
    press(&mut rt, "account/overview-old:retry");
    refresh(&mut rt);
    assert_eq!((balance(&rt).as_str(), old(&rt)), ("¥900.00", [false, true]), "the bills are still the old ones");
    press(&mut rt, "account/ledger-old:retry");
    refresh(&mut rt);
    assert!(says(&rt, not_new) && old(&rt)[1], "it still does not answer");
    world.platform.state().account_errors.insert(LEDGER.to_owned(), 0);
    press(&mut rt, "account/ledger-old:retry");
    refresh(&mut rt);
    assert!(says(&rt, "Not refreshed: The account service can’t be reached right now"), "{:?}", drawn(&rt));
    world.platform.state().account_errors.clear();
    press(&mut rt, "account/ledger-old:retry");
    refresh(&mut rt);
    assert_eq!(old(&rt), [false, false], "{:?}", drawn(&rt));
}

#[test]
fn an_answer_that_takes_its_time_is_waited_for_and_never_shown_to_another_account() {
    let world = world("account-slow");
    world.platform.state().wallets.insert("acct_a".into(), 500);
    world.platform.state().wallets.insert("acct_b".into(), 700);
    let host = world.start();
    let mut rt = window(&host, Surface::Account);

    // First establish acct_a's settled balance and bills, then hold a refresh while switching to acct_b.
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    assert_eq!(balance(&rt), "¥5.00");

    let gate = std::sync::Arc::new(StepGate::default());
    world.platform.state().account_reads = Some(gate.clone());
    world.clock.advance_millis(31_000);
    rt.window_focus(false);
    rt.window_focus(true);
    until(&mut rt, "the question", |_| gate.entered() == 1);
    assert_eq!(balance(&rt), "¥5.00", "acct_a keeps its last known balance while its own refresh is in flight");

    // Another account signs in while acct_a's settled ¥5.00 is cached and its refresh is on its way.
    let second = std::sync::Arc::new(StepGate::default());
    world.platform.state().account_reads = Some(second.clone());
    world.platform.state().signing_in = "acct_b".into();
    let first = world.browser.last_state();
    start_sign_in(&mut rt, OTHER_ACCOUNT);
    until(&mut rt, "the browser", |_| world.browser.last_state() != first);
    let link = format!("codepuppy://auth/callback?state={}&code=code-b", world.browser.last_state());
    host.ingest_deep_link(&link).unwrap();
    until(&mut rt, "the switch", |rt| production::account_of(host_of(rt)).as_deref() == Some("acct_b"));
    assert_eq!(balance(&rt), "", "acct_b must never display acct_a's ¥5.00 balance");
    gate.open();
    until(&mut rt, "the question for the other account", |_| second.entered() == 1);
    for _ in 0..3 {
        rt.invalidate();
        rt.frame(1.0 / 60.0);
    }
    // What became of the first question is nothing to the account that is there now.
    let shown = |key: &str| element(&rt, key).is_some();
    assert!(shown("account/overview:loading") && !shown("account/overview:retry"), "{:?}", drawn(&rt));
    assert_eq!(balance(&rt), "");
    second.open();
    refresh(&mut rt);
    assert_eq!(balance(&rt), "¥7.00");
    assert_eq!(label_of(&rt, "account/picture").as_deref(), Some("acct_b@example.test"));
    assert_eq!((gate.overstayed(), second.overstayed()), (0, 0));
}

#[test]
fn the_account_is_read_again_when_somebody_looks_and_after_what_costs_something() {
    let world = world("account-again");
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    ready_to_chat(&world, &mut rt, "acct_a");
    let asked = || world.platform.count(SUMMARY);
    let back = |rt: &mut Runtime<WindowShell>| {
        rt.window_focus(false);
        rt.window_focus(true);
        refresh(rt);
    };
    // The question is on its way for as long as it takes; then it is the one that was to come.
    let has_asked = |rt: &mut Runtime<WindowShell>, count: usize| {
        until(rt, "the question", |rt| asked() >= count && host_of(rt).pending_background_jobs() == 0);
        assert_eq!(asked(), count, "{:?}", world.platform.state().asked);
    };

    // A window that comes back asks when what it shows is older than half a minute.
    let before = asked();
    back(&mut rt);
    assert_eq!(asked(), before, "it was asked for just now");
    world.clock.advance_millis(31_000);
    back(&mut rt);
    has_asked(&mut rt, before + 1);
    // Whoever opens the menu looks at it.
    world.platform.state().wallets.insert("acct_a".into(), 90_000);
    press(&mut rt, ACCOUNT_KEY);
    has_asked(&mut rt, before + 2);
    until(&mut rt, "the new balance", |rt| says(rt, "¥900.00"));
    press(&mut rt, ACCOUNT_KEY);

    // Where one pays: a pre-return read while the wallet is open reads the old balance, yet returning to the
    // main window after external payment still triggers a fresh read within 30s, and a second focus stays quiet.
    go(&mut rt, Surface::Account);
    let before = asked();
    press(&mut rt, "account/top-up");
    until(&mut rt, "the wallet session", |rt| host_of(rt).pending_background_jobs() == 0);
    press(&mut rt, ACCOUNT_KEY);
    has_asked(&mut rt, before + 1);
    press(&mut rt, ACCOUNT_KEY);
    world.platform.state().wallets.insert("acct_a".into(), 120_000);
    back(&mut rt);
    has_asked(&mut rt, before + 2);
    until(&mut rt, "the paid balance", |rt| says(rt, "¥1,200.00"));
    back(&mut rt);
    has_asked(&mut rt, before + 2);

    // A turn costs something.
    go(&mut rt, Surface::Conversation);
    let before = asked();
    let session = send(&world, &mut rt, "one question");
    assert_eq!(asked(), before);
    world.engine.end_turn(&session);
    until(&mut rt, "the balance after the turn", |_| asked() > before);
}

#[test]
fn the_menu_of_the_picture_leads_everywhere_and_out() {
    let world = world("account-menu");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    press(&mut rt, ACCOUNT_KEY);
    assert!(element(&rt, "account/sign-out").is_none() && element(&rt, "account/menu-page").is_none());
    // The way in is there too, and closes the menu.
    world.platform.state().signing_in = "acct_a".into();
    sign_in(&world, &mut rt, "account/menu-sign-in", "acct_a");
    assert!(element(&rt, "account/menu-settings").is_none());

    let open = |rt: &mut Runtime<WindowShell>| {
        press(rt, ACCOUNT_KEY);
        refresh(rt);
    };
    open(&mut rt);
    for words in ["acct_a@example.test", "Pro", "5,600 left", "¥1,000.00", "1.9M"] {
        assert!(says(&rt, words), "{words} in {:?}", drawn(&rt));
    }
    press(&mut rt, "account/menu-page");
    assert!(host.shows(id_of(&rt), Surface::Account) && element(&rt, "account/menu-page").is_none());
    open(&mut rt);
    press(&mut rt, "account/menu-settings");
    assert!(host.shows(id_of(&rt), Surface::Settings));
    open(&mut rt);
    press(&mut rt, "account/menu-help");
    refresh(&mut rt);
    assert_eq!(rt.take_url_requests(), ["https://codepuppy.cn/feedback"]);

    // The look changes where one sees it: the menu stays.
    open(&mut rt);
    press(&mut rt, "account/menu-scheme#1");
    refresh(&mut rt);
    let scheme = host.settings_snapshot().ui.unwrap().value.appearance.color_scheme;
    assert_eq!(scheme, codepuppy_contracts::settings::ColorScheme::Dark);

    press(&mut rt, "account/menu-version");
    refresh(&mut rt);
    let copied = rt.take_copy_request().expect("the version");
    let text = copied.content().text().to_owned();
    assert!(text.starts_with(&format!("Code Puppy {}", env!("CARGO_PKG_VERSION"))), "{text}");
    assert!(!says(&rt, "Copied"), "nobody knows yet");
    rt.complete_copy(copied.id().unwrap(), Ok(()));
    refresh(&mut rt);
    assert!(says(&rt, "Copied"));
    world.clock.advance_millis(1_600);
    refresh(&mut rt);
    assert!(!says(&rt, "Copied"), "only for a moment");

    press(&mut rt, "account/sign-out");
    until(&mut rt, "the sign-out", |rt| production::account_of(host_of(rt)).is_none());
    refresh(&mut rt);
    go(&mut rt, Surface::Account);
    assert!(element(&rt, "account/sign-in").is_some() && !says(&rt, "acct_a@example.test"));
    world.nothing_left_this_computer();
}

#[test]
fn the_account_is_there_again_after_a_restart() {
    let world = world("account-restart");
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    host.shutdown(PATIENCE);
    drop((rt, host));

    world.platform.state().wallets.insert("acct_a".into(), 50_000);
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    until(&mut rt, "the account", |rt| balance(rt) == "¥500.00");
    until(&mut rt, "its bills", |rt| element(rt, "account/bills-export").is_some());
}

/// While the key store is locked nobody can read who is signed in. That is no sign-out, and the page and the menu say
/// what it is until somebody signs in.
#[test]
fn a_stored_sign_in_that_cannot_be_read_is_not_told_as_signed_out() {
    let world = world("account-unread");
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    host.shutdown(PATIENCE);
    drop((rt, host));

    world.keys.locked.store(true, Ordering::SeqCst);
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    let words = |message| I18nCatalog::new(Locale::EnUs).text(message);
    let unread = words(Message::AppRecordUnreadable);
    until(&mut rt, "the way in", |rt| element(rt, "account/sign-in").is_some());
    let on_the_page = says(&rt, unread);
    go(&mut rt, Surface::Conversation);
    press(&mut rt, ACCOUNT_KEY);
    refresh(&mut rt);
    let in_the_menu = (says(&rt, unread), says(&rt, words(Message::AccountSignedOut)));
    assert_eq!((on_the_page, in_the_menu), (true, (true, false)), "{:?}", drawn(&rt));

    world.keys.locked.store(false, Ordering::SeqCst);
    sign_in(&world, &mut rt, "account/menu-sign-in", "acct_a");
    go(&mut rt, Surface::Account);
    until(&mut rt, "the account", |rt| says(rt, "acct_a@example.test"));
    assert!(!says(&rt, unread));
    sign_out_by_menu(&mut rt);
    until(&mut rt, "the way in", |rt| element(rt, "account/sign-in").is_some());
    assert!(!says(&rt, unread), "it is known now that nobody is signed in");
}
