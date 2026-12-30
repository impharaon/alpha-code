//! Scenario (AC-01, `tools`): a connector that speaks the protocol of the version this repository is built with, behind the
//! engine of this repository. A tool that goes on in the background, and one that is another than it was as the model
//! called it or as the user allowed it: what the user is asked and shown, what the model is told and what the connector
//! really gets. The view of a tool is in `connector_views`.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/asking.rs"]
mod asking;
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
#[path = "../support/stand_in.rs"]
mod stand_in;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::PathBuf;
use std::time::Instant;

use asking::*;
use candidate::{ENGINE_PATIENCE, Machine};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::runtime::RuntimeState;
use codepuppy_desktop::Surface;
use codepuppy_desktop::runtime::resource_registry::ResourceKind;
use codepuppy_ui::Message;
use entrypoints::*;
use feature_conversation::{ELICITATION_SUBMIT, elicitation_input};
use packages::repo;
use serde_json::{Value, json};
use stand_in::*;
use support::*;

/// What the engine of this repository runs beside its own: whoever asks what it knows of a tool of a connector by the
/// functions the desktop asks (`packages/util/src/codepuppy-mcp-runtime.ts`), before any call of it. The file `asks`
/// names the function, and its answer is a line of `said`.
const VIEW: &str = r#"
import { appendFileSync, existsSync, readFileSync, unlinkSync } from "node:fs"

const { mcpRuntimes } = await import(bridge)
setInterval(async () => {
  if (!existsSync(asks)) return
  const { directory, of, name, args } = JSON.parse(readFileSync(asks, "utf8"))
  unlinkSync(asks)
  const says = (answer) => appendFileSync(said, JSON.stringify(answer) + "\n")
  const place = mcpRuntimes().find((runtime) => runtime.directory === directory)
  const target = of ? place?.[of] : place
  await Promise.try(() => target[name](...args, new AbortController().signal)).then(
    (value) => says({ value: value ?? null }),
    (error) => says({ error: String(error?.message ?? error) }),
  )
}, 5).unref()
"#;

struct View {
    asks: PathBuf,
    said: PathBuf,
    directory: String,
}

impl View {
    /// Beside every engine `machine` starts from now on.
    fn of(machine: &Machine) -> Self {
        let entry = &machine.install.entry;
        let [asks, said, program] = ["asks.json", "said.jsonl", "view.ts"].map(|name| entry.with_file_name(name));
        let facts = json!([repo().join("packages/util/src/codepuppy-mcp-runtime.ts"), asks, said]);
        write(&program, format!("const [bridge, asks, said] = {facts}\n{VIEW}").as_bytes());
        let engine = std::fs::read_to_string(entry).unwrap();
        write(entry, format!("import {}\n{engine}", json!(program)).as_bytes());
        Self { asks, said, directory: machine.world.directory().as_str().to_owned() }
    }

    fn said(&self) -> Vec<Value> {
        let said = std::fs::read_to_string(&self.said).unwrap_or_default();
        said.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }

    /// Asks for the function `name` of the part `of`, and goes on.
    fn begins(&self, of: &str, name: &str, args: &Value) {
        let next = self.asks.with_extension("next");
        write(
            &next,
            json!({ "directory": self.directory, "of": of, "name": name, "args": args }).to_string().as_bytes(),
        );
        std::fs::rename(next, &self.asks).unwrap();
    }

    /// The same, up to the answer.
    fn asks(&self, run: &mut Run<'_>, of: &str, name: &str, args: &Value) -> Value {
        let before = self.said().len();
        self.begins(of, name, args);
        until_within(&mut run.chat, ENGINE_PATIENCE, name, |_| self.said().len() > before);
        self.said().pop().unwrap()["value"].clone()
    }
}

