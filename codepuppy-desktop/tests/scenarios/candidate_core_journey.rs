//! T22 (AC-01, AC-02, AC-07, AC-08, AC-09, AC-20): one user on a clean data root, from the first frame
//! to the start after the next, over the engine of the packaged application
//! (`tests/support/candidate.rs`). Every step is a press, a typed text or a link in a real headless
//! window over the Production composition; the engine is a process of its own, and the model answers on a
//! port of this computer at no cost.
//!
//! `scripts/native-package/verify-t22-t25.ts` runs it against a candidate, away from the repository, and
//! keeps the lines that begin with [`TRACE`]: the ids one action has at every layer it goes through.
//!
//! The next start assembles the desktop again over the data root the first one left, in this same process;
//! its engine is a new process. The packaged program itself is started again by `--headless-smoke` and
//! `--engine-smoke` only, which go through none of these steps.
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
#[path = "../support/sockets.rs"]
mod sockets;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use candidate::*;
use codepuppy_account::Command as AccountCommand;
use codepuppy_contracts::entities::{EnginePurpose, MessageId, SessionId};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::Redacted;
use codepuppy_contracts::runtime::StartupPhase;
use codepuppy_desktop::composition::PlatformWriteHardening;
use codepuppy_desktop::composition::managed_engine::ManagedEngineActivator;
use codepuppy_desktop::runtime::ResourceKind;
use codepuppy_desktop::{DesktopHost, LinkOutcome, Surface, WindowShell};
use codepuppy_engine::{EngineApproval, EngineConnectionHandle};
use codepuppy_session::timeline::{ExecutionStatus, MessageRole};
use codepuppy_storage::packages_db::PackagesDb;
use codepuppy_ui::host::{Env, Runtime};
use entrypoints::*;
use feature_conversation::{ATTACH, ATTACHMENT_INPUT, COMPOSER};
use production::account_of;
use serde_json::{Value, json};
use sockets::*;
use support::*;

/// Begins a line that holds one step as JSON.
const TRACE: &str = "T22-TRACE ";
const SUBJECT: &str = "acct_t22";
/// The end of an application has to stay within this.
const END: Duration = Duration::from_secs(20);
/// The command the model asks to run again and again.
const COMMAND: &str = "echo t22-allowed";
const FLASH: &str = "DeepSeek V4 Flash";
const LARGE: &str = "lab-large";

fn trace(step: &str, ids: &Value) {
    println!("{TRACE}{}", json!({ "step": step, "ids": ids }));
}

fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// One start of the application on a machine, with the window the user works in.
struct Run<'a> {
    machine: &'a Machine,
    host: DesktopHost,
    activator: Arc<ManagedEngineActivator>,
    rt: Runtime<WindowShell>,
}

