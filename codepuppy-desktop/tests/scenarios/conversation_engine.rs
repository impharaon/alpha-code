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
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::components::{menu_item_key, queued_menu_key};
use codepuppy_ui::frame::{TITLE_KEY, TITLE_STATUS_KEY, TITLE_WITHIN_KEY};
use codepuppy_ui::host::{Env, Key, Mods, Runtime};
use codepuppy_ui::{I18nCatalog, Locale, Message};
use entrypoints::*;
use feature_conversation::{
    COMPACT, COMPOSER, CONTEXT_BUTTON, CONTEXT_GROUPS, CONTEXT_SOURCES, EXPORT_MARKDOWN, EXPORTED, INFO_BUTTON,
    INFO_FIGURES, QUEUE, REVERTED, SEND, STOP, UNDO_EDIT,
};
use production::poll_until;
use serde_json::json;
use support::*;

/// Where the menu of a message that waits has it go out at once, and where it is taken back.
const AT_ONCE: usize = 0;
const REMOVE: usize = 2;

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
        self.wait("the folder", |rt| offers(rt, "workspace/file", "notes.txt").is_some());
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

    /// Presses what the menu of the message `text` that waits has at `item`: [`AT_ONCE`], [`REMOVE`].
    fn asks_of(&mut self, text: &str, item: usize) {
        let place = waiting(&self.rt).iter().position(|queued| queued == text).unwrap();
        let menu = queued_menu_key(QUEUE, place);
        press(&mut self.rt, &menu);
        press(&mut self.rt, &menu_item_key(&menu, item));
    }

    /// Ends the application and with it its engine.
    fn quits(self) {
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

/// What is queued is told after the answer, what steers is told within its turn, a queued message can still
/// steer or be withdrawn, and each goes out once.
#[test]
fn a_message_waits_for_the_answer_or_steers_it() {
    let machine = machine("chat-follow");
    let mut run = Run::start(&machine);
    run.begins();
    let held = run.is_answered("the plan", "first");
    run.queues("later", &[]);
    run.queues("not at all", &["later"]);
    run.queues("now", &["later", "not at all"]);
    assert_eq!(value(&run.rt, COMPOSER), "");
    run.asks_of("now", AT_ONCE);
    run.asks_of("not at all", REMOVE);
    run.wait("it is withdrawn", |rt| !waiting(rt).iter().any(|text| text == "not at all"));
    assert_eq!(told(&machine), [["the plan"]], "nothing is told while the answer is on its way");

    machine.gateway.says_next("second");
    machine.gateway.says_next("third");
    held.end();
    run.ends_with("third");
    assert_eq!(told(&machine)[1..], [vec!["the plan", "now"], vec!["the plan", "now", "later"]]);
    assert_eq!(rows(&run.rt), ["the plan", "first", "now", "second", "later", "third"]);
    assert_eq!(waiting(&run.rt), Vec::<String>::new());

    let held = run.is_answered("again", "fourth");
    run.queues("in between", &[]);
    run.asks_of("in between", AT_ONCE);
    let session = run.session();
    run.wait("the engine lets it steer", |rt| {
        let snapshot = host_of(rt).session_snapshot();
        let queue = snapshot.timeline(&session).map(|timeline| timeline.dock().queue());
        queue.is_some_and(|queue| queue.iter().all(|queued| queued.delivery == PromptDelivery::Steer))
    });
    machine.gateway.says_next("fifth");
    held.end();
    run.ends_with("fifth");
    assert_eq!(waiting(&run.rt), Vec::<String>::new());
    let turns = told(&machine);
    assert_eq!(turns.len(), 5, "{turns:?}");
    assert_eq!(turns[4][3..], ["again", "in between"]);

    // All of them are taken back with one press, and the model hears of none.
    let held = run.is_answered("once more", "sixth");
    run.queues("neither", &[]);
    run.queues("nor", &["neither"]);
    press(&mut run.rt, &format!("{QUEUE}:clear"));
    run.wait("nothing waits", |rt| waiting(rt).is_empty());
    held.end();
    run.ends_with("sixth");
    let turns = told(&machine);
    assert_eq!((turns.len(), turns[5].last().map(String::as_str)), (6, Some("once more")), "{turns:?}");
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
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