/// A tool that takes long answers with a receipt, and goes on beside the chat: the model and the user go on too. What the
/// connector has to know meanwhile it asks the user in that chat, once. The end is written into the chat, which rests all
/// the same, and the model hears of it with the next message.
#[test]
fn a_task_of_a_connector_goes_on_beside_the_chat_asks_there_and_ends_there() {
    let machine = machine("connector-task");
    let mut run = Run::start(&machine);
    let stand_in = StandIn::joins(&mut run, "stand-in");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    let (asked, told) = run.uses("count", &of_it("count({})"), &["allow-once"]);
    assert_eq!(asked, ["count"]);
    assert!(told.contains("started background task"), "{told}");
    run.says("and what else?", "nothing else");
    until_within(&mut run.chat, ENGINE_PATIENCE, "a look at the task", |_| !stand_in.heard("tasks/get").is_empty());

    let day = json!({ "message": "Which day?", "requestedSchema": {
        "type": "object", "properties": { "day": { "type": "string" } }, "required": ["day"],
    } });
    let asks = json!({ "day": { "method": "elicitation/create", "params": day } });
    stand_in.is(&json!({ "note": "text", "task": { "status": "input_required", "inputRequests": asks } }));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the question", |rt| element(rt, elicitation_input(0)).is_some());
    fill(&mut run.chat, elicitation_input(0), "friday");
    press(&mut run.chat, ELICITATION_SUBMIT);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the answer", |_| !stand_in.heard("tasks/update").is_empty());
    let looks = stand_in.heard("tasks/get").len();
    until_within(&mut run.chat, ENGINE_PATIENCE, "another look", |_| stand_in.heard("tasks/get").len() > looks + 1);
    assert!(element(&run.chat, elicitation_input(0)).is_none(), "it still wants it, and nobody is asked again");
    let [answer] = &stand_in.heard("tasks/update")[..] else { panic!("{:?}", stand_in.heard("tasks/update")) };
    assert_eq!(answer["inputResponses"]["day"]["content"], json!({ "day": "friday" }), "{answer}");

    let turns = machine.gateway.turns().len();
    let ends = json!({ "content": [{ "type": "text", "text": "42 pages" }] });
    stand_in.is(&json!({ "note": "text", "task": { "status": "completed", "result": ends } }));
    until_within(&mut run.chat, ENGINE_PATIENCE, "the end", |rt| shows(rt, "MCP background task finished"));
    assert!(Run::is_idle(&run.chat), "nobody works in the chat");
    assert_eq!(machine.gateway.turns().len(), turns, "the model was not asked for it");
    run.says("and now?", "so many");
    assert_eq!(is_told(&run, "user", "42 pages"), 1);
    run.says("thanks", "welcome");
    assert_eq!((is_told(&run, "user", "42 pages"), stand_in.calls("count").len()), (1, 1));
    run.quits();
}

/// The task of the call `count`, under its step.
const TASK: &str = "conversation/item-tool:call_count:task-0";
const END_TASK: &str = "conversation/item-tool:call_count:task-0:cancel";

/// The connector says `words` of its task, which is `status`.
fn task_is(stand_in: &StandIn, status: &str, words: &str) {
    stand_in.is(&json!({ "note": "text", "task": { "status": status, "statusMessage": words } }));
}

/// Goes on until the card of the task says all of `words`, whether an engine has the chat or not.
fn until_card_alone_says(run: &mut Run<'_>, words: &[&str]) {
    until_within(&mut run.chat, ENGINE_PATIENCE, &format!("a card with {words:?}"), |rt| {
        reads(rt, TASK).is_some_and(|card| words.iter().all(|words| card.contains(words)))
    });
}

/// The same in a chat that rests.
fn until_card_says(run: &mut Run<'_>, words: &[&str]) {
    until_card_alone_says(run, words);
    assert!(Run::is_idle(&run.chat), "nobody works in the chat");
}

/// The task is over: it went behind the fold of its turn, to its call, and says `words` there.
fn it_is_over(run: &mut Run<'_>, words: &[&str]) {
    until_within(&mut run.chat, ENGINE_PATIENCE, "the end of the task", |rt| element(rt, TASK).is_none());
    unfolds(&mut run.chat, TASK);
    until_card_says(run, words);
    assert!(element(&run.chat, END_TASK).is_none(), "there is nothing left to end");
}