impl Run<'_> {
    fn wait(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        until_within(&mut self.rt, ENGINE_PATIENCE, what, done);
    }

    fn connection(&self) -> EngineConnectionHandle {
        self.activator.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone()
    }

    fn session(&self) -> SessionId {
        self.host.chat(id_of(&self.rt)).unwrap().session.expect("the chat has its session")
    }

    /// The user's messages of the chat as the engine keeps them.
    fn prompts(&self) -> Vec<MessageId> {
        let history = self.connection().fetch_history_snapshot(&self.session()).unwrap();
        history.messages.into_iter().filter(|entry| entry.role == MessageRole::User).map(|entry| entry.id).collect()
    }

    fn idle(&mut self, what: &str) {
        let (host, id) = (self.host.clone(), id_of(&self.rt));
        self.wait(what, |_| {
            let snapshot = host.session_snapshot();
            let session = host.chat(id).and_then(|chat| chat.session);
            let status = session.and_then(|session| Some(snapshot.timeline(&session)?.status().clone()));
            status == Some(ExecutionStatus::Idle) && host.pending_background_jobs() == 0
        });
    }

    /// Types `text` and presses send.
    fn send(&mut self, text: &str) {
        fill(&mut self.rt, COMPOSER, text);
        press_only(&mut self.rt, "conversation/send");
    }

    fn answered(&mut self, text: &str) {
        self.wait(text, |rt| shows(rt, text));
        self.idle("the end of the turn");
    }

    /// The card of a tool of the engine, which waits for its answer.
    fn card(&mut self) -> EngineApproval {
        self.wait("the card", |rt| element(rt, &card("allow-once")).is_some());
        let mut waiting = self.connection().fetch_pending_approvals(&self.session()).unwrap();
        assert_eq!(waiting.len(), 1, "{waiting:?}");
        waiting.remove(0)
    }

    /// Follows the last prompt through every layer: the id it was given before it left is the engine's own
    /// id of it, exactly one of its messages has it, and the model was asked for that session.
    fn follow(&self, step: &str, asked: Option<&EngineApproval>, call: &str) {
        let (session, prompts) = (self.session(), self.prompts());
        let snapshot = self.host.session_snapshot();
        let shown = snapshot.timeline(&session).unwrap().messages().iter();
        let shown: Vec<_> =
            shown.filter(|entry| entry.role == MessageRole::User).map(|entry| entry.id.clone()).collect();
        assert_eq!(shown, prompts, "each prompt once, under the id it left with");
        let sent = prompts.last().unwrap();
        assert_eq!(snapshot.admitted_in(sent), Some(&session));
        let turns = self.machine.gateway.turns();
        let last = turns.last().unwrap();
        assert_eq!(last.session.as_deref(), Some(session.as_str()));
        let approval = asked.map(|asked| {
            let source = asked.source.as_ref().unwrap();
            assert_eq!((&asked.session, source.call.as_str()), (&session, call));
            json!({ "requestId": asked.request.as_str(), "messageId": source.message.as_str(), "toolCall": source.call })
        });
        let answered: Vec<_> =
            last.body["messages"].as_array().unwrap().iter().filter_map(|m| m["tool_call_id"].as_str()).collect();
        assert!(call.is_empty() || answered.last() == Some(&call), "{answered:?}");
        trace(
            step,
            &json!({
                "ui": { "window": id_of(&self.rt).get(), "action": "conversation/send" },
                "submission": { "messageId": sent.as_str(), "sessionId": session.as_str() },
                "engine": {
                    "generation": self.connection().generation().get(),
                    "endpoint": self.connection().identity().key.endpoint.as_str(),
                    "historyMessageId": prompts.last().unwrap().as_str(),
                    "prompts": prompts.len(),
                },
                "approval": approval,
                "model": { "request": turns.len(), "x-opencode-session-id": last.session, "toolCall": (!call.is_empty()).then_some(call) },
            }),
        );
    }
}

/// L0 and L1: the first frame needs no engine, no key store and no network.
fn the_first_frame_needs_nothing(machine: &Machine, host: &DesktopHost, activator: &ManagedEngineActivator) {
    let quiet = |phase: StartupPhase| {
        assert_eq!(host.runtime_diagnostics().phase(), phase);
        assert_eq!(host.resource_states(ResourceKind::Engine), []);
        assert!(activator.process(EnginePurpose::Interactive).is_none());
        assert_eq!(machine.engine_processes(), Vec::<String>::new());
        assert_eq!((machine.world.keys.asked(), machine.world.platform.state().asked.len()), (0, 0));
    };
    quiet(StartupPhase::L0);
    let mut rt = host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0));
    rt.frame(0.0);
    quiet(StartupPhase::L1);
    host.close_window(id_of(&rt));
}

/// The account, and models of three kinds: the platform's, one of an endpoint of the user's own and those
/// of a provider the user has a key for, which its next engine brings.
fn an_account_and_models(run: &mut Run) {
    let epoch = |run: &Run| run.host.account_snapshot().unwrap().epoch;
    let before = epoch(run);
    go(&mut run.rt, Surface::Account);
    sign_in(&run.machine.world, &mut run.rt, "account/sign-in", SUBJECT);
    assert!(epoch(run) > before);
    trace("sign-in", &json!({ "accountEpoch": epoch(run).get(), "before": before.get() }));

    go(&mut run.rt, Surface::Models);
    press(&mut run.rt, "models/picker");
    run.wait("the platform's models", |rt| offers(rt, "models/picker-option-platform", FLASH).is_some());
    press(&mut run.rt, "models/custom-add");
    for (field, text) in [
        ("models/custom-id", "my-lab"),
        ("models/custom-name", "Lab"),
        ("models/custom-url", "https://lab.example.test/v1"),
        ("models/custom-model", LARGE),
        ("models/custom-key", "sk-t22"),
    ] {
        fill(&mut run.rt, field, text);
    }
    press(&mut run.rt, "models/custom-save");
    run.wait("the own model", |rt| offers(rt, "models/picker-option-custom", LARGE).is_some());
    // The native settings have no page for the key of a built-in provider yet; this is what one calls.
    let (provider, api_key) = (ProviderId::new("deepseek").unwrap(), Redacted::new("sk-own".to_owned()));
    let (account, key) = (run.host.account_service().unwrap(), AccountCommand::SetByokKey { provider, api_key });
    // Sealing it takes the key store, which no frame waits for.
    std::thread::spawn(move || account.apply(key).unwrap()).join().unwrap();
    choose(&mut run.rt, "models/picker-option-platform", FLASH);
    assert_eq!(run.host.models_snapshot().send_block, None);
}

