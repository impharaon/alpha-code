//! Scenario (§4.11, §6.10): what the steps of a turn say of what the model had done, in a real window over the
//! engine of this repository. What the engine reports decides: nothing in the host is replaced for it.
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

use std::path::PathBuf;
use std::sync::Arc;

use candidate::*;
use codepuppy_cloud::{CloudToolCall, FirstPartyCloudTool, TaskOrder};
use codepuppy_contracts::entities::{CanonicalToolId, ToolOrigin};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::AnsweredQuestion;
use codepuppy_desktop::composition::managed_engine::EngineInstall;
use codepuppy_desktop::{DesktopHost, HostSeams, Surface, WindowShell};
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_session::tool_display::TrustedAuthorityKind;
use codepuppy_ui::components::{PreviewPicture, ProducedFile, StepDetail, TurnStep, TurnStepState};
use codepuppy_ui::frame::TITLE_STATUS_KEY;
use codepuppy_ui::host::{Env, Key, Mods, Runtime};
use codepuppy_ui::system::png_of;
use codepuppy_ui::{I18nCatalog, Locale, Message};
use entrypoints::*;
use feature_conversation::{ELICITATION_SUBMIT, SEND, elicitation_options};
use production::CountingEngine;
use serde_json::json;
use support::*;

/// The application on a machine, with a window on a chat that is about its folder.
struct Chat {
    host: DesktopHost,
    rt: Runtime<WindowShell>,
}

impl Chat {
    fn begin(machine: &Machine, tier: PermissionTier) -> Self {
        let (host, _) = machine.start();
        let mut rt = opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)));
        ready_to_chat(&machine.world, &mut rt, "acct_a");
        go(&mut rt, Surface::Workspace);
        fill(&mut rt, "workspace/folder-input", machine.world.directory().as_str());
        press(&mut rt, "workspace/open-folder");
        until(&mut rt, "the folder", |rt| element(rt, "workspace/files").is_some());
        go(&mut rt, Surface::Conversation);
        choose_tier(&mut rt, tier);
        Self { host, rt }
    }

    fn wait(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        until_within(&mut self.rt, ENGINE_PATIENCE, what, done);
    }

    fn sends(&mut self, text: &str) {
        fill(&mut self.rt, feature_conversation::COMPOSER, text);
        press(&mut self.rt, SEND);
    }

    /// Waits for the end of the turn that says `reply` last.
    fn ends_with(&mut self, reply: &str) {
        self.wait(reply, |rt| {
            let (host, snapshot) = (host_of(rt), host_of(rt).session_snapshot());
            let session = host.chat(id_of(rt)).and_then(|chat| chat.session);
            let status = session.and_then(|session| Some(snapshot.timeline(&session)?.status().clone()));
            rows(rt).last().is_some_and(|last| last == reply) && status == Some(ExecutionStatus::Idle)
        });
    }

    /// The step of the call `id`, whether or not it is folded away.
    fn step(rt: &Runtime<WindowShell>, id: &str) -> Option<TurnStep> {
        let page = host_of(rt).page(id_of(rt)).unwrap();
        page.component::<TurnStep>(&format!("conversation/item-tool:{id}")).cloned()
    }

    fn quits(self) {
        let report = self.host.shutdown(PATIENCE);
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
    }
}