/// The user sees what the connector says of its task and ends it without opening anything: the connector is told once,
/// and says itself when it is over. From then on the task stands with its call.
#[test]
fn the_user_sees_how_far_a_task_is_and_ends_it() {
    let machine = machine("connector-task-end");
    let mut run = Run::start(&machine);
    let stand_in = StandIn::joins(&mut run, "stand-in");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    task_is(&stand_in, "working", "12 of 42 pages");
    run.uses("count", &of_it("count({})"), &["allow-once"]);
    until_card_says(&mut run, &["count", "Working in the background", "12 of 42 pages"]);
    task_is(&stand_in, "working", "30 of 42 pages");
    until_card_says(&mut run, &["30 of 42 pages"]);

    press(&mut run.chat, END_TASK);
    until_card_says(&mut run, &["Cancelling"]);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the word to the connector", |_| {
        !stand_in.heard("tasks/cancel").is_empty()
    });
    press_only(&mut run.chat, END_TASK);
    task_is(&stand_in, "cancelled", "30 of 42 pages");
    it_is_over(&mut run, &["Cancelled"]);
    assert_eq!(stand_in.heard("tasks/cancel").len(), 1);
    run.quits();
}

/// The user ends a task while no engine runs, and does nothing else. What they pressed stands: an engine is started for
/// it, takes the task up again, and its connector is told once as soon as it can be reached.
#[test]
fn a_task_the_user_ends_while_no_engine_runs_is_ended() {
    let machine = machine("connector-task-end-alone");
    let mut run = Run::start(&machine);
    let stand_in = StandIn::joins(&mut run, "stand-in");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    task_is(&stand_in, "working", "12 of 42 pages");
    run.uses("count", &of_it("count({})"), &["allow-once"]);
    until_card_says(&mut run, &["12 of 42 pages"]);

    machine.engine_crashes();
    until_within(&mut run.chat, ENGINE_PATIENCE, "the end of the engine", |_| machine.engine_processes().is_empty());
    press(&mut run.chat, END_TASK);
    until_card_alone_says(&mut run, &["Cancelling"]);
    press_only(&mut run.chat, END_TASK);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the word to the connector", |_| {
        !stand_in.heard("tasks/cancel").is_empty()
    });
    until_within(&mut run.chat, ENGINE_PATIENCE, "the chat with its new engine", Run::is_idle);
    task_is(&stand_in, "cancelled", "12 of 42 pages");
    it_is_over(&mut run, &["Cancelled"]);
    assert_eq!((stand_in.heard("tasks/cancel").len(), stand_in.calls("count").len()), (1, 1));
    run.quits();
}

/// The same in the moment the engine is lost, before anybody noticed that.
#[test]
fn a_task_the_user_ends_as_its_engine_is_lost_is_ended() {
    let machine = machine("connector-task-end-lost");
    let mut run = Run::start(&machine);
    let stand_in = StandIn::joins(&mut run, "stand-in");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    task_is(&stand_in, "working", "12 of 42 pages");
    run.uses("count", &of_it("count({})"), &["allow-once"]);
    until_card_says(&mut run, &["12 of 42 pages"]);

    machine.engine_crashes();
    press(&mut run.chat, END_TASK);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the word to the connector", |_| {
        !stand_in.heard("tasks/cancel").is_empty()
    });
    task_is(&stand_in, "cancelled", "12 of 42 pages");
    it_is_over(&mut run, &["Cancelled"]);
    assert_eq!((stand_in.heard("tasks/cancel").len(), stand_in.calls("count").len()), (1, 1));
    run.quits();
}

/// The user ends a task while no engine runs, and so many engines that are started for it are `lost` as well before they
/// say whether they have it. That is no answer.
fn ends_it_as_engines_are_lost<'a>(machine: &'a Machine, lost: usize) -> (Run<'a>, StandIn) {
    let mut run = Run::start(machine);
    let stand_in = StandIn::joins(&mut run, "stand-in");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    task_is(&stand_in, "working", "12 of 42 pages");
    run.uses("count", &of_it("count({})"), &["allow-once"]);
    until_card_says(&mut run, &["12 of 42 pages"]);

    machine.engine_crashes();
    until_within(&mut run.chat, ENGINE_PATIENCE, "the end of the engine", |_| machine.engine_processes().is_empty());
    press(&mut run.chat, END_TASK);
    let host = run.host.clone();
    for number in 1..=lost {
        until_within(&mut run.chat, ENGINE_PATIENCE, &format!("engine {number} that takes it up"), |_| {
            let is_ready = host.resource_states(ResourceKind::Engine) == [RuntimeState::Ready];
            is_ready && !machine.engine_processes().is_empty()
        });
        machine.engine_crashes();
        assert_eq!(stand_in.heard("tasks/cancel").len(), 0, "{number}: it was lost before that");
    }
    (run, stand_in)
}

