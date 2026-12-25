//! Scenario (§6.10, §6.14): a chat in a real window over the engine of this repository. What is written
//! while an answer is on its way waits for its end or steers it, an answer is stopped, and a message of
//! before is edited and sent again. The chat is measured, summed up and written into a file. What the model is
//! told decides: nothing in the host is replaced for it.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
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

use candidate::*;
use codepuppy_contracts::entities::SessionId;
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{Message, action_list_key};
use entrypoints::*;
use feature_conversation::{
    ATTACH, ATTACHMENT_INPUT, COMPACT, COMPOSER, CONTEXT_BUTTON, CONTEXT_GROUPS, CONTEXT_SOURCES, EXPORT_MARKDOWN,
    EXPORTED, HELD, INFO_BUTTON, INFO_FIGURES, REVERTED, STOP, TIER_BADGE, TIER_BUTTON, UNDO_EDIT,
};
use production::poll_until;
use serde_json::{Value, json};
use support::*;

const SEND: &str = "conversation/send";
const QUEUE: &str = "conversation/queue";
const RECONCILE: &str = "conversation/reconcile";

/// The user's messages the model was told, for every turn it was asked for.
fn told(machine: &Machine) -> Vec<Vec<String>> {
    machine.gateway.turns().iter().map(|turn| turn.texts("user")).collect()
}

/// The application on `machine`, with a window on the chat.
struct Run<'a> {
    machine: &'a Machine,
    host: DesktopHost,
    rt: Runtime<WindowShell>,
}

impl<'a> Run<'a> {
    fn start(machine: &'a Machine) -> Self {
        let (host, _) = machine.start();
        let rt = opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)));
        Self { machine, host, rt }
    }

    /// Signs in, picks a model and opens the folder: what a user does before the first message.
    fn begins(&mut self) {
        go(&mut self.rt, Surface::Account);
        sign_in(&self.machine.world, &mut self.rt, "account/sign-in", "acct_a");
        go(&mut self.rt, Surface::Models);
        press(&mut self.rt, "models/picker");
        self.wait("the models", |rt| offers(rt, "models/picker-option-platform", "DeepSeek V4 Flash").is_some());
        choose(&mut self.rt, "models/picker-option-platform", "DeepSeek V4 Flash");
        go(&mut self.rt, Surface::Workspace);
        fill(&mut self.rt, "workspace/folder-input", self.machine.world.directory().as_str());
        press(&mut self.rt, "workspace/open-folder");
        self.wait("the folder", |rt| element(rt, "workspace/files#notes.txt").is_some());
        go(&mut self.rt, Surface::Conversation);
    }

    fn wait(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        until_within(&mut self.rt, ENGINE_PATIENCE, what, done);
    }

    fn session(&self) -> SessionId {
        self.host.chat(id_of(&self.rt)).unwrap().session.expect("the chat has its session")
    }

    /// Types `text` and presses the control `with`.
    fn send(&mut self, text: &str, with: &str) {
        fill(&mut self.rt, COMPOSER, text);
        press(&mut self.rt, with);
    }

    /// Waits for the end of the turn that says `reply` last.
    fn ends_with(&mut self, reply: &str) {
        self.wait(reply, |rt| {
            let host = host_of(rt);
            let snapshot = host.session_snapshot();
            let session = host.chat(id_of(rt)).and_then(|chat| chat.session);
            let status = session.and_then(|session| Some(snapshot.timeline(&session)?.status().clone()));
            rows(rt).last().is_some_and(|last| last == reply) && status == Some(ExecutionStatus::Idle)
        });
    }

    /// Asks `question` and has it answered with `answer`.
    fn asks(&mut self, question: &str, answer: &str) {
        self.machine.gateway.says_next(answer);
        self.send(question, SEND);
        self.ends_with(answer);
    }

    /// Asks `question`, whose answer has begun with `begin` and goes on as the test says.
    fn is_answered(&mut self, question: &str, begin: &str) -> HeldAnswer {
        let machine = self.machine;
        let (held, before) = (machine.gateway.holds_next(), told(machine).len());
        self.send(question, SEND);
        self.wait("the model is asked", |_| told(machine).len() > before);
        held.say(begin);
        self.wait(begin, |rt| shows(rt, begin) && node(rt, STOP).is_some());
        held
    }

    /// Picks a tier next to the composer. The next message is sent in it.
    fn chooses(&mut self, tier: &str) {
        for control in [TIER_BUTTON, tier] {
            press(&mut self.rt, control);
        }
    }

    fn queued(&self) -> Vec<String> {
        entries(&self.rt, QUEUE)
    }

    /// Ends the application and with it its engine.
    fn quits(self) {
        assert_eq!(self.machine.engine_processes().len(), 1);
        let report = self.host.shutdown(PATIENCE);
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
        assert_eq!(self.machine.engine_processes(), Vec::<String>::new());
    }
}