/// The model has two commands run at once, and the user is asked about each. The steps the user is asked about say
/// so, and no other: the one that was allowed goes on. A card that is put aside changes nothing of what waits.
#[test]
fn the_step_that_waits_for_the_user_is_the_one_that_is_asked_about() {
    let machine = Machine::new("steps-ask");
    let mut chat = Chat::begin(&machine, PermissionTier::Ask);
    let runs = |line: &str| json!({ "command": line });
    let long = "while [ ! -e go ]; do sleep 0.1; done; echo first";
    machine.gateway.calls_next_together(&[("call_1", "shell", runs(long)), ("call_2", "shell", runs("echo second"))]);
    machine.gateway.says_next("both ran");
    chat.sends("run both");
    let states = |rt: &Runtime<WindowShell>| ["call_1", "call_2"].map(|id| Chat::step(rt, id).map(|step| step.state));
    let waits = [Some(TurnStepState::Waiting); 2];
    chat.wait("that both wait", |rt| states(rt) == waits);
    let catalog = I18nCatalog::new(Locale::EnUs);
    let title = |rt: &Runtime<WindowShell>| label_of(rt, TITLE_STATUS_KEY);
    let asks = catalog.text(Message::ConversationWaitsApproval);
    assert_eq!(title(&chat.rt).as_deref(), Some(asks));

    // The first card is about the first call: that one goes on, and the other still waits.
    press(&mut chat.rt, &card("allow-once"));
    let goes_on = [Some(TurnStepState::Running), Some(TurnStepState::Waiting)];
    chat.wait("that the first goes on", |rt| states(rt) == goes_on);
    assert_eq!(title(&chat.rt).as_deref(), Some(asks));
    // Escape returns focus to the composer and never dismisses the card.
    for _ in 0..2 {
        key(&mut chat.rt, Key::Escape, Mods::NONE);
    }
    assert!(element(&chat.rt, &card("allow-once")).is_some(), "Escape must not dismiss the approval card");
    assert_eq!((states(&chat.rt), title(&chat.rt).as_deref()), (goes_on, Some(asks)));

    write(&std::path::Path::new(machine.world.directory().as_str()).join("go"), b"");
    let first = [Some(TurnStepState::Done), Some(TurnStepState::Waiting)];
    chat.wait("the end of the first", |rt| states(rt) == first);
    // The approval card stays visible even on another page, and when returning to the chat.
    go(&mut chat.rt, Surface::Settings);
    chat.wait("the card on settings", |rt| element(rt, &card("allow-once")).is_some());
    go(&mut chat.rt, Surface::Conversation);
    chat.wait("the card again", |rt| element(rt, &card("allow-once")).is_some());
    press(&mut chat.rt, &card("allow-once"));
    chat.ends_with("both ran");
    assert_eq!(states(&chat.rt), [Some(TurnStepState::Done); 2]);
    chat.quits();
}

/// The model asks the user. Once that is answered its step says what was chosen, and opens to what there was.
#[test]
fn a_question_the_user_answered_can_be_read_again_in_its_step() {
    let machine = Machine::new("steps-question");
    let mut chat = Chat::begin(&machine, PermissionTier::Auto);
    let options = json!([
        { "label": "Friday", "description": "The end of the week" },
        { "label": "Monday", "description": "The start of it" },
    ]);
    let question = json!({ "questions": [{ "question": "Which day?", "header": "Day", "options": options }] });
    machine.gateway.calls_next("call_1", "question", &question);
    machine.gateway.says_next("the day is known");
    chat.sends("plan the week");
    chat.wait("the question", |rt| element(rt, ELICITATION_SUBMIT).is_some());
    choose(&mut chat.rt, elicitation_options(0), "Friday");
    press(&mut chat.rt, ELICITATION_SUBMIT);
    chat.ends_with("the day is known");
    let step = Chat::step(&chat.rt, "call_1").unwrap();
    assert_eq!((step.state, step.object.as_deref()), (TurnStepState::Done, Some("Which day?")));
    assert_eq!(step.end, ["You chose Friday".to_owned().into()]);
    let options = vec![("Friday".to_owned(), true), ("Monday".to_owned(), false)];
    let answered = AnsweredQuestion { question: "Which day?".to_owned(), options, own: Vec::new() };
    assert_eq!(step.detail[0], StepDetail::Answers([answered].into()));
    chat.quits();
}