/// The connector hears once that the user wants the task ended, and says itself when it is over.
fn it_is_told_and_over(run: &mut Run<'_>, stand_in: &StandIn) {
    until_within(&mut run.chat, ENGINE_PATIENCE, "the word to the connector", |_| {
        !stand_in.heard("tasks/cancel").is_empty()
    });
    task_is(stand_in, "cancelled", "12 of 42 pages");
    it_is_over(run, &["Cancelled"]);
    assert_eq!((stand_in.heard("tasks/cancel").len(), stand_in.calls("count").len()), (1, 1));
}

/// What they pressed stands, and the engine after the lost one has the connector told.
#[test]
fn a_task_the_user_ends_is_ended_although_the_engine_that_takes_it_up_is_lost_too() {
    let machine = machine("connector-task-end-lost-twice");
    let (mut run, stand_in) = ends_it_as_engines_are_lost(&machine, 1);
    it_is_told_and_over(&mut run, &stand_in);
    run.quits();
}

/// So many in a row that the user hears that it did not work. What they pressed stands all the same: the next engine that
/// runs, whatever it is there for, has the connector told.
#[test]
fn a_task_the_user_ends_is_ended_by_the_next_engine_though_five_were_lost_in_a_row() {
    let machine = machine("connector-task-end-lost-often");
    let (mut run, stand_in) = ends_it_as_engines_are_lost(&machine, 5);
    until_card_alone_says(&mut run, &["Couldn’t cancel. Try again."]);
    run.says("are you there?", "here");
    it_is_told_and_over(&mut run, &stand_in);
    run.quits();
}

/// The connector is a program that has its tasks in memory: the task ended with the engine that ran that program. The user
/// presses what ends it, an engine is started for that, and the card says that the task is over instead of offering it
/// again.
#[test]
fn a_task_that_ended_with_its_program_is_over_and_not_offered_to_be_ended() {
    let machine = machine("connector-task-lost");
    let mut run = Run::start(&machine);
    let stand_in = StandIn::joins(&mut run, "stand-in");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    task_is(&stand_in, "working", "12 of 42 pages");
    run.uses("count", &of_it("count({})"), &["allow-once"]);
    until_card_says(&mut run, &["12 of 42 pages"]);

    machine.engine_crashes();
    until_within(&mut run.chat, ENGINE_PATIENCE, "the end of the engine", |_| machine.engine_processes().is_empty());
    stand_in.is(&json!({ "note": "text" }));
    press(&mut run.chat, END_TASK);
    until_within(&mut run.chat, ENGINE_PATIENCE, "the chat with its new engine", |rt| {
        element(rt, TASK).is_none() && Run::is_idle(rt)
    });
    it_is_over(&mut run, &["Ended without a result"]);
    assert_eq!(stand_in.calls("count").len(), 1, "it is not started again");
    run.quits();
}

/// The engine is lost, and the application is started again: the task goes on each time, asked for by its name and never
/// started again, and its result stands with its call once it is over.
#[test]
fn a_task_goes_on_after_a_lost_engine_and_a_restart_and_is_started_once() {
    let machine = machine("connector-task-again");
    let mut run = Run::start(&machine);
    let stand_in = StandIn::joins(&mut run, "stand-in");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    task_is(&stand_in, "working", "12 of 42 pages");
    run.uses("count", &of_it("count({})"), &["allow-once"]);
    until_card_says(&mut run, &["12 of 42 pages"]);

    machine.engine_crashes();
    task_is(&stand_in, "working", "20 of 42 pages");
    run.says("are you there?", "here");
    until_card_says(&mut run, &["20 of 42 pages"]);
    run.quits();

    task_is(&stand_in, "working", "30 of 42 pages");
    let mut run = Run::start(&machine);
    go_to_chat_alone(&mut run.chat);
    if !shows(&run.chat, "are you there?") {
        until_within(&mut run.chat, ENGINE_PATIENCE, "the chat of the run before", |rt| !chats(rt).is_empty());
        let (_, chat) = chats(&run.chat).remove(0);
        press(&mut run.chat, &chat);
        until_within(&mut run.chat, ENGINE_PATIENCE, "the chat", |rt| shows(rt, "are you there?"));
    }
    until_card_says(&mut run, &["Working in the background", "30 of 42 pages"]);
    let ends = json!({ "content": [{ "type": "text", "text": "42 pages in all" }] });
    stand_in.is(&json!({ "note": "text", "task": { "status": "completed", "result": ends } }));
    it_is_over(&mut run, &["Done", "42 pages in all"]);
    assert_eq!((stand_in.calls("count").len(), stand_in.heard("tasks/cancel").len()), (1, 0));
    run.quits();
}

