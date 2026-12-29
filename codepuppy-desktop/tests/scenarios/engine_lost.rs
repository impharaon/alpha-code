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

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use codepuppy_contracts::entities::{EnginePurpose, SessionId};
use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::runtime::{ActivationReason, RuntimeState};
use codepuppy_desktop::application::system::diagnosis::EngineRestart;
use codepuppy_desktop::bindings::sidebar::{NEW_CHAT_KEY, chat_key};
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::composition::engine::EngineInstanceId;
use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
use codepuppy_desktop::runtime::ResourceKind;
use codepuppy_desktop::{DesktopHost, EngineActivatorPort, NoticeClicks, Notices, Place, Surface, WindowShell};
use codepuppy_engine::{ManagedLimits, ManagedNodeRuntime};
use codepuppy_permissions::tool_policy::{ToolPolicyRecord, ToolPolicySelector, ToolPolicyState};
use codepuppy_ui::components::{Component, menu_item_key, queued_menu_key};
use codepuppy_ui::host::{Env, Key, Mods, Runtime};
use codepuppy_ui::{I18nCatalog, Locale, Message, Node};
use entrypoints::*;
use feature_conversation::FeatureAction as ConversationAction;
use feature_conversation::{
    COMPOSER, CUT_OFF, HELD, HELD_SIGN_IN, OUT_OF_REACH, QUEUE, READ_AGAIN, RECONCILING, REJECTED, RESTART_ENGINE,
    SEND, STOP, elicitation_page,
};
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
        Self::begun_in(World::new(name))
    }

    fn begun_in(world: World) -> Self {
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
/// still there, and a press on it brings the next one as a new message does. The engine is in use until it has answered
/// what is asked of it once a turn is over, and only then the time begins in which nothing is wanted of it.
#[test]
fn a_message_that_waits_is_sent_at_once_also_when_its_engine_was_ended_for_want_of_use() {
    let mut world = World::new("rested-waiting");
    let (engine, is_over, gate) = (world.engine.state.clone(), AtomicBool::new(false), Arc::new(StepGate::default()));
    let held = Arc::clone(&gate);
    let answer = move |asked: &Asked| {
        if is_over.load(Ordering::SeqCst) && asked.line.starts_with("GET ") {
            held.pass();
        }
        let answer = Engine::answer(&mut engine.lock().unwrap(), asked);
        is_over.fetch_or(asked.line.ends_with("/interrupt"), Ordering::SeqCst);
        answer
    };
    Arc::get_mut(&mut world.engine).unwrap().url = serve(answer);
    let mut talk = Talk::begun_in(world);
    fill(&mut talk.rt, COMPOSER, "and the plan?");
    key(&mut talk.rt, Key::Enter, Mods::NONE);
    until(&mut talk.rt, "the queue", |rt| waiting(rt) == ["and the plan?"]);
    press_only(&mut talk.rt, STOP);
    until(&mut talk.rt, "the end of the turn", |rt| node(rt, STOP).is_none());
    gate.wait_entered(1);
    talk.world.clock.advance_millis(11 * 60_000);
    talk.host.poll_background();
    assert_eq!(talk.host.resource_states(ResourceKind::Engine), [RuntimeState::Ready]);
    gate.release(usize::MAX);
    until(&mut talk.rt, "the last answer", |rt| host_of(rt).pending_background_jobs() == 0);
    assert_eq!(gate.overstayed(), 0);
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

const TOOL: &str = "mcp:github:create_issue";

/// What the extension of the engine keeps about a tool, a document for each account, and what it was told of that.
struct ToolRule {
    rules: Mutex<BTreeMap<String, Value>>,
    /// Whose engine runs.
    account: Mutex<String>,
    /// Each with the number of the engine.
    told: Mutex<Vec<String>>,
    /// It does not say whether it takes an answer.
    is_silent: AtomicBool,
}

impl ToolRule {
    fn digest() -> String {
        format!("sha256:{}", "a".repeat(64))
    }

    fn record(state: ToolPolicyState) -> Value {
        let about = ToolPolicySelector::Tool { canonical: TOOL.to_owned() };
        let digest = (state == ToolPolicyState::Enabled).then(Self::digest);
        serde_json::to_value(ToolPolicyRecord::new(about, state, digest).unwrap()).unwrap()
    }

    /// The engine of `world` keeps it from now on. `meanwhile` it is told something else happens.
    fn kept_in(world: &mut World, meanwhile: impl Fn(&str) + Send + Sync + 'static) -> Arc<Self> {
        let rule = Arc::new(Self {
            rules: Mutex::default(),
            account: Mutex::new(String::from("acct_a")),
            told: Mutex::default(),
            is_silent: AtomicBool::new(false),
        });
        let (engine, kept) = (world.engine.state.clone(), Arc::clone(&rule));
        let answer = move |asked: &Asked| {
            let is_reply = asked.line.ends_with("/reply") && asked.line.contains("/permission/");
            let of_rules = asked.line.strip_prefix("POST /api/rpc/codepuppy.tool-policy/");
            let Some(what) = of_rules.or(is_reply.then_some("reply")) else {
                return Engine::answer(&mut engine.lock().unwrap(), asked);
            };
            let number = engine.lock().unwrap().starts.len();
            kept.told.lock().unwrap().push(format!("{what} {number}"));
            meanwhile(what);
            if is_reply {
                let is_silent = kept.is_silent.load(Ordering::SeqCst);
                return if is_silent { Reply::Lost } else { Engine::answer(&mut engine.lock().unwrap(), asked) };
            }
            let account = kept.account.lock().unwrap().clone();
            let mut rules = kept.rules.lock().unwrap();
            match what {
                "setRecord" => drop(rules.insert(account.clone(), asked.body["input"]["record"].clone())),
                "removeRecord" => drop(rules.remove(&account)),
                _ => {}
            }
            Self::listed(rules.get(&account))
        };
        Arc::get_mut(&mut world.engine).unwrap().url = serve(answer);
        rule
    }

    /// As `packages/ext/src/policy/rpc.ts` answers: the tool, and the rule about it once there is one.
    fn listed(rule: Option<&Value>) -> Reply {
        let nobody = json!({ "kind": "not-asserted" });
        let mut tool = json!({
            "canonical": TOOL, "identity": { "source": "mcp", "origin": "github", "name": "create_issue" },
            "technicalId": "github_create_issue", "authority": nobody, "bindingDigest": Self::digest(),
            "effective": { "state": "ask", "reason": { "kind": "default", "class": "third-party-mcp" } },
            "newlyDiscovered": false,
        });
        if let Some(rule) = rule {
            tool["record"] = rule.clone();
        }
        let rules = json!({
            "version": 1, "partition": { "account": "anonymous", "workspace": "w" },
            "user": { "status": "ok" }, "managed": { "status": "ok" }, "classRecords": [],
            "services": [{ "source": "mcp", "origin": "github", "class": "third-party-mcp", "authority": nobody,
                "bindingDigest": Self::digest(), "tools": [tool] }],
            "invalid": { "count": 0, "entries": [] },
        });
        Reply::Json(200, json!({ "output": rules }))
    }

    /// Asks the user about the tool as `request`.
    fn asks(engine: &Engine, session: &str, request: &str) {
        let digest = Self::digest();
        let policy = json!({ "directory": "/work", "canonical": TOOL, "askedBy": "policy", "bindingDigest": digest });
        let asked = json!({ "id": request, "sessionID": session, "action": TOOL, "resources": ["call:1"],
            "save": ["call:1"], "metadata": { "policy": policy } });
        let mut state = engine.state();
        state.asking.push(asked.clone());
        state.publish("permission.asked", &asked, session);
    }

    fn of(&self, account: &str) -> Option<Value> {
        self.rules.lock().unwrap().get(account).cloned()
    }

    fn told(&self) -> String {
        self.told.lock().unwrap().join(", ")
    }
}

/// Has the engine that runs end the first time it is told `ends_at`, before it does anything about that, and waits
/// until `go_on` for it.
struct Ending {
    engine: Arc<Mutex<Option<Arc<Engine>>>>,
    has_ended: Receiver<()>,
    go_on: Sender<()>,
}

impl Ending {
    fn at(ends_at: &'static str) -> (Self, impl Fn(&str) + Send + Sync + 'static) {
        let engine = Arc::<Mutex<Option<Arc<Engine>>>>::default();
        let ((ended, has_ended), (go_on, goes_on)) = (channel(), channel::<()>());
        let (last, goes_on) = (Arc::clone(&engine), Mutex::new(goes_on));
        let meanwhile = move |what: &str| {
            if let Some(engine) = last.lock().unwrap().take_if(|_| what == ends_at) {
                let generation = engine.state().starts.last().unwrap().generation;
                engine.watcher.lock().unwrap().as_ref().unwrap().engine_lost(generation);
                ended.send(()).unwrap();
                goes_on.lock().unwrap().recv().unwrap();
            }
        };
        (Self { engine, has_ended, go_on }, meanwhile)
    }

    /// The user always allows the tool `talk` is asked about, and the engine ends in the middle of that. The window has
    /// followed the loss by the time what that engine still answered arrives.
    fn meets(&self, talk: &mut Talk) {
        *self.engine.lock().unwrap() = Some(Arc::clone(&talk.world.engine));
        ToolRule::asks(&talk.world.engine, &talk.session, "per_1");
        let always = card("allow-always");
        until(&mut talk.rt, "the card", |rt| element(rt, &always).is_some());
        press_only(&mut talk.rt, &always);
        self.has_ended.recv_timeout(PATIENCE).unwrap();
        talk.host.poll_background();
        self.go_on.send(()).unwrap();
        until(&mut talk.rt, "the end of the answer", |rt| host_of(rt).pending_background_jobs() == 0);
        refresh(&mut talk.rt);
    }
}

/// `engineRestart`: the user always allows a tool, and the engine that asked ends while the answer is on its way: before
/// the rule is written, after that, or as it is told the answer. No other engine writes the rule. One that was written is
/// taken back by the next once that runs, because nobody confirmed the answer. The card goes at once and does not come
/// back, and nobody is told to answer again.
#[test]
fn a_rule_of_an_answer_is_written_by_the_engine_that_asked_or_by_none() {
    // The window says no more than that, and nothing once the next engine is there.
    const IS_OVER: &str = "This request was already answered or withdrawn.";
    let mut seen = Vec::new();
    let befores = [None, Some(ToolRule::record(ToolPolicyState::Ask))];
    for (ends_at, before) in
        ["inventory", "setRecord", "reply"].into_iter().flat_map(|at| befores.clone().map(|is| (at, is)))
    {
        let mut world = World::new("lost-writing");
        let (ending, meanwhile) = Ending::at(ends_at);
        let rule = ToolRule::kept_in(&mut world, meanwhile);
        rule.is_silent.store(true, Ordering::SeqCst);
        rule.rules.lock().unwrap().extend(before.clone().map(|rule| (String::from("acct_a"), rule)));
        let mut talk = Talk::begun_in(world);
        ending.meets(&mut talk);
        let sees = |talk: &mut Talk| {
            until(&mut talk.rt, "the end of the answer", |rt| host_of(rt).pending_background_jobs() == 0);
            refresh(&mut talk.rt);
            let says_else = label_of(&talk.rt, WINDOW_ERROR_KEY).filter(|says| says != IS_OVER);
            (rule.told(), element(&talk.rt, &card("allow-always")).is_some(), says_else)
        };
        let at_once = sees(&mut talk);
        talk.passes(1_000);
        until(&mut talk.rt, "what became of the turn", |rt| node(rt, CUT_OFF).is_some());
        let had = before.is_some();
        seen.push(((ends_at, had), at_once, sees(&mut talk), rule.of("acct_a") == before));
        talk.quits();
    }
    // What each was told, by its number.
    let ends = |ends_at, had: bool, at_once: &str, then: &str| {
        let [at_once, then] = [at_once, then].map(|told| (told.to_owned(), false, None));
        ((ends_at, had), at_once, then, true)
    };
    let written = "inventory 2, setRecord 2";
    let expected = [false, true].map(|had| {
        let back = if had { "inventory 3, setRecord 3" } else { "inventory 3, removeRecord 3" };
        [
            ends("inventory", had, "inventory 2", "inventory 2"),
            ends("setRecord", had, written, &format!("{written}, {back}")),
            ends("reply", had, &format!("{written}, reply 2"), &format!("{written}, reply 2, {back}")),
        ]
    });
    let [without, with] = expected;
    let expected: Vec<_> = without.into_iter().zip(with).flat_map(|(without, with)| [without, with]).collect();
    assert_eq!(seen, expected);
}

/// The application is started again on what `talk` left, and its window is there.
fn starts_again(talk: Talk) -> (World, DesktopHost, Runtime<WindowShell>) {
    let Talk { world, host, rt, .. } = talk;
    host.shutdown(PATIENCE);
    drop((rt, host));
    let host = world.start();
    let rt = window(&host);
    (world, host, rt)
}

/// Goes on for `seconds` of the application as a window does, and gives its engine the time to answer.
fn goes_on_for(world: &World, rt: &mut Runtime<WindowShell>, seconds: u32) {
    for _ in 0..seconds {
        world.clock.advance_millis(1_000);
        refresh(rt);
        until(rt, "what is under way", |rt| host_of(rt).pending_background_jobs() == 0);
    }
}

/// Whoever is signed in has an engine of his own after the `ran` that were started before: the user looks at the models.
fn another_engine_runs(world: &World, rt: &mut Runtime<WindowShell>, ran: usize) {
    if world.engine.start_count() == ran {
        go(rt, Surface::Models);
        press(rt, "models/picker");
    }
    until(rt, "an engine", |_| world.engine.start_count() > ran);
    goes_on_for(world, rt, 15);
}

/// `engineRestart`: the user always allows a tool, the engine ends once the rule is written and before it hears the
/// answer, and the user quits before another one runs. The rule is what it was before that press as soon as an engine of
/// that account runs again. Until then it waits, and the rules of another account are left alone.
#[test]
fn a_rule_nobody_confirmed_goes_with_the_next_run_of_its_account() {
    let (before, written) = (ToolRule::record(ToolPolicyState::Ask), ToolRule::record(ToolPolicyState::Enabled));
    let mut seen = Vec::new();
    for is_another in [false, true] {
        let mut world = World::new("lost-quit");
        let (ending, meanwhile) = Ending::at("setRecord");
        let rule = ToolRule::kept_in(&mut world, meanwhile);
        let theirs = ToolRule::record(ToolPolicyState::Enabled);
        rule.rules
            .lock()
            .unwrap()
            .extend([("acct_a", before.clone()), ("acct_b", theirs)].map(|(a, r)| (a.to_owned(), r)));
        let mut talk = Talk::begun_in(world);
        ending.meets(&mut talk);
        if is_another {
            let ran = talk.world.engine.start_count();
            go(&mut talk.rt, Surface::Account);
            *rule.account.lock().unwrap() = String::from("acct_b");
            sign_in(&talk.world, &mut talk.rt, OTHER_ACCOUNT, "acct_b");
            another_engine_runs(&talk.world, &mut talk.rt, ran);
        }
        let (at_the_end, ran) = (rule.of("acct_a"), talk.world.engine.start_count());
        let (world, host, mut rt) = starts_again(talk);
        another_engine_runs(&world, &mut rt, ran);
        let next_run = rule.of("acct_a");
        if is_another {
            let ran = world.engine.start_count();
            go(&mut rt, Surface::Account);
            *rule.account.lock().unwrap() = String::from("acct_a");
            sign_in(&world, &mut rt, OTHER_ACCOUNT, "acct_a");
            another_engine_runs(&world, &mut rt, ran);
        }
        let is_card = element(&rt, &card("allow-always")).is_some();
        seen.push((is_another, [at_the_end, next_run, rule.of("acct_a")], rule.of("acct_b"), is_card));
        // Nothing is left to be done, and nobody is asked for it again and again.
        let told = rule.told();
        goes_on_for(&world, &mut rt, 15);
        assert_eq!(rule.told(), told, "{is_another}");
        host.shutdown(PATIENCE);
        world.nothing_left_this_computer();
    }
    let [before, written] = [before, written].map(Some);
    let expected = [
        (false, [written.clone(), before.clone(), before.clone()], written.clone(), false),
        (true, [written.clone(), written.clone(), before], written, false),
    ];
    assert_eq!(seen, expected);
}

/// The user always allows a command, and the engine takes that while the disk is locked: nobody can write down that it
/// did. What it took stays, now and in the next run: the disk hears of it once it can, or as the user quits.
#[cfg(unix)]
#[test]
fn a_grant_the_engine_took_while_the_disk_was_locked_stays() {
    use std::os::unix::fs::PermissionsExt;

    let mut seen = Vec::new();
    for quits_at_once in [false, true] {
        let mut world = World::new("lost-locked");
        let folder = world.root.path.join(codepuppy_storage::relative_path(LayoutKey::Fence));
        let closed = folder.clone();
        let locks = move |mode| std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(mode)).unwrap();
        let as_it_answers = locks.clone();
        ToolRule::kept_in(&mut world, move |what| {
            if what == "reply" {
                as_it_answers(0o500);
            }
        });
        let mut talk = Talk::begun_in(world);
        talk.world.engine.ask(&talk.session, "per_1", "bash", &["make deploy"]);
        let always = card("allow-always");
        until(&mut talk.rt, "the card", |rt| element(rt, &always).is_some());
        press(&mut talk.rt, &always);
        until(&mut talk.rt, "the answer", |rt| element(rt, &always).is_none());
        // Whether the rule stands, and in how many files the answer is on record.
        let stands = |world: &World| {
            let rules = std::fs::read_to_string(&world.engine.state().rules).unwrap();
            let files = std::fs::read_dir(&folder).unwrap().map(|file| file.unwrap().path());
            let journal = files.filter(|file| file.file_name().unwrap().to_str().unwrap().starts_with("decisions"));
            let of_it = journal.filter(|file| std::fs::read_to_string(file).unwrap().contains("per_1"));
            (rules.contains("make deploy"), of_it.count())
        };
        goes_on_for(&talk.world, &mut talk.rt, 15);
        let locked = stands(&talk.world);
        locks(0o700);
        if !quits_at_once {
            goes_on_for(&talk.world, &mut talk.rt, 6);
        }
        let unlocked = stands(&talk.world);
        let (world, host, mut rt) = starts_again(talk);
        goes_on_for(&world, &mut rt, 15);
        seen.push((quits_at_once, locked, unlocked, stands(&world)));
        host.shutdown(PATIENCE);
    }
    let ought = [(false, (true, 1), (true, 0), (true, 0)), (true, (true, 1), (true, 1), (true, 0))];
    assert_eq!(seen, ought);
}

/// The user always allows a tool twice. Of the first answer nobody hears whether the engine took it, and then nobody
/// waits for it; the second one the engine takes. The rule stays, whatever becomes of the first, and in the next run.
#[test]
fn the_rule_of_a_second_answer_the_engine_took_stays_whatever_became_of_the_first() {
    let mut world = World::new("lost-twice");
    let rule = ToolRule::kept_in(&mut world, |_| {});
    let (before, written) = (ToolRule::record(ToolPolicyState::Ask), ToolRule::record(ToolPolicyState::Enabled));
    rule.rules.lock().unwrap().insert(String::from("acct_a"), before);
    rule.is_silent.store(true, Ordering::SeqCst);
    let mut talk = Talk::begun_in(world);
    let always = card("allow-always");
    ToolRule::asks(&talk.world.engine, &talk.session, "per_1");
    until(&mut talk.rt, "the card", |rt| element(rt, &always).is_some());
    press(&mut talk.rt, &always);
    until(&mut talk.rt, "that nobody answers", |_| rule.told().contains("reply"));
    {
        let mut state = talk.world.engine.state();
        state.asking.clear();
        let over = json!({ "sessionID": talk.session, "requestID": "per_1", "reply": null });
        state.publish("permission.replied", &over, &talk.session);
    }
    until(&mut talk.rt, "the end of the card", |rt| element(rt, &always).is_none());
    rule.is_silent.store(false, Ordering::SeqCst);
    ToolRule::asks(&talk.world.engine, &talk.session, "per_2");
    until(&mut talk.rt, "the second card", |rt| element(rt, &always).is_some());
    press(&mut talk.rt, &always);
    until(&mut talk.rt, "the second answer", |_| talk.world.engine.answers_to("per_2").len() == 1);
    talk.world.engine.crash();
    goes_on_for(&talk.world, &mut talk.rt, 15);
    let after_the_engine = rule.of("acct_a");
    let (world, host, mut rt) = starts_again(talk);
    goes_on_for(&world, &mut rt, 15);
    assert_eq!([after_the_engine, rule.of("acct_a")], [Some(written.clone()), Some(written)], "{}", rule.told());
    host.shutdown(PATIENCE);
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

/// The engine that `talk` waits for since `waited` milliseconds does not get ready for half a minute. From the tenth second
/// on the line `key` says so with `words` and for how long, and at last it has a button for another one.
fn is_late(talk: &mut Talk, waited: u32, (key, words): (&str, Message)) {
    let words = I18nCatalog::new(Locale::EnUs).text(words);
    // Nothing here waits for what is under way, as a message may wait for that very engine. The window has the time of
    // the application.
    let passes = |talk: &mut Talk, millis: u32| {
        talk.world.clock.advance_millis(millis);
        let now = talk.world.clock.now_utc().epoch_millis().unsigned_abs();
        talk.rt.set_wall_time(UNIX_EPOCH + Duration::from_millis(now));
        goes_on_looking(&mut talk.rt);
    };
    let says = |rt: &Runtime<WindowShell>| {
        let waited = element(rt, &format!("{key}:clock")).and_then(|clock| clock.text);
        reads(rt, key).filter(|said| said.contains(words)).and(waited)
    };
    let is_offered = |rt: &Runtime<WindowShell>| element(rt, RESTART_ENGINE).is_some();
    passes(talk, 9_000 - waited);
    assert_eq!((says(&talk.rt), is_offered(&talk.rt)), (None, false), "it may come at any moment");
    passes(talk, 1_000);
    until(&mut talk.rt, "that it is late", |rt| says(rt).as_deref() == Some(" (10 s)"));
    passes(talk, 19_000);
    assert_eq!((says(&talk.rt).as_deref(), is_offered(&talk.rt)), (Some(" (29 s)"), false), "it may still come");
    passes(talk, 1_000);
    until(&mut talk.rt, "the way to another one", is_offered);
}

/// The next frame of a window that is looked at, whatever is still under way.
fn goes_on_looking(rt: &mut Runtime<WindowShell>) {
    host_of(rt).poll_background();
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    rt.settle_all();
}

/// The engine that is to take the place of a lost one does not get ready, nor does the next. The user has another one
/// started from the composer each time, and the chat goes on where it was.
#[test]
fn an_engine_that_does_not_get_ready_makes_room_for_another_with_a_press_in_the_chat() {
    let mut talk = Talk::begun("stuck-again");
    let starts = talk.world.engine.start_count();
    talk.world.engine.state().stuck = true;
    talk.world.engine.crash();
    refresh(&mut talk.rt);
    // The time is counted from the loss, and the next start is a second later.
    talk.passes(1_000);
    until(&mut talk.rt, "the start", |_| talk.world.engine.state().stuck_starts == 1);
    let restarts = (LOADING, Message::ComposerEngineRestarting);
    is_late(&mut talk, 1_000, restarts);
    press_only(&mut talk.rt, RESTART_ENGINE);
    until(&mut talk.rt, "the next start", |_| talk.world.engine.state().stuck_starts == 2);
    assert_eq!(talk.world.engine.state().given_up, 1);
    is_late(&mut talk, 0, restarts);
    talk.world.engine.state().stuck = false;
    press_only(&mut talk.rt, RESTART_ENGINE);
    talk.is_named();
    assert_eq!((talk.world.engine.start_count(), talk.world.engine.state().given_up), (starts + 1, 2));
    assert!(element(&talk.rt, RESTART_ENGINE).is_none());
    talk.goes_on();
    talk.quits();
}

/// The first engine that is asked for does not get ready, and a message waits for it: it goes out with the one the user
/// has take its place, once.
#[test]
fn a_message_that_waits_for_an_engine_that_does_not_get_ready_goes_out_with_the_next() {
    let mut talk = Talk::begun("stuck-first");
    talk.world.engine.end_turn(&talk.session);
    until(&mut talk.rt, "the end of the turn", |rt| node(rt, STOP).is_none());
    until(&mut talk.rt, "the last answer", |rt| host_of(rt).pending_background_jobs() == 0);
    talk.passes(11 * 60_000);
    poll_until(&talk.host, "the end of the engine nobody uses", |host| {
        host.resource_states(ResourceKind::Engine).iter().all(|state| *state == RuntimeState::Dormant)
    });
    talk.world.engine.state().stuck = true;
    fill(&mut talk.rt, COMPOSER, "go on");
    press_only(&mut talk.rt, SEND);
    until(&mut talk.rt, "the start", |_| talk.world.engine.state().stuck_starts == 1);
    until(&mut talk.rt, "that it waits", |rt| node(rt, HELD).is_some());
    is_late(&mut talk, 0, (HELD, Message::ComposerEngineSilent));
    let goes_out = I18nCatalog::new(Locale::EnUs).text(Message::ConversationHeldUntilReady);
    assert!(reads(&talk.rt, HELD).is_some_and(|said| said.contains(goes_out)), "{:?}", reads(&talk.rt, HELD));
    talk.world.engine.state().stuck = false;
    press_only(&mut talk.rt, RESTART_ENGINE);
    until(&mut talk.rt, "the message", |_| talk.world.engine.prompts_of("go on") == 1);
    until(&mut talk.rt, "its turn", |rt| node(rt, STOP).is_some() && node(rt, HELD).is_none());
    talk.waits(60);
    assert_eq!((talk.world.engine.prompts_of("go on"), talk.world.engine.state().given_up), (1, 1));
    assert!(element(&talk.rt, WINDOW_ERROR_KEY).is_none());
    talk.quits();
}

/// A command was at work as the engine ended, and `and tell me` waited behind it. The next engine is there, nobody
/// pressed since, and the message is shown.
fn rests_behind_a_command(name: &str) -> Talk {
    let mut talk = Talk::begun(name);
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
    talk
}

/// Nobody knows what a command left that was at work as the engine ended, so nothing goes out by itself any more: what
/// waited behind it is shown until the user goes on, and goes out then, once.
#[test]
fn a_message_that_waited_as_the_engine_ended_goes_out_with_the_next_press_and_not_by_itself() {
    let mut talk = rests_behind_a_command("lost-behind");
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

/// What waits for the user says so itself, and nothing says that it goes out by itself. With something else written the
/// button sends, and both go out; with nothing it gives the message back into the input, from where it goes out once the
/// user had it looked up what became of the command.
#[test]
fn a_message_that_waits_for_the_user_says_so_and_is_sent_or_given_back() {
    let words = I18nCatalog::new(Locale::EnUs).text(Message::ConversationWaitsToGo);
    let waits = |talk: &Talk| talk.rt.elements().iter().any(|info| info.text.as_deref() == Some(words));
    for (name, more) in [("lost-rests", None), ("lost-rests-more", Some("go on"))] {
        let mut talk = rests_behind_a_command(name);
        assert_eq!((node(&talk.rt, HELD), waits(&talk)), (None, true), "{name}");
        empty(&mut talk.rt, COMPOSER);
        let buttons = |talk: &Talk| [SEND, STOP].map(|button| element(&talk.rt, button).is_some());
        assert_eq!(buttons(&talk), [false, true], "{name}: there is nothing else to send");
        if let Some(more) = more {
            fill(&mut talk.rt, COMPOSER, more);
        } else {
            press(&mut talk.rt, STOP);
            until(&mut talk.rt, "the message in the input", |rt| value(rt, COMPOSER) == "and tell me");
            assert!(!waits(&talk));
            press(&mut talk.rt, "conversation/reconcile");
            until(&mut talk.rt, "what became of the command", |rt| node(rt, RECONCILING).is_none());
        }
        assert_eq!(buttons(&talk), [true, false], "{name}");
        assert_eq!(talk.world.engine.prompts_of("and tell me"), 0, "{name}");
        press(&mut talk.rt, SEND);
        let sent: Vec<_> = ["and tell me"].into_iter().chain(more).collect();
        until(&mut talk.rt, "every message", |_| sent.iter().all(|text| talk.world.engine.prompts_of(text) > 0));
        talk.waits(60);
        assert!(sent.iter().all(|text| talk.world.engine.prompts_of(text) == 1), "{name}: each goes out once");
        assert_eq!(talk.world.engine.state().commanded.len(), 0, "{name}");
        talk.quits();
    }
}

/// A chat in which `go on` was sent through the host, which has written it down for the engine that runs and got no
/// further: no frame was drawn since. Before that `rests` ended the turn, as far as the page knows.
fn has_just_sent(name: &str, rests: impl FnOnce(&Talk)) -> Talk {
    let mut talk = Talk::begun(name);
    fill(&mut talk.rt, COMPOSER, "go on");
    rests(&talk);
    until(&mut talk.rt, "that it can be sent", |rt| element(rt, SEND).is_some());
    talk.host.conversation_action(id_of(&talk.rt), ConversationAction::Send).unwrap();
    talk
}

/// The connection of the engine that runs ends, and nobody was told yet that the engine did.
fn falls_silent(talk: &Talk) {
    let engine = &talk.world.engine;
    engine.deactivate_engine(EngineInstanceId(engine.start_count() as u64), 0);
}

/// The stream of an engine that ends breaks before the host knows of the end, and the page offers to send from then on.
/// What is sent then is for the next engine: that is started for it at once, and it goes out with that, once, without
/// another press.
#[test]
fn a_message_sent_between_the_broken_stream_and_the_end_of_the_engine_goes_out_with_the_next() {
    let mut talk = has_just_sent("lost-unknown", falls_silent);
    let starts = talk.world.engine.start_count();
    talk.world.engine.crash();
    // The clock stands: what comes by itself after a pause does not come.
    let sent = |talk: &Talk| [ASKED, "go on"].map(|sent| talk.world.engine.prompts_of(sent));
    let ends = Instant::now() + PATIENCE;
    while sent(&talk) != [1, 1] && Instant::now() < ends {
        refresh(&mut talk.rt);
    }
    assert_eq!((sent(&talk), node(&talk.rt, HELD)), ([1, 1], None));
    until(&mut talk.rt, "its turn", |rt| node(rt, STOP).is_some());
    assert_eq!((talk.world.engine.start_count(), brought_back(&talk.host)), (starts + 1, 0));
    talk.waits(60);
    assert_eq!(sent(&talk), [1, 1]);
    talk.quits();
}

/// The engine ends before it has a message that was sent for it: in a chat at rest, or as the first one that was started
/// for it, whether the end of the one before was known at the press or not. It does not go to another one by itself, and
/// waits for nothing: it is in the input again with the words for that, and goes out with the next press.
#[test]
fn a_message_whose_engine_ends_before_it_has_it_is_back_in_the_input_and_says_so() {
    let ends_turn: fn(&Talk) = |talk| talk.world.engine.end_turn(&talk.session);
    for (name, rests, is_known, starts_one) in [
        ("lost-at-rest", ends_turn, false, false),
        ("lost-twice", falls_silent, false, true),
        ("lost-before", |talk| talk.world.engine.crash(), true, true),
    ] {
        let mut talk = has_just_sent(name, rests);
        let starts = talk.world.engine.start_count();
        if !is_known {
            talk.world.engine.crash();
        }
        if starts_one {
            poll_until(&talk.host, "the next engine", |_| talk.world.engine.start_count() > starts);
            talk.world.engine.crash();
        }
        let ends = Instant::now() + PATIENCE;
        while value(&talk.rt, COMPOSER).is_empty() && Instant::now() < ends {
            refresh(&mut talk.rt);
        }
        let seen =
            |talk: &Talk| (value(&talk.rt, COMPOSER), node(&talk.rt, HELD), talk.world.engine.prompts_of("go on"));
        assert_eq!(seen(&talk), (String::from("go on"), None, 0), "{name}");
        let notices = format!("{:?}", talk.host.place(id_of(&talk.rt), Place::Notices));
        assert!(notices.contains(Message::ConversationEngineOffline.key()), "{name}: {notices}");
        assert_eq!(
            talk.world.engine.start_count(),
            starts + usize::from(starts_one),
            "{name}: none is tried on and on"
        );
        press(&mut talk.rt, SEND);
        until(&mut talk.rt, "the message", |_| talk.world.engine.prompts_of("go on") == 1);
        talk.waits(60);
        assert_eq!([ASKED, "go on"].map(|sent| talk.world.engine.prompts_of(sent)), [1, 1], "{name}");
        talk.quits();
    }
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

/// The engine ended before it said whether it has a message. The page says that nobody knows, with the way to have it
/// looked up, and looks no busier than anybody is. That keeps nobody from sending, also after a look that found nothing
/// out, and after an edit. As it is the message goes out again under its own id, unless the next engine says that it has
/// it. What was written in its place is another message, which comes after it. No engine is started to look for it before
/// the user asks for that.
#[test]
fn a_message_nobody_knows_the_outcome_of_keeps_nobody_from_sending() {
    const SENT: &str = "and the plan?";
    for (name, is_there, instead) in [
        ("lost-unclear", false, None),
        ("lost-unclear-there", true, None),
        ("lost-unclear-edited", false, Some("and the plan, please?")),
        ("lost-unclear-other", true, Some("go on")),
    ] {
        let mut talk = Talk::begun(name);
        talk.world.engine.end_turn(&talk.session);
        until(&mut talk.rt, "the end of the turn", |rt| node(rt, STOP).is_none());
        {
            let mut state = talk.world.engine.state();
            (state.lose_next_answer, state.tells_nothing) = (true, true);
        }
        fill(&mut talk.rt, COMPOSER, SENT);
        press(&mut talk.rt, SEND);
        until(&mut talk.rt, "the message", |_| talk.world.engine.prompts_of(SENT) == 1);
        let asked_for = engine_asked_for(&talk.host).len();
        talk.world.engine.crash();
        if !is_there {
            let mut state = talk.world.engine.state();
            let chat = state.chats.get_mut(&talk.session).unwrap();
            chat.messages.retain(|message| message["text"] != SENT);
            chat.running = false;
        }
        until(&mut talk.rt, "that nobody knows of it", |rt| node(rt, RECONCILING).is_some());
        let page = |talk: &Talk| {
            let notice = match node(&talk.rt, RECONCILING) {
                Some(Node::Component(Component::ComposerNotice(notice))) => notice.is_busy,
                other => panic!("{name}: {other:?}"),
            };
            (value(&talk.rt, COMPOSER), notice, element(&talk.rt, SEND).is_none_or(|send| send.disabled))
        };
        let mut seen = vec![page(&talk)];
        talk.waits(60);
        refresh(&mut talk.rt);
        seen.push(page(&talk));
        let since = engine_asked_for(&talk.host).split_off(asked_for);
        assert!(since.iter().all(|reason| *reason == ActivationReason::Recovery), "{name}: {since:?}");
        press(&mut talk.rt, "conversation/reconcile");
        talk.waits(60);
        refresh(&mut talk.rt);
        seen.push(page(&talk));
        if let Some(instead) = instead {
            empty(&mut talk.rt, COMPOSER);
            fill(&mut talk.rt, COMPOSER, instead);
        }
        seen.push(page(&talk));
        let is_open = [SENT, SENT, SENT, instead.unwrap_or(SENT)].map(|text| (text.to_owned(), false, false));
        assert_eq!(seen, is_open, "{name}");

        talk.world.engine.state().tells_nothing = false;
        press(&mut talk.rt, SEND);
        // With the first attempt, and after the message the chat began with.
        let again = (instead.is_none() && !is_there).then_some(SENT);
        let sent: Vec<_> = [SENT].into_iter().chain(again).chain(instead).collect();
        until(&mut talk.rt, "what became of both", |rt| {
            let is_settled = value(rt, COMPOSER).is_empty() && node(rt, RECONCILING).is_none();
            is_settled && talk.world.engine.prompts() > sent.len()
        });
        talk.waits(60);
        refresh(&mut talk.rt);
        let prompts = talk.world.engine.state().prompts.split_off(1);
        assert_eq!(prompts.iter().map(|(_, _, text)| text.as_str()).collect::<Vec<_>>(), sent, "{name}");
        let is_one = prompts.iter().all(|(_, id, _)| *id == prompts[0].1);
        assert_eq!(is_one, instead.is_none(), "{name}: {prompts:?}");
        let is_of_both = |row: &String| row == SENT || Some(row.as_str()) == instead;
        let said: Vec<_> = rows(&talk.rt).into_iter().filter(is_of_both).collect();
        let is_said = (is_there || instead.is_none()).then_some(SENT);
        assert_eq!(said, is_said.into_iter().chain(instead).collect::<Vec<_>>(), "{name}: each once, in this order");
        talk.quits();
    }
}

/// The message waits in the queue as the engine ends, which nobody heard, and the user goes on writing in it where it came
/// back. That is another message. It goes out once an engine let go of the one it was, and not before one says so: only
/// what was sent last is carried out.
#[test]
fn a_message_that_was_edited_where_it_came_back_goes_out_after_the_one_it_was_left_the_queue() {
    const SENT: &str = "and the plan?";
    const EDITED: &str = "and the plan? please";
    let mut talk = Talk::begun("lost-edited-in-place");
    {
        let mut state = talk.world.engine.state();
        (state.lose_next_answer, state.tells_nothing) = (true, true);
    }
    fill(&mut talk.rt, COMPOSER, SENT);
    key(&mut talk.rt, Key::Enter, Mods::NONE);
    until(&mut talk.rt, "the message", |_| talk.world.engine.prompts_of(SENT) == 1);
    talk.world.engine.crash();
    until(&mut talk.rt, "that nobody knows of it", |rt| node(rt, RECONCILING).is_some());
    fill(&mut talk.rt, COMPOSER, " please");
    assert_eq!(value(&talk.rt, COMPOSER), EDITED);
    press(&mut talk.rt, SEND);
    talk.waits(60);
    let waits = |talk: &Talk| {
        let state = talk.world.engine.state();
        let texts = state.chats[&talk.session].inbox.iter().filter_map(|item| item["payload"]["text"].as_str());
        texts.map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!((waits(&talk), talk.world.engine.prompts_of(EDITED)), (vec![SENT.to_owned()], 0));

    talk.world.engine.state().tells_nothing = false;
    talk.waits(60);
    until(&mut talk.rt, "the message", |_| talk.world.engine.prompts_of(EDITED) == 1);
    talk.waits(60);
    let served = talk.world.engine.state().served.clone();
    let last = |what: &str| served.iter().rposition(|line| line.contains(what)).unwrap();
    assert!(!waits(&talk).contains(&SENT.to_owned()) && last("/inbox/") < last("/prompt"), "{served:?}");
    assert_eq!([SENT, EDITED].map(|text| talk.world.engine.prompts_of(text)), [1, 1]);
    talk.quits();
}

/// `and the plan?` waits in the queue of the engine behind the answer to the first account as another one signs in, who
/// writes something else in its place. The next engine is asked for what waits before that goes to the chat, and has it
/// no more by then: also where it says nothing for a while, and where the application is quit meanwhile. No turn begins
/// with it, and nobody has to do anything for that. The renewal of a sign-in is none of this: the message stays where it
/// is and goes out in its turn.
#[test]
fn what_waits_in_the_queue_as_the_account_changes_is_out_of_it_before_the_next_message() {
    const LEFT: &str = "and the plan?";
    for (name, next, is_silent, quits) in [
        ("lost-account", "acct_b", false, false),
        ("lost-account-silent", "acct_b", true, false),
        ("lost-account-quits", "acct_b", true, true),
    ] {
        let mut talk = Talk::begun(name);
        fill(&mut talk.rt, COMPOSER, LEFT);
        key(&mut talk.rt, Key::Enter, Mods::NONE);
        until(&mut talk.rt, "the queue", |rt| waiting(rt) == [LEFT]);
        talk.world.engine.state().tells_nothing = is_silent;
        go(&mut talk.rt, Surface::Account);
        sign_in(&talk.world, &mut talk.rt, OTHER_ACCOUNT, next);
        go(&mut talk.rt, Surface::Conversation);
        until(&mut talk.rt, "what waited", |rt| value(rt, COMPOSER) == LEFT && waiting(rt).is_empty());
        let session = talk.session.clone();
        let waits = |world: &World| {
            let state = world.engine.state();
            state.chats[&session]
                .inbox
                .iter()
                .filter_map(|item| item["payload"]["text"].as_str())
                .any(|text| text == LEFT)
        };
        let sends = |rt: &mut Runtime<WindowShell>| {
            empty(rt, COMPOSER);
            fill(rt, COMPOSER, "mine");
            press(rt, SEND);
        };
        let (world, host, mut rt) = if quits {
            assert!(waits(&talk.world), "{name}: nobody could be asked for it");
            let next_run = starts_again(talk);
            next_run.0.engine.state().tells_nothing = false;
            next_run
        } else {
            let Talk { world, host, mut rt, .. } = talk;
            if is_silent {
                sends(&mut rt);
                for _ in 0..60 {
                    world.clock.advance_millis(1_000);
                    refresh(&mut rt);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!((waits(&world), world.engine.prompts_of("mine")) == (true, 0), "{name}: {:?}", drawn(&rt));
                world.engine.state().tells_nothing = false;
            }
            (world, host, rt)
        };
        if quits {
            press(&mut rt, &chat_key(&SessionId::new(session.as_str()).unwrap()));
            until(&mut rt, "what waited", |rt| value(rt, COMPOSER) == LEFT);
        }
        if quits || !is_silent {
            sends(&mut rt);
        }
        world.clock.advance_millis(60_000);
        until(&mut rt, "the message", |_| world.engine.prompts_of("mine") == 1);
        goes_on_for(&world, &mut rt, 60);
        let served = world.engine.state().served.clone();
        let last = |what: &str| served.iter().rposition(|line| line.contains(what)).unwrap();
        assert!(!waits(&world) && last("/inbox/") < last("/prompt"), "{name}: {served:?}");
        assert_eq!([LEFT, "mine"].map(|text| world.engine.prompts_of(text)), [1, 1], "{name}");
        assert!(element(&rt, WINDOW_ERROR_KEY).is_none());
        host.shutdown(PATIENCE);
        drop((rt, host));
        world.nothing_left_this_computer();
    }

    let mut talk = Talk::begun("lost-account-renewed");
    fill(&mut talk.rt, COMPOSER, LEFT);
    key(&mut talk.rt, Key::Enter, Mods::NONE);
    until(&mut talk.rt, "the queue", |rt| waiting(rt) == [LEFT]);
    let asked = talk.world.platform.count("POST /auth/token");
    talk.world.clock.advance_millis((TOKEN_LIFE - 60_000).try_into().unwrap());
    talk.world.platform.state().clock = Some(talk.world.clock.now_utc().epoch_millis());
    until(&mut talk.rt, "the renewal", |_| talk.world.platform.count("POST /auth/token") > asked);
    goes_on_for(&talk.world, &mut talk.rt, 60);
    assert_eq!((waiting(&talk.rt), value(&talk.rt, COMPOSER)), (vec![LEFT.to_owned()], String::new()));
    let is_left = |line: &String| line.starts_with("DELETE") && line.contains("/inbox/");
    assert!(!talk.world.engine.state().served.iter().any(is_left));
    talk.quits();
}

/// `and the plan?` waits in the queue of the engine behind the answer, and the next message is being written, as the
/// sign-in is over, or as the user signs in once more while it is good. The same person is there again: what waits is
/// where it was and nothing goes out by itself. The next message has both go out, in this order and each once.
#[test]
fn what_waits_goes_out_with_the_next_message_as_the_same_person_signs_in_again() {
    const LEFT: &str = "and the plan?";
    for (name, is_over) in [("same-account", false), ("same-account-over", true)] {
        let Talk { world, host, mut rt, session } = Talk::begun(name);
        fill(&mut rt, COMPOSER, LEFT);
        key(&mut rt, Key::Enter, Mods::NONE);
        until(&mut rt, "the queue", |rt| waiting(rt) == [LEFT]);
        fill(&mut rt, COMPOSER, "mine");
        let kept = |rt: &Runtime<WindowShell>| (waiting(rt), value(rt, COMPOSER));
        let written = (vec![LEFT.to_owned()], String::from("mine"));
        if is_over {
            world.platform.state().account_errors.insert(String::from("POST /auth/token"), 401);
            world.clock.advance_millis((TOKEN_LIFE - 60_000).try_into().unwrap());
            world.platform.state().clock = Some(world.clock.now_utc().epoch_millis());
            until(&mut rt, "that the turn is cut off", |rt| node(rt, CUT_OFF).is_some());
            goes_on_for(&world, &mut rt, 60);
            assert_eq!(kept(&rt), written, "{name}: {:?}", drawn(&rt));
            world.platform.state().account_errors.clear();
        }
        go(&mut rt, Surface::Account);
        sign_in(&world, &mut rt, if is_over { "account/reauth" } else { OTHER_ACCOUNT }, "acct_a");
        go(&mut rt, Surface::Conversation);
        goes_on_for(&world, &mut rt, 60);
        assert_eq!(kept(&rt), written, "{name}: {:?}", drawn(&rt));
        assert_eq!([LEFT, "mine"].map(|text| world.engine.prompts_of(text)), [1, 0], "{name}: nothing goes by itself");

        press(&mut rt, SEND);
        until(&mut rt, "the message", |_| world.engine.prompts_of("mine") == 1);
        goes_on_for(&world, &mut rt, 60);
        // The engine is at the first of them, and goes on with the other once that has its answer.
        assert_eq!(kept(&rt), (vec![String::from("mine")], String::new()), "{name}: {:?}", drawn(&rt));
        world.engine.end_turn(&session);
        {
            let mut engine = world.engine.state();
            let next = engine.goes_next(&session);
            assert_eq!(next.iter().map(|item| &item["payload"]["text"]).collect::<Vec<_>>(), ["mine"], "{name}");
            engine.deliver(&session, &next[0]);
        }
        until(&mut rt, "that nothing waits", |rt| waiting(rt).is_empty());
        assert_eq!(kept(&rt), (Vec::new(), String::new()), "{name}: {:?}", drawn(&rt));
        let said = |row: &String| [ASKED, LEFT, "mine"].contains(&row.as_str());
        assert_eq!(rows(&rt).into_iter().filter(said).collect::<Vec<_>>(), [ASKED, LEFT, "mine"], "{name}");
        assert_eq!([LEFT, "mine"].map(|text| world.engine.prompts_of(text)), [1, 1], "{name}: each once");
        assert_eq!(world.engine.state().chats.keys().collect::<Vec<_>>(), [&session], "{name}");
        assert!(element(&rt, WINDOW_ERROR_KEY).is_none());
        host.shutdown(PATIENCE);
        drop((rt, host));
        world.nothing_left_this_computer();
    }
}

/// `and the plan?` waits in the queue of the engine as the application ends. In the next run it waits there still, for the
/// account that sent it. The sign-in of an account and the messages are two files, and the application can end between
/// the writes of them: where another account is signed in by then, or nobody, the message is back in the input, and out
/// of the queue before anything else goes to the chat, as if the application had gone on.
#[test]
fn what_waited_as_the_application_ended_goes_on_for_the_account_that_sent_it_alone() {
    const LEFT: &str = "and the plan?";
    for (name, next) in [("kept-own", None), ("kept-other", Some("acct_b"))] {
        let mut talk = Talk::begun(name);
        fill(&mut talk.rt, COMPOSER, LEFT);
        key(&mut talk.rt, Key::Enter, Mods::NONE);
        until(&mut talk.rt, "the queue", |rt| {
            waiting(rt) == [LEFT]
                && talk.world.engine.prompts_of(LEFT) == 1
                && host_of(rt).pending_background_jobs() == 0
        });
        let folder = talk.world.root.layout().root.as_path().join(codepuppy_storage::relative_path(LayoutKey::State));
        let kept = || {
            let files = std::fs::read_dir(&folder).unwrap().map(|file| file.unwrap().path());
            let kept = files.filter(|file| file.file_name().unwrap().to_str().unwrap().starts_with("drafts"));
            kept.map(|file| (std::fs::read(&file).unwrap(), file)).collect::<Vec<_>>()
        };
        let before = kept();
        assert!(!before.is_empty());
        if let Some(next) = next {
            // Nobody can be asked for the message any more.
            talk.world.engine.state().tells_nothing = true;
            go(&mut talk.rt, Surface::Account);
            sign_in(&talk.world, &mut talk.rt, OTHER_ACCOUNT, next);
        }
        let Talk { world, host, rt, session } = talk;
        host.shutdown(PATIENCE);
        drop((rt, host));
        if next.is_some() {
            kept().into_iter().for_each(|(_, file)| std::fs::remove_file(file).unwrap());
            before.into_iter().for_each(|(said, file)| std::fs::write(file, said).unwrap());
        }
        world.engine.state().tells_nothing = false;
        let is_there = |world: &World| world.engine.state().chats[&session].inbox.len();
        assert_eq!(is_there(&world), 1, "{name}");
        let served = world.engine.state().served.len();

        let host = world.start();
        let mut rt = window(&host);
        until(&mut rt, "the chat", |rt| element(rt, &chat_key(&SessionId::new(session.as_str()).unwrap())).is_some());
        press(&mut rt, &chat_key(&SessionId::new(session.as_str()).unwrap()));
        goes_on_for(&world, &mut rt, 60);
        let page = (waiting(&rt), value(&rt, COMPOSER));
        let expected = if next.is_some() { (vec![], LEFT.to_owned()) } else { (vec![LEFT.to_owned()], String::new()) };
        assert_eq!((page, is_there(&world)), (expected, usize::from(next.is_none())), "{name}");
        empty(&mut rt, COMPOSER);
        fill(&mut rt, COMPOSER, "mine");
        press(&mut rt, SEND);
        until(&mut rt, "the message", |_| world.engine.prompts_of("mine") == 1);
        goes_on_for(&world, &mut rt, 60);
        let served = world.engine.state().served.split_off(served);
        let last = |what: &str| served.iter().rposition(|line| line.contains(what));
        assert_eq!(last("DELETE").is_some(), next.is_some(), "{name}: {served:?}");
        assert!(last("DELETE") < last("/prompt"), "{name}: {served:?}");
        assert_eq!([LEFT, "mine"].map(|text| world.engine.prompts_of(text)), [1, 1], "{name}");
        assert!(element(&rt, WINDOW_ERROR_KEY).is_none());
        host.shutdown(PATIENCE);
        drop((rt, host));
        world.nothing_left_this_computer();
    }
}

/// `and the plan?` waits in the queue of the engine as the application ends, and in the next run nobody can read who is
/// signed in. That is not nobody: the message waits there still, no engine is asked for it, and the page says why and
/// has the way to sign in. As soon as the sign-in can be read it goes on by itself. Where the key store kept it to
/// itself the user signs in: the message goes on for its own account, and for another one it is back in the input.
#[test]
fn what_waited_as_the_application_ended_waits_on_while_nobody_can_read_who_is_signed_in() {
    const LEFT: &str = "and the plan?";
    for (name, next) in [("unread-late", None), ("unread-own", Some("acct_a")), ("unread-other", Some("acct_b"))] {
        let mut talk = Talk::begun(name);
        fill(&mut talk.rt, COMPOSER, LEFT);
        key(&mut talk.rt, Key::Enter, Mods::NONE);
        until(&mut talk.rt, "the queue", |rt| {
            waiting(rt) == [LEFT]
                && talk.world.engine.prompts_of(LEFT) == 1
                && host_of(rt).pending_background_jobs() == 0
        });
        let Talk { world, host, rt, session } = talk;
        host.shutdown(PATIENCE);
        drop((rt, host));
        let served = world.engine.state().served.len();
        let stored = world.root.compose().layout.path(LayoutKey::Auth).to_path_buf();
        let aside = stored.with_extension("aside");
        match next {
            // Something else stands in its place for a while.
            None => {
                std::fs::rename(&stored, &aside).unwrap();
                std::fs::create_dir(&stored).unwrap();
            }
            Some(_) => world.keys.locked.store(true, Ordering::SeqCst),
        }

        let host = world.start();
        let mut rt = window(&host);
        host.open_chat_session(id_of(&rt), Some(SessionId::new(session.as_str()).unwrap())).unwrap();
        goes_on_for(&world, &mut rt, 60);
        // In the chat until an engine says that it has it, and then above the input.
        let page = |rt: &Runtime<WindowShell>| (shows(rt, LEFT) || waiting(rt) == [LEFT], value(rt, COMPOSER));
        let is_told = |rt: &Runtime<WindowShell>| says(rt, HELD) == Some(Message::ModelsPurseUnread.key());
        assert_eq!(page(&rt), (true, String::new()), "{name}: {:?}", drawn(&rt));
        assert!(is_told(&rt) && element(&rt, HELD_SIGN_IN).is_some(), "{name}: {:?}", drawn(&rt));
        let is_there = |world: &World| world.engine.state().chats[&session].inbox.len();
        assert_eq!(is_there(&world), 1, "{name}");

        match next {
            None => {
                std::fs::remove_dir(&stored).unwrap();
                std::fs::rename(&aside, &stored).unwrap();
            }
            Some(next) => {
                world.keys.locked.store(false, Ordering::SeqCst);
                sign_in(&world, &mut rt, HELD_SIGN_IN, next);
            }
        }
        goes_on_for(&world, &mut rt, 60);
        let is_theirs = next != Some("acct_b");
        let expected = if is_theirs { (vec![LEFT.to_owned()], String::new()) } else { (vec![], LEFT.to_owned()) };
        assert_eq!((waiting(&rt), value(&rt, COMPOSER)), expected, "{name}: {:?}", drawn(&rt));
        assert!(!is_told(&rt) && element(&rt, HELD_SIGN_IN).is_none(), "{name}: {:?}", drawn(&rt));
        assert_eq!((is_there(&world), world.engine.prompts_of(LEFT)), (usize::from(is_theirs), 1), "{name}");
        let served = world.engine.state().served.split_off(served);
        assert_eq!(served.iter().any(|line| line.contains("DELETE")), !is_theirs, "{name}: {served:?}");
        host.shutdown(PATIENCE);
        drop((rt, host));
        world.nothing_left_this_computer();
    }
}

// ── engines that are processes of their own ───────────────────────────────────────────────────

/// The engine of an installation, played by the server `managed.rs` is tested with. What a case changes about it writes
/// `engine` and `child`, the ids of what it started, into a `.json` of `records`.
struct Program {
    _ends: CleanProcesses,
    records: PathBuf,
    app: TempRoot,
}

impl Program {
    fn new(name: &str) -> Self {
        let app = TempRoot::new(name, BuildChannel::Dev);
        std::fs::create_dir_all(app.path.join("home")).unwrap();
        std::fs::create_dir_all(app.path.join("records")).unwrap();
        let records = std::fs::canonicalize(app.path.join("records")).unwrap();
        Self { _ends: CleanProcesses(records.clone()), records, app }
    }

    fn source() -> String {
        let fixture = "../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs";
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture)).unwrap()
    }

    /// The application on `world`, whose engines run `source`.
    fn runs(&self, world: &World, source: &str, limits: ManagedLimits) -> (Arc<ManagedEngineActivator>, DesktopHost) {
        let entry = self.app.path.join("engine.mjs");
        std::fs::write(&entry, source).unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let node = std::env::split_paths(&path).map(|dir| dir.join("node")).find(|file| file.is_file()).unwrap();
        let install = EngineInstall {
            runtime: ManagedNodeRuntime::Node(node),
            fence_addon: entry.clone(),
            office_manifest: entry.with_file_name("office-tools.json"),
            ext_plugin: None,
            entry,
        };
        let home = Some(self.app.path.join("home"));
        let config = ManagedEngineConfig { install, home, limits, memory_inject_disabled: false };
        let (roots, instance) = (EngineStorageRoots::IsolatedUnderDataRoot, world.root.claim());
        let activator = ManagedEngineActivator::new(&world.root.layout(), &roots, config, instance.ownership());
        let activator = Arc::new(activator.unwrap());
        let host = world.compose_on(activator.clone(), instance).desktop_host(world.config(Some(world.directory())));
        (activator, host)
    }
}

/// The processes a [`Program`] wrote down end with their test.
struct CleanProcesses(PathBuf);
impl Drop for CleanProcesses {
    fn drop(&mut self) {
        let Ok(entries) = std::fs::read_dir(&self.0) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let Ok(value) = serde_json::from_slice::<Value>(&bytes) else { continue };
            for field in ["engine", "child"] {
                if let Some(pid) = value[field].as_u64() {
                    #[cfg(unix)]
                    {
                        let _ = Command::new("/bin/kill").args(["-KILL", "--", &format!("-{pid}")]).output();
                        let _ = Command::new("/bin/kill").args(["-KILL", "--", &pid.to_string()]).output();
                    }
                    #[cfg(windows)]
                    {
                        let _ = Command::new("taskkill").args(["/F", "/T", "/PID", &pid.to_string()]).output();
                    }
                }
            }
        }
    }
}

fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let output = Command::new("/bin/ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().unwrap();
        let state = String::from_utf8_lossy(&output.stdout);
        output.status.success() && !state.trim().is_empty() && !state.trim().starts_with('Z')
    }
    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        let output = Command::new("tasklist").args(["/FI", &filter, "/NH"]).output().unwrap();
        String::from_utf8_lossy(&output.stdout).contains(&pid.to_string())
    }
}

fn kill_signal(pid: u32) {
    #[cfg(unix)]
    assert!(Command::new("/bin/kill").args(["-KILL", &pid.to_string()]).status().unwrap().success());
    #[cfg(windows)]
    assert!(Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).status().unwrap().success());
}