/// The first prompt takes a file along. The model asks for a command, which waits for the user: allowed
/// once, it runs once.
fn a_first_prompt_with_a_file(run: &mut Run) {
    let folder = &run.machine.world.folder.path;
    std::fs::write(folder.join("notes.txt"), "the notes say friday\n").unwrap();
    let notes = folder.join("notes.txt").to_str().unwrap().to_owned();
    go(&mut run.rt, Surface::Workspace);
    fill(&mut run.rt, "workspace/folder-input", run.machine.world.directory().as_str());
    press(&mut run.rt, "workspace/choose");
    run.wait("the folder", |rt| host_of(rt).chat(id_of(rt)).is_some());
    go(&mut run.rt, Surface::Conversation);
    fill(&mut run.rt, ATTACHMENT_INPUT, &notes);
    press(&mut run.rt, ATTACH);

    run.machine.gateway.calls_next("call_once", "shell", &json!({ "command": COMMAND, "description": "say it" }));
    run.machine.gateway.says_next("answer one");
    run.send("read the notes");
    let asked = run.card();
    assert_eq!((asked.action.as_str(), asked.resources.as_slice()), ("shell", [COMMAND.to_owned()].as_slice()));
    assert_eq!(run.machine.gateway.turns().len(), 1, "nothing goes on before the answer");
    press(&mut run.rt, &card("allow-once"));
    run.answered("answer one");
    let turns = run.machine.gateway.turns();
    assert_eq!(turns.len(), 2);
    let sent = turns[0].texts("user");
    assert!(sent[0].starts_with("read the notes") && sent[0].contains("the notes say friday"), "{sent:?}");
    assert_eq!(turns[1].texts("tool"), ["t22-allowed\n"], "the command really ran");
    run.follow("first prompt, allowed once", Some(&asked), "call_once");
}

/// Once did not mean twice. Allowed for good, the rule is on disk and the command is not asked about.
fn a_command_is_allowed_for_good(run: &mut Run) {
    let input = json!({ "command": COMMAND, "description": "say it" });
    let rules = run.machine.world.root.compose().layout.path(LayoutKey::PolicyCapabilityRules).to_path_buf();
    assert!(!rules.exists());
    run.machine.gateway.calls_next("call_always", "shell", &input);
    run.machine.gateway.says_next("answer two");
    run.send("once more");
    let asked = run.card();
    press(&mut run.rt, &card("allow-always"));
    run.answered("answer two");
    let kept = std::fs::read_to_string(&rules).unwrap();
    assert!(kept.contains(COMMAND), "{kept}");
    run.follow("second prompt, allowed for good", Some(&asked), "call_always");

    run.machine.gateway.calls_next("call_ruled", "shell", &input);
    run.machine.gateway.says_next("answer three");
    run.send("and again");
    run.answered("answer three");
    assert_eq!(run.machine.gateway.turns().last().unwrap().texts("tool").len(), 3);
    run.follow("third prompt, allowed by the rule", None, "call_ruled");
}

