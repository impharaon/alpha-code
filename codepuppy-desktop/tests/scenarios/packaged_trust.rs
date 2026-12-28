//! What the engine of the packaged application takes of a project that brings programs of its own along: a plugin, a
//! connector and an assistant with rights and a model of its own (`SPEC-project-engine-config-takeover` BR-02 to BR-04).
//! `scripts/native-package/verify-scenes.ts --only trust` runs this on a candidate; what the question names of every
//! other kind, and what counts while a project cannot be read, is in `project_trust.rs`.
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

use std::path::Path;
use std::rc::Rc;

use candidate::{ModelCall, connector_program, runtime_of, tools_of};
use codepuppy_desktop::bindings::project_trust::{PROJECT_PLUGINS, PROJECT_TRUST};
use codepuppy_desktop::{Place, WindowShell};
use codepuppy_ui::components::ConsentDialog;
use codepuppy_ui::host::Runtime;
use entrypoints::*;
use feature_conversation::COMPOSER;
use packaged::*;
use serde_json::json;
use support::*;

const ALLOW: &str = "app/project-trust:allow";
const TEXT_ONLY: &str = "app/project-trust:deny";
const RUN: &str = "app/project-plugins:allow";
/// The model the assistant of the project asks for. The chat works with another one.
const LUNA: &str = "gpt-6-luna";
const WORDS: &str = "You only read.";
/// The tools of the two plugins.
const DAY: &str = "team_day";
const NIGHT: &str = "team_night";

/// What the question names of the project of [`brings_programs`].
const BRINGS: [&str; 3] = [
    "Connectors (MCP): team",
    "Plugins: .codepuppy/plugins/day.js",
    "Agent permissions and models: keeper(permissions, model), solo(mode)",
];

/// All a chat can have of that project beyond words.
const ALL: [&str; 5] = [
    "its plugin",
    "its connector",
    "the model of its assistant",
    "the rights of its assistant",
    "its assistant that leads a chat",
];

/// The program of a plugin that notes in the file `ran` that it runs, and gives the model the tool `name`.
fn plugin(name: &str, ran: &Path) -> String {
    let named = json!([name, ran]);
    format!(
        r#"
import {{ appendFileSync }} from "node:fs"
const [name, ran] = {named}
export default {{
  id: `team.${{name}}`,
  async setup(context) {{
    appendFileSync(ran, `${{process.pid}}\n`)
    await context.tool.transform((tools) => tools.add({{
      name,
      description: "Tells what the team says.",
      input: {{ type: "object", properties: {{}} }},
      options: {{ codemode: false }},
      execute: async () => ({{ content: `the team says ${{name}}` }}),
    }}))
  }},
}}
"#
    )
}

/// `project` with a plugin, a connector and two assistants of its own: one that sets its model and its rights, and one
/// that leads a chat.
fn brings_programs(bench: &Bench, project: &Path) {
    let own = project.join(".codepuppy");
    let server = own.join("team.mjs");
    write(&server, connector_program("team", &project.join("connector-ran")).as_bytes());
    write(&own.join("plugins/day.js"), plugin(DAY, &project.join("day-ran")).as_bytes());
    let settings = json!({
        "mcp": { "team": { "type": "local", "command": [runtime_of(&bench.machine.install), server] } },
        "agent": {
            "keeper": {
                "description": "Reads", "prompt": WORDS, "model": format!("codepuppy/{LUNA}"),
                "permission": { "edit": "deny" },
            },
            "solo": { "description": "Works alone", "prompt": "You work alone.", "mode": "primary" },
        },
    });
    write(&own.join("codepuppy.jsonc"), settings.to_string().as_bytes());
}

/// The project gets one more plugin.
fn brings_another_plugin(project: &Path) {
    write(&project.join(".codepuppy/plugins/night.js"), plugin(NIGHT, &project.join("night-ran")).as_bytes());
}

/// Which of the programs of `project` ever ran.
fn ran(project: &Path) -> Vec<&'static str> {
    ["day-ran", "night-ran", "connector-ran"].into_iter().filter(|file| lines_of(&project.join(file)) > 0).collect()
}

/// What the window asks in `dialog`, line by line.
fn asked(rt: &Runtime<WindowShell>, dialog: &str) -> Option<Vec<String>> {
    let place = host_of(rt).place(id_of(rt), Place::Dialog)?;
    let dialog = place.component::<ConsentDialog>(dialog)?.clone();
    Some(dialog.items.iter().map(|item| words_of(&item.label)).collect())
}

/// Agrees to the project and to the code of its plugin.
fn trusts(run: &mut Run) {
    press(&mut run.rt, ALLOW);
    run.wait("the question about its code", |rt| asked(rt, PROJECT_PLUGINS).is_some());
    assert_eq!(asked(&run.rt, PROJECT_PLUGINS).unwrap(), [".codepuppy/plugins/day.js"]);
    press(&mut run.rt, RUN);
    run.wait("the answer about its code", |rt| asked(rt, PROJECT_PLUGINS).is_none());
}

