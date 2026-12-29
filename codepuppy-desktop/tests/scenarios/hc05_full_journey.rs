//! HC-05 (C5, ADR-063#entry, ADR-059#runtime): one user on one data root, from the first start to a
//! scheduled run and the clear that leaves a first start again. Every step is a press, a typed text or
//! a link in a real headless window over the Production composition, and what counts is what the window
//! draws, what the data root and the project hold and what reached the other side
//! (`tests/support/entrypoints.rs`).
//!
//! The pages are proven one by one in `tests/integration/c5_product_entrypoints_g8.rs`. Here they are
//! used one after another, so each finds what the ones before it left.
//!
//! `scripts/native-architecture/g8.ts` reads this file for the proof of HC-05.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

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

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{InstallScope, SessionId};
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_engine::sidecar_wire::{CloudCallReply, CloudCallTool};
use codepuppy_ui::host::{A11yRole, Env, Key, Mods, Runtime};
use codepuppy_ui::{Message, action_list_key, list_item_key};
use codepuppy_workspace::{ClearLevel, ClearPhase};
use entrypoints::*;
use feature_conversation::COMPOSER;
use packages::{pid, repo};
use production::account_of;
use serde_json::{Value, json};
use support::*;

/// A clip of 40 ms that the platform's own tests use, and a document and a picture other programs made.
const CLIP: &str = "codepuppy-desktop/tests/samples/platform-sample.mp4";
const SAMPLES: &str = "codepuppy-desktop/crates/codepuppy-preview/samples";
/// How many files of a folder are listed at once, and how many the long folder has.
const BATCH: usize = 2000;
const FILES: usize = BATCH + 3;

/// Opens a headless window on `surface` and waits until what the start brings back is there.
fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// What the window says went wrong.
fn alert(rt: &Runtime<WindowShell>) -> bool {
    element(rt, WINDOW_ERROR_KEY).is_some()
}

/// The project of the user: two files under git, a document, a picture and a folder with more files than
/// are listed at once.
fn project(world: &World) {
    let folder = &world.folder.path;
    for (sample, name) in [("python-docx.docx", "contract.docx"), ("pillow.png", "chart.png")] {
        std::fs::copy(repo().join(SAMPLES).join(sample), folder.join(name)).unwrap();
    }
    std::fs::create_dir_all(folder.join("long")).unwrap();
    for at in 0..FILES {
        std::fs::write(folder.join(format!("long/f{at:04}.txt")), "").unwrap();
    }
    repository(folder, &[("a.txt", "a\n"), ("b.txt", "b\n")]);
}

/// The first start: a setting is changed, and the next start shows it.
fn a_setting_outlives_the_first_start(world: &World) {
    let host = world.compose().desktop_host(world.config(None));
    let mut rt = window(&host, Surface::Settings);
    let size = a11y_node(&rt, "settings/font-size").unwrap();
    assert_eq!((size.role(), size.numeric_value()), (A11yRole::SpinButton, Some(14.0)));
    type_font_size(&mut rt, 17);
    refresh(&mut rt);
    assert_eq!(host.presented(id_of(&rt)).unwrap().font_size, 17);
    host.shutdown(PATIENCE);
}

/// The account, and then an endpoint of the user's own whose model the chat runs on.
fn an_account_and_a_model_of_ones_own(world: &World, rt: &mut Runtime<WindowShell>) {
    go(rt, Surface::Account);
    sign_in(world, rt, "account/sign-in", "acct_h");
    assert_eq!(balance(rt), yuan(100_000));
    go(rt, Surface::Models);
    press(rt, "models/picker");
    until(rt, "the platform's models", |rt| offers(rt, "models/picker-option-platform", "DeepSeek V4 Flash").is_some());
    press(rt, "models/custom-add");
    for (field, text) in [
        ("models/custom-id", "my-lab"),
        ("models/custom-url", "https://lab.example.test/v1"),
        ("models/custom-model", "lab-large"),
        ("models/custom-key", "sk-g8-journey"),
    ] {
        fill(rt, field, text);
    }
    compose(rt, "models/custom-name", "shi yan shi", "实验室");
    press(rt, "models/custom-save");
    until(rt, "the model of the endpoint", |rt| offers(rt, "models/picker-option-custom", "lab-large").is_some());
    choose(rt, "models/picker-option-custom", "lab-large");
}

