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
use codepuppy_desktop::Surface;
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
