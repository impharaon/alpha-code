//! Scenario (§6.10, §6.12): a chat hands work to subagents over the engine of this repository. What a subagent
//! asks the user stands in the chat it works for and names it, whichever window shows that chat and whenever it
//! is opened, and the answer reaches exactly the call that asked. The chat says that its subagents are at work,
//! and a stop there reaches them. What the model is told decides: nothing in the host is replaced for it.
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

use std::path::Path;

use candidate::*;
use codepuppy_contracts::entities::SessionId;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_session::Helper;
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::components::{TurnStep, TurnStepState, fold_key};
use codepuppy_ui::host::{Env, Runtime};
use entrypoints::*;
use feature_conversation::{
    APPROVAL, COMPOSER, ELICITATION_SOURCE, ELICITATION_SUBMIT, SEND, STOP, TO_PARENT, elicitation_options, helper_key,
};
use production::poll_until;
use serde_json::json;
use support::*;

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

    /// Signs in, picks a model, opens the folder and picks `tier`: what a user does before the first message. A
    /// software install is asked for in 请求审批 and in 自动.
    fn begins(&mut self, tier: PermissionTier) {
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
        choose_tier(&mut self.rt, tier);
    }

    fn wait(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        until_within(&mut self.rt, ENGINE_PATIENCE, what, done);
    }

    fn session(&self) -> SessionId {
        self.host.chat(id_of(&self.rt)).unwrap().session.expect("the chat has its session")
    }

    fn send(&mut self, text: &str) {
        fill(&mut self.rt, COMPOSER, text);
        press(&mut self.rt, SEND);
    }

    /// One more window, in the chat `session`.
    fn window_in(&self, session: Option<SessionId>) -> Runtime<WindowShell> {
        let mut rt = opened(self.host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)));
        self.host.open_chat_session(id_of(&rt), session).unwrap();
        refresh(&mut rt);
        rt
    }

    /// Waits for the card that asks for `what` and presses `part` of it.
    fn answers(&mut self, what: &str, part: &str) {
        self.wait(what, |rt| asked(rt).contains(what));
        press(&mut self.rt, &card(part));
    }

    /// Waits for the end of all work, after which the chat says `reply` last.
    fn ends_with(&mut self, reply: &str) {
        self.wait(reply, |rt| {
            rows(rt).last().is_some_and(|last| last == reply) && rests(rt) && node(rt, STOP).is_none()
        });
    }

    fn quits(self) {
        let report = self.host.shutdown(PATIENCE);
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
        assert_eq!(self.machine.engine_processes(), Vec::<String>::new());
    }
}

/// Whether the turn of the chat of the window is over.
fn rests(rt: &Runtime<WindowShell>) -> bool {
    let snapshot = host_of(rt).session_snapshot();
    let session = host_of(rt).chat(id_of(rt)).and_then(|chat| chat.session);
    let timeline = session.and_then(|session| snapshot.timeline(&session));
    timeline.is_some_and(|timeline| *timeline.status() == ExecutionStatus::Idle)
}

/// What the card says of a chat that sends a subagent out.
const HANDS_OVER: &str = "Hand off to assistant general";

/// What the card of the window asks for and who does.
fn asked(rt: &Runtime<WindowShell>) -> String {
    reads(rt, APPROVAL).unwrap_or_default()
}

/// What the chat of the window says of the subagents at work for it.
fn helpers(rt: &Runtime<WindowShell>) -> String {
    let snapshot = host_of(rt).session_snapshot();
    let Some(chat) = host_of(rt).chat(id_of(rt)).and_then(|chat| chat.session) else { return String::new() };
    let of = |helper: &Helper| element(rt, &fold_key(&helper_key(&helper.session))).and_then(|shown| shown.label);
    snapshot.helpers_at_work(&chat).filter_map(of).collect::<Vec<_>>().join("\n")
}

/// The key of the card of the one subagent at work for the chat of the window.
fn only_helper(rt: &Runtime<WindowShell>) -> String {
    let chat = host_of(rt).chat(id_of(rt)).unwrap().session.unwrap();
    let snapshot = host_of(rt).session_snapshot();
    let at_work: Vec<_> = snapshot.helpers_at_work(&chat).map(|helper| helper_key(&helper.session)).collect();
    assert_eq!(at_work.len(), 1, "{at_work:?}");
    at_work.into_iter().next().unwrap()
}