/// The folder: a document and a picture are shown as what they are, and every file of the long folder
/// can be reached.
fn a_project_is_opened_and_looked_at(world: &World, rt: &mut Runtime<WindowShell>) {
    go(rt, Surface::Workspace);
    assert_text_fields(rt, "workspace/folder-input");
    fill(rt, "workspace/folder-input", world.directory().as_str());
    press(rt, "workspace/open-folder");
    until(rt, "the folder", |rt| rail::lists(rt, "contract.docx"));
    rail::enter(rt, "contract.docx");
    until(rt, "the document", |rt| node(rt, "workspace/preview-pages").is_some());
    let pages = a11y_node(rt, "workspace/preview-pages").unwrap();
    assert!(pages.value().is_some_and(|text| text.contains("First bold & plain text")), "{pages:?}");
    rail::enter(rt, "chart.png");
    until(rt, "the picture", |rt| node(rt, feature_workspace::PICTURE_KEY).is_some());
    let facts = label_of(rt, feature_workspace::PICTURE_KEY).unwrap();
    assert!(facts.starts_with("image/png · 48 × 32 · "), "{facts}");

    rail::enter(rt, "long");
    let more = format!("… +{}", FILES - BATCH);
    rail::finds(rt, &more);
    let last = format!("f{:04}.txt", FILES - 1);
    assert!(!rail::lists(rt, &last), "not all of them are listed");
    // That row is far below the window; the keyboard gets there from the end of the list.
    let row = rail::file(&more);
    tab_to(rt, &rail::file("f0000.txt"));
    key(rt, Key::End, Mods::NONE);
    for _ in 0..10 {
        if focused(rt).as_ref() == Some(&row) {
            break;
        }
        key(rt, Key::Up, Mods::NONE);
    }
    assert_eq!(focused(rt), Some(row));
    key(rt, Key::Enter, Mods::NONE);
    until(rt, "the other files", |rt| rail::lists(rt, &last));
    // The way back stands above the list, which is scrolled to its end.
    tab_to(rt, &list_item_key(feature_workspace::WAY_KEY, 0));
    key(rt, Key::Enter, Mods::NONE);
    rail::finds(rt, "long");
    assert_eq!(host_of(rt).job_error(id_of(rt)), None);
}

/// Two windows show the same changes, and one stages the first of them. The other one's press means the
/// file it still shows there, never the one that took its place.
fn a_press_means_the_file_its_window_shows(world: &World, host: &DesktopHost, rt: &mut Runtime<WindowShell>) {
    let read = |file: &str| std::fs::read_to_string(world.folder.path.join(file)).unwrap();
    for file in ["a.txt", "b.txt"] {
        std::fs::write(world.folder.path.join(file), "changed\n").unwrap();
    }
    let change = |entry, part| action_list_key("workspace/changes", entry, part);
    let mut other = window(host, Surface::Workspace);
    for rt in [&mut *rt, &mut other] {
        rail::of_folder(rt, Message::WorkspaceReviewAll);
        until(rt, "both changes", |rt| entries(rt, "workspace/changes").len() == 2);
    }
    press(&mut other, &change(0, "stage"));
    until(&mut other, "the stage", |rt| entries(rt, "workspace/changes").len() == 1);
    // The first window has not drawn since: its first row is a.txt on the screen, and b.txt by now.
    let (x, y) = rt.find(&change(0, "revert")).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    refresh(rt);
    assert_eq!([read("a.txt"), read("b.txt")], ["changed\n", "changed\n"], "nothing the user did not mean is put back");
    // Drawn again, the first row is b.txt and the same press means it.
    press(rt, &change(0, "revert"));
    until(rt, "no change", |rt| element(rt, "workspace/changes-none").is_some());
    assert_eq!([read("a.txt"), read("b.txt")], ["changed\n", "b\n"]);
    host.close_window(id_of(&other));
}

/// Types `text`, sends it, and waits until its turn runs. Returns its session.
fn ask(world: &World, rt: &mut Runtime<WindowShell>, text: &str) -> String {
    let before = world.engine.state().prompts.len();
    fill(rt, COMPOSER, text);
    press(rt, "conversation/send");
    until(rt, "the turn", |rt| {
        world.engine.state().prompts.len() == before + 1 && node(rt, "conversation/stop").is_some()
    });
    let (session, _, sent) = world.engine.state().prompts.last().unwrap().clone();
    assert!(sent.starts_with(text), "{sent}");
    session
}

