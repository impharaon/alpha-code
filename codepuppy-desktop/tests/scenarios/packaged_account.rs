//! What a user of the packaged application has when the sign-in ends by itself, and when somebody else signs in after
//! them: they are told, nothing goes out or is paid with what is over, nothing they typed is lost, and the same work goes
//! on once they are back. `scripts/native-package/verify-scenes.ts --only account` runs this on a candidate; that an old
//! card allows nothing after another sign-in is `an_answer_for_the_account_before_allows_nothing` of
//! `packaged_permissions.rs`.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packaged.rs"]
mod packaged;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::rc::Rc;
use std::sync::Arc;

use candidate::tools_of;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::{Surface, WindowShell};
use codepuppy_ui::components::{menu_item_key, open_key, queued_menu_key};
use codepuppy_ui::host::Runtime;
use codepuppy_ui::{I18nCatalog, Locale, Message};
use entrypoints::*;
use feature_conversation::{COMPOSER, CUT_OFF, QUEUE, SEND, STOP};
use packaged::*;
use serde_json::json;
use support::*;

const RENEWAL: &str = "POST /auth/token";
const DISPATCH: &str = "POST /v1/cloud/jobs";
const OVERVIEW: &str = "GET /v1/account/summary";
const MINUTE: i64 = 60_000;
/// What stands before the name of a cloud task in the key of its card, and the question of its form.
const ABILITY: &str = "customization/offer/package:cloud-tasks/";
const QUESTION: &str = "cloud-task/field-00";
/// Who [`Run::start`] signs in, and who comes after.
const FIRST: &str = "acct_permissions";
const NEXT: &str = "acct_another";

fn text(message: Message) -> &'static str {
    I18nCatalog::new(Locale::EnUs).text(message)
}

/// Whose credential each request for a turn carried, in order.
fn payers(bench: &Bench) -> Vec<String> {
    bench.machine.gateway.turns().iter().map(|turn| subject_of(turn.bearer.as_ref().unwrap())).collect()
}

/// `minutes` go by while the application is open, and everything that falls due is done.
fn pass(run: &mut Run, minutes: u32) {
    let host = run.chat.host.clone();
    for _ in 0..minutes {
        run.bench.machine.world.clock.advance_millis(60_000);
        run.wait("what is due", |_| host.pending_background_jobs() == 0);
    }
}

/// The turn is at the point where the model is to be asked again when the computer wakes from a sleep that was longer than
/// its credentials last, and the network is not back yet. The chat says what it waits for, nothing goes out with what has
/// ended, and the same turn goes on with the renewal that gets through.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn a_turn_waits_for_a_renewal_that_does_not_get_through_and_goes_on_with_the_next() {
    let bench = Bench::new("slept");
    let (world, gateway) = (&bench.machine.world, &bench.machine.gateway);
    let mut run = Run::start(&bench);
    run.picks(PermissionTier::Ask);
    gateway.calls_next("call_slept", "shell", &json!({ "command": "echo friday", "description": "Reads the day" }));
    run.types("when is it?", SEND);
    run.wait("the card", |rt| element(rt, &card("allow-once")).is_some());
    let ended = gateway.turns().pop().unwrap().bearer.unwrap();
    {
        let mut platform = world.platform.state();
        platform.next.insert(RENEWAL.into(), [Fate::Lost].into());
        platform.expired.insert(ended.clone());
        platform.clock = Some(NOW + 2 * TOKEN_LIFE);
    }
    world.clock.advance_millis((TOKEN_LIFE + MINUTE).try_into().unwrap());
    press(&mut run.rt, &card("allow-once"));
    // The line over the steps of the turn says what it is at.
    run.wait("the reason", |rt| {
        let is_line = |key: &Option<String>| key.as_ref().is_some_and(|key| key.ends_with(":steps"));
        let reason = Some(text(Message::AccountUnreachable));
        rt.elements().iter().any(|line| is_line(&line.key) && line.label.as_deref() == reason)
    });
    assert_eq!(gateway.turns().len(), 1, "the model was asked with what had ended");

    gateway.says_next("on friday");
    world.clock.advance_millis(31_000);
    let chat = Rc::clone(&run.chat);
    run.wait("the answer", |rt| shows(rt, "on friday") && chat.is_idle());
    let turns = gateway.turns();
    assert_eq!((turns.len(), payers(&bench)), (2, vec![FIRST.to_owned(); 2]));
    assert_ne!(turns[1].bearer.as_ref(), Some(&ended), "the turn went on with what had ended");
    assert_eq!(turns[1].texts("tool").len(), 1, "it is the same turn, and the command ran once");
    run.quits();
}