/// An answer is shown as it arrives. The extensions ledger is backed up meanwhile, and the stop ends the
/// request to the model.
fn a_stream_is_shown_and_stopped(run: &mut Run) {
    let layout = run.machine.world.root.compose().layout;
    run.host.install_package(&skill_package(&layout, "journey")).unwrap();
    let held = run.machine.gateway.holds_next();
    run.send("tell a long story");
    held.say("once");
    run.wait("the first piece", |rt| shows(rt, "once"));
    held.say(" upon");
    run.wait("the second piece", |rt| shows(rt, "once upon"));

    let copy = run.host.back_up_ledger().unwrap().expect("there is a ledger now");
    assert!(copy.starts_with(layout.path(LayoutKey::Backups)), "{copy:?}");
    let elsewhere = TempRoot::new("t22-copy", BuildChannel::Dev);
    let restored = elsewhere.compose().layout;
    write(restored.path(LayoutKey::PackagesDb), &std::fs::read(&copy).unwrap());
    let ledger = PackagesDb::open_existing(&restored, Arc::new(PlatformWriteHardening)).unwrap().unwrap();
    let packages = ledger.installed_packages().unwrap();
    assert_eq!(packages.iter().map(|package| package.key.id.as_str()).collect::<Vec<_>>(), ["acme:journey"]);

    press_only(&mut run.rt, "conversation/stop");
    run.wait("the stop", |rt| node(rt, "conversation/stop").is_none());
    run.wait("the end of the request to the model", |_| held.hung_up());
    run.idle("the end of the turn");
    assert!(shows(&run.rt, "once upon"), "what was said stays");
    run.follow("fourth prompt, stopped", None, "");
}

/// The event stream breaks in the middle of an answer. It comes back by itself, what it missed is read
/// from the history, and no prompt is sent a second time.
fn a_broken_stream_is_caught_up(run: &mut Run) {
    let port = port_of(&run.activator.process(EnginePurpose::Interactive).unwrap());
    let held = run.machine.gateway.holds_next();
    run.send("and the end of it");
    held.say("they lived");
    run.wait("the first piece", |rt| shows(rt, "they lived"));
    let before = connections_to(port);
    assert_eq!((before.len(), break_connections_to(port)), (1, 1), "the event stream is the one connection");
    held.say(" happily");
    held.end();
    run.answered("they lived happily");
    run.wait("the event stream", |_| {
        let after = connections_to(port);
        after.len() == 1 && after.keys().all(|socket| !before.contains_key(socket))
    });
    run.follow("fifth prompt, over a broken stream", None, "");
}

/// A model of the user's own and one of a provider the user has a key for are asked where they are, by
/// way of the application's proxy. That server is not there: only the way to it is shown, no answer.
fn the_other_models_are_asked_where_they_are(run: &mut Run) {
    let turns = run.machine.gateway.turns().len();
    for (kind, name, authority) in
        [("custom", LARGE, "lab.example.test:443"), ("byok", "deepseek-flash", "api.deepseek.com:443")]
    {
        go(&mut run.rt, Surface::Models);
        press(&mut run.rt, "models/picker");
        choose(&mut run.rt, &format!("models/picker-option-{kind}"), name);
        go(&mut run.rt, Surface::Conversation);
        run.send(&format!("to {kind}"));
        let upstream = Arc::clone(&run.machine.world.upstream);
        run.wait(authority, |_| upstream.dialled.lock().unwrap().iter().any(|to| to == authority));
        run.wait("the turn", |rt| node(rt, "conversation/stop").is_some());
        press_only(&mut run.rt, "conversation/stop");
        run.wait("the end of the turn", |rt| node(rt, "conversation/stop").is_none());
        run.idle("the end of the turn");
        trace(&format!("a {kind} model"), &json!({ "model": name, "tunnel": authority, "answered": false }));
    }
    assert_eq!(run.machine.gateway.turns().len(), turns, "the platform was not asked instead");
    go(&mut run.rt, Surface::Models);
    press(&mut run.rt, "models/picker");
    choose(&mut run.rt, "models/picker-option-platform", FLASH);
}

/// The end of the application is the end of its engine and of everything it started.
fn the_application_ends(run: Run) {
    let process = run.activator.process(EnginePurpose::Interactive).unwrap();
    let diagnostics = run.host.runtime_diagnostics();
    assert_eq!((diagnostics.frame().sync_network(), diagnostics.frame().blocking_io()), (0, 0));
    assert_eq!(run.host.capability_counters().full_scans_in_sends, 0);
    let report = run.host.shutdown(END);
    assert_eq!((report.stopped, report.owned_children_remaining, report.unconfirmed_work), (1, 0, 0), "{report:?}");
    assert_eq!(run.machine.engine_processes(), Vec::<String>::new());
    let group = Command::new("/bin/kill").args(["-0", "--", &format!("-{}", process.pid())]).output().unwrap();
    assert!(!group.status.success(), "a process of the engine's group is left");
    trace(
        "shutdown",
        &json!({
            "desktopPid": std::process::id(),
            "enginePid": process.pid(),
            "ownedChildrenAfterExit": report.owned_children_remaining,
        }),
    );
}