/// A chat in the project: a clip goes along with what is said in it, a word that may not be sent stays
/// here, the finished turn is archived, and computer use is allowed until it is stopped. Returns its
/// session.
fn a_chat_about_a_clip_that_may_use_the_computer(world: &World, rt: &mut Runtime<WindowShell>) -> String {
    go(rt, Surface::Conversation);
    assert_text_fields(rt, COMPOSER);
    fill(rt, COMPOSER, "前一个合成词后");
    press(rt, "conversation/send");
    assert!(alert(rt), "the window says why it was not sent");
    assert_eq!(value(rt, COMPOSER), "前一个合成词后", "it can still be changed");
    empty(rt, COMPOSER);

    // The clip is uploaded once the user allows it, and what is said in it is there before the send.
    attach(rt, &repo().join(CLIP));
    until(rt, "the question about the clip", |rt| element(rt, &card("allow-once")).is_some());
    assert_eq!(world.platform.state().uploaded.len(), 0, "nothing leaves before the answer");
    press(rt, &card("allow-once"));
    until(rt, "the upload", |_| world.platform.state().uploaded.len() == 1);
    let mut said = sample(CLIP_RESULT);
    said["source_range"] = json!({ "start_ms": 0, "end_ms": 40 });
    said["response"]["text"] = json!("录音里说：周五交付");
    world.platform.state().jobs.insert("job_acct_h_1".into(), said);
    until(rt, "the transcript", |rt| {
        world.clock.advance_millis(1_000);
        said_of_file(rt, 0) == Some(Message::ConversationTranscriptReady.key())
    });
    let session = ask(world, rt, "整理这段录音");
    let posted = world.engine.state().posted.last().unwrap().clone();
    assert!(posted["text"].as_str().unwrap().contains("录音里说：周五交付"), "{posted}");
    assert_eq!(posted["files"].as_array().map(Vec::len), Some(1), "the clip itself goes along too");
    {
        let engine = world.engine.state();
        assert_eq!(engine.chats[&session].location["directory"], json!(world.directory().as_str()));
        assert_eq!(engine.chats[&session].model, json!({ "id": "lab-large", "providerID": "my-lab" }));
    }
    world.engine.say(&session, "周五交付，已记下");
    until(rt, "the answer", |rt| shows(rt, "周五交付，已记下"));
    world.engine.end_turn(&session);
    until(rt, "the archive", |_| world.platform.state().archived.len() == 1);
    let kept = world.platform.state().archived[0].clone();
    assert_eq!(kept["engine_session_id"], json!(session));
    assert_eq!(kept["messages"][1]["text"], json!("周五交付，已记下"));

    // Allowed for the chat, the next call of the driver needs no answer. Stopping ends both.
    let chat = SessionId::new(session.clone()).unwrap();
    let may = |rt: &Runtime<WindowShell>| host_of(rt).computer_use().authorize(&chat, world.clock.as_ref()).is_ok();
    let decided = |request: &str| -> Vec<String> {
        world.engine.answers_to(request).into_iter().map(|(decision, _)| decision).collect()
    };
    assert_eq!(ask(world, rt, "打开日历看看"), session, "it is the same chat");
    the_driver_asks(world, &session, "per_first");
    until(rt, "the card", |rt| element(rt, &card("allow-always")).is_some());
    assert!(!may(rt));
    press(rt, &card("allow-always"));
    until(rt, "the permission", |rt| may(rt) && decided("per_first").len() == 1);
    the_driver_asks(world, &session, "per_second");
    until(rt, "the answer in the user's name", |_| decided("per_second").len() == 1);
    assert!(element(rt, &card("allow-once")).is_none(), "nobody was asked again");
    press(rt, "conversation/stop");
    until(rt, "the stop", |rt| node(rt, "conversation/stop").is_none());
    assert!(!may(rt) && !world.engine.is_running(&session));
    ask(world, rt, "再看一次");
    the_driver_asks(world, &session, "per_third");
    until(rt, "the card", |rt| element(rt, &card("deny")).is_some());
    press(rt, &card("deny"));
    until(rt, "the refusal", |_| decided("per_third").len() == 1);
    world.engine.end_turn(&session);
    until(rt, "the end of the turn", |rt| node(rt, "conversation/stop").is_none());
    session
}

/// The driver of the application asks to click, as the gate of the extension puts it (`confirm` of
/// `packages/ext/src/policy/gate.ts`).
fn the_driver_asks(world: &World, session: &str, request: &str) {
    const CLICK: &str = "mcp:codepuppy-computer-use:click";
    let evidence = format!("sha256:{}", "b".repeat(64));
    let said = json!({
        "authority":
            { "kind": "codepuppy-bundled", "bindingId": "mcp:codepuppy-computer-use", "evidenceDigest": evidence },
        "policy": { "directory": world.directory().as_str(), "canonical": CLICK, "askedBy": "policy" },
    });
    let asked = json!({ "id": request, "sessionID": session, "action": CLICK, "resources": ["*"], "metadata": said });
    let mut engine = world.engine.state();
    engine.asking.push(asked.clone());
    engine.publish("permission.asked", &asked, session);
}