/// The platform refuses the renewal for good while an answer comes in, one more message waits and another is being typed.
/// The user is told in the chat and on the page of the account. Nothing goes out for them any more, and all they wrote
/// stays. After the next sign-in both go out in the same chat, each once and by a press of its own: what waited is not
/// sent as the account is over, and has a row that says so.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn a_sign_in_that_is_over_is_told_and_the_same_work_goes_on_after_the_next() {
    const WAITS: &str = "and then that";
    const TYPED: &str = "what I am typing";
    let bench = Bench::new("over");
    let (world, gateway) = (&bench.machine.world, &bench.machine.gateway);
    let mut run = Run::start(&bench);
    run.greets();
    let session = run.chat.session();
    let held = gateway.holds_next();
    run.types("tell me more", SEND);
    run.wait("the question", |rt| node(rt, STOP).is_some() && bench.told("tell me more") == 1);
    held.say("there is");
    run.wait("the beginning of the answer", |rt| shows(rt, "there is"));
    run.queues(WAITS);
    fill(&mut run.rt, COMPOSER, TYPED);
    let kept = |rt: &Runtime<WindowShell>| (waiting(rt), value(rt, COMPOSER));
    let written = (vec![WAITS.to_owned()], TYPED.to_owned());

    let (asked, renewals) = (gateway.calls(), world.platform.count(RENEWAL));
    world.platform.state().account_errors.insert(RENEWAL.into(), 401);
    world.clock.advance_millis((TOKEN_LIFE - 4 * MINUTE).try_into().unwrap());
    run.wait("that the turn is cut off", |rt| node(rt, CUT_OFF).is_some() && node(rt, STOP).is_none());
    run.wait("the end of the request to the model", |_| held.hung_up());
    assert_eq!(kept(&run.rt), written, "nothing typed is lost");
    let since = world.platform.state().asked.len();
    press(&mut run.rt, SEND);
    run.wait("the refusal", |rt| element(rt, WINDOW_ERROR_KEY).is_some());
    assert_eq!(label_of(&run.rt, WINDOW_ERROR_KEY).as_deref(), Some(text(Message::ModelsSelectedNeedsLogin)));
    // What it had is good for some minutes more, and then it is not.
    pass(&mut run, 10);
    assert_eq!(kept(&run.rt), written, "nothing typed is lost");
    go(&mut run.rt, Surface::Account);
    assert_eq!(says(&run.rt, "account/reauth-required"), Some(Message::AccountReauthRequired.key()));
    assert_eq!((gateway.calls(), world.platform.count(RENEWAL)), (asked, renewals + 1), "asked once, and then nobody");
    let of_them = |asked: &(String, Option<String>)| asked.1.is_some();
    assert_eq!(world.platform.state().asked[since..].iter().find(|asked| of_them(asked)), None);

    world.platform.state().account_errors.clear();
    sign_in(world, &mut run.rt, "account/reauth", FIRST);
    go(&mut run.rt, Surface::Conversation);
    assert_eq!((run.chat.session(), kept(&run.rt)), (session, written), "the same chat with all of it");
    assert_eq!(gateway.calls(), asked, "nothing goes out by itself");
    let row = reads(&run.rt, QUEUE).unwrap_or_default();
    assert!(row.contains(text(Message::ConversationNotSent)), "{row}");
    gateway.to(TYPED).says("that as well");
    press(&mut run.rt, SEND);
    let chat = Rc::clone(&run.chat);
    run.wait("the answer to what was typed", |rt| shows(rt, "that as well") && chat.is_idle());
    assert_eq!(kept(&run.rt), (vec![WAITS.to_owned()], String::new()), "what waits is sent by its own press");
    gateway.to(WAITS).says("I go on");
    let menu = queued_menu_key(QUEUE, 0);
    press(&mut run.rt, &menu);
    press(&mut run.rt, &menu_item_key(&menu, 0));
    run.wait("the answer to what waited", |rt| shows(rt, "I go on") && chat.is_idle());
    assert_eq!(kept(&run.rt), (vec![], String::new()));
    assert_eq!([WAITS, TYPED, "tell me more", "hello"].map(|said| bench.told(said)), [1; 4], "each once, in one chat");
    let turns = gateway.turns();
    let [before, after] = [&turns[1], turns.last().unwrap()].map(|turn| turn.bearer.clone().unwrap());
    assert!(before != after && subject_of(&after) == FIRST, "{after}");
    run.quits();
}