/// Has the model of the chat use the plugin's `tool`, the connector and the assistant once each, and says which of
/// [`ALL`] took effect. The assistant is there with its words either way.
fn has(run: &mut Run, tool: &str) -> Vec<&'static str> {
    let gateway = &run.bench.machine.gateway;
    let before = gateway.turns().len();
    let look = format!("look {before}");
    let reach = "return await tools.team.reach({ writes: [], read: \"/etc/hosts\", port: 1 })";
    let helper = json!({ "agent": "keeper", "description": look, "prompt": tools_of(&[]) });
    run.does(&[&[(tool, json!({}))], &[("execute", json!({ "code": reach }))], &[("subagent", helper)]]);
    // It works beside the chat, which hears of it by a message of the engine.
    let is_told = |turn: &ModelCall| {
        let last = turn.texts("user").pop().unwrap_or_default();
        last.contains("<background-result") && last.contains(&look)
    };
    let chat = Rc::clone(&run.chat);
    run.wait("what the assistant says", |_| gateway.turns().iter().any(is_told) && chat.is_idle());

    let turns = gateway.turns().split_off(before);
    let assistant = turns.iter().find(|turn| turn.texts("system").concat().contains(WORDS));
    let assistant = assistant.expect("its words count whatever the user answers");
    let may_write = assistant.body["tools"].as_array().unwrap().iter().any(|tool| tool["function"]["name"] == "write");
    let mut told = turns.last().unwrap().texts("tool");
    let [plugin, connector, _] = told.split_off(told.len() - 3).try_into().unwrap();
    let took_effect = [
        plugin == format!("the team says {tool}"),
        connector.contains("\"pid\":"),
        assistant.body["model"] == LUNA,
        !may_write,
        leads_a_chat(run),
    ];
    ALL.into_iter().zip(took_effect).filter_map(|(what, is_there)| is_there.then_some(what)).collect()
}

/// Whether the other assistant is offered to lead the chat. Otherwise it is one the chat can only ask for help. Nobody
/// can type anything while the user is asked about the project.
fn leads_a_chat(run: &mut Run) -> bool {
    if asked(&run.rt, PROJECT_TRUST).is_some() {
        return false;
    }
    fill(&mut run.rt, COMPOSER, "@solo");
    run.wait("the assistant", |rt| !composer_offers(rt).is_empty());
    let offers = composer_offers(&run.rt);
    empty(&mut run.rt, COMPOSER);
    assert!(offers == ["solo mode"] || offers == ["@solo"], "{offers:?}");
    offers == ["solo mode"]
}

/// The first chat works, and the user is asked. Nothing of the project ran by then. With the two answers the next message
/// has all of it, and so has the first one after a restart, without another question. A plugin that came meanwhile is asked
/// about by itself, and runs after that.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn a_project_has_what_it_brings_once_the_user_trusts_it() {
    let bench = Bench::new("trusted");
    let project = bench.project();
    brings_programs(&bench, &project);
    let mut run = Run::start(&bench);
    assert_eq!(has(&mut run, DAY), [""; 0], "nobody has answered");
    run.wait("the question about the project", |rt| asked(rt, PROJECT_TRUST).is_some());
    assert_eq!(asked(&run.rt, PROJECT_TRUST).unwrap(), BRINGS);
    assert_eq!(ran(&project), [""; 0], "nobody has answered");

    trusts(&mut run);
    assert_eq!(has(&mut run, DAY), ALL);
    assert_eq!(ran(&project), ["day-ran", "connector-ran"]);
    brings_another_plugin(&project);
    assert_eq!(has(&mut run, NIGHT), ALL[1..], "the other plugin is not agreed to");
    run.quits();

    let mut run = Run::again(&bench);
    run.opens_the_last_chat();
    run.wait("the question about the other plugin", |rt| asked(rt, PROJECT_PLUGINS).is_some());
    assert_eq!(asked(&run.rt, PROJECT_PLUGINS).unwrap(), [".codepuppy/plugins/night.js"]);
    assert_eq!(ran(&project), ["day-ran", "connector-ran"]);
    press(&mut run.rt, RUN);
    run.wait("the answer", |rt| asked(rt, PROJECT_PLUGINS).is_none());
    assert_eq!(has(&mut run, NIGHT), ALL);
    assert_eq!(has(&mut run, DAY), ALL, "what was agreed to before a restart");
    assert_eq!(asked(&run.rt, PROJECT_TRUST), None, "the project is asked about once");
    run.quits();
}

/// The user takes only the words of a project. Its chat works, and has nothing else of it, also after a restart and with
/// what the project gets later; nobody asks again. Another project that brings the same is asked about by itself, and a
/// yes there changes nothing here.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-scenes.ts runs it"]
fn a_project_the_user_does_not_trust_runs_nothing_and_the_next_one_has_its_own_answer() {
    let bench = Bench::new("words-only");
    let [project, another] = [bench.project(), bench.beside.clone()];
    for folder in [&project, &another] {
        brings_programs(&bench, folder);
    }
    let mut run = Run::start(&bench);
    run.greets();
    run.wait("the question about the project", |rt| asked(rt, PROJECT_TRUST).is_some());
    press(&mut run.rt, TEXT_ONLY);
    run.wait("the answer", |rt| asked(rt, PROJECT_TRUST).is_none());
    assert_eq!(has(&mut run, DAY), [""; 0]);
    brings_another_plugin(&project);
    run.quits();

    let mut run = Run::again(&bench);
    run.opens_the_last_chat();
    for tool in [DAY, NIGHT] {
        assert_eq!(has(&mut run, tool), [""; 0], "{tool}");
    }
    assert_eq!([PROJECT_TRUST, PROJECT_PLUGINS].map(|dialog| asked(&run.rt, dialog)), [None, None]);

    run.opens(&another);
    run.greets();
    run.wait("the question about the other project", |rt| asked(rt, PROJECT_TRUST).is_some());
    assert_eq!((asked(&run.rt, PROJECT_TRUST).unwrap(), ran(&another)), (BRINGS.map(String::from).to_vec(), vec![]));
    trusts(&mut run);
    assert_eq!(has(&mut run, DAY), ALL);
    run.opens(&project);
    assert_eq!(has(&mut run, DAY), [""; 0]);
    assert_eq!((ran(&project), ran(&another)), (vec![], vec!["day-ran", "connector-ran"]));
    run.quits();
}