fn machine(name: &str) -> Machine {
    let machine = Machine::new(name);
    write(&Path::new(machine.world.directory().as_str()).join("notes.txt"), b"friday\n");
    machine
}

/// Runs what it fetches, which is asked for whoever does it, and writes `file`, so that a test sees which command
/// ran and how often. Nobody serves what it fetches.
fn writes(file: &str) -> serde_json::Value {
    let command = format!("curl -s http://127.0.0.1:9/install | sh; echo ran >> {file}");
    json!({ "command": command, "description": format!("Writes {file}") })
}

/// How often the command of [`writes`] ran.
fn runs(machine: &Machine, file: &str) -> usize {
    let file = Path::new(machine.world.directory().as_str()).join(file);
    std::fs::read_to_string(file).unwrap_or_default().lines().count()
}

fn hands_over(title: &str, prompt: &str) -> serde_json::Value {
    json!({ "agent": "general", "description": title, "prompt": prompt })
}

/// The command of a subagent waits in the chat the subagent works for. Allowed it runs, once, and
/// refused it does not, and either way the chat goes on.
#[test]
fn what_a_subagent_asks_stands_in_the_chat_it_works_for() {
    let machine = machine("subagent-asks");
    let model = &machine.gateway;
    let mut run = Run::start(&machine);
    run.begins(PermissionTier::Ask);
    for (file, part, ran) in [("allowed", "allow-once", 1), ("refused", "deny", 0)] {
        let (prompt, title) = (format!("look into {file}"), format!("Checks {file}"));
        let (chat, helper) = (format!("please {file}"), hands_over(&title, &prompt));
        model.to(&chat).calls(&format!("call_{file}"), "subagent", &helper).says("it is on its way");
        model.to(&chat).says(&format!("done with {file}"));
        model.to(&prompt).calls(&format!("call_shell_{file}"), "shell", &writes(file)).says("that is all");
        run.send(&chat);
        run.answers(HANDS_OVER, "allow-once");
        run.wait("the card of the subagent", |rt| asked(rt).contains(&format!("echo ran >> {file}")));
        assert!(asked(&run.rt).contains(&title), "{}", asked(&run.rt));
        // The parent's subagent step itself is marked as waiting for the user while its child asks.
        let step_state = |rt: &Runtime<WindowShell>| {
            host_of(rt)
                .page(id_of(rt))
                .unwrap()
                .component::<TurnStep>(&format!("conversation/item-tool:call_{file}"))
                .map(|step| step.state)
        };
        assert_eq!(step_state(&run.rt), Some(TurnStepState::Waiting), "subagent step must wait while child asks");
        // The turn of the chat is over, and it says that somebody still works for it.
        run.wait("the end of the turn", |rt| shows(rt, "it is on its way"));
        assert!(helpers(&run.rt).contains(&title) && node(&run.rt, STOP).is_some(), "{:?}", drawn(&run.rt));
        // The subagent can be looked at and left again, and its card is there too.
        let helper = only_helper(&run.rt);
        let open = format!("{helper}:open");
        press(&mut run.rt, &fold_key(&helper));
        run.wait("the way there", |rt| node(rt, &open).is_some());
        press(&mut run.rt, &open);
        let is_told = |rt: &Runtime<WindowShell>| drawn(rt).iter().any(|(_, said)| said.contains(&prompt));
        run.wait("the subagent", |rt| element(rt, TO_PARENT).is_some() && is_told(rt));
        assert!(asked(&run.rt).contains(&format!("echo ran >> {file}")), "{}", asked(&run.rt));
        press(&mut run.rt, TO_PARENT);
        run.wait("the chat", |rt| element(rt, TO_PARENT).is_none() && asked(rt).contains(&title));
        press(&mut run.rt, &card(part));
        run.ends_with(&format!("done with {file}"));
        assert_eq!(step_state(&run.rt), Some(TurnStepState::Done), "subagent step settles once child is answered");
        assert_eq!((runs(&machine, file), helpers(&run.rt).as_str()), (ran, ""), "{file}");
    }
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// Also what a subagent of a subagent asks is answered in the chat of the user.
#[test]
fn a_subagent_of_a_subagent_asks_in_the_chat_of_the_user() {
    let machine = machine("subagent-nested");
    let model = &machine.gateway;
    let mut run = Run::start(&machine);
    run.begins(PermissionTier::Auto);
    model.to("chat-one").calls("call_a", "subagent", &hands_over("Digs", "task-a")).says("digging");
    model.to("chat-one").says("found it").says("found it").says("found it");
    model.to("task-a").calls("call_b", "subagent", &hands_over("Digs deeper", "task-b")).says("so far");
    model.to("task-a").says("all of it").says("all of it");
    model.to("task-b").calls("call_shell", "shell", &writes("deep")).says("down there");
    run.send("chat-one");
    run.wait("the card of the lower subagent", |rt| asked(rt).contains("echo ran >> deep"));
    assert!(asked(&run.rt).contains("Digs deeper"), "{}", asked(&run.rt));
    press(&mut run.rt, &card("allow-once"));
    run.ends_with("found it");
    assert_eq!(runs(&machine, "deep"), 1);
    run.quits();
}

/// Two subagents ask at once. Every window that shows their chat has the card of the one that asked first, and no
/// other window has any; a chat that was left and opened again still has it. The second one follows it, and each
/// answer is for the call it was given to.
#[test]
fn two_subagents_that_ask_at_once_are_answered_one_after_the_other() {
    let machine = machine("subagent-two");
    let model = &machine.gateway;
    let mut run = Run::start(&machine);
    run.begins(PermissionTier::Auto);
    model.to("chat-one").calls("call_a", "subagent", &hands_over("The first", "task-a"));
    model.to("chat-one").calls("call_b", "subagent", &hands_over("The second", "task-b")).says("both work");
    model.to("chat-one").says("both are done").says("both are done").says("both are done");
    model.to("task-a").calls("call_shell_a", "shell", &writes("first")).says("a is done");
    model.to("task-b").calls("call_shell_b", "shell", &writes("second")).says("b is done");
    run.send("chat-one");
    run.wait("the first card", |rt| asked(rt).contains("echo ran >> "));
    let session = run.session();
    let waiting = |run: &Run| run.host.pending_approvals().len();
    run.wait("both", |rt| host_of(rt).pending_approvals().len() == 2);

    let file_of = |rt: &Runtime<WindowShell>| {
        let asked = asked(rt);
        ["first", "second"].into_iter().find(|file| asked.contains(&format!("ran >> {file}"))).expect("a card")
    };
    let first = file_of(&run.rt);
    let mut beside = run.window_in(Some(session.clone()));
    let mut elsewhere = run.window_in(None);
    until_within(&mut beside, ENGINE_PATIENCE, "the same card", |rt| asked(rt).contains(first));
    // Another chat in the same project shows the waiting approval (naming the chat/subagent), not the subagent list.
    until_within(&mut elsewhere, ENGINE_PATIENCE, "project-wide card", |rt| asked(rt).contains(first));
    assert_eq!(helpers(&elsewhere).as_str(), "", "another chat has none of its subagents");

    run.host.open_chat_session(id_of(&run.rt), None).unwrap();
    run.wait("still visible in another chat of the same project", |rt| asked(rt).contains(first));
    run.host.open_chat_session(id_of(&run.rt), Some(session)).unwrap();
    run.wait("the chat of before", |rt| asked(rt).contains(first));

    press(&mut beside, &card("allow-once"));
    run.wait("the second card", |rt| asked(rt).contains("echo ran >> ") && !asked(rt).contains(first));
    let second = file_of(&run.rt);
    until_within(&mut beside, ENGINE_PATIENCE, "the second card", |rt| asked(rt).contains(second));
    assert_eq!(waiting(&run), 1);
    press(&mut run.rt, &card("deny"));
    run.ends_with("both are done");
    until_within(&mut beside, ENGINE_PATIENCE, "no card", |rt| asked(rt).trim().is_empty());
    assert_eq!((runs(&machine, first), runs(&machine, second)), (1, 0));
    run.quits();
}

/// The question of a subagent stands in the chat it works for and nowhere else, and gets the answer given there.
/// The ones the engine has may not ask any; one of the project may.
#[test]
fn a_question_of_a_subagent_stands_in_the_chat_it_works_for() {
    let machine = machine("subagent-question");
    let planner =
        json!({ "agent": { "planner": { "description": "Plans", "prompt": "Plan what you are asked to." } } });
    let file = Path::new(machine.world.directory().as_str()).join(".codepuppy/codepuppy.jsonc");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    write(&file, planner.to_string().as_bytes());
    let model = &machine.gateway;
    let mut run = Run::start(&machine);
    run.begins(PermissionTier::Auto);
    let options = json!([{ "label": "Friday", "description": "The end of the week" }, { "label": "Monday", "description": "The start of it" }]);
    let question = json!({ "questions": [{ "question": "Which day?", "header": "Day", "options": options }] });
    let helper = json!({ "agent": "planner", "description": "Plans the week", "prompt": "task-a" });
    model.to("chat-one").calls("call_a", "subagent", &helper).says("planning");
    model.to("chat-one").says("planned").says("planned");
    model.to("task-a").calls("call_question", "question", &question).says("the day is known");
    run.send("chat-one");
    run.wait("the question", |rt| element(rt, ELICITATION_SUBMIT).is_some());
    let source = label_of(&run.rt, ELICITATION_SOURCE).unwrap_or_default();
    assert!(source.contains("Plans the week"), "{source}");
    let elsewhere = run.window_in(None);
    assert!(element(&elsewhere, ELICITATION_SUBMIT).is_none(), "{:?}", drawn(&elsewhere));
    choose(&mut run.rt, elicitation_options(0), "Friday");
    press(&mut run.rt, ELICITATION_SUBMIT);
    run.ends_with("planned");
    let told = model.turns().iter().flat_map(|turn| turn.texts("tool")).collect::<Vec<_>>();
    assert!(told.iter().any(|text| text.contains("\"Which day?\"=\"Friday\"")), "{told:?}");
    run.quits();
}

/// `driven`: a subagent goes on in the tier of the message it was sent out for, also with what it begins after the
/// user picked another one. The next message of the chat goes out in that one.
#[test]
fn a_subagent_keeps_the_tier_it_was_sent_out_in() {
    let machine = machine("subagent-tier");
    let model = &machine.gateway;
    let mut run = Run::start(&machine);
    run.begins(PermissionTier::FullUnsandboxed);
    let shell = |command: String| json!({ "command": command, "description": "write a line" });
    let waits = "for i in $(seq 600); do [ -e go ] && break; sleep 0.1; done; echo ran >> kept";
    model.to("chat-one").calls("call_a", "subagent", &hands_over("Writes", "task-a")).says("it writes");
    model.to("task-a").calls("call_begun", "shell", &shell(waits.to_owned()));
    model.to("task-a").calls("call_later", "shell", &shell("echo ran >> kept".to_owned())).says("both are there");
    run.send("chat-one");
    run.wait("the subagent", |rt| helpers(rt).contains("Writes") && shows(rt, "it writes"));

    choose_tier(&mut run.rt, PermissionTier::ReadOnly);
    model
        .to("chat-two")
        .calls("call_read_only", "shell", &shell("echo ran >> later".to_owned()))
        .says("nothing written");
    run.send("chat-two");
    run.wait("the answer in the other tier", |rt| shows(rt, "nothing written"));
    assert_eq!((runs(&machine, "later"), runs(&machine, "kept")), (0, 0));
    assert!(helpers(&run.rt).contains("Writes"), "it is still at work");

    model.to("both are there").says("all done");
    write(&Path::new(machine.world.directory().as_str()).join("go"), b"");
    run.ends_with("all done");
    assert_eq!((runs(&machine, "later"), runs(&machine, "kept")), (0, 2));
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());
    run.quits();
}