/// Somebody else signs in where a task of the first one runs in the cloud and another is on its way there. They have
/// their own balance and wallet, and pay for what they send themselves. Of the tasks they see nothing, nobody asks for
/// one with their credential, and the one whose answer nobody heard is not ordered again. The first one comes back to
/// their own balance and to what their task made.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn who_signs_in_next_finds_and_pays_nothing_of_the_one_before() {
    const REPORT: &[u8] = b"three things";
    let bench = Bench::new("next");
    let (world, gateway) = (&bench.machine.world, &bench.machine.gateway);
    let platform = &world.platform;
    publish_catalog(platform);
    platform.state().wallets.extend([(FIRST.into(), 8_800), (NEXT.into(), 1_200)]);
    let mut run = Run::start(&bench);
    look_at_account_again(&mut run.rt);
    run.wait("what the first one has", |rt| balance(rt) == yuan(8_800));
    run.enters();
    run.greets();
    // One task is started from its form, for a folder the user chooses.
    let says_of_it = |rt: &Runtime<WindowShell>| {
        let states = [Message::CloudTaskQueued, Message::CloudTaskProgress, Message::CloudTaskDone].map(text);
        rt.elements().into_iter().filter_map(|shown| shown.text).find(|said| states.contains(&said.as_str()))
    };
    // The page stays at its form from then on.
    let to_the_form = |run: &mut Run| {
        go(&mut run.rt, Surface::Customization);
        run.wait("the form", |rt| node(rt, QUESTION).is_some());
    };
    go(&mut run.rt, Surface::Customization);
    run.wait("the catalog", |rt| !cards(rt, ABILITY).is_empty());
    let ability = cards(&run.rt, ABILITY).remove(0).0;
    press(&mut run.rt, &open_key(&ability));
    press(&mut run.rt, "customization/offer-start");
    to_the_form(&mut run);
    fill(&mut run.rt, QUESTION, "What is new?");
    press(&mut run.rt, "cloud-task/start#1");
    run.wait("the choice of a folder", |rt| rt.file_dialog().is_some());
    run.rt.resolve_file_dialog(Some(bench.beside.clone())).unwrap();
    run.wait("the first task", |rt| says_of_it(rt).as_deref() == Some(text(Message::CloudTaskQueued)));
    // The other one a chat orders, and nobody has heard of it yet when the account leaves.
    let task = |question: &str| {
        let input = json!({ "autonomy": "pipeline", "kind": "deep-research", "input": { "question": question } });
        tools_of(&[&[("cloud_dispatch", input)]])
    };
    go(&mut run.rt, Surface::Conversation);
    let on_its_way = Arc::new(StepGate::default());
    platform.state().dispatches = Some(Arc::clone(&on_its_way));
    run.types(&task("What was?"), SEND);
    run.wait("the second task", |_| on_its_way.entered() == 1);
    assert_eq!(platform.askers(DISPATCH), [FIRST; 2]);

    sign_out_by_menu(&mut run.rt);
    go(&mut run.rt, Surface::Account);
    platform.state().dispatches = None;
    // As long as nobody knows what they have, the page does not show what the first one had.
    platform.state().account_errors.insert(OVERVIEW.into(), 500);
    sign_in(world, &mut run.rt, "account/sign-in", NEXT);
    run.wait("their first look at the account", |_| platform.askers(OVERVIEW).last().is_some_and(|by| by == NEXT));
    let host = run.chat.host.clone();
    run.wait("what came of it", |_| host.pending_background_jobs() == 0);
    assert_eq!(balance(&run.rt), "");
    platform.state().account_errors.clear();
    assert_eq!(on_its_way.overstayed(), 0, "the answer comes after the other one signed in");
    on_its_way.open();
    let (since, sent) = (platform.state().asked.len(), gateway.turns().len());
    // Meanwhile the first task ends.
    let job = format!("job_{FIRST}_1");
    {
        let mut state = platform.state();
        state.schedules.files.insert(job.clone(), vec![("art_report", "report.md", REPORT)]);
        // What `researchRun` of the service returns.
        let result = json!({
            "kind": "research", "question": "What is new?", "searchBackend": "native", "subQuestions": ["What?"],
            "finalAnswer": "Three things.", "citations": ["https://example.com/news"],
        });
        state.jobs.insert(job.clone(), result);
    }
    let made = || std::fs::read(bench.beside.join(".codepuppy/runs").join(&job).join("artifacts/report.md")).ok();
    look_at_account_again(&mut run.rt);
    run.wait("what they have", |rt| balance(rt) == yuan(1_200));
    press(&mut run.rt, "account/top-up");
    run.wait("their wallet", |_| !platform.state().wallets_opened.is_empty());
    assert_eq!(platform.state().wallets_opened, [NEXT]);
    run.enters();
    run.greets();
    let theirs = task("What will be?");
    run.types(&theirs, SEND);
    run.wait("their own task", |_| has_done(gateway, &theirs));
    pass(&mut run, 5);
    to_the_form(&mut run);
    assert_eq!((says_of_it(&run.rt), made()), (None, None), "the task is not theirs");
    assert_eq!(platform.askers(DISPATCH), [FIRST, FIRST, NEXT], "each task is ordered once, by whoever wanted it");
    let payers = payers(&bench).split_off(sent);
    assert!(!payers.is_empty() && payers.iter().all(|payer| payer == NEXT), "{payers:?}");
    let asked = platform.state().asked[since..].to_vec();
    let is_of_the_first = |(line, by): &&(String, Option<String>)| line.contains(FIRST) || by.as_deref() == Some(FIRST);
    assert_eq!(asked.iter().find(is_of_the_first), None);

    sign_out_by_menu(&mut run.rt);
    go(&mut run.rt, Surface::Account);
    sign_in(world, &mut run.rt, "account/sign-in", FIRST);
    look_at_account_again(&mut run.rt);
    run.wait("what the first one has", |rt| balance(rt) == yuan(8_800));
    pass(&mut run, 1);
    run.wait("what their task made", |_| made().is_some());
    assert_eq!(made().as_deref(), Some(REPORT));
    to_the_form(&mut run);
    run.wait("that it is done", |rt| says_of_it(rt).as_deref() == Some(text(Message::CloudTaskDone)));
    assert_eq!(platform.askers(DISPATCH).len(), 3, "nothing is ordered again");
    run.quits();
}