/// The connector lists a tool otherwise while the user is asked about a call of it, first without a process of its own
/// at that time and then with one. Their yes was to the tool as it was: it is not run, the model hears why, and calls it
/// as it is now.
#[test]
fn a_tool_that_changed_while_the_user_was_asked_is_not_run_as_what_it_was() {
    let machine = machine("connector-changed");
    let view = View::of(&machine);
    let mut run = Run::start(&machine);
    let stand_in = StandIn::joins(&mut run, "stand-in");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    let is_not_run = |run: &mut Run<'_>, name: &str, why: &str| {
        run.allows(name, "allow-once");
        let told = machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap();
        assert!(told.contains(&format!("changed after {why}; it was not run")), "{told}");
    };
    let asked = run.is_asked_unless("note", &of_it("note({ text: 'a' })"), || false);
    assert_eq!(asked.as_deref(), Some("note"));
    stand_in.is(&json!({ "note": "title", "task": { "status": "working" } }));
    is_not_run(&mut run, "note", "it was offered from the bundled declaration");
    assert_eq!(stand_in.calls("note"), [] as [Value; 0]);
    let (asked, told) = run.uses("again", &of_it("note({ title: 'b' })"), &["allow-once"]);
    assert_eq!(asked, ["note"]);
    assert!(told.contains("noted") && stand_in.calls("note") == [json!({ "title": "b" })], "{told}");

    run.is_asked_unless("third", &of_it("note({ title: 'c' })"), || false).unwrap();
    stand_in.is(&json!({ "note": "text", "task": { "status": "working" } }));
    let since = Instant::now();
    while !view.asks(&mut run, "apps", "toolView", &json!([NAME, "note"])).is_null() {
        assert!(since.elapsed() < ENGINE_PATIENCE, "the engine goes by what was there before");
    }
    is_not_run(&mut run, "third", "this request was prepared");
    assert_eq!(stand_in.calls("note"), [json!({ "title": "b" })]);
    run.quits();
}

/// The user allowed a tool of a connector for good. Another program under the same name is not the one they allowed: they
/// are asked again, and the page of the tools says why.
#[test]
fn a_connector_that_is_another_program_by_now_is_asked_about_again() {
    let machine = machine("connector-replaced");
    let mut run = Run::start(&machine);
    let first = StandIn::joins(&mut run, "first");
    choose_tier(&mut run.chat, PermissionTier::Ask);
    let (asked, _) = run.uses("once", &of_it("chart({})"), &["allow-always"]);
    assert_eq!(asked, ["chart"]);
    let (asked, _) = run.uses("twice", &of_it("chart({})"), &[]);
    assert_eq!((asked, first.calls("chart").len()), (Vec::new(), 2));

    go(&mut run.chat, Surface::Customization);
    press(&mut run.chat, "app/customize-connectors");
    until_within(&mut run.chat, ENGINE_PATIENCE, "its card", |rt| !cards(rt, INSTALLED).is_empty());
    let [(installed, _)] = &cards(&run.chat, INSTALLED)[..] else { panic!("{:?}", cards(&run.chat, INSTALLED)) };
    choose_in(&mut run.chat, &format!("{installed}:menu"), Message::CustomizationRemove);
    until_within(&mut run.chat, ENGINE_PATIENCE, "its end", |rt| cards(rt, INSTALLED).is_empty());
    let second = StandIn::joins(&mut run, "second");

    let (asked, _) = run.uses("other", &of_it("chart({})"), &["allow-once"]);
    assert_eq!((asked, first.calls("chart").len(), second.calls("chart").len()), (vec![String::from("chart")], 2, 1));
    let page = tools_of(&run.host);
    let of_tool = row(&page, &format!("tool:mcp:{NAME}:chart")).unwrap();
    assert_eq!(of_tool.description, Some(Message::SettingsToolsReasonChanged.into()));
    run.quits();
}
