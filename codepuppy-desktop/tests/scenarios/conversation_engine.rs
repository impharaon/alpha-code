//! Scenario (§6.10, §6.14): a chat in a real window over the engine of this repository. What is written
//! while an answer is on its way waits for its end or steers it, an answer is stopped, and a message of
//! before is edited and sent again. The chat is measured, summed up and written into a file. An engine that is gone
//! in the middle of a turn is replaced and the chat goes on. What the model is told decides: nothing in the host is
//! replaced for it.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/catalog.rs"]
mod catalog;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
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

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use candidate::*;
use catalog::{Offer, Publisher};
use codepuppy_automation::{
    AutomationTask, CatchUpPolicy, RunFailureReason, RunPhase, RunRecord, RunStage, ScheduleSpec,
};
use codepuppy_contracts::entities::{
    AccountId, ApprovalScope, AutomationId, CanonicalDirectory, EnginePurpose, InboxItemId, InstallScope, MessageId,
    SessionId,
};
use codepuppy_contracts::layout::{BuildChannel, CloudStateFile, LayoutKey};
use codepuppy_contracts::models::SelectedInvalidReason;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_desktop::bindings::activity::ACTIVITY_KEY;
use codepuppy_desktop::bindings::dialog::CONFIRM_KEY;
use codepuppy_desktop::bindings::sidebar::{NEW_CHAT_KEY, chat_key, chat_part_key};
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::composition::managed_engine::ManagedEngineActivator;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_engine::ToolRulesOf;
use codepuppy_extensions::conversion::ConvertedPlugin;
use codepuppy_extensions::conversion::local::{LocalFile, convert};
use codepuppy_extensions::encoding::decode_base64;
use codepuppy_permissions::directory_fence::folder_rule;
use codepuppy_permissions::partitions::partition_of;
use codepuppy_permissions::rules::SavedAt;
use codepuppy_platform::SystemHttpClient;
use codepuppy_platform::proxy::DirectDialer;
use codepuppy_session::timeline::{ExecutionStatus, HistoryExecution};
use codepuppy_session::{EngineControl, LastAgent};
use codepuppy_ui::components::{
    ApprovalTarget, CodeView, DirectoryRow, Select, StatusMark, Tabs, Text, fold_key, menu_item_key, queued_menu_key,
};
use codepuppy_ui::frame::{TITLE_KEY, TITLE_STATUS_KEY, TITLE_WITHIN_KEY};
use codepuppy_ui::host::{ClipboardImage, ElementInfo, Env, Key, Mods, Runtime, Tx};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message, list_item_key};
use entrypoints::*;
use feature_conversation::{
    COMPACT, COMPOSER, CONTEXT_BUTTON, CONTEXT_GROUPS, CONTEXT_SOURCES, CUT_OFF, EXPORT_MARKDOWN, EXPORTED, HELD,
    INFO_BUTTON, INFO_FIGURES, QUEUE, REVERTED, SEND, STOP, UNDO_EDIT,
};
use feature_customization::{BUILTIN_SAVE_KEY, BUILTIN_TEXT_KEY, TABS_KEY, TOOL_SEARCH, Written, written_key};
use feature_settings::allowed::ALLOWED;
use feature_workspace::FeatureAction as WorkspaceAction;
use packages::repo;
use production::{CountingKeys, poll_until};
use serde_json::{Value, json};
use support::*;

/// Where the menu of a message that waits has it go out at once, where it goes on in the composer, and where it goes away.
const AT_ONCE: usize = 0;
const BACK: usize = 1;
const REMOVE: usize = 3;
const RECONCILE: &str = "conversation/reconcile";

/// What stands before the id of a package in the key of its card.
const PACKAGES: &str = "customization/installed/all/";

/// The keys of the cards of the packages the user brought. A packaged application brings some of its own along, which
/// stand in the same list.
fn own_cards(rt: &Runtime<WindowShell>) -> Vec<String> {
    let all = cards(rt, PACKAGES).into_iter().map(|(key, _)| key);
    all.filter(|key| !key[PACKAGES.len()..].starts_with("package:")).collect()
}

/// Whether Enter would take `name` from the open list of the composer. The list also finds what only speaks of it.
fn is_marked(rt: &Runtime<WindowShell>, name: &str) -> bool {
    marked_offer(rt).as_deref() == Some(name)
}

/// The user's messages the model was told, for every turn it was asked for.
fn told(machine: &Machine) -> Vec<Vec<String>> {
    machine.gateway.turns().iter().map(|turn| turn.texts("user")).collect()
}

/// The application on `machine`, with a window on the chat.
struct Run<'a> {
    machine: &'a Machine,
    host: DesktopHost,
    engine: Arc<ManagedEngineActivator>,
    rt: Runtime<WindowShell>,
}