/// The button that edits the message `text`.
fn edit_button(rt: &Runtime<WindowShell>, text: &str) -> String {
    let row = drawn(rt).into_iter().find(|(key, said)| key.ends_with(":body") && said == text);
    row.unwrap_or_else(|| panic!("{text} is not on screen: {:?}", drawn(rt))).0.replace(":body", ":edit")
}

fn machine(name: &str) -> Machine {
    let machine = Machine::new(name);
    write(&std::path::Path::new(machine.world.directory().as_str()).join("notes.txt"), b"friday\n");
    machine
}

/// What is queued is told after the answer, what steers is told within its turn, a command like any other message, a
/// queued message can still be withdrawn, and each goes out once.
#[test]
fn a_message_waits_for_the_answer_or_steers_it() {
    let machine = machine("chat-follow");
    let commands = machine.world.root.compose().layout.path(LayoutKey::EngineGlobal).join("commands");
    write(&commands.join("note.md"), b"Note $ARGUMENTS\n");
    let mut run = Run::start(&machine);
    run.begins();
    let held = run.is_answered("the plan", "first");
    run.send("later", "conversation/send-queue");
    run.wait("the queue", |rt| entries(rt, QUEUE) == ["later"]);
    run.send("not at all", "conversation/send-queue");
    run.wait("the queue", |rt| entries(rt, QUEUE) == ["later", "not at all"]);
    for steers in ["now", "/note it down"] {
        run.send(steers, "conversation/send-steer");
        run.wait("the empty field", |rt| value(rt, COMPOSER).is_empty());
    }
    let withdraw = action_list_key(QUEUE, run.queued().iter().position(|text| text == "not at all").unwrap(), "cancel");
    press(&mut run.rt, &withdraw);
    run.wait("it is withdrawn", |rt| !entries(rt, QUEUE).iter().any(|text| text == "not at all"));
    assert_eq!(told(&machine), [["the plan"]], "nothing is told while the answer is on its way");

    machine.gateway.says_next("second");
    machine.gateway.says_next("third");
    held.end();
    run.ends_with("third");
    let within = ["the plan", "now", "Note it down"];
    assert_eq!(told(&machine)[1..], [within.to_vec(), [&within[..], &["later"]].concat()]);
    assert_eq!(rows(&run.rt), ["the plan", "first", "now", "Note it down", "second", "later", "third"]);
    assert_eq!(run.queued(), Vec::<String>::new());
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// A queued message sent at once does not wait for the answer on its way: that one ends, what it said stays, and
/// only the message that was picked goes out. The other is told after it. One that a stop left waiting goes out
/// the same way.
#[test]
fn a_queued_message_is_told_at_once_when_the_user_says_so() {
    let machine = machine("chat-now");
    let mut run = Run::start(&machine);
    run.begins();
    let slow = run.is_answered("again", "fourth");
    for (text, waiting) in [("later", &["later"][..]), ("in between", &["later", "in between"][..])] {
        run.send(text, "conversation/send-queue");
        run.wait("the queue", |rt| entries(rt, QUEUE) == waiting);
    }
    let held = machine.gateway.holds_next();
    press(&mut run.rt, &action_list_key(QUEUE, 1, "steer"));
    run.wait("it is told", |_| told(&machine).len() == 2);
    assert_eq!(told(&machine)[1], ["again", "in between"]);
    poll_until(&run.host, "the model is let go", |_| slow.hung_up());
    held.say("fifth");
    run.wait("fifth", |rt| shows(rt, "fifth") && node(rt, STOP).is_some());
    assert_eq!(run.queued(), ["later"]);

    press(&mut run.rt, STOP);
    run.wait("the turn is over", |rt| node(rt, STOP).is_none());
    assert_eq!((run.queued().as_slice(), told(&machine).len()), (&[String::from("later")][..], 2));
    machine.gateway.says_next("sixth");
    press(&mut run.rt, &action_list_key(QUEUE, 0, "steer"));
    run.ends_with("sixth");
    assert_eq!(told(&machine)[2..], [["again", "in between", "later"]]);
    assert_eq!(rows(&run.rt), ["again", "fourth", "in between", "fifth", "later", "sixth"]);
    assert_eq!(run.queued(), Vec::<String>::new());
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// What starts runs in the tier something was sent in last, also a message that waited since before that. A tier
/// that was only chosen counts for nothing: it is gone after a restart. The scenes `steps` and `restore`.
#[test]
fn a_message_that_waited_runs_in_the_tier_that_was_sent_in_last() {
    let machine = machine("chat-tiers");
    let folder = std::path::PathBuf::from(machine.world.directory().as_str());
    let writes = |call: &str, file: &str| {
        let input = json!({ "command": format!("echo kept > {file}"), "description": "keep it" });
        machine.gateway.calls_next(call, "shell", &input);
    };
    let asks = |rt: &Runtime<WindowShell>| element(rt, &card("allow-once")).is_some();
    let mut run = Run::start(&machine);
    run.begins();

    let held = run.is_answered("the plan", "first");
    run.send("keep it", "conversation/send-queue");
    run.wait("the queue", |rt| entries(rt, QUEUE) == ["keep it"]);
    run.chooses("conversation/tier-ask");
    run.send("and then", "conversation/send-queue");
    run.wait("the queue", |rt| entries(rt, QUEUE) == ["keep it", "and then"]);
    writes("call_asked", "asked.txt");
    machine.gateway.says_next("second");
    machine.gateway.says_next("third");
    held.end();
    run.wait("the card", asks);
    assert!(!folder.join("asked.txt").exists());
    press(&mut run.rt, &card("allow-once"));
    run.ends_with("third");
    assert!(folder.join("asked.txt").exists());

    let held = run.is_answered("again", "fourth");
    run.send("keep that", "conversation/send-queue");
    run.wait("the queue", |rt| entries(rt, QUEUE) == ["keep that"]);
    run.chooses("conversation/tier-auto");
    run.send("and the end", "conversation/send-queue");
    run.wait("the queue", |rt| entries(rt, QUEUE) == ["keep that", "and the end"]);
    writes("call_unasked", "unasked.txt");
    machine.gateway.says_next("fifth");
    machine.gateway.says_next("sixth");
    held.end();
    run.wait("the command", |rt| folder.join("unasked.txt").exists() || asks(rt));
    assert!(!asks(&run.rt));
    run.ends_with("sixth");

    let session = run.session();
    run.chooses("conversation/tier-read-only");
    run.quits();
    let mut run = Run::start(&machine);
    run.host.open_chat_session(id_of(&run.rt), Some(session)).unwrap();
    run.wait("the chat of before", |rt| rows(rt).last().is_some_and(|last| last == "sixth"));
    assert_eq!(badge(&run.rt, TIER_BADGE), Some(Message::permission_tier(PermissionTier::Auto).key()));
    run.quits();
}

/// The stop ends the request to the model. What was said until then stays, and the chat goes on.
#[test]
fn a_stopped_answer_ends_and_the_chat_goes_on() {
    let machine = machine("chat-stop");
    let mut run = Run::start(&machine);
    run.begins();
    let held = run.is_answered("a long story", "once upon");
    press(&mut run.rt, STOP);
    run.wait("the end of the answer", |rt| node(rt, STOP).is_none());
    poll_until(&run.host, "the model is let go", |_| held.hung_up());
    assert_eq!(rows(&run.rt), ["a long story", "once upon"]);
    run.asks("shorter", "the end");
    let turns = told(&machine);
    assert_eq!((turns.len(), turns[1].last().map(String::as_str)), (2, Some("shorter")));
    run.quits();
}

/// The engine answers a command when it is done with it, however long its lines run: until then the chat is at
/// work. Stopped it ends, nothing is told and its text is back. Sent again it runs once, and what is written
/// behind it goes out after it.
#[test]
fn a_command_is_at_work_until_it_is_done_and_can_be_stopped() {
    let machine = machine("chat-command");
    let folder = std::path::PathBuf::from(machine.world.directory().as_str());
    let commands = machine.world.root.compose().layout.path(LayoutKey::EngineGlobal).join("commands");
    let line = "echo run >> began; while [ ! -e go ]; do sleep 0.1; done; cat notes.txt";
    write(&commands.join("deploy.md"), format!("Deploy $ARGUMENTS by !`{line}`\n").as_bytes());
    let began = || std::fs::read_to_string(folder.join("began")).unwrap_or_default().lines().count();
    let is_at_work = |rt: &Runtime<WindowShell>| {
        node(rt, STOP).is_some() && node(rt, "conversation/streaming").is_some() && node(rt, RECONCILE).is_none()
    };
    let mut run = Run::start(&machine);
    run.begins();
    run.send("/deploy to staging", SEND);
    run.wait("the lines of the command", |_| began() == 1);
    assert!(is_at_work(&run.rt), "{:?}", drawn(&run.rt));
    press(&mut run.rt, STOP);
    run.wait("the end of the command", |rt| node(rt, STOP).is_none());
    assert_eq!((value(&run.rt, COMPOSER).as_str(), told(&machine).len()), ("/deploy to staging", 0));
    assert!(node(&run.rt, RECONCILE).is_none() && element(&run.rt, WINDOW_ERROR_KEY).is_none());

    press(&mut run.rt, SEND);
    run.wait("the lines of the command", |_| began() == 2);
    empty(&mut run.rt, COMPOSER);
    run.send("and tell me", SEND);
    run.wait("that it waits", |rt| node(rt, HELD).is_some());
    assert!(is_at_work(&run.rt) && told(&machine).is_empty());
    machine.gateway.says_next("deployed");
    machine.gateway.says_next("told");
    write(&folder.join("go"), b"");
    run.ends_with("told");
    assert_eq!(rows(&run.rt), ["Deploy to staging by friday", "deployed", "and tell me", "told"]);
    assert_eq!((told(&machine).len(), began()), (2, 2));
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// Every finished turn goes to the archive of the website once, in order: a question, what a command makes, a
/// message that waited in the queue, and one that steered.
#[test]
fn the_finished_turns_are_archived() {
    let machine = machine("chat-archive");
    let commands = machine.world.root.compose().layout.path(LayoutKey::EngineGlobal).join("commands");
    write(&commands.join("deploy.md"), b"Deploy $ARGUMENTS by !`cat notes.txt`\n");
    let mut run = Run::start(&machine);
    run.begins();
    // The archive keeps what ends after the sign-in.
    machine.world.clock.advance_millis(1_000);
    let held = run.is_answered("friday", "the report");
    run.send("monday", "conversation/send-queue");
    run.wait("the queue", |rt| entries(rt, QUEUE) == ["monday"]);
    machine.gateway.says_next("the slides");
    held.end();
    run.ends_with("the slides");
    machine.gateway.says_next("deployed");
    run.send("/deploy to staging", SEND);
    run.ends_with("deployed");
    let held = run.is_answered("tuesday", "a draft");
    run.send("shorter", "conversation/send-steer");
    run.wait("the empty field", |rt| value(rt, COMPOSER).is_empty());
    machine.gateway.says_next("the budget");
    held.end();
    run.ends_with("the budget");
    run.wait("the archive", |_| machine.world.platform.state().archived.len() >= 5);
    refresh(&mut run.rt);
    let archived = machine.world.platform.state().archived.clone();
    let said = |turn: &Value| [0, 1].map(|index| turn["messages"][index]["text"].as_str().unwrap().to_owned());
    let said: Vec<_> = archived.iter().map(said).collect();
    let turns = [
        ["friday", "the report"],
        ["monday", "the slides"],
        ["Deploy to staging by friday", "deployed"],
        ["tuesday", "a draft"],
        ["shorter", "the budget"],
    ];
    assert_eq!(said, turns);
    assert!(archived.iter().all(|turn| turn["engine_session_id"] == archived[0]["engine_session_id"]));
    run.quits();
}

/// A command that works as another agent asks the user first, in the chat it starts. Stopped there it did nothing,
/// and the engine waits for no answer any more. Sent again and allowed it runs.
#[test]
fn a_command_that_asks_first_is_stopped_or_allowed() {
    let machine = machine("chat-command-asks");
    let commands = machine.world.root.compose().layout.path(LayoutKey::EngineGlobal).join("commands");
    write(&commands.join("ship.md"), b"---\nagent: plan\n---\n\nShip $ARGUMENTS\n");
    let mut run = Run::start(&machine);
    run.begins();
    run.chooses("conversation/tier-ask");
    run.send("/ship to staging", SEND);
    let asks = |rt: &Runtime<WindowShell>| element(rt, &card("allow-once")).is_some();
    run.wait("the card", asks);
    assert_eq!(text_of(&run.rt, &card("title")), "subagent: plan");
    assert!(node(&run.rt, STOP).is_some() && node(&run.rt, RECONCILE).is_none());
    press(&mut run.rt, STOP);
    run.wait("the end of the command", |rt| node(rt, STOP).is_none() && !asks(rt));
    assert_eq!((value(&run.rt, COMPOSER).as_str(), told(&machine).len()), ("/ship to staging", 0));

    machine.gateway.says_next("shipped");
    press(&mut run.rt, SEND);
    run.wait("the next card", asks);
    press(&mut run.rt, &card("allow-once"));
    run.ends_with("shipped");
    assert_eq!(told(&machine), [["Ship to staging"]]);
    assert!(!asks(&run.rt) && element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// The model is told the edited message and nothing of what stood behind it, also while it was answering
/// and after a restart. A chat that was taken back by mistake goes on with all of it.
#[test]
fn an_edited_message_takes_the_place_of_what_followed() {
    let machine = machine("chat-edit");
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("friday", "the report");
    run.asks("monday", "the slides");
    let session = run.session();

    let edit = edit_button(&run.rt, "monday");
    press(&mut run.rt, &edit);
    run.wait("the text of the message", |rt| value(rt, COMPOSER) == "monday" && says(rt, REVERTED).is_some());
    press(&mut run.rt, UNDO_EDIT);
    run.wait("the end of the chat", |rt| says(rt, REVERTED).is_none());
    empty(&mut run.rt, COMPOSER);
    run.asks("tuesday", "nothing");
    assert_eq!(told(&machine)[2], ["friday", "monday", "tuesday"]);

    let held = run.is_answered("wednesday", "wait");
    let edit = edit_button(&run.rt, "monday");
    press(&mut run.rt, &edit);
    run.wait("the text of the message", |rt| value(rt, COMPOSER) == "monday" && says(rt, REVERTED).is_some());
    poll_until(&run.host, "the model is let go", |_| held.hung_up());
    run.quits();

    // The chat is still taken back, and the text is still in the composer.
    let mut run = Run::start(&machine);
    run.host.open_chat_session(id_of(&run.rt), Some(session.clone())).unwrap();
    run.wait("the chat of before", |rt| says(rt, REVERTED).is_some());
    assert_eq!(value(&run.rt, COMPOSER), "monday");
    let before = told(&machine).len();
    machine.gateway.says_next("the budget");
    run.send(" morning", SEND);
    run.ends_with("the budget");
    assert_eq!(told(&machine)[before..], [["friday", "monday morning"]]);
    assert_eq!(rows(&run.rt), ["friday", "the report", "monday morning", "the budget"]);
    assert_eq!(run.session(), session);
    run.quits();
}

/// The text of `key` on screen; empty when it is not there.
fn text_of(rt: &Runtime<WindowShell>, key: &str) -> String {
    element(rt, key).and_then(|shown| shown.text).unwrap_or_default()
}

/// A document goes to the tool of this computer that reads it and a clip is named where it is. Neither is loaded
/// into the message, however large it is, and the chat shows them by their names.
#[test]
fn a_document_and_a_long_clip_are_read_on_this_computer() {
    let machine = machine("chat-attached");
    let mut run = Run::start(&machine);
    run.begins();
    let inbox = std::fs::canonicalize(&machine.world.root.path).unwrap().join("inbox");
    let [report, meeting] = ["季度报告.docx", "会议.mov"].map(|name| inbox.join(name));
    write(&report, b"PK\x03\x04 report");
    write(&meeting, b"");
    // More than the engine takes of any one file.
    std::fs::File::options().write(true).open(&meeting).unwrap().set_len(21 * 1024 * 1024).unwrap();
    for file in [&report, &meeting] {
        fill(&mut run.rt, ATTACHMENT_INPUT, file.to_str().unwrap());
        press(&mut run.rt, ATTACH);
    }
    let window = id_of(&run.rt);
    let host = run.host.clone();
    run.wait("the files", |rt| {
        let snapshot = host.session_snapshot();
        let key = host.draft_key(window).unwrap();
        let held = snapshot.drafts.get(&key).map(|draft| draft.attachments.clone()).unwrap_or_default();
        held.len() == 2
            && !held.iter().any(|file| snapshot.media.is_reading(&key, &file.url))
            && node(rt, SEND).is_some()
    });
    run.asks("what do they say", "they say friday");
    let turns = told(&machine);
    let asked = turns.last().unwrap().join("\n");
    assert!(asked.contains("季度报告.docx") && asked.contains(meeting.to_str().unwrap()), "{asked}");
    let copies = std::path::Path::new(machine.world.directory().as_str()).join(".codepuppy/attachments");
    let copy = std::fs::read_dir(copies).unwrap().next().unwrap().unwrap().path().join("季度报告.docx");
    assert_eq!(std::fs::read(copy).unwrap(), b"PK\x03\x04 report");
    let names: Vec<String> = run.rt.elements().into_iter().filter_map(|shown| shown.label).collect();
    for name in ["季度报告.docx", "会议.mov"] {
        assert!(names.iter().any(|shown| shown == name), "{names:?}");
    }
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// What the engine says of a summary without its headings.
const UNFIT_SUMMARY: &str = "Compaction summary did not match the required template";

/// How full a chat is and what it comes to is what the engine counted. Summed up, it goes on from the summary,
/// and all of it is still in the file.
#[test]
fn a_chat_is_measured_summed_up_and_written_into_a_file() {
    let machine = machine("chat-record");
    let mut run = Run::start(&machine);
    run.begins();
    machine.gateway.says_next_of("the report", 40_000);
    run.send("friday", SEND);
    run.ends_with("the report");
    run.wait("how full it is", |rt| node(rt, CONTEXT_BUTTON).is_some());
    press(&mut run.rt, CONTEXT_BUTTON);
    let groups = text_of(&run.rt, CONTEXT_GROUPS);
    assert!(groups.starts_with("Rules and memory  ") && !groups.starts_with("Rules and memory  0"), "{groups}");
    let sources = text_of(&run.rt, CONTEXT_SOURCES);
    for rule in ["Code Puppy identity  Rule  ", "Code Puppy response rules  Rule  "] {
        assert!(sources.contains(rule), "{sources}");
    }

    // The engine takes no answer without its headings for a summary and asks once more. The chat stays as it was.
    for answer in ["no", "no again"] {
        machine.gateway.says_next(answer);
    }
    press(&mut run.rt, COMPACT);
    run.wait("why there is none", |rt| shows(rt, UNFIT_SUMMARY) && node(rt, STOP).is_none());
    press(&mut run.rt, CONTEXT_BUTTON);
    let summary = "## Objective\nwhat was said so far";
    machine.gateway.says_next(summary);
    press(&mut run.rt, COMPACT);
    run.wait("the summary", |rt| shows(rt, summary) && node(rt, STOP).is_none());
    run.asks("monday", "the slides");
    let turns = told(&machine);
    assert!(turns.last().unwrap().iter().any(|text| text.contains("what was said so far")), "{turns:?}");

    press(&mut run.rt, INFO_BUTTON);
    run.wait("the figures", |rt| text_of(rt, INFO_FIGURES).starts_with("Messages  4\nYour questions  2\n"));
    let place = std::path::Path::new(machine.world.directory().as_str()).join("chat.md");
    press(&mut run.rt, EXPORT_MARKDOWN);
    run.wait("the dialog", |rt| rt.file_dialog().is_some());
    run.rt.resolve_file_dialog(Some(place.clone())).unwrap();
    run.wait("the file", |rt| node(rt, EXPORTED).is_some());
    let written = std::fs::read_to_string(place).unwrap();
    let begin = "## 用户\n\nfriday\n\n## 助手\n\nthe report\n\n";
    assert!(written.contains(begin) && written.ends_with("## 助手\n\nthe slides\n"), "{written}");
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}