/// A package of the catalog, whose connector is really disconnected when nobody uses it and connected
/// again by the next use.
fn a_connector_is_let_go_and_comes_back(world: &World, rt: &mut Runtime<WindowShell>) {
    world.platform.state().offline = true;
    go(rt, Surface::Customization);
    show_catalog(rt);
    let install = install_key(rt, "Audio and video");
    press(rt, &install);
    assert!(alert(rt), "no package could be had");
    world.platform.state().offline = false;
    install_offered(rt, "Audio and video", &pid("package:video"));
    assert!(!alert(rt));
    world.engine.offers_local("codepuppy-video");
    let asked = |what: &str| world.engine.asked(&format!("POST /api/experimental/mcp/codepuppy-video/{what}"));
    let healthy = Some(Message::CustomizationConnectorHealthy.key().to_owned());
    choose_in(rt, DETAIL_MENU, Message::CustomizationTestConnection);
    assert_eq!((page_says(rt), asked("connect"), asked("disconnect")), (healthy.clone(), 1, 0));
    world.clock.advance_millis(300_000);
    until(rt, "the end of the idle connector", |_| {
        world.clock.advance_millis(1_000);
        asked("disconnect") == 1
    });
    assert_eq!(world.engine.state().connectors["codepuppy-video"], "disabled");
    choose_in(rt, DETAIL_MENU, Message::CustomizationTestConnection);
    assert_eq!((page_says(rt), asked("connect")), (healthy, 2));
}

/// The first task, written on the page itself.
fn a_first_task_is_made_on_its_page(rt: &mut Runtime<WindowShell>) {
    go(rt, Surface::Automations);
    assert_text_fields(rt, "automation/sentence");
    compose(rt, "automation/sentence", "mei xiao shi xun jian xiang mu", "每小时巡检项目");
    press(rt, "automation/new-create");
    until(rt, "the task", |rt| automation_row(rt, "巡检项目").is_some());
    assert!(element(rt, "automation/sentence").is_none(), "what was typed became the task");
    assert_eq!(host_of(rt).window(id_of(rt)).unwrap().surface, Surface::Automations, "the page was never left");
}

/// The next start opens the chat again. Its history cannot be read at first, which the window says, and
/// opening it once more reads it.
fn the_chat_is_read_back(world: &World, host: &DesktopHost, session: &str) -> Runtime<WindowShell> {
    let mut rt = window(host, Surface::Conversation);
    let link = format!("codepuppy://chat?session={session}");
    world.engine.state().mute = true;
    host.ingest_deep_link(&link).unwrap();
    until(&mut rt, "the failure", alert);
    assert!(!shows(&rt, "周五交付，已记下"));
    world.engine.state().mute = false;
    host.ingest_deep_link(&link).unwrap();
    until(&mut rt, "the chat", |rt| shows(rt, "周五交付，已记下"));
    assert!(!alert(&rt), "the failure is over");
    rt
}

/// The task that is due runs once under its own id, and its report opens where files are shown.
fn the_task_runs_and_shows_its_report(world: &World, host: &DesktopHost, rt: &mut Runtime<WindowShell>) {
    until(rt, "the task", |rt| world.engine.prompts_of("巡检项目") == 1 && !runs_of(host_of(rt)).is_empty());
    let run = runs_of(host)[0].clone();
    let session = run.staged.session_id.as_str();
    let posted = world.engine.state().posted.last().unwrap().clone();
    assert_eq!(posted["metadata"]["codepuppyAutomationRunId"], json!(run.run_id.as_str()));
    assert_eq!(world.engine.session_of("巡检项目"), session);
    until(rt, "its turn", |_| world.engine.is_running(session));
    world.engine.say(session, "一切正常");
    world.engine.end_turn(session);
    keep_going(world, host, "the end of the run", |host| has_ended(host, 0));
    go(rt, Surface::Automations);
    show_automation(rt, "巡检项目");
    assert_eq!(text_of(rt, "automation/run-0-status"), Some(said(rt, Message::AutomationRunSucceeded)));
    press(rt, "automation/result#0");
    press(rt, "automation/run-report");
    until(rt, "the report", |rt| rail::reads(rt).is_some());
    assert!(host.shows(id_of(rt), Surface::Workspace), "the window goes where the report is");
    assert_eq!(rail::reads(rt).as_deref(), Some("一切正常"));
    assert_eq!((world.engine.prompts_of("巡检项目"), runs_of(host).len()), (1, 1), "nothing ran twice");
}