/// The next start, of another host in this process, shows what the first one left, asks the model nothing for it, and goes on with the
/// same chat, which a link with its folder opens: a start does not open the last folder by itself. The
/// command allowed for good is still allowed.
fn the_next_start_goes_on(machine: &Machine, session: &SessionId, said: &[&str]) {
    let calls = machine.gateway.calls();
    let (host, activator) = machine.start();
    let rt = window(&host, Surface::Settings);
    let mut run = Run { machine, host, activator, rt };
    assert_eq!(run.host.presented(id_of(&run.rt)).unwrap().font_size, 17);
    assert_eq!(account_of(&run.host).as_deref(), Some(SUBJECT));
    assert!(run.activator.process(EnginePurpose::Interactive).is_none(), "nothing of that needs an engine");
    go(&mut run.rt, Surface::Models);
    press(&mut run.rt, "models/picker");
    run.wait("the own model", |rt| offers(rt, "models/picker-option-custom", LARGE).is_some());
    let own = run.host.models_snapshot().custom_providers.unwrap();
    assert_eq!(own.entries().iter().map(|entry| entry.display_name.as_str()).collect::<Vec<_>>(), ["Lab"]);
    choose(&mut run.rt, "models/picker-option-platform", FLASH);

    let link =
        format!("codepuppy://chat?directory={}&session={}", machine.world.directory().as_str(), session.as_str());
    assert!(matches!(run.host.ingest_deep_link(&link).unwrap(), LinkOutcome::Opening(_)));
    run.wait("the chat", |rt| said.iter().all(|text| shows(rt, text)));
    assert_eq!((run.session(), machine.gateway.calls()), (session.clone(), calls), "reading it asks no model");
    let prompts = run.prompts();

    machine.gateway.calls_next("call_later", "shell", &json!({ "command": COMMAND, "description": "say it" }));
    machine.gateway.says_next("answer four");
    run.send("still there?");
    run.answered("answer four");
    let now = run.prompts();
    assert_eq!((now.len(), &now[..prompts.len()]), (prompts.len() + 1, prompts.as_slice()), "one prompt more");
    let sent = machine.gateway.turns().last().unwrap().texts("user");
    assert!(sent[0].starts_with("read the notes") && sent.last().unwrap() == "still there?", "{sent:?}");
    run.follow("a prompt after the next start", None, "call_later");
    the_application_ends(run);
}

#[test]
fn one_user_works_on_the_candidate_from_a_clean_start_to_the_next_one() {
    let machine = Machine::new("t22");
    trace("engine", &json!({ "source": machine.source, "entry": machine.install.entry }));
    // What a user writes who wants to be asked: the native settings edit this file.
    let ask = json!({ "permissions": [{ "action": "shell", "resource": "*", "effect": "ask" }] });
    write(machine.world.root.compose().layout.path(LayoutKey::Config), ask.to_string().as_bytes());

    let (host, activator) = machine.start();
    the_first_frame_needs_nothing(&machine, &host, &activator);
    let rt = window(&host, Surface::Settings);
    let mut run = Run { machine: &machine, host, activator, rt };
    press(&mut run.rt, "settings/tab-appearance");
    type_font_size(&mut run.rt, 17);
    assert_eq!(run.host.back_up_ledger().unwrap(), None, "there is no ledger to back up yet");
    an_account_and_models(&mut run);
    a_first_prompt_with_a_file(&mut run);
    a_command_is_allowed_for_good(&mut run);
    a_stream_is_shown_and_stopped(&mut run);
    a_broken_stream_is_caught_up(&mut run);
    the_other_models_are_asked_where_they_are(&mut run);
    let session = run.session();
    the_application_ends(run);
    let said = ["answer one", "answer two", "answer three", "once upon", "they lived happily"];
    the_next_start_goes_on(&machine, &session, &said);
    machine.world.nothing_left_this_computer();
}
