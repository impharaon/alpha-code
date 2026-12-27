//! Scenario (§4.9, HC-04, HC-05, RT-10): the engine is gone, because it ended by itself or because it is started anew.
//! Another one comes without a press, whatever the windows show, later each time and only a few times in a row. The
//! chat says what became of its turn and shows what was written of it, the next message goes on with it, and nothing
//! that was sent goes out a second time. Who does not look is told. Once no engine comes any more by itself the page
//! says so, with a way back, and the next use starts one.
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
#[path = "../support/told.rs"]
mod told;
#[path = "../support/wave2.rs"]
mod wave2;

use std::sync::Arc;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::SessionId;
use codepuppy_contracts::runtime::{ActivationReason, RuntimeState};
use codepuppy_desktop::application::system::diagnosis::EngineRestart;
use codepuppy_desktop::bindings::sidebar::NEW_CHAT_KEY;
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::runtime::ResourceKind;
use codepuppy_desktop::{DesktopHost, NoticeClicks, Notices, Surface, WindowShell};
use codepuppy_ui::Message;
use codepuppy_ui::components::{menu_item_key, queued_menu_key};
use codepuppy_ui::host::{Env, Key, Mods, Runtime};
use entrypoints::*;
use feature_conversation::{COMPOSER, CUT_OFF, HELD, OUT_OF_REACH, QUEUE, READ_AGAIN, STOP, elicitation_page};
use feature_settings::{AlertKind, FeatureAction as SettingsAction};
use production::poll_until;
use serde_json::{Value, json};
use support::*;
use told::Told;

const LOADING: &str = "conversation/syncing";
const ASKED: &str = "sum up the notes";
const BEGUN: &str = "The notes say";

/// The application with a chat in its window whose answer has begun.
struct Talk {
    world: World,
    host: DesktopHost,
    rt: Runtime<WindowShell>,
    session: String,
}