/// The user clears everything while the engine still waits for an answer of the cloud: the clear waits
/// for it as well, and nothing of it is left.
fn a_clear_waits_for_the_cloud_and_leaves_a_first_start(
    world: &World,
    host: &DesktopHost,
    rt: &mut Runtime<WindowShell>,
    session: &str,
) {
    let held = Arc::new(StepGate::default());
    world.platform.state().dispatches = Some(Arc::clone(&held));
    let epoch = host.account_snapshot().unwrap().epoch;
    let answers = host.sidecar_answers();
    std::thread::scope(|scope| {
        let review = r#"{"kind":"code-review"}"#;
        let late = scope.spawn(move || cloud_tool(&answers, epoch, session, CloudCallTool::CloudDispatch, review));
        held.wait_entered(1);
        ask_to_clear(rt, ClearLevel::Data);
        press_only(rt, "app/clear-dialog:confirm");
        // The answer is all it can wait for once the last engine has ended.
        until(rt, "the end of the engines", |_| world.engine.state().open.is_empty());
        let until_then = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until_then {
            host.poll_background();
            rt.frame(1.0 / 60.0);
            assert!(matches!(host.clear_phase(), ClearPhase::Quiescing { .. }), "{:?}", host.clear_phase());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(account_of(host).as_deref(), Some("acct_h"), "nothing goes while an answer may be written");
        held.open();
        let reply = late.join().unwrap();
        assert!(matches!(reply, CloudCallReply::Succeeded { .. }), "{reply:?}");
        assert_eq!(held.overstayed(), 0);
        until(rt, "the clear", |rt| matches!(host_of(rt).clear_phase(), ClearPhase::Completed { .. }));
    });
    until(rt, "what the pages read again", |rt| host_of(rt).pending_background_jobs() == 0);
    refresh(rt);
    let left = |root: &Path| -> Vec<_> { std::fs::read_dir(root).into_iter().flatten().flatten().collect() };
    assert!(left(&world.root.path).is_empty(), "{:?}", left(&world.root.path));
    assert_eq!((account_of(host), host.presented(id_of(rt)).unwrap().font_size), (None, 14));
    assert_eq!(host.package_state(&pid("package:video"), &InstallScope::Global), None);
    assert_eq!(host.cloud_snapshot().map(|runs| runs.pending.len()), Some(0), "nor of the late answer");
    assert_eq!((runs_of(host), alert(rt)), (Vec::new(), false));
    assert_eq!(std::fs::read_to_string(world.folder.path.join("b.txt")).unwrap(), "b\n", "the project is the user's");
}

/// HC-05. What the desktop calls a thing is what the other side calls it, so each step can be followed
/// across the restarts; a failure on the way is said where it happened, and the thread that draws the
/// windows never waits for the disk or the network.
#[test]
fn one_user_goes_from_the_first_start_to_a_scheduled_run() {
    let world = World::new("g8-journey");
    publish_catalog(&world.platform);
    project(&world);
    a_setting_outlives_the_first_start(&world);

    let host = world.compose().desktop_host(world.config(None));
    let mut rt = window(&host, Surface::Settings);
    assert_eq!(host.presented(id_of(&rt)).unwrap().font_size, 17);
    an_account_and_a_model_of_ones_own(&world, &mut rt);
    a_project_is_opened_and_looked_at(&world, &mut rt);
    a_press_means_the_file_its_window_shows(&world, &host, &mut rt);
    let session = a_chat_about_a_clip_that_may_use_the_computer(&world, &mut rt);
    a_connector_is_let_go_and_comes_back(&world, &mut rt);
    a_first_task_is_made_on_its_page(&mut rt);
    let waited = |host: &DesktopHost| {
        let diagnostics = host.runtime_diagnostics();
        (diagnostics.frame().blocking_io(), diagnostics.frame().sync_network())
    };
    assert_eq!(waited(&host), (0, 0));
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
    drop((rt, host));

    // An hour later the application starts again: everything is where it was.
    world.clock.advance_millis(3_600_000);
    let sent = world.engine.state().prompts.len();
    let host = world.start();
    let mut rt = the_chat_is_read_back(&world, &host, &session);
    assert!(host.package_state(&pid("package:video"), &InstallScope::Global).is_some());
    the_task_runs_and_shows_its_report(&world, &host, &mut rt);
    let prompts: Vec<Value> = world.engine.state().posted.clone();
    assert_eq!(prompts.len(), sent + 1, "only the task was sent: {prompts:?}");
    a_clear_waits_for_the_cloud_and_leaves_a_first_start(&world, &host, &mut rt, &session);
    assert_eq!(waited(&host), (0, 0));
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
    world.nothing_left_this_computer();
}