/// An engine is killed in the middle of a turn, and what it started does not end when it is asked to, so it takes a while
/// until all of it is gone. The page says at once that the turn is over. What the user sends from then on goes out with
/// the next engine, once, and without a second press.
#[cfg(unix)]
#[test]
fn a_message_sent_while_a_killed_engine_is_still_put_away_goes_out_with_the_next() {
    const STAYS: &str = "process.on('SIGTERM', () => {}); setInterval(() => {}, 600000); console.log('stays')";
    let world = World::new("lost-put-away");
    std::fs::create_dir_all(&world.root.path).unwrap();
    let program = Program::new("lost-put-away-app");
    let [chats, sent, runs] = ["chats", "sent", "runs.json"].map(|name| program.records.join(name));
    let source = Program::source()
        .replacen(
            "const sessions = new Map()",
            &format!(
                "import {{ appendFileSync, existsSync, readFileSync, writeFileSync }} from 'node:fs'\n\
                 const sessions = new Map(existsSync({chats:?}) ? JSON.parse(readFileSync({chats:?}, 'utf8')) : [])\n\
                 const keep = () => writeFileSync({chats:?}, JSON.stringify([...sessions]))"
            ),
            1,
        )
        .replacen(
            "  const answer = `msg_answer_${session.messages.length}`",
            &format!(
                "  appendFileSync({sent:?}, `${{item.payload.text}}\\n`)\n\
                 keep()\n\
                 if (item.payload.text === {ASKED:?}) return publish('session.execution.started', {{ sessionID: session.id }}, session)\n\
                 const answer = `msg_answer_${{session.messages.length}}`"
            ),
            1,
        )
        .replacen("data([{ id: \"deepseek-chat\"", "data([{ id: 'deepseek-v4-flash', providerID: 'codepuppy' }, { id: \"deepseek-chat\"", 1)
        .replacen(
            "spawn(process.execPath, [\"--eval\", \"setTimeout(() => {}, 600000)\"], { stdio: \"ignore\" })",
            &format!(
                "const child = spawn(process.execPath, ['--eval', {STAYS:?}], {{ stdio: ['ignore', 'pipe', 'ignore'] }})\n\
                 child.stdout.once('data', () => writeFileSync({runs:?}, JSON.stringify({{ engine: process.pid, child: child.pid }})))"
            ),
            1,
        );
    let (activator, host) = program.runs(&world, &source, ManagedLimits::DEFAULT);
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    fill(&mut rt, COMPOSER, ASKED);
    press(&mut rt, SEND);
    let process = || activator.process(EnginePurpose::Interactive);
    let ids = || -> Option<Value> { serde_json::from_slice(&std::fs::read(&runs).ok()?).ok() };
    let is_up = || process().zip(ids()).is_some_and(|(engine, ids)| ids["engine"] == engine.pid());
    until(&mut rt, "the turn", |rt| node(rt, STOP).is_some() && is_up());

    let (gone, ids) = (process().unwrap().pid(), ids().unwrap());
    fill(&mut rt, COMPOSER, "go on");
    kill_signal(gone);
    until(&mut rt, "that the turn is over", |rt| element(rt, SEND).is_some());
    assert!(pid_alive(ids["child"].as_u64().unwrap() as u32), "the engine is still put away");
    press(&mut rt, SEND);
    let sent = || std::fs::read_to_string(&sent).unwrap().lines().filter(|line| *line == "go on").count();
    until(&mut rt, "what becomes of it", |rt| node(rt, REJECTED).is_some() || node(rt, HELD).is_some() || sent() > 0);
    refresh(&mut rt);
    assert_eq!((sent(), node(&rt, REJECTED), value(&rt, COMPOSER)), (1, None, String::new()));
    until(&mut rt, "the end of its turn", |rt| node(rt, STOP).is_none() && shows(rt, "go on"));
    assert_eq!((sent(), process().is_some_and(|engine| engine.pid() != gone)), (1, true));

    let report = host.shutdown(PATIENCE);
    drop((rt, host));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
    world.nothing_left_this_computer();
}