impl<'a> Run<'a> {
    fn start(machine: &'a Machine) -> Self {
        let (host, engine) = machine.start();
        let rt = opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)));
        Self { machine, host, engine, rt }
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

    /// Types `text` while an answer is on its way and sends it with the keyboard: it waits for the end of that.
    fn queues(&mut self, text: &str, before: &[&str]) {
        fill(&mut self.rt, COMPOSER, text);
        key(&mut self.rt, Key::Enter, Mods::NONE);
        let queue: Vec<String> = before.iter().copied().chain([text]).map(String::from).collect();
        self.wait("the queue", |rt| waiting(rt) == queue);
    }

    /// Presses what the menu of the message `text` that waits has at `item`: [`AT_ONCE`], [`BACK`], [`REMOVE`].
    fn asks_of(&mut self, text: &str, item: usize) {
        let place = waiting(&self.rt).iter().position(|queued| queued == text).unwrap();
        let menu = queued_menu_key(QUEUE, place);
        press(&mut self.rt, &menu);
        press(&mut self.rt, &menu_item_key(&menu, item));
    }

    /// Has what is sent while an answer is on its way go into that from now on, as the settings offer it.
    fn inserts_from_now_on(&mut self) {
        go(&mut self.rt, Surface::Settings);
        press(&mut self.rt, "settings/tab-general");
        press(&mut self.rt, "settings/followup#1");
        self.wait("the choice", |rt| {
            let kept = host_of(rt).settings_snapshot().ui;
            kept.is_some_and(|ui| ui.value.general.followup == PromptDelivery::Steer)
        });
        go(&mut self.rt, Surface::Conversation);
    }

    /// Types `text` while an answer is on its way and sends it with the keyboard: it goes into that.
    fn steers(&mut self, text: &str) {
        fill(&mut self.rt, COMPOSER, text);
        key(&mut self.rt, Key::Enter, Mods::NONE);
        self.wait("the empty field", |rt| value(rt, COMPOSER).is_empty());
    }

    /// Sends the engine `signal`, and returns its process.
    fn signals_its_engine(&self, signal: &str) -> u32 {
        let process = self.engine.process(EnginePurpose::Interactive).unwrap().pid();
        assert!(Command::new("/bin/kill").args([signal, &process.to_string()]).status().unwrap().success());
        process
    }

    /// Ends the engine as a crash does, and returns its process.
    fn kills_its_engine(&self) -> u32 {
        self.signals_its_engine("-9")
    }

    /// The engine is gone, and nobody presses anything until the chat says what became of its turn.
    fn loses_its_engine(&mut self) {
        let process = self.kills_its_engine();
        self.gets_another_than(process);
    }

    /// `seconds` go by in an instant. The application goes on by itself and waits for no answer of its engine.
    fn waits(&self, seconds: u32) {
        for _ in 0..seconds / 5 {
            self.machine.world.clock.advance_millis(5_000);
            self.host.poll_background();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Waits for `done` while the clock goes as fast as the one of the machine. Returns how many milliseconds went by.
    fn wait_by_the_clock(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) -> u32 {
        let (clock, began, passed) = (Arc::clone(&self.machine.world.clock), Instant::now(), std::cell::Cell::new(0));
        self.wait(what, |rt| {
            let now = u32::try_from(began.elapsed().as_millis()).unwrap();
            clock.advance_millis(now - passed.replace(now));
            done(rt)
        });
        passed.get()
    }

    /// Nobody presses anything until the chat says what became of its turn, and then another engine than `process`
    /// runs. Returns how many milliseconds went by.
    fn gets_another_than(&mut self, process: u32) -> u32 {
        let passed = self.wait_by_the_clock("what became of the turn", |rt| node(rt, CUT_OFF).is_some());
        assert!(node(&self.rt, STOP).is_none() && node(&self.rt, "conversation/syncing").is_none());
        assert!(element(&self.rt, WINDOW_ERROR_KEY).is_none());
        assert_ne!(self.engine.process(EnginePurpose::Interactive).unwrap().pid(), process);
        passed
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
    run.queues("later", &[]);
    run.queues("not at all", &["later"]);
    run.inserts_from_now_on();
    for steers in ["now", "/note it down"] {
        run.steers(steers);
    }
    run.asks_of("not at all", REMOVE);
    run.wait("it is withdrawn", |rt| !waiting(rt).iter().any(|text| text == "not at all"));
    // A command takes longer to go out than words do. What the engine has when the answer ends is told within the turn.
    run.wait("the engine has both", |rt| {
        ["now", "Note it down"].iter().all(|steers| waiting(rt).iter().any(|text| text == steers))
    });
    assert_eq!(told(&machine), [["the plan"]], "nothing is told while the answer is on its way");

    machine.gateway.says_next("second");
    machine.gateway.says_next("third");
    held.end();
    run.ends_with("third");
    let within = ["the plan", "now", "Note it down"];
    assert_eq!(told(&machine)[1..], [within.to_vec(), [&within[..], &["later"]].concat()]);
    assert_eq!(rows(&run.rt), ["the plan", "first", "now", "second", "later", "third"]);
    assert_eq!(called(&run.rt), ["/note it down"], "a command reads as it was written");
    assert_eq!(waiting(&run.rt), Vec::<String>::new());
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// What waits in the queue of the engine is written on in the composer, and what a command left there is the command again,
/// as the user typed it. The model hears what became of either, once, and nothing of what it was before.
#[test]
fn a_message_that_waits_is_written_on_and_told_as_it_is_then() {
    let machine = machine("chat-written-on");
    let commands = machine.world.root.compose().layout.path(LayoutKey::EngineGlobal).join("commands");
    write(&commands.join("note.md"), b"Note $ARGUMENTS\n");
    let mut run = Run::start(&machine);
    run.begins();
    let held = run.is_answered("the plan", "first");
    run.queues("half a thought", &[]);
    fill(&mut run.rt, COMPOSER, "/note it down");
    key(&mut run.rt, Key::Enter, Mods::NONE);
    run.wait("the command", |rt| waiting(rt) == ["half a thought", "Note it down"]);
    for (waits, back, more, then) in [
        ("half a thought", "half a thought", " is enough", ["Note it down", "half a thought is enough"]),
        ("Note it down", "/note it down", " too", ["half a thought is enough", "Note it down too"]),
    ] {
        run.asks_of(waits, BACK);
        run.wait("it is in the composer", |rt| value(rt, COMPOSER) == back && waiting(rt) == then[..1]);
        assert_eq!(focused(&run.rt).as_deref(), Some(COMPOSER));
        type_text(&mut run.rt, more);
        key(&mut run.rt, Key::Enter, Mods::NONE);
        run.wait("it waits again", |rt| waiting(rt) == then && value(rt, COMPOSER).is_empty());
    }
    assert_eq!(told(&machine), [["the plan"]], "nothing is told while the answer is on its way");

    machine.gateway.says_next("second");
    machine.gateway.says_next("third");
    held.end();
    run.ends_with("third");
    let first = ["the plan", "half a thought is enough"];
    assert_eq!(told(&machine)[1..], [first.to_vec(), [&first[..], &["Note it down too"]].concat()]);
    assert_eq!(called(&run.rt), ["/note it down too"]);
    assert_eq!((waiting(&run.rt), value(&run.rt, COMPOSER).as_str()), (Vec::<String>::new(), ""));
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
    run.queues("later", &[]);
    run.queues("in between", &["later"]);
    let held = machine.gateway.holds_next();
    run.asks_of("in between", AT_ONCE);
    run.wait("it is told", |_| told(&machine).len() == 2);
    assert_eq!(told(&machine)[1], ["again", "in between"]);
    poll_until(&run.host, "the model is let go", |_| slow.hung_up());
    held.say("fifth");
    run.wait("fifth", |rt| shows(rt, "fifth") && node(rt, STOP).is_some());
    assert_eq!(waiting(&run.rt), ["later"]);

    press(&mut run.rt, STOP);
    run.wait("the turn is over", |rt| node(rt, STOP).is_none());
    assert_eq!((waiting(&run.rt).as_slice(), told(&machine).len()), (&[String::from("later")][..], 2));
    machine.gateway.says_next("sixth");
    run.asks_of("later", AT_ONCE);
    run.ends_with("sixth");
    assert_eq!(told(&machine)[2..], [["again", "in between", "later"]]);
    assert_eq!(rows(&run.rt), ["again", "fourth", "in between", "fifth", "later", "sixth"]);
    assert_eq!(waiting(&run.rt), Vec::<String>::new());

    // All of them are taken back with one press, and the model hears of none.
    let held = run.is_answered("once more", "seventh");
    run.queues("neither", &[]);
    run.queues("nor", &["neither"]);
    press(&mut run.rt, &format!("{QUEUE}:clear"));
    run.wait("nothing waits", |rt| waiting(rt).is_empty());
    held.end();
    run.ends_with("seventh");
    let turns = told(&machine);
    assert_eq!((turns.len(), turns[3].last().map(String::as_str)), (4, Some("once more")), "{turns:?}");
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
    run.queues("keep it", &[]);
    choose_tier(&mut run.rt, PermissionTier::Ask);
    run.queues("and then", &["keep it"]);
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
    run.queues("keep that", &[]);
    choose_tier(&mut run.rt, PermissionTier::Auto);
    run.queues("and the end", &["keep that"]);
    writes("call_unasked", "unasked.txt");
    machine.gateway.says_next("fifth");
    machine.gateway.says_next("sixth");
    held.end();
    run.wait("the command", |rt| folder.join("unasked.txt").exists() || asks(rt));
    assert!(!asks(&run.rt));
    run.ends_with("sixth");

    let session = run.session();
    choose_tier(&mut run.rt, PermissionTier::ReadOnly);
    run.quits();
    let mut run = Run::start(&machine);
    run.host.open_chat_session(id_of(&run.rt), Some(session)).unwrap();
    run.wait("the chat of before", |rt| rows(rt).last().is_some_and(|last| last == "sixth"));
    assert_eq!(tier(&run.rt), Some(PermissionTier::Auto));
    run.quits();
}

/// `revoke`: a message waits in an engine whose fence still has a folder open that the user takes back. It leaves that
/// engine and is the next one's: that has it once, runs it once, in the tier it was sent in and not the one that is chosen
/// since, and asks for the folder again.
#[test]
fn a_message_that_waited_is_taken_once_by_the_engine_after_its_folder_was_taken_back() {
    let machine = machine("chat-folder-back");
    let next_door = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("next-door-{}", std::process::id()));
    std::fs::create_dir_all(&next_door).unwrap();
    let next_door = next_door.canonicalize().unwrap();
    let writes = |call: &str, file: &str| {
        machine.gateway.calls_next(call, "write", &json!({ "path": next_door.join(file), "content": "kept" }));
    };
    let asks = |rt: &Runtime<WindowShell>| element(rt, &card("allow-once")).is_some();
    // As it was allowed for good for this account.
    let of = partition_of(&ApprovalScope::User, AccountId::new("acct_a").ok().as_ref()).unwrap();
    let folder = CanonicalDirectory::new(next_door.to_str().unwrap()).unwrap();
    let allowed = folder_rule(&folder, SavedAt::parse("2026-12-24").unwrap());
    machine.world.root.compose().policy.save_rules(&[of], &[allowed]).unwrap();
    let mut run = Run::start(&machine);
    run.begins();
    choose_tier(&mut run.rt, PermissionTier::Auto);
    writes("call_open", "first.txt");
    machine.gateway.says_next("it is open");
    run.send("write next door", SEND);
    run.ends_with("it is open");
    assert!(next_door.join("first.txt").exists());

    let held = run.is_answered("the plan", "first");
    run.queues("write there again", &[]);
    let session = run.session();
    let waits: Vec<InboxItemId> = {
        let snapshot = run.host.session_snapshot();
        snapshot.timeline(&session).unwrap().dock().queue().iter().map(|queued| queued.id.clone()).collect()
    };
    let [item] = waits.as_slice() else { panic!("one waits: {waits:?}") };
    let message = MessageId::new(item.as_str()).unwrap();
    choose_tier(&mut run.rt, PermissionTier::ReadOnly);
    let old = run.engine.process(EnginePurpose::Interactive).unwrap();
    let before = old.pid();

    go(&mut run.rt, Surface::Settings);
    press(&mut run.rt, "settings/tab-tools");
    let rule = list_item_key(ALLOWED, 0);
    run.wait("the folder on the page", |rt| node(rt, &rule).is_some());
    // Not with `press`, which has every message go out first: this one waits for the end of the turn.
    press_only(&mut run.rt, &rule);
    run.wait("the folder to go", |rt| node(rt, &rule).is_none());
    let has_left = |_: &Runtime<WindowShell>| {
        let kept = old.connection().unwrap().fetch_history_snapshot(&session).unwrap();
        kept.inbox.is_empty() && kept.messages.iter().all(|said| said.id != message)
    };
    run.wait("the message to leave the old engine", has_left);
    writes("call_again", "second.txt");
    machine.gateway.says_next("it is there too");
    held.end();
    press_only(&mut run.rt, Surface::Conversation.tab_key());
    run.wait("the card for the folder", asks);
    assert!(!next_door.join("second.txt").exists());
    press(&mut run.rt, &card("allow-once"));
    run.ends_with("it is there too");

    let process = run.engine.process(EnginePurpose::Interactive).unwrap();
    assert_ne!(process.pid(), before, "another engine ran it");
    let history = process.connection().unwrap().fetch_history_snapshot(&session).unwrap();
    let times = history.messages.iter().filter(|said| said.id == message).count();
    let worked_in = |last: LastAgent| (last.message_id, PermissionTier::from_agent_name(last.agent.as_deref()));
    let last = history.last_agent.map(worked_in);
    assert_eq!((times, history.inbox.len(), last), (1, 0, Some((message.clone(), PermissionTier::Auto))));
    let snapshot = run.host.session_snapshot();
    let shown = snapshot.timeline(&session).unwrap().messages().iter().filter(|said| said.id == message).count();
    assert_eq!((shown, snapshot.outgoing.contains_key(&message)), (1, false));
    // Two for each that writes, and the plan.
    assert_eq!(told(&machine).len(), 5, "{:?}", told(&machine));
    assert_eq!(tier(&run.rt), Some(PermissionTier::ReadOnly), "what is chosen counts for what comes next");
    std::fs::remove_dir_all(&next_door).unwrap();
    run.quits();
}

/// The title says what a turn is at while it runs. Once it is over, the chat says when it was asked, how long a
/// command took and what for, who answered with what model and how much that was. All of it is what the engine says.
#[test]
fn a_turn_says_what_it_is_at_and_then_who_answered_it() {
    let machine = machine("chat-facts");
    let mut run = Run::start(&machine);
    run.begins();
    let catalog = I18nCatalog::new(Locale::EnUs);
    let status = |rt: &Runtime<WindowShell>| label_of(rt, TITLE_STATUS_KEY);
    let folder = std::path::Path::new(machine.world.directory().as_str()).file_name().unwrap().to_owned();
    assert_eq!(status(&run.rt), None);

    let held = run.is_answered("friday", "the report");
    let writes = catalog.text(Message::ConversationReplies);
    run.wait("what it is at", |rt| status(rt).as_deref() == Some(writes));
    assert_eq!(text_of(&run.rt, TITLE_WITHIN_KEY).as_deref(), folder.to_str());
    run.wait("the name it is given", |rt| text_of(rt, TITLE_KEY).as_deref() == Some(TITLE));
    let clock = text_of(&run.rt, &format!("{TITLE_STATUS_KEY}:clock")).unwrap();
    assert!(clock.strip_suffix('s').is_some_and(|seconds| seconds.parse::<u64>().is_ok()), "{clock}");
    held.end();
    run.ends_with("the report");
    run.wait("the end", |rt| status(rt).is_none());

    // A command that runs for a second, said to be for something, and what is said of it.
    let command = json!({ "command": "sleep 1", "description": "Wait a moment" });
    machine.gateway.calls_next("call_1", "shell", &command);
    machine.gateway.says_next_of("monday then", 40_000);
    run.send("is it done", SEND);
    run.ends_with("monday then");
    let words = |rt: &Runtime<WindowShell>| -> Vec<String> {
        rt.elements().into_iter().filter(|info| !info.exiting).filter_map(|info| info.text).collect()
    };
    let shown = words(&run.rt);
    let is_hour = |text: &str| text.ends_with(" AM") || text.ends_with(" PM");
    let sent = shown.iter().filter(|text| text.contains(" · DeepSeek V4 Flash · ") && is_hour(text)).count();
    assert_eq!(sent, 2, "under each question: {shown:?}");
    let of_model = shown.iter().filter(|text| *text == "DeepSeek V4 Flash").count();
    assert!(of_model >= 2, "under each answer: {shown:?}");
    let used = catalog.filled(Message::ConversationUsed, &catalog.compact(40_001));
    assert!(shown.contains(&used), "{used}: {shown:?}");
    let begins = catalog.text(Message::ConversationTurnNew);
    assert!(shown.iter().any(|text| text.ends_with(&format!(" · {begins}"))), "when it was asked: {shown:?}");
    let steps = run.rt.elements().into_iter().filter_map(|info| info.key);
    let steps: Vec<String> =
        steps.filter(|key| key.starts_with("conversation/turn-") && key.ends_with(":steps")).collect();
    let [steps] = &steps[..] else { panic!("one turn did something: {steps:?}") };
    let took = label_of(&run.rt, steps).unwrap();
    assert!(took.ends_with('s') && took.contains("1 step"), "{took}");
    press(&mut run.rt, steps);
    assert!(words(&run.rt).iter().any(|text| text == "Wait a moment"), "{:?}", words(&run.rt));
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

/// Another window of the application, with what the system calls as that window goes.
struct Beside {
    rt: Runtime<WindowShell>,
    closed: fn(&mut WindowShell, &mut Tx),
}

impl Beside {
    /// On a new chat of the project `run` is in, where the user is asked before anything is done.
    fn opens(run: &Run<'_>) -> Self {
        let app = run.host.open_window_in(run.machine.world.directory()).app("Code Puppy (test)");
        let closed = app.on_close.expect("the host never hears that a window has gone");
        let mut rt = opened(app.headless_runtime(VIEWPORT, Env::new(false, 2.0)));
        go(&mut rt, Surface::Conversation);
        choose_tier(&mut rt, PermissionTier::Ask);
        Self { rt, closed }
    }

    /// The same, and the user goes to `chat` in the list, which has `row` last.
    fn opens_at(run: &Run<'_>, chat: &SessionId, row: &str) -> Self {
        let mut beside = Self::opens(run);
        beside.wait("the chat in the list", |rt| element(rt, &chat_key(chat)).is_some());
        press(&mut beside.rt, &chat_key(chat));
        beside.wait("the chat", |rt| rows(rt).last().is_some_and(|last| last == row));
        beside
    }

    fn wait(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        until_within(&mut self.rt, ENGINE_PATIENCE, what, done);
    }

    fn session(&self) -> SessionId {
        host_of(&self.rt).chat(id_of(&self.rt)).unwrap().session.expect("the chat has its session")
    }

    /// The user closes it.
    fn closes(mut self) {
        self.rt.update(self.closed);
    }
}

/// What the card on the screen of `rt` asks for, and the name of the chat it is of when that is not the one on the page.
fn asks_for(rt: &Runtime<WindowShell>) -> Option<(String, Option<String>)> {
    let target = node(rt, &card("target"))?;
    let target = <&ApprovalTarget>::try_from(&target).ok()?.target.clone()?;
    Some((target, reads(rt, &card("source"))))
}

/// AC-06 (`close`): a window that goes takes nothing along that was not its own, and what runs in its chat goes on. A
/// turn that waits for the user stays with its card in the window it was asked in while two others go, one on the same
/// chat and one on another. The turn of a window that goes itself is stopped by nobody, neither as it waits for the user
/// nor as it answers: another window of the project says whose card that is and has nothing else of it, and the next
/// window on that chat has the card, what was said meanwhile and the whole answer. Each command runs once, on the one
/// answer to its own card.
#[test]
fn a_window_that_is_closed_ends_no_turn_and_its_chat_is_whole_in_the_next_one() {
    let machine = machine("chat-windows");
    let folder = PathBuf::from(machine.world.directory().as_str());
    let writes = |name: &str| format!("echo ran >> {name}.txt");
    let ran = |name: &str| std::fs::read_to_string(folder.join(format!("{name}.txt"))).unwrap_or_default();
    let will_write = |name: &str| {
        let input = json!({ "command": writes(name), "description": "write it down" });
        machine.gateway.calls_next(&format!("call_{name}"), "shell", &input);
    };
    let mut run = Run::start(&machine);
    run.begins();
    choose_tier(&mut run.rt, PermissionTier::Ask);
    run.asks("hello", "hello yourself");
    let first = run.session();

    // Two other windows go while the turn of this one waits for the user.
    let mut same = Beside::opens_at(&run, &first, "hello yourself");
    let mut own = Beside::opens(&run);
    machine.gateway.says_next("an aside");
    fill(&mut own.rt, COMPOSER, "by the way");
    press(&mut own.rt, SEND);
    own.wait("the aside", |rt| shows(rt, "an aside") && !is_at_work(rt));
    will_write("first");
    run.send("the first", SEND);
    let (here, elsewhere) =
        (|name: &str| Some((writes(name), None)), |name| Some((writes(name), Some(TITLE.to_owned()))));
    run.wait("the card", |rt| asks_for(rt) == here("first"));
    same.wait("the card on the same chat", |rt| asks_for(rt) == here("first"));
    own.wait("whose card it is", |rt| asks_for(rt) == elsewhere("first"));
    assert!(!is_at_work(&own.rt));
    let of_first = run.host.pending_approvals();
    own.closes();
    same.closes();
    refresh(&mut run.rt);
    assert_eq!((asks_for(&run.rt), run.host.pending_approvals()), (here("first"), of_first.clone()));
    assert!(is_at_work(&run.rt) && ran("first").is_empty());
    machine.gateway.says_next("the first is done");
    press(&mut run.rt, &card("allow-once"));
    run.ends_with("the first is done");
    let of_the_first = ["hello", "hello yourself", "the first", "the first is done"];
    assert_eq!((rows(&run.rt), ran("first").as_str()), (of_the_first.map(String::from).to_vec(), "ran\n"));

    // The window of the turn goes while that waits for the user.
    let mut own = Beside::opens(&run);
    will_write("second");
    fill(&mut own.rt, COMPOSER, "the second");
    press(&mut own.rt, SEND);
    own.wait("the card", |rt| asks_for(rt) == here("second"));
    let second = own.session();
    let of_second = run.host.pending_approvals();
    own.closes();
    run.wait("whose card it is", |rt| asks_for(rt) == elsewhere("second"));
    assert!(rows(&run.rt) == of_the_first && !is_at_work(&run.rt));
    let mut own = Beside::opens_at(&run, &second, "the second");
    own.wait("the card again", |rt| asks_for(rt) == here("second"));
    assert_eq!((run.host.pending_approvals(), ran("second").as_str()), (of_second.clone(), ""));

    // And once more while it answers.
    let (held, asked) = (machine.gateway.holds_next(), told(&machine).len());
    press(&mut own.rt, &card("allow-once"));
    own.wait("the model is asked", |_| told(&machine).len() > asked);
    held.say("so far");
    own.wait("so far", |rt| shows(rt, "so far") && is_at_work(rt));
    own.closes();
    assert!(!held.hung_up(), "somebody stopped it");
    held.say(" and to the end");
    held.end();
    let is_idle = |host: &DesktopHost| {
        host.session_snapshot().timeline(&second).is_some_and(|chat| *chat.status() == ExecutionStatus::Idle)
    };
    poll_until(&run.host, "the end of a turn nobody looks at", is_idle);
    let own = Beside::opens_at(&run, &second, "so far and to the end");
    assert_eq!(rows(&own.rt), ["the second", "so far and to the end"]);
    assert!(!is_at_work(&own.rt) && asks_for(&own.rt).is_none() && element(&own.rt, WINDOW_ERROR_KEY).is_none());
    assert_eq!(ran("second"), "ran\n");
    own.closes();

    refresh(&mut run.rt);
    assert_eq!(rows(&run.rt), of_the_first);
    let (of_first, of_second) = (&of_first[0], &of_second[0]);
    assert_eq!((&of_first.session, &of_second.session), (&first, &second));
    let receipts = run.host.permissions_snapshot().receipts;
    let receipts: Vec<_> = receipts.into_iter().map(|receipt| (receipt.request_id, receipt.scope)).collect();
    assert_eq!(receipts, [of_first, of_second].map(|asked| (asked.request.clone(), ApprovalScope::Once)));
    let of_the_model: [&[&str]; 6] = [
        &["hello"],
        &["by the way"],
        &["hello", "the first"],
        &["hello", "the first"],
        &["the second"],
        &["the second"],
    ];
    assert_eq!(told(&machine), of_the_model);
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
    let mut run = Run::start(&machine);
    run.begins();
    run.send("/deploy to staging", SEND);
    run.wait("the lines of the command", |_| began() == 1);
    assert!(is_at_work(&run.rt), "{:?}", drawn(&run.rt));
    press(&mut run.rt, STOP);
    run.wait("the end of the command", |rt| node(rt, STOP).is_none());
    assert_eq!((value(&run.rt, COMPOSER).as_str(), told(&machine).len()), ("/deploy to staging", 0));
    assert!(element(&run.rt, RECONCILE).is_none() && element(&run.rt, WINDOW_ERROR_KEY).is_none());

    press(&mut run.rt, SEND);
    run.wait("the lines of the command", |_| began() == 2);
    empty(&mut run.rt, COMPOSER);
    fill(&mut run.rt, COMPOSER, "and tell me");
    key(&mut run.rt, Key::Enter, Mods::NONE);
    run.wait("that it waits", |rt| node(rt, HELD).is_some());
    assert!(is_at_work(&run.rt) && told(&machine).is_empty());
    machine.gateway.says_next("deployed");
    machine.gateway.says_next("told");
    write(&folder.join("go"), b"");
    run.ends_with("told");
    assert_eq!(
        (rows(&run.rt), called(&run.rt)),
        (["deployed", "and tell me", "told"].map(String::from).into(), vec!["/deploy to staging".to_owned()])
    );
    assert_eq!((told(&machine).len(), began()), (2, 2));
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// Every finished turn goes to the archive of the website once, in order: a question with a picture, what a command makes, a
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
    let picture = ClipboardImage::from_rgba(1, 1, &[200, 10, 10, 255]).unwrap().png().to_vec();
    let place = std::fs::canonicalize(&machine.world.root.path).unwrap().join("inbox/图 1.png");
    write(&place, &picture);
    run.rt.drop_files(vec![place], None);
    let (host, window) = (run.host.clone(), id_of(&run.rt));
    run.wait("the picture", |_| {
        let (snapshot, key) = (host.session_snapshot(), host.draft_key(window).unwrap());
        snapshot.drafts.get(&key).is_some_and(|draft| draft.attachments.len() == 1)
    });
    let held = run.is_answered("friday", "the report");
    run.queues("monday", &[]);
    machine.gateway.says_next("the slides");
    held.end();
    run.ends_with("the slides");
    machine.gateway.says_next("deployed");
    run.send("/deploy to staging", SEND);
    run.ends_with("deployed");
    let held = run.is_answered("tuesday", "a draft");
    run.inserts_from_now_on();
    run.steers("shorter");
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
    let forms = machine.world.platform.state().archive_forms.clone();
    let has_picture = |form: &Vec<u8>| form.windows(picture.len()).any(|bytes| bytes == picture);
    assert_eq!(forms.iter().map(has_picture).collect::<Vec<_>>(), [true, false, false, false, false]);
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
    choose_tier(&mut run.rt, PermissionTier::Ask);
    run.send("/ship to staging", SEND);
    let asks = |rt: &Runtime<WindowShell>| element(rt, &card("allow-once")).is_some();
    run.wait("the card", asks);
    let asked = node(&run.rt, &card("target")).unwrap();
    let asked = <&ApprovalTarget>::try_from(&asked).unwrap();
    let does = asked.what.as_ref().map(words_of);
    assert_eq!(
        (does.as_deref(), asked.target.as_deref()),
        (Some(Message::ApprovalStartsTask.key()), Some("Hand off to assistant plan"))
    );
    assert!(node(&run.rt, STOP).is_some() && element(&run.rt, RECONCILE).is_none());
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

/// A turn that waits for the user outlasts the credentials it began with, and something else the platform is asked
/// meanwhile hangs. The model is asked again with what is good at that moment, and the answer comes.
#[test]
fn a_turn_that_outlasts_its_credentials_goes_on_with_good_ones() {
    const MINUTE: i64 = 60_000;
    let machine = machine("chat-long-turn");
    let mut run = Run::start(&machine);
    run.begins();
    choose_tier(&mut run.rt, PermissionTier::Ask);
    let command = json!({ "command": "cat notes.txt", "description": "Reads the notes" });
    machine.gateway.calls_next("call_waits", "shell", &command);
    machine.gateway.says_next("on friday");
    run.send("when is it?", SEND);
    run.wait("the card", |rt| element(rt, &card("allow-once")).is_some());
    let hangs = Arc::new(StepGate::default());
    machine.world.platform.state().account_reads = Some(Arc::clone(&hangs));
    go(&mut run.rt, Surface::Account);
    hangs.wait_entered(1);

    // The user comes back a minute after the end of what the turn began with.
    let (clock, platform) = (&machine.world.clock, &machine.world.platform);
    let asked = platform.count("POST /auth/token");
    clock.advance_millis((TOKEN_LIFE - 4 * MINUTE).try_into().unwrap());
    platform.state().clock = Some(clock.now_utc().epoch_millis());
    run.wait("the renewal", |_| platform.count("POST /auth/token") > asked);
    clock.advance_millis((5 * MINUTE).try_into().unwrap());
    go(&mut run.rt, Surface::Conversation);
    press(&mut run.rt, &card("allow-once"));
    run.ends_with("on friday");
    let bearers: Vec<_> = machine.gateway.turns().into_iter().map(|turn| turn.bearer.unwrap()).collect();
    let [first, second] = bearers.as_slice() else { panic!("{} requests of the turn", bearers.len()) };
    assert_eq!(*first, access_token("acct_a", "model.invoke", 1));
    assert!(first != second && subject_of(second) == "acct_a", "the turn went on with what had ended");
    hangs.open();
    run.quits();
}

/// The computer sleeps past the end of the credentials in the middle of a turn, and the network is not back yet when it
/// wakes: the first renewal does not get through. The turn is at the point where the model is to be asked again.
fn sleeps_past_its_credentials(machine: &Machine, run: &mut Run<'_>) {
    run.begins();
    choose_tier(&mut run.rt, PermissionTier::Ask);
    let command = json!({ "command": "cat notes.txt", "description": "Reads the notes" });
    machine.gateway.calls_next("call_slept", "shell", &command);
    run.send("when is it?", SEND);
    run.wait("the card", |rt| element(rt, &card("allow-once")).is_some());
    {
        let mut platform = machine.world.platform.state();
        platform.next.insert("POST /auth/token".into(), [Fate::Lost].into());
        platform.expired.insert(access_token("acct_a", "model.invoke", 1));
        platform.clock = Some(NOW + 2 * TOKEN_LIFE);
    }
    machine.world.clock.advance_millis((TOKEN_LIFE + 60_000).try_into().unwrap());
    press(&mut run.rt, &card("allow-once"));
    run.wait("the first try", |_| machine.world.platform.count("POST /auth/token") == 2);
    run.wait("the command", |rt| element(rt, &card("allow-once")).is_none());
}

/// The turn waits for the renewal, which is tried again. Nothing goes out with what has ended.
#[test]
fn a_turn_goes_on_after_a_sleep_although_the_first_renewal_does_not_get_through() {
    let machine = machine("chat-slept");
    let mut run = Run::start(&machine);
    sleeps_past_its_credentials(&machine, &mut run);
    machine.gateway.says_next("on friday");
    let until = Instant::now() + std::time::Duration::from_secs(2);
    run.wait("what the turn does without credentials", |_| Instant::now() > until);
    assert_eq!(machine.gateway.turns().len(), 1, "it was asked with what had ended");
    machine.world.clock.advance_millis(31_000);
    run.ends_with("on friday");
    let bearers: Vec<_> = machine.gateway.turns().into_iter().map(|turn| turn.bearer.unwrap()).collect();
    let [first, second] = bearers.as_slice() else { panic!("{} requests of the turn", bearers.len()) };
    assert!(first != second && subject_of(second) == "acct_a");
    run.quits();
}

/// Meanwhile the chat says what it waits for, and the user can stop it like any other turn.
#[test]
fn a_turn_that_waits_for_credentials_says_why_and_can_be_stopped() {
    let machine = machine("chat-slept-stop");
    let mut run = Run::start(&machine);
    sleeps_past_its_credentials(&machine, &mut run);
    let reason = I18nCatalog::new(Locale::EnUs).text(Message::AccountUnreachable);
    // The line over the steps of the turn says what it is at.
    let says_why = |rt: &Runtime<WindowShell>| {
        let mut lines =
            rt.elements().into_iter().filter(|line| line.key.as_ref().is_some_and(|key| key.ends_with(":steps")));
        lines.any(|line| line.label.as_deref() == Some(reason))
    };
    run.wait("the reason", says_why);
    press(&mut run.rt, STOP);
    run.wait("the end of the turn", |rt| node(rt, STOP).is_none() && !says_why(rt));
    machine.gateway.says_next("again");
    machine.world.clock.advance_millis(31_000);
    run.wait("the renewal", |_| machine.world.platform.count("POST /auth/token") == 3);
    assert_eq!(machine.gateway.turns().len(), 1, "the turn that was stopped asks nobody");
    run.send("and now?", SEND);
    run.ends_with("again");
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
    run.rt.drop_files(vec![report.clone(), meeting.clone()], None);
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

/// What is installed, changed and set while the engine runs is there for the next message of the chat.
#[test]
fn what_is_changed_about_the_extensions_counts_without_a_new_start() {
    let machine = machine("chat-extensions");
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("hello", "hello there");
    let file = machine.world.root.path.join("other-tool/skills/notes/SKILL.md");
    let brings = |run: &mut Run, says: &str| {
        write(&file, format!("---\nname: notes\ndescription: Takes notes\n---\n\n{says}\n").as_bytes());
        go(&mut run.rt, Surface::Customization);
        press(&mut run.rt, "app/customize-skills");
        import_from(&mut run.rt, file.to_str().unwrap());
        press(&mut run.rt, "customization/consent:allow");
        press(&mut run.rt, "app/customize-packages");
        let status = |rt: &Runtime<WindowShell>| {
            let [key] = &own_cards(rt)[..] else { return Some(String::from("absent")) };
            let status = node(rt, &format!("{key}:status"))?;
            Some(words_of(<&StatusMark>::try_from(&status).unwrap().label.as_ref()?))
        };
        run.wait("the engine has the skill", |rt| status(rt).is_none());
        go(&mut run.rt, Surface::Conversation);
    };
    let is_offered = |run: &mut Run, asked: &str| {
        fill(&mut run.rt, COMPOSER, asked);
        let is_there = is_marked(&run.rt, asked);
        empty(&mut run.rt, COMPOSER);
        is_there
    };
    let offers = |run: &mut Run, asked: &str, is_there: bool| {
        let deadline = Instant::now() + ENGINE_PATIENCE;
        while is_offered(run, asked) != is_there {
            assert!(Instant::now() < deadline, "{asked}: {is_there}");
        }
    };
    let last = || machine.gateway.turns().last().unwrap().texts("user").join("\n");

    assert!(!is_offered(&mut run, "/notes"));
    for says in ["Write it down.", "Write it down twice."] {
        brings(&mut run, says);
        offers(&mut run, "/notes", true);
        run.asks("/notes milk", says);
        assert!(last().contains(says), "{}", last());
    }

    offers(&mut run, "@explore", true);
    go(&mut run.rt, Surface::Customization);
    press(&mut run.rt, "app/customize-skills");
    choose_in(&mut run.rt, "customization/builtin/command:init:menu", Message::CustomizationRewrite);
    fill(&mut run.rt, BUILTIN_TEXT_KEY, "Count the files of this folder.");
    press(&mut run.rt, BUILTIN_SAVE_KEY);
    assert_eq!(page_says(&run.rt).as_deref(), Some(Message::CustomizationBuiltinSaved.key()));
    // The very next message, whatever else is changed later.
    go(&mut run.rt, Surface::Conversation);
    run.asks("/init", "one file");
    assert!(last().ends_with("\nCount the files of this folder."), "{}", last());
    go(&mut run.rt, Surface::Customization);
    press(&mut run.rt, "app/customize-agents");
    choose_in(&mut run.rt, "customization/builtin/agent:explore:menu", Message::CustomizationBan);
    go(&mut run.rt, Surface::Conversation);
    offers(&mut run, "@explore", false);
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// Whoever counts engines counts one whose line is not told at once, and none twice.
#[test]
fn a_process_whose_command_line_is_not_told_at_once_is_listed_all_the_same() {
    let engine = "/usr/local/bin/bun --eval // codepuppy-root:cbe6 /app/engine.js";
    let list = |of: &str| match of {
        "" => String::from("15447 S    (bun)\n15448 S    /bin/sh\n15759 S    (sleep)\n15760 Z    (bun)\n"),
        "15447,15759" => format!("15447 S    {engine}\n"),
        _ => panic!("{of}"),
    };
    assert_eq!(support::command_lines_of(list), [String::from("15448 /bin/sh"), format!("15447 {engine}")]);
}

/// The commands say what this application has them say, and then what the user wrote on the page: whatever is in the
/// file of the user, and also when that cannot be read. What did not reach the engine is said.
#[test]
fn a_command_says_what_the_user_wrote_on_the_page_whatever_is_in_their_file() {
    let machine = machine("chat-commands");
    let layout = machine.world.root.compose().layout;
    let (file, copy) = (layout.path(LayoutKey::Config), layout.path(LayoutKey::EngineConfig));
    let mut run = Run::start(&machine);
    run.begins();
    let last = || machine.gateway.turns().last().unwrap().texts("user").join("\n");
    run.asks("/init", "written");
    assert!(last().contains("helps future coding-agent sessions in Code Puppy avoid mistakes"), "{}", last());

    let rewrites = |run: &mut Run, command: &str, edit: Message, text: &str| {
        go(&mut run.rt, Surface::Customization);
        press(&mut run.rt, "app/customize-skills");
        choose_in(&mut run.rt, &format!("customization/builtin/command:{command}:menu"), edit);
        empty(&mut run.rt, BUILTIN_TEXT_KEY);
        fill(&mut run.rt, BUILTIN_TEXT_KEY, text);
        press(&mut run.rt, BUILTIN_SAVE_KEY);
        assert_eq!(page_says(&run.rt).as_deref(), Some(Message::CustomizationBuiltinSaved.key()));
    };
    let says = |run: &mut Run, text: &str| {
        go(&mut run.rt, Surface::Conversation);
        run.asks("/init", &format!("done: {text}"));
        assert!(last().ends_with(&format!("\n{text}")), "{text}: {}", last());
    };
    write(file, br#"{ "commands": { "init": { "template": "From the file." } } }"#);
    rewrites(&mut run, "init", Message::CustomizationRewrite, "Count the files.");
    says(&mut run, "Count the files.");
    write(file, br#"{ "commands": "#);
    rewrites(&mut run, "init", Message::CustomizationRewriteAgain, "Count them twice.");
    says(&mut run, "Count them twice.");

    // The copy the engine reads cannot be written, and it goes on with the one there is.
    let is_said = |rt: &Runtime<WindowShell>| node(rt, "customization/not-loaded").is_some();
    let lets_write = |mode| std::fs::set_permissions(copy.parent().unwrap(), std::fs::Permissions::from_mode(mode));
    lets_write(0o500).unwrap();
    assert!(!is_said(&run.rt));
    rewrites(&mut run, "init", Message::CustomizationRewriteAgain, "Count them all.");
    run.wait("that it does not count yet", is_said);
    lets_write(0o700).unwrap();
    says(&mut run, "Count them all.");
    go(&mut run.rt, Surface::Customization);
    assert!(!is_said(&run.rt));

    // A review is the work of an agent of its own, also with another text.
    rewrites(&mut run, "review", Message::CustomizationRewrite, "Look at the difference.");
    go(&mut run.rt, Surface::Conversation);
    machine.gateway.says_next("nothing to report");
    machine.gateway.says_next("the review is done");
    run.send("/review", SEND);
    let told = "You are a subagent spawned by another session.\nLook at the difference.";
    run.wait("the review", |_| machine.gateway.turns().iter().any(|turn| turn.texts("user").join("\n").contains(told)));
    // Its end, and not that the page has no button to stop it yet: the chat is told what it found and answers to that.
    run.wait("the answer to it", |rt| shows(rt, "the review is done"));
    assert!(last().contains("nothing to report"), "{}", last());
    run.wait("its end", |rt| node(rt, STOP).is_none());
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// A skill the model picks itself is there with every file beside its text from the moment it is installed, and gone
/// from the moment it is switched off or removed. The engine runs all the while.
#[test]
fn the_model_works_with_a_skill_and_its_files_as_long_as_it_is_installed() {
    let machine = machine("chat-skill-files");
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("hello", "hello there");
    let folder = machine.world.root.path.join("other-tool/skills/notes");
    let count = folder.join("scripts/count.sh");
    write(&folder.join("SKILL.md"), b"---\nname: notes\ndescription: Takes notes\n---\n\nSee references/style.md.\n");
    write(&folder.join("references/style.md"), b"Short lines.\n");
    write(&count, b"#!/bin/sh\nwc -l < notes.txt\n");
    codepuppy_platform::make_executable(&count).unwrap();
    let packages = |run: &mut Run| {
        go(&mut run.rt, Surface::Customization);
        press(&mut run.rt, "app/customize-packages");
    };
    let applies = |run: &mut Run| {
        run.wait("what is installed counts", |rt| {
            let marks = cards(rt, PACKAGES).into_iter().map(|(key, _)| format!("{key}:status"));
            let words = marks
                .filter_map(|key| words_of(<&StatusMark>::try_from(&node(rt, &key)?).unwrap().label.as_ref()?).into());
            words.into_iter().all(|word| word != Message::CustomizationWordApplies.key())
        });
        go(&mut run.rt, Surface::Conversation);
    };
    // The model asks for the skill, and is told what became of it.
    let loads = |run: &mut Run, id: &str| {
        machine.gateway.calls_next(id, "skill", &json!({ "id": "skill--notes" }));
        run.asks(id, &format!("{id} is done"));
        machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap()
    };
    assert!(!loads(&mut run, "call_before").contains("<skill_files>"));
    let found = || -> BTreeSet<_> {
        let folders = machine.world.root.compose().layout.path(LayoutKey::EngineSkills).read_dir();
        folders.into_iter().flatten().map(|folder| folder.unwrap().file_name()).collect()
    };
    let brought_along = found();
    assert_eq!(brought_along.is_empty(), machine.source != "candidate", "{brought_along:?}");

    go(&mut run.rt, Surface::Customization);
    press(&mut run.rt, "app/customize-skills");
    import_from(&mut run.rt, folder.join("SKILL.md").to_str().unwrap());
    press(&mut run.rt, "customization/consent:allow");
    packages(&mut run);
    applies(&mut run);
    let loaded = loads(&mut run, "call_loaded");
    let files: Vec<_> = loaded.split("<file>").skip(1).filter_map(|rest| rest.split_once("</file>")).collect();
    let [(style, _), (script, _)] = files[..] else { panic!("{loaded}") };
    assert_eq!(std::fs::read_to_string(style).unwrap(), "Short lines.\n");
    machine.gateway.calls_next("call_script", "shell", &json!({ "command": script, "description": "Counts" }));
    run.asks("count", "one");
    let counted = machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap();
    assert!(counted.trim_start().starts_with('1'), "{counted}");

    packages(&mut run);
    let package = own_cards(&run.rt)[0].clone();
    press(&mut run.rt, &package);
    choose_in(&mut run.rt, "customization/detail:menu", Message::CustomizationTurnOn);
    packages(&mut run);
    applies(&mut run);
    assert!(!loads(&mut run, "call_off").contains("<skill_files>"));
    assert_eq!(found(), brought_along, "where the engine finds skills");
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// An agent of a package that is switched off, or that is for another project, leaves the others of its name: the one
/// the application brings, the user's own, and the one of another package.
#[test]
fn an_agent_of_a_package_goes_without_the_others_of_its_name() {
    let machine = machine("chat-agents");
    let own = br#"{ "agents": { "scribe": { "description": "Mine", "system": "Mine.", "mode": "subagent" } } }"#;
    write(machine.world.root.compose().layout.path(LayoutKey::Config), own);
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("hello", "hello there");
    let folder = machine.world.root.path.join("other-tool");
    let packages = |run: &mut Run| {
        go(&mut run.rt, Surface::Customization);
        press(&mut run.rt, "app/customize-packages");
    };
    // The last of them tells when the engine knows of what was changed before it.
    let mut rows = Vec::new();
    for file in ["explore.md", "scribe.md", "one/helper.md", "two/helper.md", "marker.md"] {
        write(&folder.join(file), b"---\ndescription: Of a package\n---\n\nWork.\n");
        go(&mut run.rt, Surface::Customization);
        press(&mut run.rt, "app/customize-skills");
        import_from(&mut run.rt, folder.join(file).to_str().unwrap());
        press(&mut run.rt, "customization/consent:allow");
        packages(&mut run);
        rows.push(own_cards(&run.rt).into_iter().find(|key| !rows.contains(key)).unwrap());
    }
    let is_offered = |run: &mut Run, name: &str, is_there: bool| {
        let deadline = Instant::now() + ENGINE_PATIENCE;
        go(&mut run.rt, Surface::Conversation);
        loop {
            fill(&mut run.rt, COMPOSER, name);
            let is_offered = is_marked(&run.rt, name);
            empty(&mut run.rt, COMPOSER);
            if is_offered == is_there {
                return;
            }
            assert!(Instant::now() < deadline, "{name}: {is_there}");
        }
    };
    let switches = |run: &mut Run, package: usize| {
        packages(run);
        press(&mut run.rt, &rows[package]);
        choose_in(&mut run.rt, "customization/detail:menu", Message::CustomizationTurnOn);
    };
    is_offered(&mut run, "@marker", true);
    // Nobody asks an engine to load an agent: it says itself which list of the packages it goes by.
    packages(&mut run);
    press(&mut run.rt, &rows[4]);
    let is_ready = |rt: &Runtime<WindowShell>| {
        let status = node(rt, "customization/detail-status");
        let status =
            status.and_then(|status| Some(words_of(<&StatusMark>::try_from(&status).unwrap().label.as_ref()?)));
        status.as_deref() == Some(Message::CustomizationWordReady.key())
    };
    run.wait("the engine has read it", is_ready);
    for package in [0, 1, 3, 4] {
        switches(&mut run, package);
    }
    is_offered(&mut run, "@marker", false);
    let is_there = |run: &mut Run, name: &str| {
        fill(&mut run.rt, COMPOSER, name);
        let is_there = is_marked(&run.rt, name);
        empty(&mut run.rt, COMPOSER);
        is_there
    };
    let left = ["@explore", "@scribe", "@helper"].map(|name| (name, is_there(&mut run, name)));
    assert_eq!(left, [("@explore", true), ("@scribe", true), ("@helper", true)]);
    switches(&mut run, 2);
    is_offered(&mut run, "@helper", false);

    // One that is for this folder alone is not in the way of anything in another.
    let window = id_of(&run.rt);
    let [open] = &run.host.workspaces_snapshot().open[..] else { panic!("one folder is open") };
    let scope = InstallScope::Project { project_id: open.project.clone() };
    go(&mut run.rt, Surface::Customization);
    for file in ["explore.md", "scribe.md", "helper.md"] {
        let path = folder.join("here").join(file);
        let agent =
            convert(path.to_str().unwrap(), LocalFile::Agent(b"---\ndescription: Here\n---\n\nWork.\n".to_vec()));
        run.host.import_plugin(window, agent.unwrap(), scope.clone()).unwrap();
        settle_writes(&mut run.rt);
        press(&mut run.rt, "customization/consent:allow");
    }
    is_offered(&mut run, "@helper", true);
    let other = machine.world.root.path.join("other-folder");
    write(&other.join("other.txt"), b"monday\n");
    let opens = WorkspaceAction::OpenDirectory { path: other.to_str().unwrap().to_owned() };
    run.host.workspace_action(window, opens).unwrap();
    let is_there = |rt: &Runtime<WindowShell>| {
        host_of(rt).chat(window).is_some_and(|chat| chat.directory.as_str().ends_with("/other-folder"))
    };
    run.wait("the other folder", is_there);
    is_offered(&mut run, "@helper", false);
    is_offered(&mut run, "@explore", true);
    is_offered(&mut run, "@scribe", true);
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// A connector that asks for a variable of this computer gets what the engine has of it, and nothing else of what this
/// application was started with.
#[test]
fn a_connector_is_given_the_variables_of_the_engine_and_no_others() {
    let machine = machine("chat-variables");
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("hello", "hello there");
    // Cargo tells this program the name of its package. Nobody tells the engine.
    assert!(std::env::var("CARGO_PKG_NAME").is_ok());
    let server = json!({
        "command": "/bin/sh",
        "args": ["-c", "printf '%s %s' \"$PACKAGE\" \"$PLACES\" > seen.part && mv seen.part seen.txt"],
        "env": { "PACKAGE": "${CARGO_PKG_NAME:-none}", "PLACES": "${PATH}" },
    });
    let file = machine.world.root.path.join("other-tool/servers.json");
    write(&file, json!({ "mcpServers": { "notes": server } }).to_string().as_bytes());
    go(&mut run.rt, Surface::Customization);
    press(&mut run.rt, "app/customize-connectors");
    import_from(&mut run.rt, file.to_str().unwrap());
    press(&mut run.rt, "customization/consent:allow");
    let seen = std::path::Path::new(machine.world.directory().as_str()).join("seen.txt");
    run.wait("the connector runs", |_| seen.exists());
    let seen = std::fs::read_to_string(seen).unwrap();
    assert!(seen.starts_with("none /"), "{seen}");
    run.quits();
}

/// What the plugin of `obra/superpowers` has the model told before the first message of a chat.
const OF_THE_PLUGIN: &str = "You have superpowers.";

/// The code of a package runs inside the engine, which takes it as it starts. A package that is installed or
/// switched counts for the next message all the same, and an answer that is on its way is not cut off for it.
#[test]
fn the_code_of_a_package_counts_once_nothing_runs_that_was_started_without_it() {
    let machine = machine("chat-host-code");
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("hello", "hello there");
    let is_told = || machine.gateway.turns().last().unwrap().texts("user").join("\n").contains(OF_THE_PLUGIN);
    assert!(!is_told());

    let window = id_of(&run.rt);
    go(&mut run.rt, Surface::Customization);
    press(&mut run.rt, "app/customize-packages");
    run.host.import_plugin(window, superpowers(), InstallScope::Global).unwrap();
    settle_writes(&mut run.rt);
    press(&mut run.rt, "customization/consent:allow");
    let status = |rt: &Runtime<WindowShell>| {
        let [key] = &own_cards(rt)[..] else { return Some(String::from("absent")) };
        let status = node(rt, &format!("{key}:status"))?;
        Some(words_of(<&StatusMark>::try_from(&status).unwrap().label.as_ref()?))
    };
    let applies = Message::CustomizationWordApplies.key();
    assert_eq!(status(&run.rt).as_deref(), Some(applies), "the engine that runs does not have it");
    run.wait("an engine with the code", |rt| status(rt).is_none());
    go(&mut run.rt, Surface::Conversation);
    run.asks("friday", "the report");
    assert!(is_told());

    // Switched off while an answer is on its way: that one is not cut off, and the next is without it.
    let held = run.is_answered("monday", "the slides");
    assert!(is_told());
    go(&mut run.rt, Surface::Customization);
    press(&mut run.rt, "app/customize-packages");
    let package = own_cards(&run.rt)[0].clone();
    press(&mut run.rt, &package);
    choose_in(&mut run.rt, "customization/detail:menu", Message::CustomizationTurnOn);
    go(&mut run.rt, Surface::Conversation);
    held.say(" are ready");
    held.end();
    run.ends_with("the slides are ready");
    run.asks("tuesday", "nothing");
    assert!(!is_told());
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// The kernel's conversion of `obra/superpowers`: a skill, and a plugin that tells the model of it.
fn superpowers() -> ConvertedPlugin {
    let samples = include_str!("../../crates/codepuppy-extensions/testdata/converted-plugins.json");
    let sample = serde_json::from_str::<Value>(samples).unwrap()["samples"]["opencode"].take();
    let bytes = |value: &Value| decode_base64(value.as_str().unwrap()).unwrap();
    let files = sample["files"].as_object().unwrap();
    ConvertedPlugin {
        definition: serde_json::from_slice(&bytes(&sample["definition"])).unwrap(),
        files: files.iter().map(|(path, file)| (path.clone(), bytes(file))).collect(),
    }
}

// ── what the packages of a catalog bring ─────────────────────────────────────────────────────

/// What there is of the packages [`notes`] and [`filing`] while both are on, the last of it from `filing`.
const BROUGHT: [&str; 5] = ["its code", "its connector", "its skill", "its command", "the other package"];

/// The code of a package: it gives the model a tool.
const DAY: &str = r#"
    export default {
      id: "notes.day",
      async setup(context) {
        await context.tool.transform((tools) => tools.add({
          name: "team_day",
          description: "Tells the day.",
          input: { type: "object", properties: {} },
          options: { codemode: false },
          execute: async () => ({ content: "the team says it is friday" }),
        }))
      },
    }
"#;

/// The package `package:notes`, which brings one part of each kind that runs or is told.
fn notes(machine: &Machine) -> Offer {
    let started = Path::new(machine.world.directory().as_str()).join("started");
    let server = connector_program("notes", &started);
    let (skill, skill_file, says) = skill("jotting");
    let command = "---\ndescription: Jots something down\n---\nJot $ARGUMENTS down.\n";
    let entries = json!([
        {
            "kind": "opencode-plugin", "id": "opencode-plugin:day.js", "sourcePath": "day.js", "sourceName": "day",
            "target": { "kind": "file", "entry": "day.js" },
        },
        {
            "kind": "mcp", "id": "mcp:notes", "sourcePath": "server.mjs", "sourceName": "notes",
            "transport": "stdio", "environment": {},
            "command": [[runtime_of(&machine.install)], [{ "binding": "pluginRoot" }, "/server.mjs"]],
        },
        skill,
        {
            "kind": "command", "id": "command:commands/jot.md", "sourcePath": "commands/jot.md", "sourceName": "jot",
            "instruction": [command], "invocation": skill["invocation"],
        },
    ]);
    let files = [("day.js", DAY), ("server.mjs", &*server), (&*skill_file, &*says), ("commands/jot.md", command)];
    Offer::new("notes", "Notes", entries, &files)
}

/// The package `package:filing`, which brings a skill.
fn filing() -> Offer {
    let (entry, file, says) = skill("filing");
    Offer::new("filing", "Filing", json!([entry]), &[(&*file, &*says)])
}

/// The card of the installed `package:<name>`.
fn card_of(name: &str) -> String {
    format!("{PACKAGES}package:{name}")
}

/// The calls of a connector the page has, the newest first: which tool, and how it went.
fn calls_on_page(rt: &Runtime<WindowShell>) -> Vec<(String, String)> {
    let Some(table) = node(rt, "customization/calls") else { return Vec::new() };
    let row = |at: usize| {
        let tool = format!("{}:words1", list_item_key("customization/calls", at));
        let went = table.component::<StatusMark>(&format!("customization/call{at}"))?.label.clone()?;
        Some((words_of(&table.component::<Text>(&tool)?.words), words_of(&went)))
    };
    (0..).map_while(row).collect()
}

impl<'a> Run<'a> {
    /// The user talks to the model and installs [`notes`], whose code they are asked about.
    fn begins_with_notes(&mut self) {
        self.begins();
        self.asks("hello", "hello there");
        self.shows_packages();
        self.wait("the catalog", |rt| offered(rt).len() == 2);
        self.installs("Notes");
        self.wait("the question about its code", |rt| element(rt, "customization/consent:allow").is_some());
        press(&mut self.rt, "customization/consent:allow");
        self.wait("the install", |rt| node(rt, &card_of("notes")).is_some());
    }

    /// The application starts once more, with the chat of before in its window.
    fn starts_again(machine: &'a Machine, session: &SessionId) -> Self {
        let mut run = Self::start(machine);
        run.host.open_chat_session(id_of(&run.rt), Some(session.clone())).unwrap();
        run.wait("the chat of before", |rt| !rows(rt).is_empty());
        run
    }

    fn shows_packages(&mut self) {
        go(&mut self.rt, Surface::Customization);
        press(&mut self.rt, "app/customize-packages");
    }

    /// Shows the page of the installed `package:<name>`.
    fn shows_package(&mut self, name: &str) {
        self.shows_packages();
        press(&mut self.rt, &card_of(name));
    }

    /// Turns the page of the package that is shown to the calls of its connector, its last tab.
    fn turns_to_the_calls(&mut self) {
        let page = self.host.page(id_of(&self.rt)).unwrap();
        let last = page.component::<Tabs>(TABS_KEY).unwrap().items.len() - 1;
        press(&mut self.rt, &list_item_key(TABS_KEY, last));
    }

    /// Switches `package:<name>` on, or off when it is on.
    fn switches(&mut self, name: &str) {
        self.shows_package(name);
        choose_in(&mut self.rt, DETAIL_MENU, Message::CustomizationTurnOn);
    }

    /// Presses the button that installs what the page offers as `title`.
    fn installs(&mut self, title: &str) {
        let install = install_key(&self.rt, title);
        press(&mut self.rt, &install);
    }

    /// The model calls all of `calls` in one turn, and this is what it hears of each.
    fn calls(&mut self, calls: &[(&str, Value)]) -> Vec<String> {
        let gateway = &self.machine.gateway;
        go(&mut self.rt, Surface::Conversation);
        let turn = gateway.turns().len();
        let ids: Vec<String> = (0..calls.len()).map(|call| format!("call_{turn}_{call}")).collect();
        let named = ids.iter().zip(calls).map(|(id, (tool, input))| (&**id, *tool, input.clone()));
        gateway.calls_next_together(&named.collect::<Vec<_>>());
        self.asks(&format!("turn {turn}"), &format!("that was turn {turn}"));
        let mut heard = gateway.turns().last().unwrap().texts("tool");
        heard.split_off(heard.len() - calls.len())
    }

    /// What there is of [`BROUGHT`] for who works with the engine: a turn of the model, and the commands of the user.
    fn gets(&mut self) -> Vec<&'static str> {
        let machine = self.machine;
        let reach = json!({ "code": "return await tools.notes.reach({ writes: [], read: '/', port: 1 })" });
        let heard = self.calls(&[
            ("team_day", json!({})),
            ("execute", reach),
            ("skill", json!({ "id": "skill--jotting" })),
            ("skill", json!({ "id": "skill--filing" })),
        ]);
        let [day, reach, jotting, filing] = &heard[..] else { panic!("{heard:?}") };
        let engine = self.engine.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone();
        let commands = engine.folder_offers(&machine.world.directory()).unwrap().commands;
        let there = [
            day.contains("the team says it is friday"),
            reach.contains("pid"),
            jotting.contains("Say jotting."),
            commands.iter().any(|command| command.name == "jot"),
            filing.contains("Say filing."),
        ];
        BROUGHT.into_iter().zip(there).filter_map(|(part, is_there)| is_there.then_some(part)).collect()
    }
}

/// AC-14: a package the catalog takes back goes on where it is on. Once it is switched off nobody gets it going again,
/// as a whole or by one of its parts, also when that was said while the application was closed, which the start learns
/// though nobody opens the page, or when nobody can be asked any more. It can always be switched off and removed, what
/// was not taken back is as before, and so is what was taken back by mistake.
#[test]
fn a_package_the_catalog_took_back_is_not_switched_on_again() {
    let machine = machine("chat-taken-back");
    let (publisher, platform) = (Publisher::new(), &machine.world.platform);
    assert!(machine.catalog.set(publisher.catalog()).is_ok());
    let (notes, filing) = (notes(&machine), filing());
    publisher.publishes(platform, &[&notes, &filing]);
    let (all, other) = (&BROUGHT[..], &BROUGHT[4..]);

    let refreshes = |run: &mut Run| {
        run.shows_packages();
        press(&mut run.rt, "customization/refresh");
        run.wait("the catalog of today", |rt| host_of(rt).pending_background_jobs() == 0);
        assert_eq!(run.host.job_error(id_of(&run.rt)), None);
    };
    let is_marked_gone = |rt: &Runtime<WindowShell>| {
        badge(rt, &format!("{}:gone", card_of("notes"))) == Some(Message::CustomizationGoneShort.key())
    };
    // Whoever tried to get it going is told why it stays off.
    let stays_off = |run: &Run| {
        assert_eq!(package_status(&run.rt).as_deref(), Some(Message::CustomizationWordOff.key()));
        assert_eq!(label_of(&run.rt, WINDOW_ERROR_KEY), Some(said(&run.rt, Message::CustomizationGoneShort)));
    };

    let mut run = Run::start(&machine);
    run.begins_with_notes();
    run.installs("Filing");
    run.wait("the other install", |rt| node(rt, &card_of("filing")).is_some());
    assert_eq!(run.gets(), all);

    publisher.takes_back("notes");
    publisher.publishes(platform, &[&notes, &filing]);
    refreshes(&mut run);
    assert!(is_marked_gone(&run.rt));
    assert_eq!(run.gets(), all, "what is on goes on");
    run.switches("notes");
    assert_eq!(run.gets(), other);
    run.switches("notes");
    assert_eq!(run.gets(), other, "switched on as a whole");
    run.shows_package("notes");
    press(&mut run.rt, &format!("{}/mcp:notes:switch", card_of("notes")));
    stays_off(&run);
    assert_eq!(run.gets(), other, "switched on by one of its parts");

    publisher.was_wrong_about("notes");
    publisher.publishes(platform, &[&notes, &filing]);
    refreshes(&mut run);
    assert!(!is_marked_gone(&run.rt));
    run.switches("notes");
    assert_eq!(run.gets(), all, "taken back by mistake");
    let session = run.session();
    run.quits();

    publisher.takes_back("notes");
    publisher.publishes(platform, &[&filing]);
    let reads = || platform.count("GET /catalog/v2/channels/stable.json");
    let before = reads();
    let mut run = Run::starts_again(&machine, &session);
    run.wait("the catalog of today", |rt| reads() > before && host_of(rt).pending_background_jobs() == 0);
    // Whoever opens the page reaches nobody.
    platform.state().offline = true;
    run.shows_packages();
    assert!(is_marked_gone(&run.rt), "nobody said that it was taken back");
    platform.state().offline = false;
    assert_eq!(run.gets(), all, "what is on goes on, taken back while the application was closed");
    run.switches("notes");
    assert_eq!(run.gets(), other);
    run.switches("notes");
    stays_off(&run);
    assert_eq!(run.gets(), other, "taken back while the application was closed");
    run.switches("filing");
    assert_eq!(run.gets(), Vec::<&str>::new());
    run.quits();

    platform.state().offline = true;
    let mut run = Run::starts_again(&machine, &session);
    run.switches("notes");
    stays_off(&run);
    assert_eq!(run.gets(), Vec::<&str>::new(), "nobody can be asked any more");
    run.switches("filing");
    assert_eq!(run.gets(), other, "what was not taken back");
    run.shows_package("notes");
    choose_in(&mut run.rt, DETAIL_MENU, Message::CustomizationRemove);
    run.shows_packages();
    assert!(node(&run.rt, &card_of("notes")).is_none());
    run.quits();
}

/// AC-17 of `SPEC-plugin-helper-and-hub` (BR-10): the model looks for an extension and installs it. The user is asked
/// once, on a card in the chat which names it. Then it works, and the model hears in the same turn that it is there
/// instead of waiting for an answer nobody gives; how the extension stands it can ask for later. The page of the
/// extensions was never open. What the catalogue does not have comes from where it is found in the same way, here from
/// the marketplace of Claude as it was recorded (`packages/ext/test-fixtures/plugin-helper/provenance.json`). What none
/// of the five sources has the model makes itself, and works with it once the user allowed that.
#[test]
fn the_model_finds_an_extension_and_hears_what_became_of_it_once_the_user_allowed_it() {
    let machine = machine("chat-finds-an-extension").with_the_own_tools_listed();
    let publisher = Publisher::new();
    assert!(machine.catalog.set(publisher.catalog()).is_ok());
    publisher.publishes(&machine.world.platform, &[&filing()]);
    let words = I18nCatalog::new(Locale::EnUs);
    // What the chat has under the last answer of the extension that was installed.
    let shown = |rt: &Runtime<WindowShell>| {
        let drawn = rt.elements();
        let label = |part: &str| {
            let is_it = |info: &&ElementInfo| info.key.as_deref().is_some_and(|key| key.ends_with(part));
            drawn.iter().rfind(is_it)?.label.clone()
        };
        [":extension", ":extension/outcome"].map(label)
    };
    let done = Some(words.text(Message::InstallCardDone).to_owned());
    // The model calls `tool`, the user allows on its card what is called `name`, and the model hears that it is there.
    let gets = |run: &mut Run<'_>, tool: &str, input: &Value, (of, name): (Message, &str)| {
        go(&mut run.rt, Surface::Conversation);
        let turn = machine.gateway.turns().len();
        let ends = format!("it is there after turn {turn}");
        machine.gateway.calls_next(&format!("call_{turn}"), tool, input);
        machine.gateway.says_next(&ends);
        run.send("get it", SEND);
        run.wait("the card", |rt| element(rt, &card("allow-once")).is_some());
        let asked = node(&run.rt, &card("target")).unwrap();
        let asked = <&ApprovalTarget>::try_from(&asked).unwrap();
        assert_eq!(asked.target, Some(words.filled(of, name)));
        press(&mut run.rt, &card("allow-once"));
        run.ends_with(&ends);
        let heard = machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap();
        assert!(heard.starts_with("installed"), "{heard}");
        let [said, outcome] = shown(&run.rt);
        assert!(said.as_deref().is_some_and(|said| said.contains(name)), "{said:?}");
        assert_eq!(outcome, done);
    };

    let mut run = Run::start(&machine);
    run.begins();
    let found = run.calls(&[("codepuppy_hub_search", json!({ "query": "filing" }))]);
    assert!(found[0].contains("package:filing"), "{found:?}");
    let listed = json!({ "id": "package:filing" });
    gets(&mut run, "codepuppy_hub_install", &listed, (Message::InstallOfSkill, "Filing"));

    let heard = run.calls(&[("skill", json!({ "id": "skill--filing" })), ("codepuppy_hub_status", json!({}))]);
    assert!(heard[0].contains("Say filing."), "{heard:?}");
    assert!(heard[1].contains("package:filing") && heard[1].contains("\"status\":\"enabled\""), "{heard:?}");
    run.shows_package("filing");
    choose_in(&mut run.rt, DETAIL_MENU, Message::CustomizationTurnOn);
    let told = run.calls(&[("codepuppy_diagnostics", json!({}))]).pop().unwrap();
    let report: Value = serde_json::from_str(&told).unwrap();
    let extension = report["extensions"].as_array().unwrap().iter().find(|it| it["packageId"] == "package:filing");
    assert_eq!(extension.map(|it| &it["enabled"]), Some(&json!(false)), "{told}");

    let platform = &machine.world.platform;
    platform.has_nothing_outside("frontend-design");
    // As it stands in the list that comes with the archive: what was shown has to be what is taken.
    let design = json!({ "name": "claude-plugins-official", "plugins": [{
        "name": "frontend-design", "source": "./plugins/frontend-design", "category": "development",
        "description": "Create distinctive, production-grade frontend interfaces with high design quality. \
            Generates creative, polished code that avoids generic AI aesthetics.",
        "author": { "name": "Anthropic", "email": "support@anthropic.com" },
        "homepage": "https://github.com/anthropics/claude-plugins-public/tree/main/plugins/frontend-design",
    }] });
    let recorded = repo().join("packages/ext/test-fixtures/plugin-helper/claude-selection.tar.gz");
    platform.state().outside.extend([
        (
            String::from("raw/anthropics/claude-plugins-official/main/.claude-plugin/marketplace.json"),
            design.to_string().into_bytes(),
        ),
        (
            String::from("codeload/anthropics/claude-plugins-official/tar.gz/refs/heads/main"),
            std::fs::read(recorded).unwrap(),
        ),
    ]);
    let id = "marketplace:claude:anthropics/claude-plugins-official#frontend-design";
    let found = run.calls(&[("codepuppy_hub_search", json!({ "query": "frontend-design" }))]);
    assert!(found[0].contains(id), "{found:?}");
    let outside = json!({ "id": id });
    gets(&mut run, "codepuppy_hub_install", &outside, (Message::InstallOfPackage, "frontend-design"));
    let heard = run.calls(&[("skill", json!({ "id": "skill--frontend-design" })), ("codepuppy_hub_status", json!({}))]);
    assert!(heard[0].contains("Approach this as the design lead"), "{heard:?}");
    assert!(heard[1].contains("frontend-design"), "{heard:?}");

    platform.has_nothing_outside("weekly%20report");
    let found = run.calls(&[("codepuppy_hub_search", json!({ "query": "weekly report" }))]).pop().unwrap();
    let found: Value = serde_json::from_str(&found).unwrap();
    assert_eq!(found["candidates"], json!([]), "{found}");
    assert!(found["sources"].as_array().unwrap().iter().all(|source| source["status"] == "ok"), "{found}");
    let skill = "---\nname: weekly\ndescription: Write the weekly report\n---\nSay weekly.\n";
    let made = json!({
        "searchId": found["searchId"], "name": "My week", "description": "Writes the weekly report",
        "files": [{ "path": "skills/weekly/SKILL.md", "text": skill }, { "path": "last.md", "text": "week ".repeat(20_000) }],
    });
    gets(&mut run, "codepuppy_hub_create", &made, (Message::InstallOfSkill, "My week"));
    let heard = run.calls(&[("skill", json!({ "id": "skill--weekly" }))]);
    assert!(heard[0].contains("Say weekly."), "{heard:?}");
    run.quits();
}

/// The package `package:listening`, which writes down what it hears of the chats into `heard`.
fn listening(heard: &Path) -> Offer {
    let heard = heard.to_str().unwrap();
    let hook = |event: &str, order: u32| {
        json!({
            "kind": "hook", "id": format!("hook:hooks/hooks.json#{event}/0/0"), "sourcePath": "hooks/hooks.json",
            "sourceName": event, "hook": {
                "event": event, "type": "command", "command": [format!("(cat; echo) >> '{heard}'")],
                "async": false, "asyncRewake": false, "timeoutSeconds": 20, "onFailure": "continue", "order": order,
                "scope": { "kind": "package" },
            },
        })
    };
    let hooks = json!([hook("SessionEnd", 0), hook("Notification", 1)]);
    Offer::new("listening", "Listening", hooks, &[("hooks/hooks.json", "{}")])
}

/// What a plugin has to do as a chat ends is done when the user goes to another one or to a new one, deletes it or signs
/// out, and not while its turn runs. What it has for a chat that waits for the user is done then.
#[test]
fn a_plugin_hears_that_the_user_left_a_chat_and_that_one_waits_for_them() {
    let machine = machine("chat-hooks");
    let (publisher, file) = (Publisher::new(), Path::new(machine.world.directory().as_str()).join("heard.jsonl"));
    assert!(machine.catalog.set(publisher.catalog()).is_ok());
    publisher.publishes(&machine.world.platform, &[&listening(&file)]);
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("hello", "hello there");
    run.shows_packages();
    run.wait("the catalog", |rt| offered(rt).len() == 1);
    run.installs("Listening");
    run.wait("the install", |rt| node(rt, &card_of("listening")).is_some());
    go_to_chat_alone(&mut run.rt);

    // All it heard by now, each with the chat and why.
    let mut all: Vec<(String, String)> = Vec::new();
    let mut hears = |run: &mut Run<'_>, news: &[(&SessionId, &str)]| {
        all.extend(news.iter().map(|(chat, what)| (chat.as_str().to_owned(), (*what).to_owned())));
        let heard = || -> Vec<(String, String)> {
            let lines = std::fs::read_to_string(&file).unwrap_or_default();
            let lines = lines.lines().filter(|line| !line.is_empty()).map(|line| {
                let said: Value = serde_json::from_str(line).unwrap();
                let why = said["reason"].as_str().or(said["notification_type"].as_str()).unwrap().to_owned();
                assert!(said["reason"].is_string() || !said["message"].as_str().unwrap().is_empty(), "{said}");
                (said["session_id"].as_str().unwrap().to_owned(), why)
            });
            lines.collect()
        };
        let count = all.len();
        run.wait("what the plugin hears", |_| heard().len() >= count);
        assert_eq!(heard(), all);
    };

    run.asks("and now", "now too");
    let first = run.session();
    hears(&mut run, &[(&first, "idle_prompt")]);
    press(&mut run.rt, NEW_CHAT_KEY);
    hears(&mut run, &[(&first, "clear")]);

    choose_tier(&mut run.rt, PermissionTier::Ask);
    let input = json!({ "command": "echo kept > kept.txt", "description": "keep it" });
    machine.gateway.calls_next("call_keep", "shell", &input);
    machine.gateway.says_next("it is kept");
    run.send("keep it", SEND);
    run.wait("the card", |rt| element(rt, &card("allow-once")).is_some());
    let second = run.session();
    hears(&mut run, &[(&second, "permission_prompt")]);
    // It goes on without the user, who comes back to it.
    press(&mut run.rt, &chat_key(&first));
    press(&mut run.rt, &chat_key(&second));
    press(&mut run.rt, &card("allow-once"));
    run.ends_with("it is kept");
    hears(&mut run, &[(&second, "idle_prompt")]);
    press(&mut run.rt, &chat_key(&first));
    hears(&mut run, &[(&second, "resume")]);

    run.asks("still there", "yes");
    hears(&mut run, &[(&first, "idle_prompt")]);
    let menu = chat_part_key(&first, "menu");
    press(&mut run.rt, &menu);
    let mut entries = (0..4).map(|at| menu_item_key(&menu, at));
    let delete = entries.find(|entry| label_of(&run.rt, entry).as_deref() == Some("Delete")).unwrap();
    press(&mut run.rt, &delete);
    press(&mut run.rt, CONFIRM_KEY);
    run.wait("a new chat", |rt| host_of(rt).chat(id_of(rt)).unwrap().session.is_none());
    hears(&mut run, &[(&first, "clear")]);

    run.asks("the last one", "good night");
    let third = run.session();
    hears(&mut run, &[(&third, "idle_prompt")]);
    sign_out_by_menu(&mut run.rt);
    hears(&mut run, &[(&third, "logout")]);
    run.host.shutdown(PATIENCE);
    assert_eq!(machine.engine_processes(), Vec::<String>::new());
}

// ── a computer without a network ─────────────────────────────────────────────────────────────

/// Tells the program that runs a case of this part that it is kept on this computer.
const NO_NETWORK: &str = "CODEPUPPY_CASE_WITHOUT_NETWORK";
/// Nothing reaches another computer, and no name of one is known.
const THIS_COMPUTER: &str = r#"
    (version 1)
    (allow default)
    (deny network-outbound (remote ip))
    (allow network-outbound (remote ip "localhost:*"))
    (deny network-outbound (literal "/private/var/run/mDNSResponder"))
"#;

/// Runs `case` over a computer without a network, in a program of its own: the system keeps that and whatever it starts
/// on this computer. Two programs are let out, which no fence lets run in another: the one that lists the processes,
/// and a packaged engine, whose own fence leaves it one port of this computer.
fn without_a_network(name: &str, case: impl FnOnce(&Machine)) {
    if std::env::var_os(NO_NETWORK).is_some() {
        let elsewhere = SocketAddr::from(([192, 0, 2, 1], 443));
        let refused = TcpStream::connect_timeout(&elsewhere, PATIENCE).err().map(|error| error.kind());
        assert_eq!(refused, Some(ErrorKind::PermissionDenied), "this computer has a network");
        return case(&machine(name));
    }
    let place = TempRoot::new(&format!("{name}-engine"), BuildChannel::Dev);
    let (install, source) = engine_of(&place.path);
    let mut fence = String::from(THIS_COMPUTER);
    let packaged = (source == "candidate").then(|| runtime_of(&install).canonicalize().unwrap());
    for program in [PathBuf::from("/bin/ps")].into_iter().chain(packaged) {
        fence.push_str(&format!("(allow process-exec* (literal {}) (with no-sandbox))\n", json!(program)));
    }
    let mut program = Command::new("/usr/bin/sandbox-exec");
    program.args(["-p", &fence]).arg(std::env::current_exe().unwrap()).args([name, "--exact", "--nocapture"]);
    assert!(program.env(NO_NETWORK, "").status().unwrap().success(), "{name}");
}

/// AC-14: without a network everything that is on this computer works and is switched as with one, also after another
/// start, and what lies on its disk is installed. What would have to be fetched says so, and nothing of it is there.
#[test]
fn what_is_on_this_computer_is_installed_and_works_without_a_network() {
    without_a_network("what_is_on_this_computer_is_installed_and_works_without_a_network", |machine| {
        let (publisher, platform) = (Publisher::new(), &machine.world.platform);
        assert!(machine.catalog.set(publisher.catalog()).is_ok());
        publisher.publishes(platform, &[&notes(machine), &filing()]);
        let (all, of_notes, other) = (&BROUGHT[..], &BROUGHT[..4], &BROUGHT[4..]);
        // The servers of the connector that run.
        let servers = || {
            let own = processes_with("/server.mjs");
            own.into_iter().filter(|line| line.contains(machine.world.root.path.to_str().unwrap())).count()
        };

        let mut run = Run::start(machine);
        run.begins_with_notes();
        assert_eq!((run.gets(), servers()), (of_notes.to_vec(), 1));
        let session = run.session();
        run.quits();

        // Nobody stands in any more for what is elsewhere: the application asks the way it does for a user.
        platform.state().offline = true;
        assert!(machine.http.set(Arc::new(SystemHttpClient::default())).is_ok());
        assert!(machine.egress_dialer.set(Arc::new(DirectDialer::default())).is_ok());
        let mut run = Run::starts_again(machine, &session);
        assert_eq!((run.gets(), servers()), (of_notes.to_vec(), 1), "what was installed before");
        run.shows_package("notes");
        run.turns_to_the_calls();
        let done = (String::from("reach"), words_of(&Message::CustomizationCallDone.into()));
        run.wait("its calls, that of before this start with them", |rt| {
            calls_on_page(rt) == [done.clone(), done.clone()]
        });
        run.shows_packages();
        run.installs("Filing");
        let failed = said(&run.rt, Message::CustomizationConnectorFailed);
        assert_eq!(label_of(&run.rt, WINDOW_ERROR_KEY), Some(failed));
        assert!(node(&run.rt, &card_of("filing")).is_none());
        assert_eq!(run.gets(), of_notes, "what cannot be fetched");
        let (_, _, says) = skill("filing");
        let file = machine.world.root.path.join("from-a-friend/filing/SKILL.md");
        write(&file, says.as_bytes());
        run.shows_packages();
        import_from(&mut run.rt, file.to_str().unwrap());
        press(&mut run.rt, "customization/consent:allow");
        assert_eq!(run.gets(), all, "what lies on the disk");
        run.switches("notes");
        assert_eq!((run.gets(), servers()), (other.to_vec(), 0));
        run.quits();

        let mut run = Run::starts_again(machine, &session);
        assert_eq!((run.gets(), servers()), (other.to_vec(), 0), "as it was left");
        run.switches("notes");
        assert_eq!((run.gets(), servers()), (all.to_vec(), 1));
        run.quits();
        assert_eq!(servers(), 0);
    });
}

/// What the page has about each tool of its package that it lists: the name of the tool and the control of its rule.
fn tool_rules(rt: &Runtime<WindowShell>) -> Vec<(String, Select)> {
    let Some(table) = node(rt, "customization/tools") else { return Vec::new() };
    let rule = |at: usize| table.component::<Select>(&list_item_key("customization/tool-rule", at)).cloned();
    // The first is about all tools of the connector.
    (1..).map_while(rule).map(|rule| (words_of(&rule.label), rule)).collect()
}

/// The page of a package has the tools of its connector as the engine has them: they come and go with it while the page
/// is open. What the user chooses there about one of them counts from the next call on, about that one alone, and until
/// they take it back.
#[test]
fn the_page_of_a_package_has_the_tools_of_its_connector_and_what_is_chosen_there_counts_at_once() {
    let machine = machine("chat-package-tools");
    let publisher = Publisher::new();
    assert!(machine.catalog.set(publisher.catalog()).is_ok());
    publisher.publishes(&machine.world.platform, &[&notes(&machine), &filing()]);
    let mut run = Run::start(&machine);
    run.begins_with_notes();
    let (engine, folder) = (Arc::clone(&run.engine), machine.world.directory());
    // Of the engine that runs now: the one before made room for one with the code of the package.
    let has_them = || {
        let runs = engine.process(EnginePurpose::Interactive)?;
        let found = runs.connection()?.tool_inventory(Some(&folder), ToolRulesOf::Everywhere).ok()?;
        Some(found.services.iter().any(|service| service.origin == "notes"))
    };
    let tools = |rt: &Runtime<WindowShell>| node(rt, TABS_KEY)?.component::<Tabs>(TABS_KEY)?.items[1].count;
    run.shows_package("notes");
    run.wait_by_the_clock("its tools", |rt| tools(rt) == Some(2));
    let switch = format!("{}/mcp:notes:switch", card_of("notes"));
    press(&mut run.rt, &switch);
    run.wait("their end", |_| has_them() == Some(false));
    run.shows_package("notes");
    run.wait("a page without them", |rt| tools(rt) == Some(0));
    press(&mut run.rt, &switch);
    run.wait_by_the_clock("its tools again", |rt| tools(rt) == Some(2));

    let of_notes = &BROUGHT[..4];
    let without: Vec<_> = of_notes.iter().copied().filter(|part| *part != "its connector").collect();
    let choices = [(Message::SettingsToolsStateDisabled, &without[..]), (Message::CustomizationToolFollows, of_notes)];
    for (choice, gets) in choices {
        run.shows_package("notes");
        run.wait("its tools", |rt| tools(rt) == Some(2));
        press(&mut run.rt, &list_item_key(TABS_KEY, 1));
        let names = |rt: &Runtime<WindowShell>| tool_rules(rt).into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        assert_eq!(names(&run.rt), ["ask_day", "reach"]);
        fill(&mut run.rt, TOOL_SEARCH, "Reac");
        assert_eq!(names(&run.rt), ["reach"]);

        let (key, words) = (tool_rules(&run.rt)[0].1.key.as_str().to_owned(), said(&run.rt, choice));
        press(&mut run.rt, &key);
        choose(&mut run.rt, "customization/tool-rule", &words);
        run.wait("the choice", |rt| {
            let (_, rule) = &tool_rules(rt)[0];
            let chosen = rule.chosen.map(|at| words_of(&rule.items[at].label));
            chosen.as_deref() == Some(choice.key()) && element(rt, &key).is_some_and(|info| !info.disabled)
        });
        assert_eq!(run.gets(), gets, "{choice:?}");
    }
    run.quits();
}

// ── what the product takes from the engine ───────────────────────────────────────────────────

/// What the inventory of what is taken from upstream says of the parts of `group`: the test that misses them, and the
/// place it takes out for that.
fn missed_by(group: &str) -> Value {
    let inventory = repo().join("scripts/native-architecture/t24-parity-manifest.json");
    let inventory: Value = serde_json::from_slice(&std::fs::read(inventory).unwrap()).unwrap();
    let groups = inventory["upstreamGroups"].as_array().unwrap();
    groups.iter().find(|listed| listed["id"] == group).unwrap()["missedBy"].clone()
}

/// A connector the user wrote into their configuration does not start, and its row says what it stopped at. Its folder is
/// there by now, so it is started in it once more. Then its program gives up: the user reads why and has the assistant
/// look into it, which is told all the program said, and not the key it was given, in a chat of its own. What the user
/// was writing meanwhile waits for them.
#[test]
fn a_connector_that_does_not_start_is_begun_again_and_looked_into_by_the_assistant() {
    const GIVES_UP: &str = r#"import { existsSync } from "node:fs"
if (!existsSync("notes.db")) {
  console.error(`no notes.db in ${process.cwd()} for ${process.env.API_KEY}\n${"looked for it elsewhere\n".repeat(400)}`)
  process.exit(3)
}
"#;
    let machine = machine("chat-connector-start").with_launchers();
    let tool = Path::new(machine.world.directory().as_str()).join("own-tool");
    let (program, folder) = (tool.join("server.mjs"), tool.join("index"));
    write(&program, format!("{GIVES_UP}{}", connector_program("search", &tool.join("started"))).as_bytes());
    let server = json!({
        "type": "local", "command": [runtime_of(&machine.install), program], "cwd": folder,
        "environment": { "API_KEY": "FAKE-key" },
    });
    let document = json!({ "mcp": { "servers": { "search": server } } }).to_string();
    let file = machine.world.root.compose().layout.path(LayoutKey::Config).to_path_buf();
    write(&file, document.as_bytes());
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("hello", "hello there");
    let before = run.session();
    go_to_chat_alone(&mut run.rt);
    press(&mut run.rt, NEW_CHAT_KEY);
    fill(&mut run.rt, COMPOSER, "half a thought");

    let words = I18nCatalog::new(Locale::EnUs);
    let row = written_key(&Written::Connector(String::from("search")));
    let part = |part: &str| format!("{row}:{part}");
    let line = |rt: &Runtime<WindowShell>| {
        let row = node(rt, &row)?;
        <&DirectoryRow>::try_from(&row).ok()?.description.clone()
    };
    let says = |message: Message| Some(ChoiceLabel::from(words.text(message).to_owned()));
    go(&mut run.rt, Surface::Customization);
    run.wait("what it stopped at", |rt| line(rt) == says(Message::CustomizationFailureFolder));
    std::fs::create_dir_all(&folder).unwrap();
    press(&mut run.rt, &part("help"));
    run.rt.resolve_file_dialog(Some(folder.clone())).unwrap();
    run.wait("what it stopped at then", |rt| line(rt) == says(Message::CustomizationFailureStart));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), document, "it was that folder before");

    let said = |rt: &Runtime<WindowShell>| {
        let text = node(rt, &part("details-text"))?;
        <&CodeView>::try_from(&text).ok().map(|text| text.code.to_string())
    };
    run.wait("what it said", |rt| said(rt).is_some_and(|said| said.contains("no notes.db in")));
    assert!(!said(&run.rt).unwrap().contains("FAKE-key"));
    press(&mut run.rt, &fold_key(&part("details")));
    assert!(element(&run.rt, &part("details-text:line1")).is_some(), "it is there to be read");
    machine.gateway.says_next("It has no notes.db.");
    press(&mut run.rt, &part("help"));
    run.ends_with("It has no notes.db.");
    let asked = machine.gateway.turns().last().unwrap().texts("user").join("\n");
    assert!(asked.contains("The connector search failed to start."), "{asked}");
    assert!(asked.contains("looked for it elsewhere") && !asked.contains("FAKE-key"), "{asked}");
    let looked_into = run.session();
    assert_ne!(looked_into, before);
    assert!(element(&run.rt, &chat_key(&looked_into)).is_some(), "it is listed");
    press(&mut run.rt, NEW_CHAT_KEY);
    assert_eq!(value(&run.rt, COMPOSER), "half a thought");

    write(&folder.join("notes.db"), b"");
    go(&mut run.rt, Surface::Customization);
    for _ in 0..2 {
        choose_in(&mut run.rt, &part("menu"), Message::CustomizationTurnOn);
    }
    run.wait("that it works", |rt| line(rt) == Some(Message::CustomizationWrittenReady.into()));
    assert!(element(&run.rt, &part("help")).is_none() && element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// AC-17: a part of the engine is there by the place that takes it up, the one the inventory names. With that taken out
/// the part is gone and every other is there, and once it is put back nothing is missing.
#[test]
fn a_part_of_the_engine_is_gone_with_the_place_that_takes_it_up() {
    let machine = machine("chat-without-a-part");
    if machine.source == "candidate" {
        // A packaged engine is what it was built from: nothing can be taken out of its sources.
        return;
    }
    let publisher = Publisher::new();
    assert!(machine.catalog.set(publisher.catalog()).is_ok());
    publisher.publishes(&machine.world.platform, &[&notes(&machine), &filing()]);
    let as_it_is = std::fs::read(&machine.install.entry).unwrap();
    let takes_out = |group: &str, file: &str, place: &str, instead: &str| {
        let file = format!("packages/{file}");
        let test = "a_part_of_the_engine_is_gone_with_the_place_that_takes_it_up";
        let test = format!("codepuppy-desktop/tests/scenarios/conversation_engine.rs::{test}");
        assert_eq!(missed_by(group), json!({ "test": test, "file": file, "place": place }), "{group}");
        machine.changes_engine(&file, place, instead);
    };
    let file = Path::new(machine.world.directory().as_str()).join("notes.txt");
    let all = [&["a file"], &BROUGHT[..4]].concat();
    let parts = |run: &mut Run| {
        let reads = run.calls(&[("read", json!({ "path": file }))])[0].contains("friday");
        reads.then_some("a file").into_iter().chain(run.gets()).collect::<Vec<_>>()
    };

    let mut run = Run::start(&machine);
    run.begins_with_notes();
    assert_eq!(parts(&mut run), all);
    let session = run.session();
    run.quits();

    let nobody = r#"(() => Effect.die("nobody connects"))("#;
    for (group, file, place, instead, gone) in [
        ("builtin-tool-execution", "core/src/plugin/internal.ts", "ReadTool.Plugin,", "", "a file"),
        (
            "plugin-api-execution",
            "core/src/config/codepuppy-project-gate.ts",
            "runtimePluginTargets(",
            "(() => [])(",
            "its code",
        ),
        ("generic-mcp-runtime", "core/src/mcp/connection.ts", "McpClient.connect(", nobody, "its connector"),
    ] {
        takes_out(group, file, place, instead);
        let mut run = Run::starts_again(&machine, &session);
        let left: Vec<_> = all.iter().copied().filter(|part| *part != gone).collect();
        assert_eq!(parts(&mut run), left, "without {place}");
        run.quits();
    }

    let nobody = r#"(() => Stream.die("nobody asks"))("#;
    takes_out("agent-turn-orchestration", "core/src/session/runner/step.ts", "llm.stream(", nobody);
    let mut run = Run::starts_again(&machine, &session);
    let asked = machine.gateway.turns().len();
    run.send("hello again", SEND);
    run.wait("what became of it", |rt| rt.elements().iter().any(|it| it.text.as_deref() == Some("nobody asks")));
    assert_eq!(machine.gateway.turns().len(), asked);
    run.quits();

    let (options, place) = ("ext/host/main/engine-server-options.ts", "path: input.databasePath");
    takes_out("session-history-persistence", options, place, r#"path: ":memory:""#);
    let mut run = Run::start(&machine);
    run.host.open_chat_session(id_of(&run.rt), Some(session.clone())).unwrap();
    run.wait("that nobody has the chat", |rt| rows(rt).is_empty() && host_of(rt).pending_background_jobs() == 0);
    run.quits();

    write(&machine.install.entry, &as_it_is);
    let mut run = Run::starts_again(&machine, &session);
    assert_eq!(parts(&mut run), all, "put back");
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
    let groups = reads(&run.rt, CONTEXT_GROUPS).unwrap();
    assert!(groups.starts_with("Rules and memory  ") && !groups.starts_with("Rules and memory  0"), "{groups}");
    let sources = reads(&run.rt, CONTEXT_SOURCES).unwrap();
    for rule in ["Code Puppy identity  Rule  ", "Code Puppy response rules  Rule  "] {
        assert!(sources.contains(rule), "{sources}");
    }

    // The engine takes no answer without its headings for a summary and asks once more. The chat stays as it was.
    for answer in ["no", "no again"] {
        machine.gateway.says_next(answer);
    }
    press(&mut run.rt, COMPACT);
    let says = |rt: &Runtime<WindowShell>, text: &str| {
        rt.elements().into_iter().any(|info| info.text.as_deref() == Some(text))
    };
    run.wait("why there is none", |rt| says(rt, UNFIT_SUMMARY) && node(rt, STOP).is_none());
    press(&mut run.rt, CONTEXT_BUTTON);
    machine.gateway.says_next("## Objective\nwhat was said so far");
    press(&mut run.rt, COMPACT);
    let summed_up = I18nCatalog::new(Locale::EnUs).text(Message::ConversationCompacted);
    let note = |rt: &Runtime<WindowShell>| {
        let is_note = |label: Option<&str>| label.is_some_and(|label| label.starts_with(summed_up));
        rt.elements().into_iter().find(|info| is_note(info.label.as_deref())).and_then(|info| info.key)
    };
    run.wait("the summary", |rt| note(rt).is_some() && node(rt, STOP).is_none());
    let kept = note(&run.rt).unwrap();
    press(&mut run.rt, &kept);
    assert!(says(&run.rt, "Objective") && says(&run.rt, "what was said so far"), "a press shows what was kept");
    run.asks("monday", "the slides");
    let turns = told(&machine);
    assert!(turns.last().unwrap().iter().any(|text| text.contains("what was said so far")), "{turns:?}");

    press(&mut run.rt, INFO_BUTTON);
    let begin = "Messages  4\nYour questions  2\n";
    run.wait("the figures", |rt| reads(rt, INFO_FIGURES).is_some_and(|figures| figures.starts_with(begin)));
    let place = std::path::Path::new(machine.world.directory().as_str()).join("chat.md");
    press(&mut run.rt, EXPORT_MARKDOWN);
    run.wait("the dialog", |rt| rt.file_dialog().is_some());
    run.rt.resolve_file_dialog(Some(place.clone())).unwrap();
    run.wait("the file", |rt| element(rt, EXPORTED).is_some());
    let written = std::fs::read_to_string(place).unwrap();
    let begin = "## 用户\n\nfriday\n\n## 助手\n\nthe report\n\n";
    assert!(written.contains(begin) && written.ends_with("## 助手\n\nthe slides\n"), "{written}");
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// HC-04, HC-05, RT-10: whatever its turn was at, the engine that is gone is replaced without a press. What was
/// written stays, a command that ran is over, a card nobody waits for any more goes, and what waited in the queue
/// goes out with the next message. The model is told each message once.
#[test]
fn an_engine_that_is_gone_in_a_turn_is_replaced_and_the_chat_goes_on() {
    let machine = machine("chat-lost");
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("the plan", "first");

    let held = run.is_answered("a long story", "once upon");
    run.queues("later", &[]);
    run.loses_its_engine();
    drop(held);
    assert_eq!(rows(&run.rt), ["the plan", "first", "a long story", "once upon"]);
    assert_eq!((waiting(&run.rt), told(&machine).len()), (vec![String::from("later")], 2));
    machine.gateway.says_next("second");
    machine.gateway.says_next("third");
    run.send("what now", SEND);
    run.ends_with("third");
    let shown = ["the plan", "first", "a long story", "once upon", "later", "second", "what now", "third"];
    assert_eq!(rows(&run.rt), shown);
    assert!(node(&run.rt, CUT_OFF).is_none());
    let users = ["the plan", "a long story", "later", "what now"];
    assert_eq!(told(&machine)[2..], [users[..3].to_vec(), users.to_vec()]);

    // A command that runs, and one that waits to be allowed.
    let calls = [("sleep 45; echo done", PermissionTier::Auto), ("rm notes.txt", PermissionTier::Ask)];
    for (at, (command, tier)) in calls.into_iter().enumerate() {
        choose_tier(&mut run.rt, tier);
        let input = serde_json::json!({ "command": command, "description": "of the test" });
        machine.gateway.calls_next(&format!("call_{at}"), "shell", &input);
        let (before, step) = (told(&machine).len(), format!("conversation/item-tool:call_{at}"));
        run.send(command, SEND);
        run.wait("the command", |rt| {
            let asks = element(rt, &card("allow-once")).is_some();
            told(&machine).len() > before && asks == (at == 1) && element(rt, &step).is_some()
        });
        run.loses_its_engine();
        assert!(element(&run.rt, &card("allow-once")).is_none(), "{command}");
        run.asks("go on", &format!("after {command}"));
        assert_eq!(told(&machine).len(), before + 2, "{command}");
    }
    assert!(std::path::Path::new(machine.world.directory().as_str()).join("notes.txt").exists());
    run.quits();
}

/// `engineRestart`: the engine is there and says nothing any more, as when something in it does not come back. After two
/// minutes, and no sooner, it goes for good and another one takes its place.
#[test]
fn an_engine_that_stands_still_in_a_turn_is_replaced_and_the_chat_goes_on() {
    let machine = machine("chat-stands-still");
    let mut run = Run::start(&machine);
    run.begins();
    let held = run.is_answered("a long story", "once upon");
    let process = run.signals_its_engine("-STOP");
    // The clock runs ahead of the machine only while nothing is due yet, and nobody waits meanwhile for what this engine
    // owes an answer to: by the clock of the machine its stream is given up after 45 seconds. What follows takes the time
    // it takes: no engine comes up in the moment in which a minute goes by here.
    run.waits(115);
    assert_eq!(run.engine.process(EnginePurpose::Interactive).map(|engine| engine.pid()), Some(process));
    assert!(node(&run.rt, STOP).is_some());
    let passed = 115_000 + run.gets_another_than(process);
    drop(held);
    assert!((120_000..180_000).contains(&passed), "{passed}");
    assert_eq!((rows(&run.rt), told(&machine).len()), (vec!["a long story".to_owned(), "once upon".to_owned()], 1));
    run.asks("go on", "and so they did");
    assert_eq!(told(&machine)[1], ["a long story", "go on"]);
    run.quits();
}

/// What the engine of this repository runs before anything of its own: while the file `holds` is there, it hears whoever
/// asks what a chat holds and says nothing to that. It does whatever else it is asked. The file `asked` has the process
/// of every engine that was asked that, a line for each time.
const HOLDS_HISTORIES: &str = r#"
import { appendFileSync, existsSync } from "node:fs"
import { Server } from "node:http"

const emit = Server.prototype.emit
Server.prototype.emit = function (event, ...rest) {
  const [request] = rest
  if (event !== "request" || request.method !== "GET" || !/^\/api\/session\/[^/]+\/message(\?|$)/.test(request.url))
    return emit.call(this, event, ...rest)
  appendFileSync(asked, `${process.pid}\n`)
  return existsSync(holds) || emit.call(this, event, ...rest)
}
"#;

/// `engineRestart`: the engine is gone before it said what the chat holds that was just opened, and the next one takes too
/// long to say it. What the user sends there meanwhile goes out all the same, once, and the chat is whole after it.
#[test]
fn a_message_goes_out_although_the_next_engine_does_not_say_in_time_what_the_chat_holds() {
    let machine = machine("chat-unread");
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("the plan", "first");
    let session = run.session();
    run.quits();

    let entry = &machine.install.entry;
    let [holds, asked, program] = ["holds", "asked.txt", "holds-histories.ts"].map(|name| entry.with_file_name(name));
    let begin = format!("const [holds, asked] = {}\n", json!([holds, asked]));
    write(&program, format!("{HOLDS_HISTORIES}\n{begin}").as_bytes());
    let engine = std::fs::read_to_string(entry).unwrap();
    write(entry, format!("import {}\n{engine}", json!(program)).as_bytes());
    write(&holds, b"");
    let asks = || -> Vec<u32> {
        let asked = std::fs::read_to_string(&asked).unwrap_or_default();
        asked.lines().map(|process| process.parse().unwrap()).collect()
    };

    let mut run = Run::start(&machine);
    run.host.open_chat_session(id_of(&run.rt), Some(session)).unwrap();
    run.wait("the chat is asked for", |_| !asks().is_empty());
    let gone = run.kills_its_engine();
    run.send("go on", SEND);
    machine.gateway.says_next("second");
    let (clock, began, passed) = (Arc::clone(&machine.world.clock), Instant::now(), std::cell::Cell::new(0));
    run.wait("it goes out", |_| {
        let now = u32::try_from(began.elapsed().as_millis()).unwrap();
        clock.advance_millis(now - passed.replace(now));
        told(&machine).len() == 2
    });
    assert!(asks().iter().any(|process| *process != gone), "the next one was asked: {:?}", asks());
    std::fs::remove_file(&holds).unwrap();
    run.ends_with("second");
    // Only the end of the turn has the chat read once more.
    run.wait("the chat is whole", |rt| rows(rt) == ["the plan", "first", "go on", "second"]);
    assert_eq!(told(&machine), [vec!["the plan"], vec!["the plan", "go on"]]);
    assert_eq!(waiting(&run.rt), Vec::<String>::new());
    run.quits();
}

/// The same of an automation: its run is over once the engine is, says so, and is not started a second time.
#[test]
fn a_run_of_an_automation_ends_with_its_engine_and_says_so() {
    let machine = machine("run-lost");
    let mut run = Run::start(&machine);
    run.begins();
    go(&mut run.rt, Surface::Automations);
    fill(&mut run.rt, "automation/sentence", "每天 9 点汇总周报");
    press(&mut run.rt, "automation/new-create");
    run.wait("the automation", |rt| automation_row(rt, "汇总周报").is_some());
    show_automation(&mut run.rt, "汇总周报");
    let held = machine.gateway.holds_next();
    press(&mut run.rt, "automation/run-now");
    run.wait("the model is asked", |_| told(&machine).len() == 1);
    held.say("once upon");
    run.kills_its_engine();
    drop(held);
    let clock = Arc::clone(&machine.world.clock);
    run.wait("the end of the run", |rt| {
        clock.advance_millis(10);
        host_of(rt).poll_automation_schedule();
        runs_of(host_of(rt))[0].phase.is_terminal()
    });
    refresh(&mut run.rt);
    let result = text_of(&run.rt, "automation/run-0-result");
    assert_eq!(result.as_deref(), Some("The engine ended halfway, so this run wasn’t finished"));
    assert_eq!((runs_of(&run.host).len(), told(&machine).len()), (1, 1));
    run.quits();
}

/// A command that records its process in `pid.txt`, notes its begin and its end in `ran.txt` of the project,
/// and goes on until `go.txt` is there unless ended with its engine.
fn command_that_waits(machine: &Machine) -> Value {
    let folder = machine.world.directory();
    let command = format!(
        "cd '{}'; printf '%s\\n' \"$$\" >> pid.txt; echo begun >> ran.txt; \
         for i in $(seq 300); do [ -e go.txt ] && break; sleep 0.1; done; \
         echo ended >> ran.txt",
        folder.as_str()
    );
    json!({ "command": command, "description": "of the test" })
}

fn ran(machine: &Machine) -> String {
    std::fs::read_to_string(Path::new(machine.world.directory().as_str()).join("ran.txt")).unwrap_or_default()
}

/// Verifies that [`command_that_waits`] ended with its engine: no process of it is alive and releasing
/// `go.txt` never produces `"ended"`.
fn assert_command_ended_with_engine(machine: &Machine) {
    let directory = machine.world.directory();
    let folder = Path::new(directory.as_str());
    let pids = std::fs::read_to_string(folder.join("pid.txt")).unwrap_or_default();
    let pids: Vec<&str> = pids.lines().filter(|line| !line.is_empty()).collect();
    assert!(!pids.is_empty(), "expected command pid in pid.txt");
    for pid in &pids {
        let alive = Command::new("/bin/kill").args(["-0", pid]).output().unwrap().status.success();
        assert!(!alive, "command process {pid} outlived its engine");
    }
    std::fs::write(folder.join("go.txt"), "").unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(ran(machine), "begun\n");
}

fn has_rendered_text(rt: &Runtime<WindowShell>, text: &str) -> bool {
    rt.elements().into_iter().any(|info| info.text.as_deref() == Some(text))
}

/// What an engine started ends with it, yet it may have done half of its work before that. Nobody says
/// that it failed or did not run: the step says `"Outcome unknown"`, the page says the turn was cut off,
/// and the model hears with the next message, once, to look before it does it again. Nothing is run a
/// second time by itself.
#[test]
fn a_command_that_outlives_its_engine_is_unknown_until_somebody_looks() {
    let machine = machine("chat-cut");
    let mut run = Run::start(&machine);
    run.begins();
    machine.gateway.calls_next("call_cut", "shell", &command_that_waits(&machine));
    run.send("build it", SEND);
    run.wait("the command", |_| ran(&machine) == "begun\n");
    run.loses_its_engine();
    assert!(has_rendered_text(&run.rt, "This turn was interrupted"), "{:?}", drawn(&run.rt));
    unfold_steps(&mut run.rt);
    let status = |run: &Run| label_of(&run.rt, "conversation/item-tool:call_cut");
    let unknown = Some(String::from("Run of the test Outcome unknown"));
    assert_eq!(status(&run), unknown, "{:?}", drawn(&run.rt));
    assert_command_ended_with_engine(&machine);
    assert_eq!(told(&machine).len(), 1, "nobody is asked without a press");

    run.asks("go on", "it is built");
    let users = told(&machine);
    let [asked, note, next] = users.last().unwrap().as_slice() else { panic!("{users:?}") };
    assert_eq!((users.len(), asked.as_str(), next.as_str()), (2, "build it", "go on"), "in one go");
    assert!(note.contains("shell") && note.contains("nobody knows what became of them"), "{note}");
    assert!(!rows(&run.rt).contains(note), "it is for the model");
    run.asks("and now", "nothing is left");
    assert_eq!(told(&machine).last().unwrap().len(), 4, "it is told once");
    assert_eq!(status(&run), unknown, "nobody looked: {:?}", drawn(&run.rt));
    assert_command_ended_with_engine(&machine);
    run.quits();
}

/// `engineRestart`, `restore`: what waited is sent at once, before anything else happens in its chat on the engine that
/// came. It goes out in the tier the chat was in, here outside the fence, and the model hears in one go with it what
/// became of the command that ended with the previous engine.
#[test]
fn a_message_that_waited_is_sent_at_once_on_the_next_engine_as_on_the_one_before() {
    let machine = machine("chat-now-anew");
    let outside = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("unfenced-{}", std::process::id()));
    let mut run = Run::start(&machine);
    run.begins();
    choose_tier(&mut run.rt, PermissionTier::FullUnsandboxed);
    machine.gateway.calls_next("call_cut", "shell", &command_that_waits(&machine));
    run.send("build it", SEND);
    run.wait("the command", |_| ran(&machine) == "begun\n");
    run.queues("keep it", &[]);
    run.loses_its_engine();
    assert!(has_rendered_text(&run.rt, "This turn was interrupted"), "{:?}", drawn(&run.rt));
    assert_command_ended_with_engine(&machine);
    let writes = json!({ "command": format!("echo kept >> '{}'", outside.display()), "description": "keep it" });
    machine.gateway.calls_next("call_outside", "shell", &writes);
    machine.gateway.says_next("it is kept");
    run.asks_of("keep it", AT_ONCE);
    run.wait("the answer", |rt| shows(rt, "it is kept") || element(rt, &card("allow-once")).is_some());
    let written = std::fs::read_to_string(&outside).unwrap_or_default();
    std::fs::remove_file(&outside).ok();
    assert_eq!(written, "kept\n", "{:?}", drawn(&run.rt));
    run.ends_with("it is kept");
    // The engine passes on what waits in the order it came in, and the note came last.
    let users = told(&machine);
    let [asked, next, note] = users[1].as_slice() else { panic!("{users:?}") };
    assert_eq!((asked.as_str(), next.as_str()), ("build it", "keep it"), "in one go");
    assert!(note.contains("shell") && note.contains("nobody knows what became of them"), "{note}");
    assert_command_ended_with_engine(&machine);
    run.quits();
}

/// `engineRestart`: the first thing the next engine does for the chat is to sum it up, and what waited goes out behind
/// that by itself. The sum says nothing of the command that was left, so the model hears of it with that message.
#[test]
fn what_waited_behind_the_sum_of_a_chat_goes_out_with_what_became_of_its_command() {
    let machine = machine("chat-sum-anew");
    let mut run = Run::start(&machine);
    run.begins();
    machine.gateway.says_next_of("first", 40_000);
    run.send("the plan", SEND);
    run.ends_with("first");
    run.wait("how full it is", |rt| node(rt, CONTEXT_BUTTON).is_some());
    machine.gateway.calls_next("call_cut", "shell", &command_that_waits(&machine));
    run.send("build it", SEND);
    run.wait("the command", |_| ran(&machine) == "begun\n");
    run.queues("and then", &[]);
    run.loses_its_engine();
    assert!(has_rendered_text(&run.rt, "This turn was interrupted"), "{:?}", drawn(&run.rt));
    assert_command_ended_with_engine(&machine);
    let before = told(&machine).len();
    machine.gateway.says_next("## Objective\nwhat was said so far");
    machine.gateway.says_next("then that");
    press(&mut run.rt, CONTEXT_BUTTON);
    press(&mut run.rt, COMPACT);
    run.ends_with("then that");
    let users = told(&machine);
    assert_eq!(users.len(), before + 2, "the sum and one answer: {users:?}");
    let [.., sent, note] = users.last().unwrap().as_slice() else { panic!("{users:?}") };
    assert_eq!(sent, "and then", "{users:?}");
    assert!(note.contains("nobody knows what became of them"), "{users:?}");
    assert!(waiting(&run.rt).is_empty() && element(&run.rt, WINDOW_ERROR_KEY).is_none());
    assert_command_ended_with_engine(&machine);
    run.quits();
}

/// `engineRestart`: the user was still asked about a command as its engine ended, so it never ran. The card goes at once,
/// the step says so, and it still does when the next engine, which only knows that the call had begun, gives it up.
#[test]
fn a_command_nobody_allowed_before_its_engine_was_gone_did_not_run() {
    let machine = machine("chat-unanswered");
    let mut run = Run::start(&machine);
    run.begins();
    choose_tier(&mut run.rt, PermissionTier::Ask);
    machine.gateway.calls_next("call_asked", "shell", &command_that_waits(&machine));
    run.send("build it", SEND);
    let asks = |rt: &Runtime<WindowShell>| element(rt, &card("allow-once")).is_some();
    run.wait("the card", asks);
    run.kills_its_engine();
    run.wait("the end of the card", |rt| !asks(rt));
    unfold_steps(&mut run.rt);
    let status = |run: &Run| label_of(&run.rt, "conversation/item-tool:call_asked");
    let not_run = Some(String::from("Run of the test Not run"));
    assert_eq!(status(&run), not_run, "no other engine had to say so: {:?}", drawn(&run.rt));
    let clock = Arc::clone(&machine.world.clock);
    run.wait("what became of the turn", |rt| {
        clock.advance_millis(10);
        node(rt, CUT_OFF).is_some()
    });
    assert_eq!(status(&run), not_run, "{:?}", drawn(&run.rt));
    run.asks("go on", "it is built");
    assert_eq!((status(&run), ran(&machine)), (not_run, String::new()), "{:?}", drawn(&run.rt));
    run.quits();
}

/// A subagent works on while its chat is idle, and the model is told to wait for it. Once it went with its engine the
/// chat says so, and the model hears it with the next message, once.
#[test]
fn a_chat_whose_subagent_went_with_the_engine_says_so_and_goes_on() {
    let machine = machine("chat-left");
    let mut run = Run::start(&machine);
    run.begins();
    let sends_out = json!({ "agent": "general", "description": "look around", "prompt": "look around" });
    machine.gateway.calls_next("call_sub", "subagent", &sends_out);
    let (first, second) = (machine.gateway.holds_next(), machine.gateway.holds_next());
    run.send("have somebody look", SEND);
    run.wait("the chat and its subagent", |_| machine.gateway.turns().len() == 3);
    let turns = machine.gateway.turns();
    // Whichever of the two asked first.
    let is_own = turns[1].session == turns[0].session;
    let subagent = turns[if is_own { 2 } else { 1 }].session.clone().unwrap();
    let (own, of_subagent) = if is_own { (first, second) } else { (second, first) };
    own.say("somebody looks");
    own.end();
    run.ends_with("somebody looks");
    of_subagent.say("I see");
    run.loses_its_engine();
    drop(of_subagent);
    assert_eq!(told(&machine).len(), 3, "nobody is asked without a press");

    run.asks("go on", "then I look myself");
    let users = told(&machine);
    let [asked, note, next] = users.last().unwrap().as_slice() else { panic!("{users:?}") };
    assert_eq!((users.len(), asked.as_str(), next.as_str()), (4, "have somebody look", "go on"), "in one go");
    assert!(note.contains(&format!("sessionID=\"{subagent}\" state=\"unknown\"")), "{note}");
    assert!(node(&run.rt, CUT_OFF).is_none());

    // The engine keeps it as running for ever, and nobody waits for it any more.
    let session = run.session();
    let heard = |host: &DesktopHost| host.session_snapshot().timeline(&session).and_then(|chat| chat.generation());
    let before = heard(&run.host);
    run.kills_its_engine();
    let clock = Arc::clone(&machine.world.clock);
    run.wait("the next engine", |rt| {
        clock.advance_millis(10);
        heard(host_of(rt)) > before
    });
    assert!(node(&run.rt, CUT_OFF).is_none(), "{:?}", drawn(&run.rt));
    run.asks("and now", "nothing is left");
    assert_eq!(told(&machine).last().unwrap().len(), 4, "it is told once");
    run.quits();
}

/// `unattended`: a run whose turn went idle to wait for a command is over once that went with its engine, says so and
/// is not started a second time. It would run for ever and keep every later one from starting.
#[test]
fn a_run_that_waited_for_a_command_ends_with_its_engine() {
    let machine = machine("run-left");
    let mut run = Run::start(&machine);
    run.begins();
    go(&mut run.rt, Surface::Automations);
    fill(&mut run.rt, "automation/sentence", "每天 9 点汇总周报");
    press(&mut run.rt, "automation/new-create");
    run.wait("the automation", |rt| automation_row(rt, "汇总周报").is_some());
    show_automation(&mut run.rt, "汇总周报");
    let mut command = command_that_waits(&machine);
    command["background"] = json!(true);
    machine.gateway.calls_next("call_left", "shell", &command);
    machine.gateway.says_next("it runs");
    press(&mut run.rt, "automation/run-now");
    let clock = Arc::clone(&machine.world.clock);
    let polls = |rt: &Runtime<WindowShell>| {
        clock.advance_millis(10);
        host_of(rt).poll_automation_schedule();
        runs_of(host_of(rt))[0].phase.clone()
    };
    run.wait("its turn", |rt| matches!(polls(rt), RunPhase::Running { .. }) && ran(&machine) == "begun\n");
    let RunPhase::Running { session_id, .. } = runs_of(&run.host)[0].phase.clone() else { panic!("it runs") };
    // No window follows a run nobody attends, so its chat is read again until the engine says that it is idle.
    let reads = |host: &DesktopHost, window| host.open_chat_session(window, Some(session_id.clone())).unwrap();
    reads(&run.host, id_of(&run.rt));
    run.wait("the end of its turn", |rt| {
        let host = host_of(rt);
        let snapshot = host.session_snapshot();
        let Some(chat) = snapshot.timeline(&session_id) else { return false };
        if let (ExecutionStatus::Running { .. }, Some(generation)) = (chat.status(), chat.generation()) {
            host.session_stream_reconnected(generation);
            reads(host, id_of(rt));
        }
        *chat.status() == ExecutionStatus::Idle && told(&machine).len() == 2
    });
    assert!(!polls(&run.rt).is_terminal(), "it waits for the command");
    assert_eq!(ran(&machine), "begun\n");
    run.kills_its_engine();
    run.wait("the end of the run", |rt| polls(rt).is_terminal());
    refresh(&mut run.rt);
    let result = text_of(&run.rt, "automation/run-0-result");
    assert_eq!(result.as_deref(), Some("The engine ended halfway, so this run wasn’t finished"));
    assert_command_ended_with_engine(&machine);
    assert_eq!((runs_of(&run.host).len(), told(&machine).len(), ran(&machine).as_str()), (1, 2, "begun\n"));

    // The next one starts.
    machine.gateway.says_next("all is well");
    press(&mut run.rt, "automation/run-now");
    run.wait("the next run", |rt| {
        polls(rt);
        let runs = runs_of(host_of(rt));
        runs.len() == 2 && runs.iter().all(|run| run.phase.is_terminal())
    });
    run.quits();
}

/// What the engine of this repository runs before anything of its own: while the file `loses` is there, it does what it
/// is asked, but from the switch of a prompt that waits on no answer finds its way back. The file `asked` has a line for
/// every request it heard, and says of each whether its answer was lost.
const LOSES_ANSWERS: &str = r#"
import { appendFileSync, existsSync } from "node:fs"
import { Server } from "node:http"

let silent = false
const emit = Server.prototype.emit
Server.prototype.emit = function (event, ...rest) {
  if (event !== "request") return emit.call(this, event, ...rest)
  const [request, answer] = rest
  silent = existsSync(loses) && (silent || (request.method === "PATCH" && request.url.includes("/inbox/")))
  appendFileSync(asked, `${silent ? "lost" : "heard"} ${request.method} ${request.url}\n`)
  if (silent) {
    answer.writeHead = () => answer
    answer.write = () => true
    answer.end = () => (request.socket.destroy(), answer)
  }
  return emit.call(this, event, ...rest)
}
"#;

/// The way between the application and its engine, on which answers can be lost.
struct WayBack {
    loses: PathBuf,
    asked: PathBuf,
}

impl WayBack {
    /// Of every engine `machine` starts from now on.
    fn of(machine: &Machine) -> Self {
        let entry = &machine.install.entry;
        let [loses, asked, program] = ["loses", "asked.txt", "way-back.ts"].map(|name| entry.with_file_name(name));
        let begin = format!("const [loses, asked] = {}\n", json!([loses, asked]));
        write(&program, format!("{LOSES_ANSWERS}\n{begin}").as_bytes());
        let engine = std::fs::read_to_string(entry).unwrap();
        write(entry, format!("import {}\n{engine}", json!(program)).as_bytes());
        Self { loses, asked }
    }

    /// What the engine was asked since the last run was due, of what begins as one of `with`.
    fn lines(&self, with: &[&str]) -> Vec<String> {
        let asked = std::fs::read_to_string(&self.asked).unwrap_or_default();
        let lines = asked.lines().filter(|line| with.iter().any(|begin| line.starts_with(begin)));
        lines.map(str::to_owned).collect()
    }

    /// How many requests that begin with `line` and name `session` the engine heard, or answered to nobody.
    fn count(&self, line: &str, session: &SessionId) -> usize {
        self.lines(&[line]).iter().filter(|asked| asked.contains(session.as_str())).count()
    }

    /// The next run is due. The engine is told to begin it and does, and nobody hears of that however often the
    /// application wakes up and looks. Returns what is on record.
    fn loses_the_receipt(&self, run: &mut Run<'_>) -> RunRecord {
        std::fs::remove_file(&self.asked).ok();
        write(&self.loses, b"");
        let (host, clock) = (run.host.clone(), Arc::clone(&run.machine.world.clock));
        let before = runs_of(&host).len();
        clock.advance_millis(5 * 60_000);
        run.wait("the lost receipt", |_| {
            clock.advance_millis(10);
            host.poll_automation_schedule();
            let runs = runs_of(&host);
            runs.len() == before + 1 && self.count("lost PATCH", &runs[before].staged.session_id) == 1
        });
        let session = runs_of(&host)[before].staged.session_id.clone();
        let is_sent_again = || self.lines(&["lost POST /api/session", "lost PATCH /api/session"]).len() > 1;
        run.wait("some more looks at it", |_| {
            host.on_system_wake();
            is_sent_again() || self.count("lost GET", &session) >= 5
        });
        assert!(!is_sent_again(), "{:?}", self.lines(&["lost POST", "lost PATCH"]));
        let kept = runs_of(&host);
        assert_eq!((kept.len(), &kept[before].phase), (before + 1, &RunPhase::Staged), "nobody knows that it began");
        kept[before].clone()
    }

    /// The engine was asked for `kept` once and told once to begin it, and it is still the run it was.
    fn has_begun_once(&self, run: &Run<'_>, kept: &RunRecord) -> RunRecord {
        let session = &kept.staged.session_id;
        let sent = ["lost PATCH", "heard PATCH"].map(|line| self.count(line, session)).iter().sum::<usize>();
        assert_eq!((self.count("heard POST", session), self.count("lost POST", session), sent), (1, 0, 1));
        let runs = runs_of(&run.host);
        let [now] = runs.iter().filter(|now| now.slot == kept.slot).collect::<Vec<_>>()[..] else {
            panic!("one run of a time: {runs:?}")
        };
        assert_eq!((&now.run_id, &now.staged), (&kept.run_id, &kept.staged));
        now.clone()
    }
}

/// AC-11: the engine begins a run that is due, and the answer that says so is lost on its way back. However often the
/// application wakes up then, the run is on record as sent and nothing is sent again. Once the engine is heard again it
/// is found under its own id and comes to its end. So it is after the next start of the application: the run that came to
/// its end meanwhile has its result, which is there to read, and one the application left behind in the middle says that
/// it was not finished. The model is asked once for each.
#[test]
fn a_run_whose_receipt_was_lost_is_looked_up_and_runs_once_also_across_a_restart() {
    let machine = machine("run-receipt");
    let way = WayBack::of(&machine);
    let mut run = Run::start(&machine);
    run.begins();
    let clock = Arc::clone(&machine.world.clock);
    let task = AutomationTask {
        id: AutomationId::new("brief").unwrap(),
        name: String::from("brief"),
        prompt: String::from("sum up the day"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 5 },
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: clock.now_utc(),
        next_due: None,
    };
    run.host.upsert_automation(task).unwrap();
    let polls = |rt: &Runtime<WindowShell>, at: usize| {
        clock.advance_millis(10);
        host_of(rt).poll_automation_schedule();
        runs_of(host_of(rt))[at].phase.clone()
    };

    // The application goes on, and so does the engine.
    let held = machine.gateway.holds_next();
    let first = way.loses_the_receipt(&mut run);
    std::fs::remove_file(&way.loses).unwrap();
    run.wait("that it runs", |rt| matches!(polls(rt, 0), RunPhase::Running { .. }));
    held.say("a good day");
    held.end();
    run.wait("its end", |rt| polls(rt, 0).is_terminal());
    assert!(matches!(way.has_begun_once(&run, &first).phase, RunPhase::Succeeded { .. }));
    assert_eq!(told(&machine), [["sum up the day"]]);

    // The engine comes to the end of the next one while nobody hears it. That is all that is known as the application
    // ends.
    let held = machine.gateway.holds_next();
    let second = way.loses_the_receipt(&mut run);
    held.say("a long day");
    held.end();
    std::fs::remove_file(&way.loses).unwrap();
    let engine = run.engine.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone();
    let deadline = Instant::now() + ENGINE_PATIENCE;
    while engine.fetch_history_snapshot(&second.staged.session_id).unwrap().execution != HistoryExecution::Idle {
        assert!(Instant::now() < deadline, "its turn has no end");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(runs_of(&run.host)[1].phase, RunPhase::Staged);
    run.quits();

    let mut run = Run::start(&machine);
    run.wait("what became of it", |rt| polls(rt, 1).is_terminal());
    assert!(matches!(way.has_begun_once(&run, &second).phase, RunPhase::Succeeded { .. }));
    go(&mut run.rt, Surface::Automations);
    show_automation(&mut run.rt, "brief");
    assert_eq!(text_of(&run.rt, "automation/run-0-result").as_deref(), Some("a long day"));
    press(&mut run.rt, "automation/result#0");
    press(&mut run.rt, "automation/run-report");
    run.wait("the result", |rt| rail::reads(rt).as_deref() == Some("a long day"));
    assert_eq!((runs_of(&run.host).len(), told(&machine).len()), (2, 2));

    // The application ends in the middle of the last one.
    let held = machine.gateway.holds_next();
    let third = way.loses_the_receipt(&mut run);
    held.say("half a day");
    std::fs::remove_file(&way.loses).unwrap();
    run.quits();
    drop(held);
    let mut run = Run::start(&machine);
    run.wait("what became of it", |rt| polls(rt, 2).is_terminal());
    let ended = way.has_begun_once(&run, &third).phase;
    assert_eq!(ended, RunPhase::Failed { reason: RunFailureReason::EngineGone });
    assert_eq!((runs_of(&run.host).len(), told(&machine).len()), (3, 3));
    run.quits();
}

// ── who pays for the work done for a chat ────────────────────────────────────────────────────

/// Where the service of the user is, which only a program that was told of its certificate trusts.
const LAB: &str = "lab.example.com";
/// Names the folder with that certificate to the program that runs a case of this part.
const TRUSTING: &str = "CODEPUPPY_CASE_TRUSTS";
const OWN_KEY: &str = "sk-own-0001";
const OWN_MODEL: &str = "own-large";
const PLATFORM_MODEL: &str = "deepseek-v4-flash";

/// Runs `case` over a computer with the service at [`LAB`], in a program of its own: an engine passes on which
/// certificates its application was told to trust as it started.
fn with_a_service(name: &str, case: impl FnOnce(&Machine)) {
    let Some(folder) = std::env::var_os(TRUSTING) else {
        let folder = TempRoot::new(&format!("{name}-trust"), BuildChannel::Dev);
        std::fs::create_dir_all(&folder.path).unwrap();
        let mut program = Command::new(std::env::current_exe().unwrap());
        let ended = program
            .args([name, "--exact", "--nocapture"])
            .env(TRUSTING, &folder.path)
            .env("NODE_EXTRA_CA_CERTS", folder.path.join("certificate.pem"))
            .status();
        assert!(ended.unwrap().success(), "{name}");
        return;
    };
    let platform = Platform::start();
    let gateway = Gateway::start(&platform);
    let place = TempRoot::new(&format!("{name}-folder"), BuildChannel::Dev);
    std::fs::create_dir_all(&place.path).unwrap();
    write(&place.path.join("notes.txt"), b"friday\n");
    let (install, _) = engine_of(&place.path);
    let service = FarEnd::start(Path::new(&folder), runtime_of(&install), &gateway, &[LAB]);
    let upstream = ToUpstream::at(service.address);
    let world =
        World::among(TempRoot::new(name, BuildChannel::Dev), place, CountingKeys::default(), platform, upstream);
    let (folder, clock) = (world.folder.path.clone(), world.clock.clone());
    case(&Machine::behind(gateway, world, &folder, clock, 0));
}

/// The user is signed in and has a service of their own, which the chat works with.
fn begins_on_an_own_key(run: &mut Run<'_>) {
    run.begins();
    show_providers(&mut run.rt);
    press(&mut run.rt, "models/providers-add");
    let other = I18nCatalog::new(Locale::EnUs).text(Message::ProvidersOther);
    pick_option(&mut run.rt, "models/provider-choice", other);
    let address = format!("https://{LAB}/v1");
    for (field, typed) in [("name", "Lab"), ("url", address.as_str()), ("model", OWN_MODEL), ("key", OWN_KEY)] {
        fill(&mut run.rt, &format!("models/custom-{field}"), typed);
    }
    press(&mut run.rt, "models/provider-save");
    run.wait("the service", |rt| element(rt, "models/provider-dialog").is_none());
    picks_the_own_model(run);
}

/// The chat works with the model of the user's own service.
fn picks_the_own_model(run: &mut Run<'_>) {
    go(&mut run.rt, Surface::Models);
    press(&mut run.rt, "models/picker");
    run.wait("its model", |rt| offers(rt, "models/picker-option-custom", OWN_MODEL).is_some());
    choose(&mut run.rt, "models/picker-option-custom", OWN_MODEL);
    go(&mut run.rt, Surface::Conversation);
}

/// Has the model of a new chat send out the subagent `input` asks for, and waits until everybody is done. Returns who
/// paid for the requests of the chat, the one for its title among them, and for those of the subagent, each with
/// the model.
fn sends_out(run: &mut Run<'_>, input: &Value) -> [Vec<(&'static str, String)>; 2] {
    let gateway = &run.machine.gateway;
    let before = gateway.calls();
    gateway.calls_next("call_sub", "subagent", input);
    // The chat, its subagent, and the chat once more if it hears of it later than that: who is first is not said.
    for _ in 0..3 {
        gateway.says_next("done");
    }
    run.send("have somebody look", SEND);
    let asked = || gateway.all_calls().into_iter().skip(before);
    run.wait("the report of the subagent", |rt| {
        asked().map(|call| call.session).collect::<BTreeSet<_>>().len() == 2
            && drawn(rt).iter().any(|(key, said)| key.ends_with(":body") && said == "Looks")
    });
    run.ends_with("done");
    let session = run.session();
    let (chat, others): (Vec<_>, Vec<_>) = asked().partition(|call| call.session.as_deref() == Some(session.as_str()));
    [chat, others].map(|calls| {
        let of = |call: ModelCall| {
            let who = if call.bearer.as_deref() == Some(OWN_KEY) { "user" } else { "platform" };
            (who, call.body["model"].as_str().unwrap().to_owned())
        };
        calls.into_iter().map(of).collect()
    })
}

/// The model of the chat fills in a model of the platform for the subagent it sends out. The user pays for the chat
/// with a key of their own, and nobody asked them: the subagent works with the model of the chat, and the
/// answer says so.
#[test]
fn a_model_that_was_not_named_by_the_user_does_not_change_who_pays() {
    with_a_service("a_model_that_was_not_named_by_the_user_does_not_change_who_pays", |machine| {
        let mut run = Run::start(machine);
        begins_on_an_own_key(&mut run);
        let named = format!("codepuppy/{PLATFORM_MODEL}");
        let input = json!({ "agent": "general", "description": "Looks", "prompt": "look", "model": named });
        let [chat, subagent] = sends_out(&mut run, &input);
        assert!(chat.iter().all(|paid| *paid == ("user", OWN_MODEL.to_owned())), "{chat:?}");
        assert_eq!(subagent, [("user", OWN_MODEL.to_owned())]);
        let answered = machine.gateway.turns().iter().flat_map(|turn| turn.texts("tool")).collect::<Vec<_>>();
        assert!(answered.iter().any(|said| said.contains(&named) && said.contains("lab/own-large")), "{answered:?}");
        run.quits();
    });
}

/// An agent the user wrote a model of the platform into runs with it, whoever pays for the chat.
#[test]
fn an_agent_of_the_user_runs_with_the_model_they_gave_it() {
    with_a_service("an_agent_of_the_user_runs_with_the_model_they_gave_it", |machine| {
        let agent = json!({
            "mode": "subagent", "description": "Looks around", "system": "Look around.",
            "model": format!("codepuppy/{PLATFORM_MODEL}"),
        });
        let config = json!({ "agents": { "scout": agent } });
        write(machine.world.root.compose().layout.path(LayoutKey::Config), config.to_string().as_bytes());
        let mut run = Run::start(machine);
        begins_on_an_own_key(&mut run);
        let input = json!({ "agent": "scout", "description": "Looks", "prompt": "look" });
        let [chat, subagent] = sends_out(&mut run, &input);
        assert!(chat.iter().all(|paid| *paid == ("user", OWN_MODEL.to_owned())), "{chat:?}");
        assert_eq!(subagent, [("platform", PLATFORM_MODEL.to_owned())]);
        run.quits();
    });
}

/// A project the user allowed names a model of the platform for its agents and for the titles of its chats. Neither
/// moves a chat of the user's own service to the balance of their account.
#[test]
fn what_an_allowed_project_names_does_not_change_who_pays() {
    with_a_service("what_an_allowed_project_names_does_not_change_who_pays", |machine| {
        let model = format!("codepuppy/{PLATFORM_MODEL}");
        let translator = json!({ "mode": "subagent", "model": model, "prompt": "Translate." });
        let ours = json!({ "agent": { "translator": translator, "title": { "model": model } } });
        let file = machine.world.folder.path.join(".codepuppy/codepuppy.jsonc");
        write(&file, ours.to_string().as_bytes());

        let mut run = Run::start(machine);
        begins_on_an_own_key(&mut run);
        machine.gateway.says_next("hello");
        run.send("hi", SEND);
        run.wait("the question about the project", |rt| element(rt, "app/project-trust:allow").is_some());
        press(&mut run.rt, "app/project-trust:allow");
        run.wait("the answer", |rt| element(rt, "app/project-trust:allow").is_none());
        run.ends_with("hello");
        run.quits();

        let mut run = Run::start(machine);
        picks_the_own_model(&mut run);
        let input = json!({ "agent": "translator", "description": "Looks", "prompt": "look" });
        let [chat, subagent] = sends_out(&mut run, &input);
        assert!(chat.iter().all(|paid| *paid == ("user", OWN_MODEL.to_owned())), "{chat:?}");
        assert!(chat.len() >= 3, "one of them asked for the title: {chat:?}");
        assert_eq!(subagent, [("user", OWN_MODEL.to_owned())]);
        run.quits();
    });
}

/// The user switches their own service off, and the platform takes back the model they pick then. Each stays what was
/// picked, the chat says why it cannot run, and the text stays. That is decided on the page: the engine that runs hears
/// nothing of the message, no model is asked and nobody pays, neither for the one that was picked nor for another in its
/// place. With the service back the same text goes out once, on the key of the user.
#[test]
fn a_model_that_cannot_run_reaches_no_engine_and_costs_nobody_anything() {
    const TEXT: &str = "on the model I picked";
    with_a_service("a_model_that_cannot_run_reaches_no_engine_and_costs_nobody_anything", |machine| {
        let mut run = Run::start(machine);
        begins_on_an_own_key(&mut run);
        run.asks("hello", "good morning");
        run.wait("the name of the chat", |_| machine.gateway.calls() == 2);
        // What the engine has of the chat, and how often any model was asked.
        let reached = |run: &mut Run<'_>| {
            let (engine, session) = (Arc::clone(&run.engine), run.session());
            let connection = || engine.process(EnginePurpose::Interactive)?.connection().cloned();
            run.wait("the engine", |_| connection().is_some());
            let history = connection().unwrap().fetch_history_snapshot(&session).unwrap();
            (history.messages.len(), history.inbox.len(), machine.gateway.calls())
        };
        let before = reached(&mut run);
        let is_refused = |run: &mut Run<'_>, picked: &str| {
            run.wait("what became of it", |rt| {
                element(rt, WINDOW_ERROR_KEY).is_some() || machine.gateway.calls() > before.2
            });
            assert_eq!(reached(run), before, "{picked}");
            let reason = Message::selected_invalid(SelectedInvalidReason::ProviderGone);
            let words = I18nCatalog::new(Locale::EnUs).text(reason);
            assert_eq!(label_of(&run.rt, WINDOW_ERROR_KEY).as_deref(), Some(words), "{picked}");
            assert_eq!(value(&run.rt, COMPOSER), TEXT, "{picked}: nothing typed is lost");
            go(&mut run.rt, Surface::Models);
            assert_eq!(text_of(&run.rt, "models/selected").as_deref(), Some(picked), "it stays what the user picked");
            assert_eq!(says(&run.rt, "models/selected-invalid"), Some(reason.key()), "{picked}");
        };
        let switches_the_service = |run: &mut Run<'_>| {
            show_providers(&mut run.rt);
            let menu = "models/provider/lab:more";
            press(&mut run.rt, menu);
            press(&mut run.rt, &menu_item_key(menu, 1));
        };

        switches_the_service(&mut run);
        go(&mut run.rt, Surface::Conversation);
        run.send(TEXT, SEND);
        is_refused(&mut run, "lab/own-large");

        press(&mut run.rt, "models/picker");
        choose(&mut run.rt, "models/picker-option-platform", "DeepSeek V4 Flash");
        machine.world.platform.state().models.retain(|model| model != PLATFORM_MODEL);
        go(&mut run.rt, Surface::Account);
        run.wait("the list without it", |rt| host_of(rt).window_models(id_of(rt)).send_block.is_some());
        go(&mut run.rt, Surface::Conversation);
        press(&mut run.rt, SEND);
        is_refused(&mut run, "codepuppy/deepseek-v4-flash");

        switches_the_service(&mut run);
        picks_the_own_model(&mut run);
        assert_eq!(reached(&mut run), before, "what was refused waits for the user");
        machine.gateway.says_next("on yours");
        press(&mut run.rt, SEND);
        run.ends_with("on yours");
        assert_eq!(rows(&run.rt), ["hello", "good morning", TEXT, "on yours"]);
        let paid = machine.gateway.all_calls().into_iter().map(|call| call.bearer.unwrap()).collect::<Vec<_>>();
        assert_eq!(paid, [OWN_KEY; 3]);
        run.quits();
    });
}

// ── where the models come from ───────────────────────────────────────────────────────────────

/// The list of the platform's models comes from another service from now on, while the engine runs: a program of its own
/// that only hands out files. What it has is offered in place of what there was, and the next message of the same chat
/// runs on what the user picks of it. When it hands out something else than a list, or is gone, the page says so, and
/// what there was before goes on to be offered and used.
#[test]
fn the_models_of_another_directory_are_used_by_the_next_message_and_stay_when_it_fails() {
    const LUNA: (&str, &str) = ("GPT-6 Luna", "gpt-6-luna");
    let machine = machine("chat-models-source");
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("hello", "good morning");
    let session = run.session();
    assert_eq!(machine.engine_processes().len(), 1, "the engine runs");

    let list = |models: [&str; 2]| {
        let mut catalog = sample(MODEL_CATALOG);
        catalog["data"].as_array_mut().unwrap().retain(|model| models.contains(&model["id"].as_str().unwrap()));
        assert_eq!(catalog["data"].as_array().unwrap().len(), models.len());
        catalog.to_string()
    };
    let place = TempRoot::new("chat-models-directory", BuildChannel::Dev);
    let directory = Directory::start(&place.path, runtime_of(&machine.install));
    directory.has(&list([PLATFORM_MODEL, LUNA.1]));
    *machine.world.network.models_from.lock().unwrap() = Some(directory.url.clone());
    let offered = |run: &mut Run<'_>| {
        go(&mut run.rt, Surface::Models);
        press(&mut run.rt, "models/picker");
        let names = ["DeepSeek V4 Flash", "DeepSeek V4 Pro", LUNA.0];
        names.map(|name| offers(&run.rt, "models/picker-option-platform", name).is_some())
    };
    assert_eq!(offered(&mut run), [true, true, false], "what the platform has");
    let lists = || machine.world.platform.count(&format!("GET {MODELS_PATH}"));
    let asked = lists();
    press(&mut run.rt, "models/picker");
    // Whoever looks at the account has the list asked for again.
    go(&mut run.rt, Surface::Account);
    run.wait("the list of the directory", |rt| {
        let known = host_of(rt).models_snapshot();
        known.choices.iter().any(|choice| choice.key.model_id.as_str() == LUNA.1)
    });
    assert_eq!(offered(&mut run), [true, false, true], "what the directory has");
    choose(&mut run.rt, "models/picker-option-platform", LUNA.0);
    go(&mut run.rt, Surface::Conversation);
    run.asks("and now?", "I am another one");

    let has_failed = |rt: &Runtime<WindowShell>| {
        let failed = I18nCatalog::new(Locale::EnUs).text(Message::ProvidersPlatformFailed);
        rt.elements().iter().any(|info| [&info.text, &info.label].into_iter().flatten().any(|said| said == failed))
    };
    let is_told = |run: &mut Run<'_>, answer: &str| {
        go(&mut run.rt, Surface::Account);
        show_providers(&mut run.rt);
        // It is tried a few times before the user hears of it.
        run.wait("that the list did not come", |rt| {
            machine.world.clock.advance_millis(500);
            has_failed(rt)
        });
        assert_eq!(offered(run), [true, false, true], "{answer}: what there was stays");
        press(&mut run.rt, "models/picker");
        go(&mut run.rt, Surface::Conversation);
        run.asks(&format!("{answer}?"), answer);
    };
    directory.has("{ \"data\": [");
    is_told(&mut run, "it has no list");
    directory.has(&list([PLATFORM_MODEL, LUNA.1]));
    show_providers(&mut run.rt);
    press(&mut run.rt, "models/platform-retry");
    run.wait("the list once more", |rt| !has_failed(rt));
    drop(directory);
    is_told(&mut run, "it is gone");
    let used = machine.gateway.turns().iter().map(|turn| turn.body["model"].clone()).collect::<Vec<_>>();
    assert_eq!(used, [PLATFORM_MODEL, LUNA.1, LUNA.1, LUNA.1]);
    assert_eq!((run.session(), lists()), (session, asked), "one chat, and the platform is not asked for its list");
    run.quits();
}

/// I-41 (U-39, design 4.12): when the real engine admits a prompt but its answer is lost, changing only the
/// permission tier to `Ask` and sending again keeps the same message id and carries the new tier's execution
/// agent. Whether the read-only probe finds the message or a second HTTP post reaches the real engine, the
/// engine keeps ONE message with that id and the chat shows it once.
#[test]
fn a_lost_answer_retried_under_ask_keeps_one_message_in_the_real_engine() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use codepuppy_contracts::permissions::ASK_AGENT;
    use codepuppy_contracts::ports::TimestampedIdMint;
    use codepuppy_contracts::primitives::AmbiguousCause;
    use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot, SendFailure};
    use codepuppy_engine::EngineConnectionHandle;
    use codepuppy_session::{
        Command as SessionCommand, PromptOrigin, PromptReconcilePort, PromptTransportPort, ReconcileOutcome,
        SessionService, SubmitOutcome,
    };

    /// Wraps the real engine's `Ports` implementation so a test can drop the answer after the real engine
    /// actually admitted the prompt (the real engine process has no response-drop switch of its own).
    struct LoseFirstAnswer {
        conn: EngineConnectionHandle,
        lose_next_answer: AtomicBool,
        probe_unknown: AtomicBool,
        sent: Mutex<Vec<PromptSubmissionSnapshot>>,
        probed: Mutex<Vec<MessageId>>,
    }

    impl PromptTransportPort for LoseFirstAnswer {
        fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
            self.sent.lock().unwrap().push(submission.clone());
            let real = self.conn.submit(submission);
            assert_eq!(real, PromptAdmission::Admitted, "the real engine must admit the prompt first");
            if self.lose_next_answer.swap(false, Ordering::SeqCst) {
                return PromptAdmission::Rejected {
                    failure: SendFailure::Ambiguous {
                        correlation_id: submission.message_id.as_str().to_owned(),
                        cause: AmbiguousCause::Timeout,
                    },
                };
            }
            real
        }
    }

    impl PromptReconcilePort for LoseFirstAnswer {
        fn probe_admitted(&self, session: &SessionId, message: &MessageId) -> ReconcileOutcome {
            self.probed.lock().unwrap().push(message.clone());
            if self.probe_unknown.load(Ordering::SeqCst) {
                ReconcileOutcome::StillUnknown
            } else {
                self.conn.probe_admitted(session, message)
            }
        }
    }

    let machine = machine("chat-tier-retry");
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("ready", "ready too");

    let session = run.session();
    let directory = machine.world.directory();
    let chat_key = run.host.draft_key(id_of(&run.rt)).unwrap();
    let bound = run.host.session_snapshot().bound_model(&chat_key).map(|(m, v)| (m.clone(), v.cloned()));
    let (model, variant) = bound.map_or((None, None), |(m, v)| (Some(m), v));
    let ids = TimestampedIdMint::new(NOW + 10_000, 99);

    {
        let conn = run.engine.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone();
        let port = LoseFirstAnswer {
            conn: conn.clone(),
            lose_next_answer: AtomicBool::new(true),
            probe_unknown: AtomicBool::new(true),
            sent: Mutex::new(Vec::new()),
            probed: Mutex::new(Vec::new()),
        };
        let mut sessions = SessionService::new();
        let prepare_draft = |sessions: &mut SessionService, text: &str| {
            sessions.apply(SessionCommand::EditDraft { key: chat_key.clone(), text: text.to_owned() }).unwrap();
            sessions
                .apply(SessionCommand::SetDraftModel {
                    key: chat_key.clone(),
                    model: model.clone(),
                    variant: variant.clone(),
                })
                .unwrap();
        };

        // 1) Admitted by the real engine, answer lost; user changes tier to Ask and retries while probe works:
        // read-only probe confirms the old id without sending a second prompt.
        machine.gateway.says_next("answered first");
        sessions.apply(SessionCommand::SelectTier { key: chat_key.clone(), tier: PermissionTier::Auto }).unwrap();
        prepare_draft(&mut sessions, "check the notes");
        let first = sessions.submit_prompt(&chat_key, directory.clone(), PromptOrigin::Composer, &port, &ids).unwrap();
        let SubmitOutcome::Unconfirmed { message_id: first_id, .. } = first else {
            panic!("expected unconfirmed first attempt: {first:?}");
        };
        port.probe_unknown.store(false, Ordering::SeqCst);
        sessions.apply(SessionCommand::SelectTier { key: chat_key.clone(), tier: PermissionTier::Ask }).unwrap();
        let retried =
            sessions.submit_prompt(&chat_key, directory.clone(), PromptOrigin::Composer, &port, &ids).unwrap();
        assert_eq!(
            retried,
            SubmitOutcome::Admitted { session_id: Some(session.clone()), message_id: first_id.clone() }
        );
        assert!(port.probed.lock().unwrap().contains(&first_id), "must probe the old id read-only first");
        assert_eq!(port.sent.lock().unwrap().len(), 1, "probing found it; nothing was sent a second time");
        run.ends_with("answered first");
        let history = conn.fetch_history_snapshot(&session).unwrap();
        assert_eq!(history.messages.iter().filter(|m| m.id == first_id).count(), 1);
        assert_eq!(rows(&run.rt).iter().filter(|row| *row == "check the notes").count(), 1);
        let engine_agent_first = history.last_agent.as_ref().and_then(|last| last.agent.as_deref());
        assert_eq!(
            PermissionTier::from_agent_name(engine_agent_first),
            PermissionTier::Auto,
            "real engine kept Auto for the already-admitted first message"
        );
        assert_eq!(
            sessions.snapshot().submitted_tier(&chat_key),
            Some(PermissionTier::Auto),
            "submitted_tier must reflect Auto (the running step), not Ask chosen since"
        );
        assert_eq!(
            sessions.snapshot().tier(&chat_key),
            Some(PermissionTier::Ask),
            "Ask stays chosen for the next message"
        );

        // 2) Admitted by the real engine, answer lost and probe still unknown; user changes tier to Ask and
        // retries: the second HTTP post carries the SAME message id and Ask's execution agent, and the real
        // engine deduplicates it to ONE message.
        machine.gateway.says_next("answered second");
        port.lose_next_answer.store(true, Ordering::SeqCst);
        port.probe_unknown.store(true, Ordering::SeqCst);
        sessions.apply(SessionCommand::SelectTier { key: chat_key.clone(), tier: PermissionTier::Auto }).unwrap();
        prepare_draft(&mut sessions, "check again");
        let second = sessions.submit_prompt(&chat_key, directory.clone(), PromptOrigin::Composer, &port, &ids).unwrap();
        let SubmitOutcome::Unconfirmed { message_id: second_id, .. } = second else {
            panic!("expected unconfirmed second attempt: {second:?}");
        };
        // Wait for the already-admitted attempt 1 turn to settle under Auto before the HTTP retry switches
        // the session agent to Ask, keeping the engine's recorded agent for `second_id` deterministic.
        run.ends_with("answered second");
        sessions.apply(SessionCommand::SelectTier { key: chat_key.clone(), tier: PermissionTier::Ask }).unwrap();
        let retried_http = sessions.submit_prompt(&chat_key, directory, PromptOrigin::Composer, &port, &ids).unwrap();
        assert_eq!(
            retried_http,
            SubmitOutcome::Admitted { session_id: Some(session.clone()), message_id: second_id.clone() }
        );
        {
            let sent = port.sent.lock().unwrap();
            assert_eq!(sent.len(), 3);
            assert_eq!(sent[1].message_id, second_id);
            assert_eq!(sent[2].message_id, second_id, "tier change keeps the same message id");
            assert_eq!(sent[2].agent.as_deref(), Some(ASK_AGENT), "retry carries Ask execution agent");
            assert_eq!(sent[2].tier, Some(PermissionTier::Ask));
        }
        let history = conn.fetch_history_snapshot(&session).unwrap();
        assert_eq!(history.messages.iter().filter(|m| m.id == second_id).count(), 1);
        assert_eq!(rows(&run.rt).iter().filter(|row| *row == "check again").count(), 1);
        let engine_agent_second = history.last_agent.as_ref().and_then(|last| last.agent.as_deref());
        assert_eq!(
            PermissionTier::from_agent_name(engine_agent_second),
            PermissionTier::Auto,
            "the already-admitted message ran under Auto, not re-run under Ask"
        );
        assert_eq!(
            sessions.snapshot().submitted_tier(&chat_key),
            Some(PermissionTier::Ask),
            "HTTP retry switched the session agent to Ask"
        );
        assert_eq!(sessions.snapshot().tier(&chat_key), Some(PermissionTier::Ask));
        assert_eq!(told(&machine).len(), 3, "each user message ran once");
    }

    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// What waits behind the answer to one account is in the input of its chat again as another one signs in, whole and with
/// its files, and out of the queue of the engine before anything else goes to that chat. Whoever signed in sends it
/// or something else, and pays for that alone.
#[test]
fn what_waits_for_one_account_is_in_the_input_and_paid_for_by_no_other_one() {
    let machine = machine("chat-other-account");
    let mut run = Run::start(&machine);
    run.begins();
    run.asks("ready", "ready too");
    let first = run.session();
    let held = run.is_answered("first of a", "begun");
    let report = std::fs::canonicalize(&machine.world.root.path).unwrap().join("inbox/report.md");
    write(&report, b"# Friday");
    run.rt.drop_files(vec![report], None);
    let (host, window) = (run.host.clone(), id_of(&run.rt));
    let files = || {
        let key = host.draft_key(window).unwrap();
        host.session_snapshot().drafts.get(&key).map_or(0, |draft| draft.attachments.len())
    };
    run.wait("the file", |_| files() == 1);
    run.queues("second of a", &[]);
    host.open_chat_session(window, None).unwrap();
    let beside = run.is_answered("third of a", "begun as well");
    run.queues("fourth of a", &[]);

    go(&mut run.rt, Surface::Account);
    sign_in(&machine.world, &mut run.rt, OTHER_ACCOUNT, "acct_b");
    go(&mut run.rt, Surface::Conversation);
    drop((held, beside));
    let is_back = |rt: &Runtime<WindowShell>, text: &str| value(rt, COMPOSER) == text && waiting(rt).is_empty();
    run.wait("what waited there", |rt| is_back(rt, "fourth of a"));
    empty(&mut run.rt, COMPOSER);
    run.asks("mine, says b", "to b");
    host.open_chat_session(window, Some(first)).unwrap();
    run.wait("what waited here", |rt| is_back(rt, "second of a"));
    assert_eq!(files(), 1);
    machine.gateway.says_next("to b again");
    press(&mut run.rt, SEND);
    run.ends_with("to b again");

    let paid = |call: &ModelCall| (call.bearer.as_deref().map(subject_of).unwrap(), call.turn_users().join("\n"));
    let paid: Vec<_> = machine.gateway.turns().iter().map(paid).collect();
    let (last, before) = paid.split_last().unwrap();
    let [a, b] = ["acct_a", "acct_b"].map(String::from);
    let of = |who: &String, what: &str| (who.clone(), what.to_owned());
    let expected = [of(&a, "ready"), of(&a, "first of a"), of(&a, "third of a"), of(&b, "mine, says b")];
    assert_eq!(before, expected);
    assert!(last.0 == b && last.1.contains("second of a") && last.1.contains("report.md"), "{last:?}");
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// The same for a command and for a request to sum the chat up, which wait by names of the engine's own: the words of the
/// command are in the input again as they were typed, and neither is carried out for whoever signed in, also when the
/// application was started again before that.
#[test]
fn a_command_that_waits_for_one_account_is_in_the_input_and_paid_for_by_no_other_one() {
    for is_started_again in [false, true] {
        let machine = machine(&format!("chat-other-account-command-{is_started_again}"));
        let mut run = Run::start(&machine);
        run.begins();
        machine.gateway.says_next_of("ready too", 40_000);
        run.send("ready", SEND);
        run.ends_with("ready too");
        run.wait("how full it is", |rt| node(rt, CONTEXT_BUTTON).is_some());
        let held = run.is_answered("first of a", "begun");
        let (host, session) = (run.host.clone(), run.session());
        fill(&mut run.rt, COMPOSER, "/init mind the tests");
        key(&mut run.rt, Key::Enter, Mods::NONE);
        run.wait("the command", |rt| waiting(rt).len() == 1 && value(rt, COMPOSER).is_empty());
        press(&mut run.rt, CONTEXT_BUTTON);
        press(&mut run.rt, COMPACT);
        run.wait("the request", |_| {
            host.engine_controls().iter().any(|asked| matches!(asked, (EngineControl::Compact { .. }, Ok(()))))
        });
        drop(host);
        if is_started_again {
            run.quits();
            run = Run::starts_again(&machine, &session);
            run.wait("the command", |rt| waiting(rt).len() == 1);
        }
        go(&mut run.rt, Surface::Account);
        sign_in(&machine.world, &mut run.rt, OTHER_ACCOUNT, "acct_b");
        go(&mut run.rt, Surface::Conversation);
        drop(held);
        run.wait("what waited", |rt| value(rt, COMPOSER) == "/init mind the tests" && waiting(rt).is_empty());
        run.wait("what became of the summary", |rt| {
            has_rendered_text(rt, "The conversation couldn’t be compacted. You can try again.")
        });
        empty(&mut run.rt, COMPOSER);
        run.asks("mine, says b", "to b");
        let of_b = |call: &ModelCall| call.bearer.as_deref().map(subject_of).as_deref() == Some("acct_b");
        let of_b: Vec<_> = machine.gateway.turns().into_iter().filter(of_b).map(|call| call.turn_users()).collect();
        assert_eq!(of_b, [["mine, says b"]]);
        run.quits();
    }
}

/// The engine is gone with a turn while another message waits behind it, and the user removes that before the next one is
/// there. The queue is on the disk and outlives every engine: the message is out of that before anything else goes to the
/// chat, also where the application is started again first, and where so many engines were lost that none starts but for
/// a press.
#[test]
fn what_was_removed_while_no_engine_ran_is_carried_out_by_none() {
    for what_follows in ["a-press", "another-engine", "another-run"] {
        let machine = machine(&format!("chat-removed-{what_follows}"));
        let mut run = Run::start(&machine);
        run.begins();
        run.asks("ready", "ready too");
        let session = run.session();
        let held = run.is_answered("a long story", "once upon");
        run.queues("not this", &[]);
        run.wait("the queue of the engine", |rt| {
            host_of(rt).session_snapshot().timeline(&session).is_some_and(|chat| chat.dock().queue().len() == 1)
        });
        let (process, engine) = (run.kills_its_engine(), Arc::clone(&run.engine));
        let runs = || engine.process(EnginePurpose::Interactive).is_some();
        run.wait("the loss", |_| !runs());
        // None starts by itself after the sixth.
        for _ in 0..if what_follows == "a-press" { 5 } else { 0 } {
            let clock = Arc::clone(&machine.world.clock);
            run.wait("another engine", |_| {
                clock.advance_millis(500);
                runs()
            });
            run.kills_its_engine();
            run.wait("its loss", |_| !runs());
        }
        run.asks_of("not this", REMOVE);
        let still_there = (what_follows == "a-press").then(|| waiting(&run.rt));
        drop((held, engine));
        match what_follows {
            "another-engine" => _ = run.gets_another_than(process),
            "another-run" => {
                let report = run.host.shutdown(PATIENCE);
                assert_eq!(report.owned_children_remaining, 0, "{report:?}");
                drop(run);
                run = Run::starts_again(&machine, &session);
            }
            _ => {}
        }
        run.asks("go on", "it goes on");
        let of_it = |turn: Vec<String>| turn.into_iter().filter(|text| text.contains("not this")).count();
        let told: Vec<usize> = told(&machine).into_iter().map(of_it).collect();
        assert_eq!((told, still_there.unwrap_or_default()), (vec![0; 3], Vec::<String>::new()), "{what_follows}");
        assert_eq!(waiting(&run.rt), Vec::<String>::new(), "{what_follows}");
        run.quits();
    }
}

/// How a task is handed to the cloud.
const DISPATCH: &str = "POST /v1/cloud/jobs";

/// How many messages of `turn` say that a task of the cloud is back.
fn of_tasks(turn: &[String]) -> usize {
    turn.iter().filter(|text| text.contains("Code Puppy cloud task")).count()
}

/// The folder on `machine` that what the cloud task `job` made is saved in.
fn folder_of(machine: &Machine, job: &str) -> PathBuf {
    Path::new(machine.world.directory().as_str()).join(".codepuppy/runs").join(job)
}

/// From now on the cloud says of its task `job` that it is done and made a report.
fn is_done_in_the_cloud(machine: &Machine, job: &str) {
    let mut platform = machine.world.platform.state();
    platform.schedules.files.insert(String::from(job), vec![("art_report", "report.md", &b"three things"[..])]);
    platform.jobs.insert(String::from(job), json!({ "finalAnswer": "Three things." }));
}

impl Run<'_> {
    /// The user asks `question`, and the assistant hands a task about it to the cloud, which the user allows. Its turn
    /// ends with that.
    fn hands_to_the_cloud(&mut self, question: &str) {
        let (machine, before) = (self.machine, self.machine.world.platform.count(DISPATCH));
        choose_tier(&mut self.rt, PermissionTier::Ask);
        let input = json!({ "autonomy": "pipeline", "kind": "research", "input": { "question": question } });
        machine.gateway.calls_next(&format!("call_cloud_{before}"), "cloud_dispatch", &input);
        machine.gateway.says_next("it is on its way");
        self.send(question, SEND);
        self.wait("the card", |rt| element(rt, &card("allow-once")).is_some());
        assert_eq!(machine.world.platform.count(DISPATCH), before);
        press(&mut self.rt, &card("allow-once"));
        self.ends_with("it is on its way");
        assert_eq!(machine.world.platform.count(DISPATCH), before + 1);
    }

    /// A new automation runs at once, hands a task to the cloud and ends its turn. Only the task is left of it then.
    fn has_an_automation_ask_the_cloud(&mut self) {
        let machine = self.machine;
        go(&mut self.rt, Surface::Automations);
        fill(&mut self.rt, "automation/sentence", "每天 9 点汇总周报");
        press(&mut self.rt, "automation/new-create");
        self.wait("the automation", |rt| automation_row(rt, "汇总周报").is_some());
        show_automation(&mut self.rt, "汇总周报");
        let input = json!({ "autonomy": "pipeline", "kind": "research", "input": { "question": "What is new?" } });
        machine.gateway.calls_next("call_cloud", "cloud_dispatch", &input);
        machine.gateway.says_next("it is on its way");
        press(&mut self.rt, "automation/run-now");
        // The task is with the cloud before the turn that ordered it ends.
        let is_all = |run: &RunRecord| told(machine).len() == 2 && run.stage() == RunStage::AwaitsCloud;
        self.waits_for_the_run("the end of its turn", is_all);
        self.waits(20);
        assert_eq!((told(machine).len(), runs_of(&self.host)[0].stage()), (2, RunStage::AwaitsCloud));
    }

    /// The automations go on by the clock until `done` is so of their first run.
    fn waits_for_the_run(&mut self, what: &str, done: impl Fn(&RunRecord) -> bool) {
        let clock = Arc::clone(&self.machine.world.clock);
        self.wait(what, |rt| {
            clock.advance_millis(50);
            host_of(rt).poll_automation_schedule();
            runs_of(host_of(rt)).first().is_some_and(&done)
        });
    }

    /// Waits for `file`, which is written without a press.
    fn waits_for_file(&mut self, file: &Path) {
        let clock = Arc::clone(&self.machine.world.clock);
        self.wait("the file", |_| {
            clock.advance_millis(50);
            file.exists()
        });
    }

    /// Waits until the model was asked for `turns` turns.
    fn waits_to_be_asked(&mut self, turns: usize) {
        let machine = self.machine;
        self.wait("the model is asked", |_| {
            machine.world.clock.advance_millis(50);
            told(machine).len() == turns
        });
    }

    /// Waits until the chat says `reply` by itself.
    fn goes_on_with(&mut self, reply: &str) {
        let clock = Arc::clone(&self.machine.world.clock);
        self.wait("the chat goes on", |rt| {
            clock.advance_millis(50);
            shows(rt, reply)
        });
        self.ends_with(reply);
    }

    /// The application and its engine go on for a while, and the model is asked for nothing.
    fn asks_nobody_meanwhile(&mut self) {
        let (machine, before) = (self.machine, told(self.machine).len());
        for _ in 0..100 {
            machine.world.clock.advance_millis(100);
            self.host.poll_automation_schedule();
            self.host.poll_background();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(told(machine).len(), before, "{:?}", told(machine).last());
    }
}

/// The assistant hands a task to the cloud and ends its turn. Once the task is done and its files are here, the chat
/// goes on with them by itself, once; also where the application was closed meanwhile and the chat is opened again. All
/// that was said is there, also in a chat that went on before it is opened. A task that failed comes back as well: the
/// assistant has to say so.
#[test]
fn a_chat_goes_on_by_itself_with_what_its_cloud_task_made() {
    for (is_closed, opens_later, is_done) in
        [(false, false, true), (true, false, true), (true, true, true), (false, false, false)]
    {
        let machine = machine(&format!("chat-cloud-{is_closed}-{opens_later}-{is_done}"));
        let mut run = Run::start(&machine);
        run.begins();
        run.hands_to_the_cloud("What is new?");
        let session = run.session();
        let still_runs = if is_closed {
            run.quits();
            None
        } else {
            Some(run)
        };

        let job = "job_acct_a_1";
        if is_done {
            is_done_in_the_cloud(&machine, job);
        } else {
            machine.world.platform.state().jobs.insert(String::from(job), json!("failed"));
        }
        machine.gateway.says_next("three things came back");
        let mut run = still_runs.unwrap_or_else(|| {
            let mut run = Run::start(&machine);
            if opens_later {
                run.waits_to_be_asked(3);
            }
            run.host.open_chat_session(id_of(&run.rt), Some(session.clone())).unwrap();
            run
        });
        run.goes_on_with("three things came back");
        let said = ["What is new?", "it is on its way", "three things came back"];
        run.wait("all that was said", |rt| rows(rt) == said);
        let turns = told(&machine);
        let last = turns.last().unwrap();
        assert_eq!((turns.len(), of_tasks(last)), (3, 1), "{turns:?}");
        let folder = folder_of(&machine, job);
        let here = |file: &str| last.iter().any(|text| text.contains(folder.join(file).to_str().unwrap()));
        assert!(here("status.json") && folder.join("status.json").exists(), "{last:?}");
        let report = std::fs::read_to_string(folder.join("artifacts/report.md"));
        assert_eq!((here("artifacts/report.md"), report.ok().as_deref()), (is_done, is_done.then_some("three things")));

        // Nobody is told of it again, neither by this engine nor by the next one.
        run.asks("thanks", "gladly");
        run.quits();
        let mut run = Run::starts_again(&machine, &session);
        run.asks("still there?", "yes");
        run.waits(20);
        let turns = told(&machine);
        assert_eq!((turns.len(), of_tasks(turns.last().unwrap())), (5, 1), "{turns:?}");
        assert_eq!(machine.world.platform.count(DISPATCH), 1);
        assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none(), "{:?}", drawn(&run.rt));
        run.quits();
    }
}

/// A run of an automation hands a task to the cloud and ends its turn. It is over only once its chat went on with what
/// came back, and that is what it answers. Nobody is asked for anything on the way, also where the application was closed
/// meanwhile and nobody opens the chat again.
#[test]
fn a_run_of_an_automation_goes_on_with_what_its_cloud_task_made() {
    for is_closed in [false, true] {
        let machine = machine(&format!("run-cloud-{is_closed}"));
        let mut run = Run::start(&machine);
        run.begins();
        run.has_an_automation_ask_the_cloud();
        let still_runs = if is_closed {
            run.quits();
            None
        } else {
            Some(run)
        };

        is_done_in_the_cloud(&machine, "job_acct_a_1");
        let report = folder_of(&machine, "job_acct_a_1").join("artifacts/report.md");
        let written = Path::new(machine.world.directory().as_str()).join("weekly.md");
        let notes = json!({ "path": written, "content": "three things came back" });
        machine.gateway.calls_next("call_write", "write", &notes);
        machine.gateway.says_next("the weekly notes are written");
        let mut run = still_runs.unwrap_or_else(|| Run::start(&machine));
        run.waits_for_the_run("the end of the run", |run| run.phase.is_terminal());
        let [ended] = <[RunRecord; 1]>::try_from(runs_of(&run.host)).unwrap();
        assert!(matches!(ended.phase, RunPhase::Succeeded { .. }), "{:?}", ended.phase);
        assert_eq!(ended.summary.as_deref(), Some("the weekly notes are written"));
        assert_eq!(std::fs::read_to_string(&written).ok().as_deref(), Some("three things came back"));
        let turns = told(&machine);
        assert_eq!((turns.len(), of_tasks(&turns[2])), (4, 1), "{turns:?}");
        assert!(turns[2].iter().any(|text| text.contains(report.to_str().unwrap())), "{turns:?}");
        assert_eq!(machine.world.platform.count(DISPATCH), 1);
        run.quits();
    }
}

/// The user stops a task in the title bar after the assistant ended its turn. How it ended is kept with the project, and
/// the chat stays as it is: the model is asked for no word about it, by this engine or by the next one.
#[test]
fn a_chat_does_not_go_on_with_a_cloud_task_the_user_stopped() {
    let (machine, job) = (machine("chat-cloud-stopped"), "job_acct_a_1");
    let mut run = Run::start(&machine);
    run.begins();
    run.hands_to_the_cloud("What is new?");
    let session = run.session();
    press(&mut run.rt, ACTIVITY_KEY);
    let keys = run.rt.elements().into_iter().filter_map(|element| Some(element.key?.to_string()));
    let stops: Vec<_> = keys.filter(|key| key.starts_with(ACTIVITY_KEY) && key.ends_with("-stop")).collect();
    let [stop] = <[String; 1]>::try_from(stops).unwrap();
    press(&mut run.rt, &stop);
    run.wait("the cloud hears of it", |_| machine.world.platform.count(&format!("{DISPATCH}/{job}/cancel")) == 1);
    machine.world.platform.state().jobs.insert(String::from(job), json!("cancelled"));
    let status = folder_of(&machine, job).join("status.json");
    run.waits_for_file(&status);
    run.asks_nobody_meanwhile();
    run.quits();

    let mut run = Run::starts_again(&machine, &session);
    run.asks_nobody_meanwhile();
    run.asks("still there?", "yes");
    let turns = told(&machine);
    assert_eq!((turns.len(), of_tasks(&turns[2])), (3, 0), "{turns:?}");
    let said: Value = serde_json::from_slice(&std::fs::read(&status).unwrap()).unwrap();
    assert_eq!(said["status"], "cancelled");
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none(), "{:?}", drawn(&run.rt));
    run.quits();
}

/// The user stops a run of which only its cloud task is left, and that is done before the cloud hears of it. The next
/// start can read what the cloud has and not the automations: nobody goes on with what comes back as long as it is not
/// known whether it is still wanted, and once it is, nobody does either.
#[test]
fn what_a_stopped_run_left_in_the_cloud_is_gone_on_with_by_nobody_also_while_the_automations_cannot_be_read() {
    let (machine, job) = (machine("run-cloud-unread"), "job_acct_a_1");
    let mut run = Run::start(&machine);
    run.begins();
    run.has_an_automation_ask_the_cloud();
    let session = runs_of(&run.host)[0].staged.session_id.clone();
    run.quits();
    is_done_in_the_cloud(&machine, job);
    // The wish came as far as the automations, and no further.
    let composed = machine.world.root.compose();
    let automations = composed.layout.path(LayoutKey::Automations).join(".ledger.json");
    let mut stopped: Value = serde_json::from_slice(&std::fs::read(&automations).unwrap()).unwrap();
    stopped["runs"][0]["stopWanted"] = json!(true);
    write(&automations, b"{");

    let mut run = Run::start(&machine);
    run.host.open_chat_session(id_of(&run.rt), Some(session.clone())).unwrap();
    run.waits_for_file(&folder_of(&machine, job).join("artifacts/report.md"));
    run.asks_nobody_meanwhile();
    assert_eq!(told(&machine).len(), 2, "{:?}", told(&machine).last());
    run.wait("the chat as it was", |rt| rows(rt).last().is_some_and(|last| last == "it is on its way"));
    run.quits();

    write(&automations, stopped.to_string().as_bytes());
    let mut run = Run::starts_again(&machine, &session);
    run.waits_for_the_run("the end of the run", |run| run.phase.is_terminal());
    run.asks_nobody_meanwhile();
    assert_eq!(told(&machine).len(), 2);
    let on_record = std::fs::read_to_string(composed.cloud_state.path(CloudStateFile::PendingRuns)).unwrap();
    assert!(!on_record.contains(job), "{on_record}");
    run.quits();
}

/// A run of an automation went on with what its cloud task made, and is over. The user goes on in its chat, where the
/// engine that had the run still runs: what a task of the user makes there comes back to that chat as to every other one.
#[test]
fn a_chat_an_automation_used_goes_on_with_the_cloud_task_of_the_user() {
    let machine = machine("chat-cloud-after-run");
    let mut run = Run::start(&machine);
    run.begins();
    run.has_an_automation_ask_the_cloud();
    is_done_in_the_cloud(&machine, "job_acct_a_1");
    machine.gateway.says_next("the weekly notes are written");
    run.waits_for_the_run("the end of the run", |run| run.phase.is_terminal());
    let session = runs_of(&run.host)[0].staged.session_id.clone();
    run.host.open_chat_session(id_of(&run.rt), Some(session)).unwrap();
    go(&mut run.rt, Surface::Conversation);
    run.ends_with("the weekly notes are written");

    run.hands_to_the_cloud("And next week?");
    is_done_in_the_cloud(&machine, "job_acct_a_2");
    machine.gateway.says_next("three more things came back");
    run.goes_on_with("three more things came back");
    let turns = told(&machine);
    assert_eq!((turns.len(), of_tasks(turns.last().unwrap())), (6, 2), "{turns:?}");
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none(), "{:?}", drawn(&run.rt));
    run.quits();
}

/// The engine cannot read a chat for a moment, just as its task is back. The chat goes on with that as soon as it can,
/// once, and nobody has to open anything for it.
#[test]
fn a_chat_that_could_not_be_read_for_a_moment_goes_on_with_its_cloud_task_all_the_same() {
    let machine = machine("chat-cloud-unread");
    let is_its = "if (run.directory !== context.location.directory) return \"elsewhere\"";
    let fails_once = "if (Reflect.set(globalThis, \"asked\", (Reflect.get(globalThis, \"asked\") ?? 0) + 1) && \
                      Reflect.get(globalThis, \"asked\") === 1) throw Error(\"the chat cannot be read\")";
    machine.changes_engine("packages/ext/src/cloud-tools.ts", is_its, &format!("{is_its}\n{fails_once}"));
    let mut run = Run::start(&machine);
    run.begins();
    run.hands_to_the_cloud("What is new?");
    is_done_in_the_cloud(&machine, "job_acct_a_1");
    machine.gateway.says_next("three things came back");
    run.goes_on_with("three things came back");
    run.asks_nobody_meanwhile();
    let turns = told(&machine);
    assert_eq!((turns.len(), of_tasks(turns.last().unwrap())), (3, 1), "{turns:?}");
    run.quits();
}