fn window(host: &DesktopHost) -> Runtime<WindowShell> {
    opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// How often an engine was started that nobody pressed for.
fn brought_back(host: &DesktopHost) -> usize {
    engine_asked_for(host).into_iter().filter(|reason| *reason == ActivationReason::Recovery).count()
}

impl Talk {
    fn begun(name: &str) -> Self {
        let world = World::new(name);
        let host = world.start();
        let mut rt = window(&host);
        ready_to_chat(&world, &mut rt, "acct_a");
        let session = send(&world, &mut rt, ASKED);
        world.engine.begin_to_say(&session, BEGUN);
        until(&mut rt, "the begin of the answer", |rt| shows(rt, BEGUN));
        assert_eq!(brought_back(&host), 0);
        Self { world, host, rt, session }
    }

    /// The model has two commands run, `call_asked` and `call_runs`, and the user is asked about the first.
    fn runs_two_commands(&mut self) {
        let session = &self.session;
        let display = json!({ "codepuppyDisplay": {
            "identity": { "source": "builtin", "origin": "opencode", "name": "shell" },
            "technicalId": "shell", "authority": { "kind": "not-asserted" }, "location": { "kind": "local" },
        } });
        let calls = [("call_asked", "the deploy"), ("call_runs", "the build")];
        let input = |what: &str| json!({ "command": "make", "description": what });
        {
            let mut state = self.world.engine.state();
            let mut tells = |kind: &str, mut data: Value| {
                data["sessionID"] = json!(session);
                data["assistantMessageID"] = json!("msg_calls");
                state.publish(&format!("session.{kind}"), &data, session);
            };
            tells("step.started", json!({}));
            for (id, what) in calls {
                tells("tool.input.started", json!({ "id": id, "name": "shell" }));
                tells("tool.called", json!({ "id": id, "input": input(what), "executed": false }));
                tells("tool.progress", json!({ "id": id, "metadata": display }));
            }
            // As the engine keeps them until they have an end.
            let kept = calls.map(|(id, what)| {
                let time = json!({ "created": NOW, "ran": NOW });
                let at_work = json!({ "status": "running", "input": input(what), "metadata": display });
                json!({ "type": "tool", "id": id, "name": "shell", "time": time, "state": at_work })
            });
            let answer = json!({ "id": "msg_calls", "type": "assistant", "time": { "created": NOW }, "content": kept });
            state.chats.get_mut(session).unwrap().messages.push(answer);
            let source = json!({ "type": "tool", "messageID": "msg_calls", "id": "call_asked" });
            let asked = json!({ "id": "per_1", "sessionID": session, "action": "shell", "resources": ["make"],
                "source": source });
            state.asking.push(asked.clone());
            state.publish("permission.asked", &asked, session);
        }
        until(&mut self.rt, "the card", |rt| element(rt, &card("allow-once")).is_some());
    }

    /// Lets `millis` pass, and what is due by then begin.
    fn passes(&mut self, millis: u32) {
        self.world.clock.advance_millis(millis);
        refresh(&mut self.rt);
    }

    /// `seconds` pass in which the application goes on by itself, waiting for no answer of its engine.
    fn waits(&self, seconds: u32) {
        for _ in 0..seconds / 5 {
            self.world.clock.advance_millis(5_000);
            self.host.poll_background();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Whether the page only says that it loads.
    fn is_loading(&self) -> bool {
        node(&self.rt, LOADING).is_some() && element(&self.rt, READ_AGAIN).is_none()
    }

    /// The chat is there again with a turn that was cut off, and nothing was sent for it.
    fn is_named(&mut self) {
        until(&mut self.rt, "what became of the turn", |rt| node(rt, CUT_OFF).is_some());
        assert!(!self.is_loading() && node(&self.rt, STOP).is_none(), "{:?}", drawn(&self.rt));
        assert!(shows(&self.rt, ASKED) && shows(&self.rt, BEGUN), "{:?}", rows(&self.rt));
        assert!(element(&self.rt, WINDOW_ERROR_KEY).is_none());
        assert_eq!(self.world.engine.prompts(), 1);
    }

    /// The next message goes to the same chat, and nothing says any more that something was cut off.
    fn goes_on(&mut self) {
        assert_eq!(send(&self.world, &mut self.rt, "go on"), self.session);
        assert!(node(&self.rt, CUT_OFF).is_none());
        self.world.engine.say(&self.session, "They are about the plan");
        until(&mut self.rt, "the answer", |rt| shows(rt, "They are about the plan"));
        assert!(shows(&self.rt, BEGUN));
        for sent in [ASKED, "go on"] {
            assert_eq!(self.world.engine.prompts_of(sent), 1, "{sent}");
        }
    }

    fn quits(self) {
        self.host.shutdown(PATIENCE);
        self.world.nothing_left_this_computer();
    }
}

#[test]
fn a_turn_its_engine_ended_in_is_named_without_a_press_and_the_next_message_goes_on() {
    let mut talk = Talk::begun("lost-turn");
    let starts = talk.world.engine.start_count();
    talk.world.engine.crash();
    refresh(&mut talk.rt);
    assert!(talk.is_loading() && node(&talk.rt, STOP).is_none(), "nobody runs what could be stopped");
    talk.passes(999);
    assert_eq!((talk.world.engine.start_count(), brought_back(&talk.host)), (starts, 0), "not at once");
    talk.passes(1);
    talk.is_named();
    assert_eq!((talk.world.engine.start_count(), brought_back(&talk.host)), (starts + 1, 1));
    talk.goes_on();
    assert_eq!(talk.world.engine.start_count(), starts + 1);
    talk.quits();
}

/// `engineRestart`: it neither ends nor answers, and every chat waits for it. It may be at something long, so it has two
/// minutes, not counting those the computer slept. No package is in it that could be to blame.
#[test]
fn an_engine_that_says_nothing_any_more_makes_room_and_its_turn_is_named() {
    let mut talk = Talk::begun("silent-turn");
    let starts = talk.world.engine.start_count();
    let ended = |talk: &Talk| talk.world.engine.state().ended_hung.len();
    talk.world.engine.state().hung = true;
    talk.waits(60);
    talk.world.clock.advance_millis(3_600_000);
    talk.waits(145);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!((ended(&talk), talk.world.engine.start_count()), (0, starts));
    talk.waits(10);
    until(&mut talk.rt, "the end of the engine", |_| talk.world.engine.state().ended_hung.len() == 1);
    talk.passes(1_000);
    talk.is_named();
    assert_eq!((talk.world.engine.start_count(), brought_back(&talk.host)), (starts + 1, 1));
    talk.goes_on();
    talk.waits(300);
    assert_eq!((ended(&talk), talk.world.engine.start_count()), (1, starts + 1), "the next one gives signs of life");
    talk.quits();
}

/// Without this the chat would load for as long as the user waits.
#[test]
fn an_engine_that_keeps_failing_is_given_up_and_a_press_brings_it_back() {
    let mut talk = Talk::begun("lost-for-good");
    talk.world.engine.state().broken = true;
    talk.world.engine.crash();
    refresh(&mut talk.rt);
    let Talk { world, host, rt, .. } = &mut talk;
    let failed = |world: &World| world.engine.state().failed_starts;
    until(rt, "the end of the tries", |rt| {
        world.clock.advance_millis(1_000);
        node(rt, OUT_OF_REACH).is_some()
    });
    assert_eq!((failed(world), brought_back(host)), (5, 5));
    assert!(node(rt, LOADING).is_none() && shows(rt, BEGUN), "{:?}", drawn(rt));
    for _ in 0..5 {
        world.clock.advance_millis(3_600_000);
        refresh(rt);
    }
    assert_eq!(failed(world), 5, "nobody tries any more by himself");

    // A press that does not help is told, and there is another one.
    press(rt, READ_AGAIN);
    until(rt, "the failure", |rt| element(rt, WINDOW_ERROR_KEY).is_some() && element(rt, READ_AGAIN).is_some());
    assert_eq!((failed(world), brought_back(host)), (6, 5));
    world.engine.state().broken = false;
    press(rt, READ_AGAIN);
    talk.is_named();
    talk.goes_on();
    talk.quits();
}

/// What waited in the queue as the application ended is asked for in the next run. No engine starts there: it is tried as
/// often as after a loss and no more. The page says so with a way by hand, and that one press goes on with the message.
#[test]
fn what_an_earlier_run_sent_is_looked_for_as_often_as_an_engine_comes_by_itself_and_then_with_a_press() {
    let mut talk = Talk::begun("lost-before");
    fill(&mut talk.rt, COMPOSER, "and tell me");
    key(&mut talk.rt, Key::Enter, Mods::NONE);
    until(&mut talk.rt, "that it waits there", |rt| node(rt, QUEUE).is_some() && node(rt, HELD).is_none());
    let Talk { world, host, rt, session } = talk;
    host.shutdown(PATIENCE);
    drop((rt, host));

    world.engine.state().broken = true;
    let host = world.start();
    let mut rt = window(&host);
    host.open_chat_session(id_of(&rt), Some(SessionId::new(session.as_str()).unwrap())).unwrap();
    refresh(&mut rt);
    assert!(shows(&rt, "and tell me"), "{:?}", drawn(&rt));
    until(&mut rt, "the end of the tries", |rt| {
        world.clock.advance_millis(1_000);
        node(rt, OUT_OF_REACH).is_some()
    });
    let failed = world.engine.state().failed_starts;
    for _ in 0..5 {
        world.clock.advance_millis(3_600_000);
        refresh(&mut rt);
    }
    assert_eq!(world.engine.state().failed_starts, failed, "nobody tries any more by himself");
    assert!(failed <= 10 && shows(&rt, "and tell me"), "{failed} {:?}", drawn(&rt));

    world.engine.state().broken = false;
    press(&mut rt, READ_AGAIN);
    until(&mut rt, "what became of it", |_| {
        host.session_snapshot().outgoing.values().all(|sent| !sent.is_from_restart())
    });
    until(&mut rt, "the message where it was", |rt| node(rt, QUEUE).is_some());
    assert_eq!(world.engine.prompts_of("and tell me"), 1);
    drop(rt);
    host.shutdown(PATIENCE);
}

/// The user hears of a turn they do not look at as of one that failed, once, and the notice leads to it.
#[test]
fn a_turn_that_is_cut_off_behind_the_users_back_is_told_once() {
    let mut talk = Talk::begun("lost-behind");
    let (told, clicks) = (Arc::<Told>::default(), Arc::<NoticeClicks>::default());
    talk.host.notify_by(Notices { port: told.clone(), clicks: clicks.clone() });
    talk.host.connect_sounds(told.clone());
    let errors = SettingsAction::SetNotification(AlertKind::Errors, true);
    talk.host.settings_action(id_of(&talk.rt), errors).unwrap();
    press(&mut talk.rt, NEW_CHAT_KEY);
    talk.world.engine.crash();
    refresh(&mut talk.rt);
    talk.passes(1_000);
    until(&mut talk.rt, "the notice", |_| !told.notices.lock().unwrap().is_empty());
    for _ in 0..5 {
        talk.passes(60_000);
    }
    let [notice] = std::mem::take(&mut *told.notices.lock().unwrap()).try_into().unwrap();
    let failed = [Message::AlertFailed, Message::ConversationCutOff].map(|message| said(&talk.rt, message));
    assert_eq!([notice.title, notice.body], failed);
    assert_eq!(*told.sounds.lock().unwrap(), ["nope-03"]);
    assert_eq!((talk.world.engine.prompts(), brought_back(&talk.host)), (1, 1));
    clicks.on(&notice.target);
    talk.is_named();
    talk.goes_on();
    talk.quits();
}

/// Nothing ran and nobody looked at anything of it. The next one is there before somebody needs it, and is not started
/// again and again. One that does not come by itself comes with the first use, which sees no failure.
#[test]
fn an_engine_that_is_lost_while_nothing_runs_is_there_for_the_next_use() {
    for keeps_failing in [false, true] {
        let mut talk = Talk::begun("lost-idle");
        talk.world.engine.end_turn(&talk.session);
        until(&mut talk.rt, "the end of the turn", |rt| node(rt, STOP).is_none());
        press(&mut talk.rt, NEW_CHAT_KEY);
        let starts = talk.world.engine.start_count();
        talk.world.engine.state().broken = keeps_failing;
        talk.world.engine.crash();
        for _ in 0..40 {
            talk.passes(1_000);
        }
        let tries = if keeps_failing { 5 } else { 1 };
        for _ in 0..5 {
            talk.passes(600_000);
        }
        assert_eq!(brought_back(&talk.host), tries, "{keeps_failing}");
        assert_eq!(talk.world.engine.start_count(), starts + usize::from(!keeps_failing));
        assert!(!talk.is_loading() && element(&talk.rt, READ_AGAIN).is_none(), "the new chat waits for nothing");
        talk.world.engine.state().broken = false;
        let session = send(&talk.world, &mut talk.rt, "another matter");
        assert_ne!(session, talk.session);
        assert!(element(&talk.rt, WINDOW_ERROR_KEY).is_none());
        assert_eq!((talk.world.engine.prompts_of("another matter"), brought_back(&talk.host)), (1, tries));
        talk.quits();
    }
}

/// The turn was stopped, and nothing was wanted of the engine for so long that it was ended. The message that waited is
/// still there, and a press on it brings the next one as a new message does.
#[test]
fn a_message_that_waits_is_sent_at_once_also_when_its_engine_was_ended_for_want_of_use() {
    let mut talk = Talk::begun("rested-waiting");
    fill(&mut talk.rt, COMPOSER, "and the plan?");
    key(&mut talk.rt, Key::Enter, Mods::NONE);
    until(&mut talk.rt, "the queue", |rt| waiting(rt) == ["and the plan?"]);
    press(&mut talk.rt, STOP);
    until(&mut talk.rt, "the end of the turn", |rt| node(rt, STOP).is_none());
    talk.passes(11 * 60_000);
    poll_until(&talk.host, "the end of the engine", |host| {
        host.resource_states(ResourceKind::Engine).iter().all(|state| *state == RuntimeState::Dormant)
    });
    refresh(&mut talk.rt);
    assert_eq!(waiting(&talk.rt), ["and the plan?"]);
    let starts = talk.world.engine.start_count();
    let menu = queued_menu_key(QUEUE, 0);
    press(&mut talk.rt, &menu);
    press(&mut talk.rt, &menu_item_key(&menu, 0));
    until(&mut talk.rt, "the turn", |rt| waiting(rt).is_empty() && node(rt, STOP).is_some());
    assert!(element(&talk.rt, WINDOW_ERROR_KEY).is_none() && shows(&talk.rt, "and the plan?"));
    assert_eq!((talk.world.engine.start_count(), brought_back(&talk.host)), (starts + 1, 0));
    assert_eq!(talk.world.engine.prompts_of("and the plan?"), 1, "it is not sent a second time");
    talk.quits();
}

/// What the engine asked goes with it at once: an answer would reach nobody.
#[test]
fn a_card_and_a_question_go_with_the_engine_that_asked() {
    let mut talk = Talk::begun("lost-asked");
    let form = json!({ "id": "frm_1", "sessionID": talk.session, "title": "Sign in to the calendar",
        "fields": [{ "key": "page", "type": "external", "title": "page", "url": "https://example.com/authorize" }] });
    talk.world.engine.state().publish("form.created", &json!({ "form": form }), &talk.session);
    until(&mut talk.rt, "the question", |rt| node(rt, elicitation_page(0)).is_some());
    talk.world.engine.ask(&talk.session, "req_1", "bash", &["make deploy"]);
    until(&mut talk.rt, "the card", |rt| element(rt, &card("allow-once")).is_some());
    let starts = talk.world.engine.start_count();
    talk.world.engine.crash();
    until(&mut talk.rt, "the end of both", |rt| {
        element(rt, &card("allow-once")).is_none() && node(rt, elicitation_page(0)).is_none()
    });
    assert_eq!(talk.world.engine.start_count(), starts, "no other engine had to say so");
    talk.passes(1_000);
    talk.is_named();
    assert_eq!(talk.world.engine.answers_to("req_1"), []);
    talk.quits();
}

/// Two commands had begun as their engine `ends`, and the user was still asked about one of them. That one never ran,
/// which its step says at once, and still does when the next engine only knows that both had begun. What became of the
/// other nobody knows.
fn says_which_command_did_not_run(name: &str, ends: impl FnOnce(&Talk)) {
    let mut talk = Talk::begun(name);
    talk.runs_two_commands();
    ends(&talk);
    until(&mut talk.rt, "the end of the card", |rt| element(rt, &card("allow-once")).is_none());
    let says = |talk: &mut Talk, id: &str| {
        let key = format!("conversation/item-tool:{id}");
        // They are folded once the turn is over.
        if element(&talk.rt, &key).is_none() {
            unfold_steps(&mut talk.rt);
        }
        label_of(&talk.rt, &key)
    };
    let not_run = Some(String::from("Run the deploy Not run"));
    assert_eq!(says(&mut talk, "call_asked"), not_run, "{:?}", drawn(&talk.rt));
    talk.passes(1_000);
    talk.is_named();
    let unknown = Some(String::from("Run the build Outcome unknown"));
    let both = ["call_asked", "call_runs"].map(|id| says(&mut talk, id));
    assert_eq!(both, [not_run, unknown], "{:?}", drawn(&talk.rt));
    assert_eq!(talk.world.engine.answers_to("per_1"), []);
    talk.quits();
}

/// `engineRestart`: no other engine has to say so.
#[test]
fn a_command_the_user_was_still_asked_about_did_not_run() {
    says_which_command_did_not_run("lost-unanswered", |talk| talk.world.engine.crash());
}

/// `engineRestart`: the user has the engine started anew, and the next one is there before anybody looked.
#[test]
fn a_command_the_user_was_still_asked_about_did_not_run_whoever_comes_next() {
    says_which_command_did_not_run("anew-unanswered", |talk| {
        let starts = talk.world.engine.start_count();
        talk.host.restart_engine(id_of(&talk.rt));
        let given_up = Instant::now() + PATIENCE;
        while talk.world.engine.start_count() == starts {
            assert!(Instant::now() < given_up, "the next engine did not start");
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}

/// `engineRestart` (AC-11 of the four tiers): two windows draw the card of a request as its engine ends, and each is
/// pressed on that picture, one before another engine is there and one after it asked for the same call. Nobody is
/// answered and nothing is remembered. The request of the next engine waits for an answer of its own, and gets it.
#[test]
fn a_late_press_on_a_card_of_an_engine_that_is_gone_decides_nothing() {
    let mut talk = Talk::begun("lost-late");
    let mut other = window(&talk.host);
    talk.host.ingest_deep_link(&format!("codepuppy://chat?session={}", talk.session)).unwrap();
    let [once, always] = ["allow-once", "allow-always"].map(card);
    let asks = |talk: &Talk, request: &str| talk.world.engine.ask(&talk.session, request, "bash", &["make deploy"]);
    asks(&talk, "per_old");
    for rt in [&mut talk.rt, &mut other] {
        until(rt, "the card", |rt| element(rt, &once).is_some());
    }
    talk.world.engine.crash();
    press_only(&mut talk.rt, &always);
    refresh(&mut talk.rt);
    assert!(element(&talk.rt, &once).is_none(), "{:?}", drawn(&talk.rt));
    talk.passes(1_000);
    until(&mut talk.rt, "what became of the turn", |rt| node(rt, CUT_OFF).is_some());
    assert_eq!(send(&talk.world, &mut talk.rt, "go on"), talk.session);
    asks(&talk, "per_new");
    until(&mut talk.rt, "the card of the next engine", |rt| element(rt, &once).is_some());

    press_only(&mut other, &always);
    for rt in [&mut talk.rt, &mut other] {
        refresh(rt);
        assert!(element(rt, &once).is_some(), "the one that waits is still there: {:?}", drawn(rt));
    }
    let answers = |talk: &Talk| ["per_old", "per_new"].map(|request| talk.world.engine.answers_to(request).len());
    assert_eq!(answers(&talk), [0, 0]);
    press(&mut other, &once);
    until(&mut talk.rt, "the answer", |rt| element(rt, &once).is_none());
    assert_eq!(answers(&talk), [0, 1]);
    let rules = std::fs::read_to_string(&talk.world.engine.state().rules).unwrap_or_default();
    assert!(!rules.contains("make deploy"), "{rules}");
    talk.quits();
}

/// The user has the engine started anew in the middle of an answer, and that start fails: the chat is not left at
/// work on nothing, nor does it wait for a press.
#[test]
fn a_turn_that_ends_as_the_engine_is_started_anew_is_named_also_when_that_start_fails() {
    let mut talk = Talk::begun("lost-anew");
    talk.world.engine.state().broken = true;
    talk.host.restart_engine(id_of(&talk.rt));
    until(&mut talk.rt, "the failure", |rt| {
        talk.world.engine.state().failed_starts > 0 && host_of(rt).engine_restart() != EngineRestart::Running
    });
    assert!(node(&talk.rt, STOP).is_none(), "{:?}", drawn(&talk.rt));
    talk.world.engine.state().broken = false;
    let Talk { world, rt, .. } = &mut talk;
    until(rt, "the chat", |rt| {
        world.clock.advance_millis(1_000);
        node(rt, CUT_OFF).is_some()
    });
    talk.is_named();
    talk.goes_on();
    talk.quits();
}

/// A command was at work as the engine ended, and a message waited behind it. Nobody knows what the command left, so
/// nothing goes out by itself any more: the message is shown until the user goes on, and goes out then, once.
#[test]
fn a_message_that_waited_as_the_engine_ended_goes_out_with_the_next_press_and_not_by_itself() {
    let mut talk = Talk::begun("lost-behind");
    talk.world.engine.end_turn(&talk.session);
    until(&mut talk.rt, "the end of the turn", |rt| node(rt, STOP).is_none());
    {
        let mut state = talk.world.engine.state();
        state.has.insert("command", json!([{ "name": "deploy", "template": "Deploy the site:" }]));
        state.asks_first = Some("per_1");
    }
    fill(&mut talk.rt, COMPOSER, "/deploy to staging");
    press(&mut talk.rt, "conversation/send");
    until(&mut talk.rt, "the card", |rt| element(rt, &card("allow-once")).is_some());
    empty(&mut talk.rt, COMPOSER);
    fill(&mut talk.rt, COMPOSER, "and tell me");
    key(&mut talk.rt, Key::Enter, Mods::NONE);
    until(&mut talk.rt, "that it waits", |rt| node(rt, HELD).is_some());

    let starts = talk.world.engine.start_count();
    talk.world.engine.crash();
    // It comes back by itself after a moment.
    (0..3).for_each(|_| talk.passes(1_000));
    until(&mut talk.rt, "the next engine", |_| talk.world.engine.start_count() == starts + 1);
    talk.waits(60);
    refresh(&mut talk.rt);
    assert_eq!(talk.world.engine.prompts_of("and tell me"), 0, "nobody pressed since");
    assert!(shows(&talk.rt, "and tell me"), "{:?}", drawn(&talk.rt));

    empty(&mut talk.rt, COMPOSER);
    fill(&mut talk.rt, COMPOSER, "go on");
    key(&mut talk.rt, Key::Enter, Mods::NONE);
    until(&mut talk.rt, "both messages", |_| {
        ["and tell me", "go on"].iter().all(|text| talk.world.engine.prompts_of(text) > 0)
    });
    talk.waits(60);
    refresh(&mut talk.rt);
    for sent in ["and tell me", "go on"] {
        assert_eq!(talk.world.engine.prompts_of(sent), 1, "{sent}");
    }
    assert_eq!(talk.world.engine.state().commanded.len(), 0, "nor did the command");
    talk.quits();
}

/// A message that is on its way as the engine ends is looked for by its own id. The one the user writes meanwhile
/// goes out once, and does not wait for the time the next start would have.
#[test]
fn a_message_on_its_way_as_the_engine_ends_goes_out_once() {
    let mut talk = Talk::begun("lost-sent");
    talk.world.engine.end_turn(&talk.session);
    until(&mut talk.rt, "the end of the turn", |rt| node(rt, STOP).is_none());
    talk.world.engine.state().lose_next_answer = true;
    fill(&mut talk.rt, COMPOSER, "and the plan?");
    press(&mut talk.rt, "conversation/send");
    until(&mut talk.rt, "the message", |_| talk.world.engine.prompts_of("and the plan?") == 1);
    talk.world.engine.crash();
    fill(&mut talk.rt, COMPOSER, "go on");
    until(&mut talk.rt, "the next message", |rt| {
        let sends = element(rt, "conversation/send").is_some_and(|send| !send.disabled);
        sends && node(rt, "conversation/reconciling").is_none()
    });
    press(&mut talk.rt, "conversation/send");
    until(&mut talk.rt, "the turn", |rt| talk.world.engine.prompts_of("go on") == 1 && node(rt, STOP).is_some());
    until(&mut talk.rt, "both messages", |rt| shows(rt, "and the plan?") && shows(rt, "go on"));
    for sent in [ASKED, "and the plan?", "go on"] {
        assert_eq!(talk.world.engine.prompts_of(sent), 1, "{sent}");
    }
    talk.quits();
}