/// The model uses a tool that comes with the application, and one of its cloud. Their steps say whose they are and
/// where they ran, and what the cloud was asked for. What is asked about does not follow from that: the gate of the
/// extension asks for both, by its own knowledge of whose they are.
#[test]
fn a_tool_of_the_application_is_shown_as_its_own() {
    let machine = Machine::new("steps-own").with_the_own_tools_listed();
    let mut chat = Chat::begin(&machine, PermissionTier::Ask);
    let mut uses = |call: &str, tool: &str, input: serde_json::Value| {
        let reply = format!("used {tool}");
        machine.gateway.calls_next(call, tool, &input);
        machine.gateway.says_next(&reply);
        chat.sends(&format!("use {tool}"));
        chat.wait("the card", |rt| element(rt, &card("allow-once")).is_some());
        press(&mut chat.rt, &card("allow-once"));
        chat.ends_with(&reply);
        let step = Chat::step(&chat.rt, call).unwrap();
        (step.state, step.verb, step.object, step.detail)
    };
    let catalog = I18nCatalog::new(Locale::EnUs);
    let from = |whose, place| StepDetail::Origin(format!("{} · {}", catalog.text(whose), catalog.text(place)).into());

    let (state, verb, object, detail) = uses("call_1", "codepuppy_echo", json!({ "text": "hello" }));
    assert_eq!((state, verb), (TurnStepState::Done, Some(Message::StepFromBuiltin.into())));
    assert_eq!(object.as_deref(), Some("codepuppy_echo"));
    let hidden = StepDetail::Note(Message::StepHiddenOwn.into());
    assert_eq!(detail, [hidden, from(Message::StepFromBuiltin, Message::StepRanHere)]);

    let (state, verb, object, detail) = uses("call_2", "cloud_web_search", json!({ "query": "weekly report" }));
    assert_eq!((state, verb), (TurnStepState::Done, Some(Message::StepSearch.into())));
    assert_eq!(object.as_deref(), Some("weekly report"));
    let asked = StepDetail::Output("weekly report".to_owned());
    assert_eq!(detail, [asked, from(Message::StepFromCloud, Message::StepRanInCloud)]);
    chat.quits();
}

/// A line under the answer of a file the assistant handed over: its key, the name, the kind and the size of the small
/// picture.
type Handed = (String, String, String, Option<(u32, u32)>);

fn handed(rt: &Runtime<WindowShell>) -> Vec<Handed> {
    let page = host_of(rt).page(id_of(rt)).unwrap();
    let keys = rt.elements().into_iter().filter_map(|info| info.key).filter(|key| key.contains(":given-"));
    let line = |key: String| {
        let line = page.component::<ProducedFile>(&key)?;
        let (kind, picture) = line.handed.clone()?;
        let size = picture.map(|picture| (picture.width, picture.height));
        Some((key, line.name.clone(), kind, size))
    };
    keys.filter_map(line).collect()
}

/// The picture the assistant took up and the files of a task of the cloud it asked about have a line each under the
/// answer. A press shows the picture beside the chat, as the call gave it although the file is gone, and what the task
/// made from where it was saved in the folder it was started for.
#[test]
fn what_the_assistant_hands_over_is_seen_under_its_answer_and_opens_beside_it() {
    const REPORT: &[u8] = b"three things are new";
    let machine = Machine::new("steps-handed").with_the_own_tools_listed();
    let folder = PathBuf::from(machine.world.directory().as_str());
    let chart = png_of(120, 60, &[200, 40, 60, 255].repeat(120 * 60)).unwrap();
    std::fs::write(folder.join("chart.png"), chart).unwrap();
    let mut chat = Chat::begin(&machine, PermissionTier::Auto);
    machine.gateway.calls_next("call_1", "read", &json!({ "path": "chart.png" }));
    machine.gateway.says_next("this is the chart");
    chat.sends("show me the chart");
    chat.ends_with("this is the chart");
    let is_chart = |rt: &Runtime<WindowShell>| matches!(&handed(rt)[..], [(_, name, kind, Some((120, 60)))] if name == "chart.png" && kind == "PNG");
    chat.wait("the small picture", is_chart);
    std::fs::remove_file(folder.join("chart.png")).unwrap();
    let line = handed(&chat.rt).remove(0).0;
    press(&mut chat.rt, &line);
    let at_the_right = |rt: &Runtime<WindowShell>| {
        let shown = node(rt, feature_workspace::PICTURE_KEY)?;
        let picture = &<&PreviewPicture>::try_from(&shown).ok()?.picture;
        Some((picture.width, picture.height))
    };
    chat.wait("the picture beside the chat", |rt| at_the_right(rt) == Some((120, 60)));

    let folder = machine.world.directory();
    let body = json!({ "autonomy": "pipeline", "kind": "code-review", "input": { "code": "fn main() {}" } });
    let order = Some(TaskOrder { kind: Some("code-review".to_owned()), folder, session: None, run: None });
    let task = CloudToolCall::new(FirstPartyCloudTool::Dispatch, body.to_string());
    chat.host.cloud_dispatch(&CloudToolCall { order, ..task }).unwrap();
    let job = "job_acct_a_1";
    {
        let mut state = machine.world.platform.state();
        // What the sample of the service says of a task that is done names this file.
        state.schedules.files.insert(job.into(), vec![("art_job_fixture1_0_deadbeef", "review.md", REPORT)]);
        state.jobs.insert(job.into(), json!("completed"));
    }
    machine.gateway.calls_next("call_3", "cloud_status", &json!({ "job_id": job }));
    machine.gateway.says_next("it is done");
    chat.sends("what became of it");
    chat.ends_with("it is done");
    let of_the_task = |rt: &Runtime<WindowShell>| {
        handed(rt).into_iter().find(|(_, name, kind, size)| name == "review.md" && kind == "MD" && size.is_none())
    };
    let line = of_the_task(&chat.rt).expect("what the task made is named").0;
    let clock = Arc::clone(&machine.world.clock);
    chat.wait("the file", |rt| {
        clock.advance_millis(1_000);
        element(rt, &line).is_some_and(|line| line.role == "button")
    });
    press(&mut chat.rt, &line);
    chat.wait("what the task made", |rt| {
        rt.elements().iter().any(|info| info.text.as_deref().is_some_and(|text| text.contains("three things are new")))
    });
    chat.quits();
}