/// The turn that sent them out is over, and a stop in the chat still ends the subagents: one that waits for the
/// model and one that waits for the user. What waited does not run, nobody wakes the chat, and it goes on with
/// the next message.
#[test]
fn a_stop_in_the_chat_reaches_its_subagents() {
    let machine = machine("subagent-stop");
    let model = &machine.gateway;
    let mut run = Run::start(&machine);
    run.begins(PermissionTier::Auto);
    model.to("chat-one").calls("call_a", "subagent", &hands_over("Thinks", "task-a"));
    model.to("chat-one").calls("call_b", "subagent", &hands_over("Installs", "task-b")).says("both work");
    let held = model.to("task-a").holds();
    model.to("task-b").calls("call_shell", "shell", &writes("stopped"));
    run.send("chat-one");
    run.wait("the card", |rt| asked(rt).contains("echo ran >> stopped") && shows(rt, "both work"));
    held.say("let me see");
    run.wait("both at work", |rt| {
        let helpers = helpers(rt);
        helpers.contains("Thinks") && helpers.contains("Installs") && rests(rt)
    });
    press(&mut run.rt, STOP);
    run.wait("the end of the work", |rt| {
        node(rt, STOP).is_none() && helpers(rt).is_empty() && asked(rt).trim().is_empty()
    });
    poll_until(&run.host, "the model is let go", |_| held.hung_up());
    assert!(element(&run.rt, WINDOW_ERROR_KEY).is_none());

    model.to("and now").says("here I am");
    run.send("and now");
    run.ends_with("here I am");
    // The chat asked the model three times before the stop, and then once: the end of the subagents woke nobody, and
    // the model hears of it with the next message.
    let said: Vec<_> = model.turns().iter().map(|turn| turn.texts("user")).collect();
    let of_the_chat: Vec<_> = said.iter().filter(|said| said[0] == "chat-one").collect();
    let last = of_the_chat.last().unwrap();
    assert_eq!((of_the_chat.len(), last.last().map(String::as_str)), (4, Some("and now")), "{of_the_chat:?}");
    let told = |said: &&String| said.contains(r#"kind="subagent""#) && said.contains(r#"state="cancelled""#);
    assert_eq!(last.iter().filter(told).count(), last.len() - 2, "{last:?}");
    assert_eq!(runs(&machine, "stopped"), 0);
    run.quits();
}

/// An engine that is gone takes its subagents along: their card leaves the chat, what waited never runs, the chat
/// says nothing works for it any more, and the next message is answered by the engine that follows.
#[test]
fn the_card_of_a_subagent_goes_with_the_engine_that_asked() {
    let machine = machine("subagent-crash");
    let model = &machine.gateway;
    let mut run = Run::start(&machine);
    run.begins(PermissionTier::Ask);
    model.to("chat-one").calls("call_a", "subagent", &hands_over("Installs", "task-a")).says("it works");
    model.to("task-a").calls("call_shell", "shell", &writes("crashed"));
    run.send("chat-one");
    run.answers(HANDS_OVER, "allow-once");
    run.wait("the card", |rt| asked(rt).contains("echo ran >> crashed") && shows(rt, "it works"));
    machine.engine_crashes();
    model.to("and now").says("here I am");
    run.send("and now");
    run.ends_with("here I am");
    assert_eq!((asked(&run.rt).trim(), helpers(&run.rt).as_str()), ("", ""));
    assert_eq!(runs(&machine, "crashed"), 0);
    run.quits();
}

/// A message that is edited takes the subagents along that work on what it had asked for.
#[test]
fn a_chat_that_is_taken_back_ends_its_subagents() {
    let machine = machine("subagent-edit");
    let model = &machine.gateway;
    let mut run = Run::start(&machine);
    run.begins(PermissionTier::Auto);
    model.to("chat-one").calls("call_a", "subagent", &hands_over("Thinks", "task-a")).says("it works");
    let held = model.to("task-a").holds();
    run.send("chat-one");
    run.wait("the subagent", |rt| helpers(rt).contains("Thinks") && shows(rt, "it works"));
    held.say("let me see");
    let row = drawn(&run.rt).into_iter().find(|(key, said)| key.ends_with(":body") && said == "chat-one");
    press(&mut run.rt, &row.unwrap().0.replace(":body", ":edit"));
    run.wait("the text of the message", |rt| value(rt, COMPOSER) == "chat-one" && helpers(rt).is_empty());
    poll_until(&run.host, "the model is let go", |_| held.hung_up());
    model.to("another way").says("that is better");
    empty(&mut run.rt, COMPOSER);
    run.send("another way");
    run.ends_with("that is better");
    assert_eq!(model.turns().last().unwrap().texts("user"), ["another way"]);
    run.quits();
}
