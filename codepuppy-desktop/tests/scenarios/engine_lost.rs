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

use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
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

/// `engineRestart`: the user always allows a tool, and the engine that asked ends while the answer is on its way: before
/// the rule is written, after that, or as it is told the answer. No other engine writes the rule. One that was written is
/// taken back by the next once that runs, because nobody confirmed the answer. The card goes at once and does not come
/// back, and nobody is told to answer again.
#[test]
fn a_rule_of_an_answer_is_written_by_the_engine_that_asked_or_by_none() {
    const TOOL: &str = "mcp:github:create_issue";
    // The window says no more than that, and nothing once the next engine is there.
    const IS_OVER: &str = "This request was already answered or withdrawn.";
    let mut seen = Vec::new();
    for ends_at in ["inventory", "setRecord", "reply"] {
        let mut world = World::new("lost-writing");
        let told = Arc::<Mutex<Vec<String>>>::default();
        let ends = Arc::<Mutex<Option<Arc<Engine>>>>::default();
        let ((ended, has_ended), (go_on, goes_on)) = (channel(), channel::<()>());
        let (log, last, engine, goes_on) =
            (told.clone(), ends.clone(), world.engine.state.clone(), Mutex::new(goes_on));
        let digest = format!("sha256:{}", "a".repeat(64));
        let (kept, binding) = (Mutex::new(Value::Null), digest.clone());
        let answer = move |asked: &Asked| {
            let is_reply = asked.line.ends_with("/per_1/reply");
            let of_rules = asked.line.strip_prefix("POST /api/rpc/codepuppy.tool-policy/");
            let Some(what) = of_rules.or(is_reply.then_some("reply")) else {
                return Engine::answer(&mut engine.lock().unwrap(), asked);
            };
            let starts = engine.lock().unwrap().starts.clone();
            log.lock().unwrap().push(format!("{what} {}", starts.len()));
            let ending = last.lock().unwrap().take_if(|_| what == ends_at);
            if let Some(engine) = ending {
                engine.watcher.lock().unwrap().as_ref().unwrap().engine_lost(starts.last().unwrap().generation);
                ended.send(()).unwrap();
                goes_on.lock().unwrap().recv().unwrap();
            }
            if is_reply {
                return Reply::Lost;
            }
            // As `packages/ext/src/policy/rpc.ts` answers: the tool, and the rule about it once there is one.
            let mut kept = kept.lock().unwrap();
            match what {
                "setRecord" => *kept = asked.body["input"]["record"].clone(),
                "removeRecord" => *kept = Value::Null,
                _ => {}
            }
            let nobody = json!({ "kind": "not-asserted" });
            let mut tool = json!({
                "canonical": TOOL, "identity": { "source": "mcp", "origin": "github", "name": "create_issue" },
                "technicalId": "github_create_issue", "authority": nobody, "bindingDigest": binding,
                "effective": { "state": "ask", "reason": { "kind": "default", "class": "third-party-mcp" } },
                "newlyDiscovered": false,
            });
            if !kept.is_null() {
                tool["record"] = kept.clone();
            }
            let rules = json!({
                "version": 1, "partition": { "account": "anonymous", "workspace": "w" },
                "user": { "status": "ok" }, "managed": { "status": "ok" }, "classRecords": [],
                "services": [{ "source": "mcp", "origin": "github", "class": "third-party-mcp", "authority": nobody,
                    "bindingDigest": binding, "tools": [tool] }],
                "invalid": { "count": 0, "entries": [] },
            });
            Reply::Json(200, json!({ "output": rules }))
        };
        Arc::get_mut(&mut world.engine).unwrap().url = serve(answer);
        let mut talk = Talk::begun_in(world);
        *ends.lock().unwrap() = Some(Arc::clone(&talk.world.engine));
        let policy = json!({ "directory": "/work", "canonical": TOOL, "askedBy": "policy", "bindingDigest": digest });
        let asked = json!({ "id": "per_1", "sessionID": talk.session, "action": TOOL, "resources": ["call:1"],
            "save": ["call:1"], "metadata": { "policy": policy } });
        {
            let mut state = talk.world.engine.state();
            state.asking.push(asked.clone());
            state.publish("permission.asked", &asked, &talk.session);
        }
        let always = card("allow-always");
        until(&mut talk.rt, "the card", |rt| element(rt, &always).is_some());
        press_only(&mut talk.rt, &always);
        has_ended.recv_timeout(PATIENCE).unwrap();
        // The window has followed the loss by the time what that engine still answered arrives.
        talk.host.poll_background();
        go_on.send(()).unwrap();
        let sees = |talk: &mut Talk| {
            until(&mut talk.rt, "the end of the answer", |rt| host_of(rt).pending_background_jobs() == 0);
            refresh(&mut talk.rt);
            let says_else = label_of(&talk.rt, WINDOW_ERROR_KEY).filter(|says| says != IS_OVER);
            (told.lock().unwrap().join(", "), element(&talk.rt, &always).is_some(), says_else)
        };
        let at_once = sees(&mut talk);
        talk.passes(1_000);
        until(&mut talk.rt, "what became of the turn", |rt| node(rt, CUT_OFF).is_some());
        seen.push((ends_at, at_once, sees(&mut talk)));
        talk.quits();
    }
    // What each was told, by its number.
    let ends = |ends_at, at_once: &str, then: &str| {
        let [at_once, then] = [at_once, then].map(|told| (told.to_owned(), false, None));
        (ends_at, at_once, then)
    };
    let expected = [
        ends("inventory", "inventory 2", "inventory 2"),
        ends("setRecord", "inventory 2, setRecord 2", "inventory 2, setRecord 2, inventory 3, removeRecord 3"),
        ends(
            "reply",
            "inventory 2, setRecord 2, reply 2",
            "inventory 2, setRecord 2, reply 2, inventory 3, removeRecord 3",
        ),
    ];
    assert_eq!(seen, expected);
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

/// Every brought-back engine dies during its start (by a signal, by an error, by a lost pipe, both
/// before `ready` and during initial registration), with the clock set by hand: each such end counts
/// once, the pauses are those of `PAUSES` (`[1, 2, 4, 8, 16]` s), after the last one nothing starts
/// by itself and the page offers the way by hand, and no engine or child process is left behind.
#[test]
fn every_engine_that_ends_during_its_start_counts_once_and_leaves_no_process_behind() {
    use std::path::Path;
    use std::process::Command;

    use codepuppy_contracts::entities::EnginePurpose;
    use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots};
    use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
    use codepuppy_engine::{ManagedLimits, ManagedNodeRuntime};

    struct CleanProcesses(std::path::PathBuf);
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

    let world = World::new("dies-starting");
    std::fs::create_dir_all(&world.root.path).unwrap();
    let app_dir = TempRoot::new("dies-starting-app", BuildChannel::Dev);
    std::fs::create_dir_all(app_dir.path.join("home")).unwrap();
    let records = app_dir.path.join("records");
    std::fs::create_dir_all(&records).unwrap();
    let records = std::fs::canonicalize(&records).unwrap();
    let _cleanup = CleanProcesses(records.clone());

    let fixture = "../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs";
    let base = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture)).unwrap();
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
    let patched = base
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

    let entry = app_dir.path.join("engine.mjs");
    std::fs::write(&entry, patched).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let node_bin = std::env::split_paths(&path).map(|dir| dir.join("node")).find(|file| file.is_file()).unwrap();
    let install = EngineInstall {
        runtime: ManagedNodeRuntime::Node(node_bin),
        fence_addon: entry.clone(),
        office_manifest: entry.with_file_name("office-tools.json"),
        ext_plugin: None,
        entry,
    };
    let limits = ManagedLimits { drain: Duration::from_millis(300), ..ManagedLimits::DEFAULT };
    let config =
        ManagedEngineConfig { install, home: Some(app_dir.path.join("home")), limits, memory_inject_disabled: false };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = world.root.claim();
    let activator =
        Arc::new(ManagedEngineActivator::new(&world.root.layout(), &roots, config, instance.ownership()).unwrap());
    let host = world.compose_on(activator.clone(), instance).desktop_host(world.config(Some(world.directory())));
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
    use std::path::Path;
    use std::process::Command;

    use codepuppy_contracts::entities::EnginePurpose;
    use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots};
    use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
    use codepuppy_engine::{ManagedLimits, ManagedNodeRuntime};

    struct CleanProcesses(std::path::PathBuf);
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

    let world = World::new("idle-bring-up-loss");
    std::fs::create_dir_all(&world.root.path).unwrap();
    let app_dir = TempRoot::new("idle-bring-up-loss-app", BuildChannel::Dev);
    std::fs::create_dir_all(app_dir.path.join("home")).unwrap();
    let records = app_dir.path.join("records");
    std::fs::create_dir_all(&records).unwrap();
    let records = std::fs::canonicalize(&records).unwrap();
    let _cleanup = CleanProcesses(records.clone());

    let fixture = "../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs";
    let base = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture)).unwrap();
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
    let patched = base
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

    let entry = app_dir.path.join("engine.mjs");
    std::fs::write(&entry, patched).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let node_bin = std::env::split_paths(&path).map(|dir| dir.join("node")).find(|file| file.is_file()).unwrap();
    let install = EngineInstall {
        runtime: ManagedNodeRuntime::Node(node_bin),
        fence_addon: entry.clone(),
        office_manifest: entry.with_file_name("office-tools.json"),
        ext_plugin: None,
        entry,
    };
    let limits = ManagedLimits { start: Duration::from_secs(3), drain: Duration::from_millis(300) };
    let config =
        ManagedEngineConfig { install, home: Some(app_dir.path.join("home")), limits, memory_inject_disabled: false };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let instance = world.root.claim();
    let activator =
        Arc::new(ManagedEngineActivator::new(&world.root.layout(), &roots, config, instance.ownership()).unwrap());
    let host = world.compose_on(activator.clone(), instance).desktop_host(world.config(Some(world.directory())));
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