/// Whose a tool is comes from the installation the application starts its engines from, and from what its cloud offers.
/// What is on none of these lists is not its own, whoever vouches for it, and without them only the cloud's are.
#[test]
fn the_own_tools_are_those_the_installation_lists_and_those_of_the_cloud() {
    use TrustedAuthorityKind::{Bundled, Cloud};
    let root = TempRoot::new("own-tools", BuildChannel::Dev);
    // Nothing of this computer is opened by asking for it.
    let shown = || {
        let own = HostSeams::system(&root.layout(), CountingEngine::managed(), |_| None).unwrap().system.own_tools;
        let evidence = Sha256Digest::hash_bytes(b"the files of some version");
        [
            (ToolOrigin::Plugin, "plugin:%2Fan%2Folder%2Fversion:codepuppy_echo", Bundled, "plugin:codepuppy-ext"),
            (ToolOrigin::Mcp, "mcp:word:read_docx", Bundled, "mcp:word"),
            (ToolOrigin::Plugin, "plugin:codepuppy-cloud:cloud_web_search", Cloud, "native:codepuppy-cloud"),
            (ToolOrigin::Plugin, "plugin:%2Fan%2Folder%2Fversion:tidy", Bundled, "plugin:codepuppy-ext"),
        ]
        .map(|(origin, tool, kind, binding)| {
            own.verifies(origin, &CanonicalToolId::new(tool).unwrap(), kind, binding, &evidence)
        })
    };
    assert_eq!(shown(), [false, false, true, false]);

    let install = EngineInstall::of_this_application(&codepuppy_storage::resolve_data_layout(&root.layout()).unwrap());
    // As `packages/ext/scripts/build.ts` writes it.
    let extension = r#"{
  "moduleSha256": "6e340b9cffb37a989ca544e6bb780a2c78901d3fb33738768511a30617afa01d",
  "tools": ["cloud_web_search", "codepuppy_echo"],
  "readable": { "cloud_web_search": "Search the web", "codepuppy_echo": "Echo" }
}
"#;
    write(&install.ext_plugin.unwrap().join("bundled-tools.json"), extension.as_bytes());
    // A real one (`packages/ext/test-fixtures/office-mcp/PROVENANCE.txt`).
    write(&install.office_manifest, include_bytes!("../../../packages/ext/test-fixtures/office-mcp/tools.json"));
    assert_eq!(shown(), [true, true, true, false]);
}