/// Every brought-back engine dies during its start (by a signal, by an error, by a lost pipe, both
/// before `ready` and during initial registration), with the clock set by hand: each such end counts
/// once, the pauses are those of `PAUSES` (`[1, 2, 4, 8, 16]` s), after the last one nothing starts
/// by itself and the page offers the way by hand, and no engine or child process is left behind.
#[test]
fn every_engine_that_ends_during_its_start_counts_once_and_leaves_no_process_behind() {
    let world = World::new("dies-starting");
    std::fs::create_dir_all(&world.root.path).unwrap();
    let program = Program::new("dies-starting-app");
    let records = &program.records;
    let sessions_file = records.join("sessions.json");
    let modes_file = records.join("fail-modes.json");
    let header = format!(
        "import {{ existsSync, readFileSync, renameSync, writeFileSync }} from 'node:fs'\n\
         const RECORDS_DIR = {records:?}\n\
         const SESSIONS_FILE = {sessions_file:?}\n\
         const MODES_FILE = {modes_file:?}\n\
         let startedGen = 0\n\
         let failMode = null\n\
         function loadSessions() {{\n\
           if (!existsSync(SESSIONS_FILE)) return\n\
           for (const [k, v] of JSON.parse(readFileSync(SESSIONS_FILE, 'utf8'))) sessions.set(k, v)\n\
         }}\n\
         function saveSessions() {{\n\
           const tmp = SESSIONS_FILE + '.tmp.' + process.pid\n\
           writeFileSync(tmp, JSON.stringify([...sessions.entries()]))\n\
           renameSync(tmp, SESSIONS_FILE)\n\
         }}\n\
         function popFailMode() {{\n\
           if (!existsSync(MODES_FILE)) return null\n\
           const list = JSON.parse(readFileSync(MODES_FILE, 'utf8'))\n\
           const next = list.shift() ?? null\n\
           const tmp = MODES_FILE + '.tmp.' + process.pid\n\
           writeFileSync(tmp, JSON.stringify(list))\n\
           renameSync(tmp, MODES_FILE)\n\
           return next\n\
         }}\n"
    );
    let patched = Program::source()
        .replacen(
            "const sessions = new Map()",
            &format!("const sessions = new Map()\n{header}\nloadSessions()"),
            1,
        )
        .replacen(
            "sessions.set(session.id, session)",
            "sessions.set(session.id, session); saveSessions()",
            1,
        )
        .replacen(
            "publish(\"session.execution.succeeded\", { sessionID: session.id }, session)",
            "saveSessions()\n\
             publish(\"session.step.started\", { sessionID: session.id, assistantMessageID: answer, ordinal: 0 }, session)\n\
             publish(\"session.text.delta\", { sessionID: session.id, assistantMessageID: answer, ordinal: 0, delta: \"done\" }, session)\n\
             publish(\"session.text.ended\", { sessionID: session.id, assistantMessageID: answer, ordinal: 0, text: \"done\" }, session)\n\
             publish(\"session.execution.succeeded\", { sessionID: session.id }, session)",
            1,
        )
        .replacen(
            "if (area === \"model\" && !id) return data([{ id: \"deepseek-chat\", providerID: \"deepseek-byok\" }])",
            "if (area === \"model\" && !id) {\n\
               if (failMode === 'signal-late') { process.kill(process.pid, 'SIGKILL'); return }\n\
               if (failMode === 'pipe-late') { for (const s of streams) s.destroy(); server.close(); port?.close?.(); process.exit(1); return }\n\
               return data([\n\
                 { id: 'deepseek-v4-flash', providerID: 'codepuppy' },\n\
                 { id: 'deepseek-chat', providerID: 'deepseek-byok' },\n\
               ])\n\
             }",
            1,
        )
        .replacen(
            "spawn(process.execPath, [\"--eval\", \"setTimeout(() => {}, 600000)\"], { stdio: \"ignore\" })",
            "startedGen = Number(message.bootstrap?.sidecarGeneration ?? 0)\n\
             failMode = popFailMode()\n\
             const detached = spawn(process.execPath, ['--eval', 'setInterval(() => {}, 600000)'], { detached: true, stdio: 'ignore' })\n\
             detached.unref()\n\
             const rec = `${RECORDS_DIR}/gen-${startedGen}.json`\n\
             writeFileSync(rec + '.tmp', JSON.stringify({ engine: process.pid, child: detached.pid, mode: failMode }))\n\
             renameSync(rec + '.tmp', rec)\n\
             if (failMode === 'signal-early') { process.kill(process.pid, 'SIGKILL'); return }\n\
             if (failMode === 'error') { port.postMessage({ type: 'error', error: { message: 'startup failed' } }); setImmediate(() => process.exit(1)); return }\n\
             if (failMode === 'pipe-early') { port.close?.(); setImmediate(() => process.exit(0)); return }",
            1,
        );

    let limits = ManagedLimits { drain: Duration::from_millis(300), ..ManagedLimits::DEFAULT };
    let (activator, host) = program.runs(&world, &patched, limits);
    let mut rt = window(&host);

    let read_gen = |gen_num: u64| -> Option<(u32, u32)> {
        let bytes = std::fs::read(records.join(format!("gen-{gen_num}.json"))).ok()?;
        let value: Value = serde_json::from_slice(&bytes).ok()?;
        Some((value["engine"].as_u64()? as u32, value["child"].as_u64()? as u32))
    };
    let started_gens = || -> Vec<u64> {
        let mut gens: Vec<u64> = (1..=16).filter(|&g| read_gen(g).is_some()).collect();
        gens.sort_unstable();
        gens
    };
    let wait_done = |what: &str, pred: &dyn Fn() -> bool| {
        let deadline = Instant::now() + PATIENCE;
        while !pred() {
            assert!(Instant::now() < deadline, "{what} timed out (started_gens={:?})", started_gens());
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    ready_to_chat(&world, &mut rt, "acct_a");
    fill(&mut rt, COMPOSER, "hello");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the first answer", |rt| shows(rt, "done"));
    let base_gen = *started_gens().last().expect("running engine generation");
    let (eng1, child1) = read_gen(base_gen).unwrap();
    assert!(pid_alive(eng1) && pid_alive(child1));

    // Arm the 5 startup-death modes (signal, error, lost pipe, both before ready and during registration).
    std::fs::write(
        &modes_file,
        serde_json::to_vec(&json!(["signal-early", "error", "pipe-early", "signal-late", "pipe-late"])).unwrap(),
    )
    .unwrap();

    // Crash the running engine; wait until its process tree is gone and let the host notice the loss.
    kill_signal(eng1);
    wait_done("running engine tree gone", &|| {
        !pid_alive(eng1) && !pid_alive(child1) && activator.process(EnginePurpose::Interactive).is_none()
    });
    refresh(&mut rt);

    // Next 5 brought-back engines each end during their start across PAUSES = [1, 2, 4, 8, 16] s.
    for (offset, pause_secs) in [(1_u64, 1_u32), (2, 2), (3, 4), (4, 8), (5, 16)] {
        let expected_gen = base_gen + offset;
        world.clock.advance_millis(pause_secs * 1_000 - 1);
        refresh(&mut rt);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(
            *started_gens().last().unwrap(),
            expected_gen - 1,
            "gen {expected_gen} started before its {pause_secs}s pause elapsed"
        );

        world.clock.advance_millis(1);
        refresh(&mut rt);
        wait_done(&format!("gen {expected_gen} spawn"), &|| read_gen(expected_gen).is_some());
        let (eng_pid, child_pid) = read_gen(expected_gen).unwrap();
        wait_done(&format!("gen {expected_gen} startup failure settled and process tree gone"), &|| {
            !pid_alive(eng_pid)
                && !pid_alive(child_pid)
                && activator.process(EnginePurpose::Interactive).is_none()
                && host.resource_states(ResourceKind::Engine) != vec![RuntimeState::Starting]
        });
    }

    // After the 5th failed recovery start (6 ends in a row), no further clock advance is needed to give up.
    until(&mut rt, "out of reach with manual retry button", |rt| {
        node(rt, OUT_OF_REACH).is_some() && element(rt, READ_AGAIN).is_some()
    });
    assert_eq!(*started_gens().last().unwrap(), base_gen + 5, "every startup death must count once");
    assert_eq!(brought_back(&host), 5);

    for _ in 0..5 {
        world.clock.advance_millis(3_600_000);
        refresh(&mut rt);
    }
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(*started_gens().last().unwrap(), base_gen + 5, "nothing starts by itself after giving up");
    assert!(activator.process(EnginePurpose::Interactive).is_none());
    for g in started_gens() {
        let (eng_pid, child_pid) = read_gen(g).unwrap();
        assert!(!pid_alive(eng_pid) && !pid_alive(child_pid), "gen {g} leaked process ({eng_pid}, {child_pid})");
    }

    // Pressing the manual retry control brings the next generation back and restores the chat.
    let recovered_gen = base_gen + 6;
    press(&mut rt, READ_AGAIN);
    until(&mut rt, "the chat recovers by hand", |rt| node(rt, OUT_OF_REACH).is_none() && shows(rt, "done"));
    assert_eq!(*started_gens().last().unwrap(), recovered_gen);
    let (eng_rec, child_rec) = read_gen(recovered_gen).unwrap();

    let report = host.shutdown(PATIENCE);
    drop((rt, host));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
    assert!(!pid_alive(eng_rec) && !pid_alive(child_rec), "shutdown left recovered engine or its child behind");
    world.nothing_left_this_computer();
}

/// When stopping a broken engine leaves something unconfirmed behind (quarantine), every recovery
/// request is refused without starting a new engine: each refused attempt still counts once in
/// `Life`, follows `PAUSES`, stops asking after the fifth refusal, and offers manual recovery.
#[test]
fn a_quarantined_engine_whose_stop_leaves_something_behind_counts_each_refusal_once_and_stops_retrying() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use codepuppy_contracts::entities::ServerOwner;
    use codepuppy_desktop::EngineActivatorPort;
    use codepuppy_desktop::composition::egress::EngineEgress;
    use codepuppy_desktop::composition::engine::{
        Aspect, EngineInstanceId, EngineLossWatcher, EngineRuntimePorts, EngineStart,
    };
    use codepuppy_desktop::runtime::{StartFailure, StopReport};
    use codepuppy_ui::DiagnosticLabel;

    struct UnconfirmedStopActivator {
        inner: Arc<Engine>,
        leaves_behind: AtomicBool,
        deactivations: AtomicUsize,
    }

    impl EngineActivatorPort for UnconfirmedStopActivator {
        fn engine_owner(&self) -> ServerOwner {
            self.inner.engine_owner()
        }

        fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
            self.inner.is_behind(instance, aspect)
        }

        fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
            self.inner.activate_engine(start)
        }

        fn deactivate_engine(&self, instance: EngineInstanceId, within_ms: u32) -> StopReport {
            self.deactivations.fetch_add(1, Ordering::SeqCst);
            if self.leaves_behind.load(Ordering::SeqCst) {
                self.inner.disconnect_engine(instance);
                StopReport::Unconfirmed
            } else {
                self.inner.deactivate_engine(instance, within_ms)
            }
        }

        fn disconnect_engine(&self, instance: EngineInstanceId) {
            self.inner.disconnect_engine(instance);
        }

        fn signs_of_life(&self, instance: EngineInstanceId) -> Option<u64> {
            self.inner.signs_of_life(instance)
        }

        fn end_hung(&self, instance: EngineInstanceId) {
            self.inner.end_hung(instance);
        }

        fn watch_losses(&self, watcher: Arc<dyn EngineLossWatcher>) {
            self.inner.watch_losses(watcher);
        }

        fn leave_through(&self, egress: Arc<EngineEgress>) {
            self.inner.leave_through(egress);
        }
    }

    let world = World::new("quarantined-stop");
    let activator = Arc::new(UnconfirmedStopActivator {
        inner: world.engine.clone(),
        leaves_behind: AtomicBool::new(false),
        deactivations: AtomicUsize::new(0),
    });
    let host = world.compose_with(activator.clone()).desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host);
    ready_to_chat(&world, &mut rt, "acct_a");
    let session = send(&world, &mut rt, ASKED);
    world.engine.begin_to_say(&session, BEGUN);
    until(&mut rt, "the begin of the answer", |rt| shows(rt, BEGUN));

    let quarantined = DiagnosticLabel::sanitize("stop-unconfirmed");
    let engine_requests = |host: &DesktopHost| {
        host.runtime_diagnostics().spans().into_iter().filter(|span| span.kind == ResourceKind::Engine).count()
    };
    let quarantined_requests = |host: &DesktopHost| {
        host.runtime_diagnostics()
            .spans()
            .into_iter()
            .filter(|span| span.kind == ResourceKind::Engine && span.error_code.as_ref() == Some(&quarantined))
            .count()
    };

    let requests_before = engine_requests(&host);
    let starts_before = world.engine.start_count();
    let stops_before = activator.deactivations.load(Ordering::SeqCst);
    activator.leaves_behind.store(true, Ordering::SeqCst);

    // Crash the running engine; its fault drain reports `StopReport::Unconfirmed` and quarantines the slot.
    world.engine.crash();
    refresh(&mut rt);
    let wait_done = |what: &str, pred: &dyn Fn() -> bool| {
        let deadline = Instant::now() + PATIENCE;
        while !pred() {
            assert!(Instant::now() < deadline, "{what} timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    refresh(&mut rt);
    wait_done("initial fault drain settled as quarantined", &|| {
        activator.deactivations.load(Ordering::SeqCst) == stops_before + 1
    });
    assert_eq!(quarantined_requests(&host), 0);

    // Five refused recovery attempts across PAUSES = [1, 2, 4, 8, 16] s, without any new engine start.
    for (attempt, pause_secs) in [(1_usize, 1_u32), (2, 2), (3, 4), (4, 8), (5, 16)] {
        world.clock.advance_millis(pause_secs * 1_000 - 1);
        refresh(&mut rt);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            quarantined_requests(&host),
            attempt - 1,
            "attempt {attempt} fired before its {pause_secs}s pause elapsed"
        );

        world.clock.advance_millis(1);
        refresh(&mut rt);
        wait_done(&format!("quarantined attempt {attempt}"), &|| quarantined_requests(&host) >= attempt);
        refresh(&mut rt);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(quarantined_requests(&host), attempt, "attempt {attempt} must be requested once");
        assert_eq!(world.engine.start_count(), starts_before, "quarantined slot must not start an engine");
    }

    until(&mut rt, "out of reach with manual retry button", |rt| {
        node(rt, OUT_OF_REACH).is_some() && element(rt, READ_AGAIN).is_some()
    });
    for _ in 0..50 {
        world.clock.advance_millis(60_000);
        refresh(&mut rt);
    }
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(quarantined_requests(&host), 5, "no further recovery requests after giving up");
    assert_eq!(engine_requests(&host) - requests_before, 5, "total recovery requests made");

    // Once the leftover clears, pressing the manual retry button drains cleanly, starts a new engine, and recovers.
    activator.leaves_behind.store(false, Ordering::SeqCst);
    press(&mut rt, READ_AGAIN);
    until(&mut rt, "cut-off turn named after manual retry", |rt| {
        node(rt, OUT_OF_REACH).is_none() && node(rt, CUT_OFF).is_some()
    });
    assert_eq!(world.engine.start_count(), starts_before + 1);
    host.shutdown(PATIENCE);
    world.nothing_left_this_computer();
}

/// Regression for p14a `packaged_recovery`: an idle engine killed the moment `process.connection()`
/// becomes visible (or crashing while opening `/api/event`) must neither expose `connection()`
/// before `RuntimeState::Ready` (which dropped the loss as `NotStarted` with `is_missed = false`)
/// nor hang `bring_up` for the full `limits.start` inside `wait_connected`.
#[test]
fn an_idle_engine_killed_once_its_connection_appears_or_dying_on_events_recovers_without_hanging() {
    let world = World::new("idle-bring-up-loss");
    std::fs::create_dir_all(&world.root.path).unwrap();
    let program = Program::new("idle-bring-up-loss-app");
    let records = &program.records;
    let modes_file = records.join("fail-modes.json");
    let header = format!(
        "import {{ existsSync, readFileSync, renameSync, writeFileSync }} from 'node:fs'\n\
         const RECORDS_DIR = {records:?}\n\
         const MODES_FILE = {modes_file:?}\n\
         let startedGen = 0\n\
         let failMode = null\n\
         function popFailMode() {{\n\
           if (!existsSync(MODES_FILE)) return null\n\
           const list = JSON.parse(readFileSync(MODES_FILE, 'utf8'))\n\
           const next = list.shift() ?? null\n\
           const tmp = MODES_FILE + '.tmp.' + process.pid\n\
           writeFileSync(tmp, JSON.stringify(list))\n\
           renameSync(tmp, MODES_FILE)\n\
           return next\n\
         }}\n"
    );
    let patched = Program::source()
        .replacen("const sessions = new Map()", &format!("const sessions = new Map()\n{header}"), 1)
        .replacen(
            "if (path[1] === \"event\") {",
            "if (path[1] === \"info\" && failMode === 'slow-bring-up') await new Promise((done) => setTimeout(done, 600))\n\
             if (path[1] === \"event\") {\n\
               if (failMode === 'kill-on-event') { process.kill(process.pid, 'SIGKILL'); return }\n\
               if (failMode === 'slow-bring-up') await new Promise((done) => setTimeout(done, 600))",
            1,
        )
        .replacen(
            "if (area === \"model\" && !id) return data([{ id: \"deepseek-chat\", providerID: \"deepseek-byok\" }])",
            "if (area === \"model\" && !id) return data([\n\
               { id: 'deepseek-v4-flash', providerID: 'codepuppy' },\n\
               { id: 'deepseek-chat', providerID: 'deepseek-byok' },\n\
             ])",
            1,
        )
        .replacen(
            "spawn(process.execPath, [\"--eval\", \"setTimeout(() => {}, 600000)\"], { stdio: \"ignore\" })",
            "startedGen = Number(message.bootstrap?.sidecarGeneration ?? 0)\n\
             failMode = message.bootstrap?.policy?.account ? popFailMode() : null\n\
             const detached = spawn(process.execPath, ['--eval', 'setInterval(() => {}, 600000)'], { detached: true, stdio: 'ignore' })\n\
             detached.unref()\n\
             const rec = `${RECORDS_DIR}/gen-${startedGen}.json`\n\
             writeFileSync(rec + '.tmp', JSON.stringify({ engine: process.pid, child: detached.pid, mode: failMode, account: message.bootstrap?.policy?.account ?? null }))\n\
             renameSync(rec + '.tmp', rec)",
            1,
        );

    let limits = ManagedLimits { start: Duration::from_secs(3), drain: Duration::from_millis(300) };
    let (activator, host) = program.runs(&world, &patched, limits);
    let mut rt = opened(host.open_window(Surface::Account).headless(VIEWPORT, Env::new(false, 2.0)));

    let connected_pid = || {
        let process = activator.process(EnginePurpose::Interactive)?;
        process.connection().map(|_| process.pid())
    };
    let read_gen = |gen_num: u64| -> Option<(u32, u32, Option<String>)> {
        let bytes = std::fs::read(records.join(format!("gen-{gen_num}.json"))).ok()?;
        let value: Value = serde_json::from_slice(&bytes).ok()?;
        Some((
            value["engine"].as_u64()? as u32,
            value["child"].as_u64()? as u32,
            value["account"].as_str().map(str::to_owned),
        ))
    };
    let started_gens = || -> Vec<u64> { (1..=16).filter(|&g| read_gen(g).is_some()).collect() };

    // Start the signed-in engine without any turn (`is_missed == false`, nothing runs), and kill
    // it from an observer the exact moment `process.connection()` (`Chat::pid()`) becomes `Some`.
    std::fs::write(&modes_file, serde_json::to_vec(&json!(["slow-bring-up"])).unwrap()).unwrap();
    let killed_rx = {
        let (tx, rx) = std::sync::mpsc::channel();
        let activator = Arc::clone(&activator);
        let records = records.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + PATIENCE;
            while Instant::now() < deadline {
                if let Some(pid) = activator
                    .process(EnginePurpose::Interactive)
                    .and_then(|process| process.connection().map(|_| process.pid()))
                {
                    let signed_in = (1..=16_u64).any(|g| {
                        std::fs::read(records.join(format!("gen-{g}.json")))
                            .ok()
                            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                            .is_some_and(|v| v["engine"].as_u64() == Some(u64::from(pid)) && v["account"].is_string())
                    });
                    if signed_in {
                        kill_signal(pid);
                        let _ = tx.send(pid);
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        rx
    };
    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    go(&mut rt, Surface::Conversation);
    let gone = loop {
        if let Ok(pid) = killed_rx.try_recv() {
            break pid;
        }
        refresh(&mut rt);
        std::thread::sleep(Duration::from_millis(10));
    };

    let deadline = Instant::now() + PATIENCE;
    while activator.process(EnginePurpose::Interactive).is_some() {
        assert!(Instant::now() < deadline, "killed idle engine never cleared");
        refresh(&mut rt);
        std::thread::sleep(Duration::from_millis(10));
    }

    // Advance the 1s recovery pause: the next engine must come back by itself even though no turn ran.
    world.clock.advance_millis(1_000);
    let recover_deadline = Instant::now() + Duration::from_millis(2_500);
    let mut next_pid = None;
    while Instant::now() < recover_deadline {
        refresh(&mut rt);
        if let Some(pid) = connected_pid().filter(|&pid| pid != gone) {
            next_pid = Some(pid);
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(
        (next_pid.is_some(), brought_back(&host)),
        (true, 1),
        "idle engine killed once connection() appeared did not recover: next_pid={next_pid:?}, started_gens={:?}",
        started_gens()
    );

    // Also prove an engine dying by itself on `/api/event` during recovery settles promptly without
    // waiting out `limits.start`, counts once, and recovers on the next pause (4s after losses 2 and 3).
    let second_pid = next_pid.unwrap();
    std::fs::write(&modes_file, serde_json::to_vec(&json!(["kill-on-event"])).unwrap()).unwrap();
    kill_signal(second_pid);
    until(&mut rt, "second engine cleared", |_| activator.process(EnginePurpose::Interactive).is_none());

    let before_event_death = started_gens().len();
    let event_attempt_at = Instant::now();
    world.clock.advance_millis(2_000);
    let deadline = Instant::now() + PATIENCE;
    while started_gens().len() == before_event_death {
        assert!(Instant::now() < deadline, "kill-on-event recovery never spawned");
        refresh(&mut rt);
        std::thread::sleep(Duration::from_millis(10));
    }
    while activator.process(EnginePurpose::Interactive).is_some()
        || host.resource_states(ResourceKind::Engine) == vec![RuntimeState::Starting]
    {
        assert!(Instant::now() < deadline, "kill-on-event recovery never settled");
        refresh(&mut rt);
        std::thread::sleep(Duration::from_millis(10));
    }
    let event_death_ms = event_attempt_at.elapsed().as_millis();
    assert_eq!(
        (event_death_ms < 1_500, brought_back(&host)),
        (true, 2),
        "event-stream death took {event_death_ms}ms instead of aborting before {:?}",
        limits.start
    );

    world.clock.advance_millis(4_000);
    until(&mut rt, "recovered after event-stream death", |_| connected_pid().is_some_and(|pid| pid != second_pid));

    let report = host.shutdown(PATIENCE);
    drop((rt, host));
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
    for g in started_gens() {
        let (eng_pid, child_pid, _) = read_gen(g).unwrap();
        assert!(!pid_alive(eng_pid) && !pid_alive(child_pid), "gen {g} leaked ({eng_pid}, {child_pid})");
    }
    world.nothing_left_this_computer();
}
