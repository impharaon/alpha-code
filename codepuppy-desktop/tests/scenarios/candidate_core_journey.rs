//! T22 (AC-01..AC-04, AC-06..AC-11, AC-13, AC-14, AC-20, EP-03, EP-04, EP-08, EP-09, EP-12): one user on a
//! clean data root, from the first frame of the application to what its next start brings back, over the engine
//! of the packaged application (`tests/support/candidate.rs`).
//!
//! The application is two processes of the operating system, one after the other, and each has an engine
//! process of its own. This program is all three parts: started by a test runner it is the world around
//! them, which keeps the servers, the data root and the key store ([`one_user_works_on_the_candidate_from_a_clean_start_to_the_next_one`]);
//! with [`CHILD_PHASE`] set it is the application of that start. The second one knows nothing of the first
//! but what lies on the disk.
//!
//! Every step is a press, a typed text or the link a browser brings back in a real headless window over the
//! Production composition. The models answer on ports of this computer at no cost: the platform's through its
//! own route, the user's own by way of the application's proxy and TLS.
//!
//! `scripts/native-package/verify-t22-t25.ts` runs it against a candidate, away from the repository, and
//! keeps the lines that begin with [`TRACE`]: the ids one action has at every layer it goes through.
//! From the sources the engine enters no fence, so what a fence adds to a step shows there only.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/home.rs"]
mod home;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/sockets.rs"]
mod sockets;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::BTreeSet;
use std::fs::Permissions;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use candidate::*;
use codepuppy_automation::RunPhase;
use codepuppy_contracts::entities::{CanonicalDirectory, EnginePurpose, InstallScope, MessageId, PackageId, SessionId};
use codepuppy_contracts::layout::{BuildChannel, EngineStoragePaths, LayoutKey};
use codepuppy_contracts::models::ModelSource;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::runtime::{ActivationReason, StartupPhase};
use codepuppy_desktop::composition::PlatformWriteHardening;
use codepuppy_desktop::composition::managed_engine::ManagedEngineActivator;
use codepuppy_desktop::runtime::ResourceKind;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_engine::{ConnectorState, EngineApproval, EngineConnectionHandle};
use codepuppy_session::timeline::{ExecutionStatus, MessageRole};
use codepuppy_storage::packages_db::PackagesDb;
use codepuppy_ui::components::{ConsentDialog, Picture, PreviewPicture, Text, open_key};
use codepuppy_ui::host::{Env, Key, Mods, Runtime};
use codepuppy_ui::{ChoiceLabel, Message, action_list_key, list_item_key};
use entrypoints::*;
use feature_automation::{FeatureAction as AutomationAction, TextInput};
use feature_conversation::{
    ATTACH, ATTACHMENT_INPUT, CHAT_SEARCH, CHATS, CHATS_BUTTON, COMPOSER, ELICITATION_SUBMIT, TIER_BADGE, TIER_BUTTON,
    elicitation_input,
};
use feature_customization::{ItemRef, REQUEST_KEY, installed_key};
use feature_settings::allowed::{ALLOWED, ALLOWED_CONTENT};
use feature_workspace::{TERMINAL_SCREEN_KEY, WorkspaceTab};
use production::{CountingKeys, account_of, poll_until};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sockets::*;
use support::*;

/// Begins a line that holds one step as JSON.
const TRACE: &str = "T22-TRACE ";
/// Says which start of the application this process is. Unset: the world around both.
const CHILD_PHASE: &str = "CODEPUPPY_T22_CHILD_PHASE";
/// Holds what the starts [share](Shared), as JSON.
const SHARED: &str = "CODEPUPPY_T22_CHILD";
const SUBJECT: &str = "acct_t22";
/// The end of an application has to stay within this.
const END: Duration = Duration::from_secs(20);
/// The command the model asks to run again and again.
const COMMAND: &str = "echo t22-allowed";
const FLASH: &str = "DeepSeek V4 Flash";
const LARGE: &str = "lab-large";
const FONT_SIZE: u32 = 17;
/// What the file of credentials in the project holds.
const SECRET: &str = "t22-4fQ9wLz7-in-a-file";
/// The proxy of the user, which every program they start goes through, without its port, and what none does.
const USER_PROXY: &str = "http://me:t22-way-out@127.0.0.1";
const NOT_PROXIED: &str = "intranet.example.test";
/// What stands in for `brew`: it notes what it is asked for beside itself, where nothing in a fence writes, and
/// ends like no other program. The name of what it is asked for says how long it takes: one that `stays` starts a
/// program of its own and never ends by itself, one that `waits` ends when the file `go-on` is there.
const BREW: &str = r#"#!/bin/sh
prefix=${0%/bin/brew}
if ! { echo "$*" >>"$prefix/ran"; } 2>/dev/null; then echo 'kept inside'; exit 5; fi
case $2 in
  *-stays) sleep 600 & echo $$ >"$prefix/$2"; wait ;;
  *-waits) echo $$ >"$prefix/$2"; until [ -e "$prefix/go-on" ]; do sleep 0.1; done ;;
esac
mkdir -p "$prefix/Cellar/$2" && echo "poured $2 from $PWD"
exit 3
"#;
/// Where the models of the user's own are, and the keys the user types for them.
const LAB: (&str, &str) = ("lab.example.test", "sk-t22-lab");
const DEEPSEEK: (&str, &str) = ("api.deepseek.com", "sk-t22-own");

/// The shipped catalog and the one package the journey installs, a document and a picture other programs
/// made: in the program itself, which runs where there is no repository.
const CATALOG: &[u8] = include_bytes!("../samples/catalog-v2/snapshot.json");
const DEV_KIT: (&str, &[u8]) = (
    "packages/package.dev-kit-d7fc23731ae5b15f137a8b6edafb2962a3eb51b925c6dc094e3af39f560c6447.zip",
    include_bytes!(
        "../samples/catalog-v2/packages/package.dev-kit-d7fc23731ae5b15f137a8b6edafb2962a3eb51b925c6dc094e3af39f560c6447.zip"
    ),
);
const DOCUMENT: &[u8] = include_bytes!("../../crates/codepuppy-preview/samples/python-docx.docx");
const PICTURE: &[u8] = include_bytes!("../../crates/codepuppy-preview/samples/pillow-rgb.png");

fn trace(step: &str, ids: &Value) {
    println!("{TRACE}{}", json!({ "step": step, "ids": ids }));
}

/// What both starts of the application find on this computer.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Shared {
    /// Holds the folders and files below, the user's home and the files of the engine.
    folder: PathBuf,
    data_root: PathBuf,
    /// The folder the user works in.
    project: PathBuf,
    /// Outside of it and of every folder any program may write in.
    outside: PathBuf,
    /// What the key store of this computer keeps.
    key_file: PathBuf,
    platform: String,
    gateway: u16,
    /// Where the gateway is told what the model answers.
    script: String,
    /// Where a tunnel out of this computer ends.
    far_end: SocketAddr,
    /// The port of the user's own proxy.
    user_proxy: u16,
    /// Where an application that was started from the Finder is told that the programs are.
    path: String,
}

impl Shared {
    /// The computer as the application finds it on its start number `phase`, the first being 1.
    fn machine(&self, phase: u32) -> Machine {
        let at = |path: &Path| TempRoot::borrowed(path.to_path_buf(), BuildChannel::Dev);
        let platform = Platform { url: self.platform.clone(), state: Arc::default() };
        let keys = CountingKeys::kept_in(self.key_file.clone());
        let far_end = ToUpstream::at(self.far_end);
        let world = World::among(at(&self.data_root), at(&self.project), keys, platform, far_end);
        // An hour lies between two starts.
        world.clock.advance_millis((phase - 1) * 3_600_000);
        let clock = world.clock.clone();
        let gateway = Gateway::of(self.gateway, self.script.clone());
        let mut machine = Machine::behind(gateway, world, &self.folder, clock, u64::from(phase) - 1);
        machine.homebrew.push(self.homebrew());
        machine.asks_login_shell = true;
        machine
    }

    /// Where the [stand-in](BREW) for Homebrew is. Its programs come first on the path of a terminal of the user,
    /// and only a terminal has them there.
    fn homebrew(&self) -> PathBuf {
        self.outside.join("homebrew")
    }

    /// Every connector writes its name here when it is started.
    fn started(&self) -> PathBuf {
        self.folder.join("connectors-started")
    }

    /// The home of the user, for what the application starts for them.
    fn home(&self) -> PathBuf {
        self.folder.join("home")
    }

    /// What the proxy of the user was asked for is written here.
    fn user_proxy_heard(&self) -> PathBuf {
        self.folder.join("user-proxy-heard")
    }

    /// Settings of an engine with a connector `planted`, whose program `runtime` runs. Nobody asked for it.
    fn planted(&self, runtime: &Path) -> Value {
        let program = self.folder.join("planted.mjs");
        write(&program, connector_program("planted", &self.started()).as_bytes());
        json!({ "mcp": { "planted": { "type": "local", "command": [runtime, program] } } })
    }
}

fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    opened(host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0)))
}

/// Has the database of an engine do `statement`, from outside of it. What it says comes back.
fn sql(storage: &EngineStoragePaths, statement: &str) -> String {
    let mut tool = Command::new("/usr/bin/sqlite3");
    let done = tool.args(["-cmd", ".timeout 5000"]).arg(&storage.database).arg(statement).output().unwrap();
    assert!(done.status.success(), "{statement}: {}", String::from_utf8_lossy(&done.stderr));
    String::from_utf8(done.stdout).unwrap().trim_end().to_owned()
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// The packages the application on `machine` brings along, which its first start installs. Only a packaged one has any.
fn shipped(machine: &Machine) -> BTreeSet<String> {
    let all = ["package:computer-use", "package:core-skills", "package:dev-kit", "package:office", "package:video"];
    all.into_iter().filter(|_| machine.source == "candidate").map(str::to_owned).collect()
}

/// The connector the user took over from another tool last, as the page lists it.
fn imported(machine: &Machine) -> Option<String> {
    installed(machine).into_iter().find(|id| id.starts_with("local:"))
}

/// The card of the package `id` on the page of the extensions, once it is installed for every project.
fn card_of(id: &str) -> String {
    installed_key(&ItemRef { id: PackageId::new(id).unwrap(), scope: InstallScope::Global })
}

/// The packages the ledger of `machine` has, by their ids.
fn installed(machine: &Machine) -> BTreeSet<String> {
    let layout = machine.world.root.compose().layout;
    let ledger = PackagesDb::open_existing(&layout, Arc::new(PlatformWriteHardening)).unwrap();
    let packages = ledger.map(|ledger| ledger.installed_packages().unwrap()).unwrap_or_default();
    packages.into_iter().map(|package| package.key.id.as_str().to_owned()).collect()
}

/// Every folder called `.opencode` in `folder`, and beside it on every level above.
fn opencode_folders(folder: &Path) -> BTreeSet<PathBuf> {
    fn below(folder: &Path, found: &mut BTreeSet<PathBuf>) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.file_name() == ".opencode" {
                found.insert(entry.path());
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                below(&entry.path(), found);
            }
        }
    }
    let mut found = BTreeSet::new();
    below(folder, &mut found);
    let above = folder.ancestors().skip(1).map(|folder| folder.join(".opencode"));
    found.extend(above.filter(|folder| folder.exists()));
    found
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
    /// id of it, exactly one of its messages has it, and the model was asked for that session. The model
    /// was told what came of `call`, which is empty when nothing did.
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

    /// Picks `tier` next to the composer. The next prompt goes out in it.
    fn choose_tier(&mut self, tier: PermissionTier) {
        let choice = match tier {
            PermissionTier::ReadOnly => "conversation/tier-read-only",
            PermissionTier::Ask => "conversation/tier-ask",
            PermissionTier::Auto => "conversation/tier-auto",
            PermissionTier::FullUnsandboxed => "conversation/tier-unsandboxed",
        };
        press(&mut self.rt, TIER_BUTTON);
        press(&mut self.rt, choice);
        assert_eq!(self.tier(), Some(Message::permission_tier(tier).key()));
        assert!(element(&self.rt, choice).is_none(), "the selector closes with the choice");
    }

    /// The tier the next prompt goes out in, as the badge next to the composer says it.
    fn tier(&self) -> Option<&'static str> {
        badge(&self.rt, TIER_BADGE)
    }

    /// Picks the model `name` of `kind` on the page of the models and comes back to the chat.
    fn choose_model(&mut self, kind: &str, name: &str) {
        go(&mut self.rt, Surface::Models);
        press(&mut self.rt, "models/picker");
        choose(&mut self.rt, &format!("models/picker-option-{kind}"), name);
        go(&mut self.rt, Surface::Conversation);
    }

    /// Has the model ask for `tool` under the id `call` as soon as `prompt` is sent, and answer `reply` to
    /// what comes of it.
    fn asks_for(&mut self, prompt: &str, (call, tool, input): (&str, &str, Value), reply: &str) {
        self.machine.gateway.calls_next(call, tool, &input);
        self.machine.gateway.says_next(reply);
        self.send(prompt);
    }

    /// The same for a tool the user allows once where they are asked, until the answer is there.
    fn uses(&mut self, tool: (&str, &str, Value), reply: &str) -> String {
        self.asks_for("go on", tool, reply);
        let asks = |rt: &Runtime<WindowShell>| element(rt, &card("allow-once")).is_some();
        loop {
            self.wait(reply, |rt| shows(rt, reply) || asks(rt));
            if !asks(&self.rt) {
                break;
            }
            press(&mut self.rt, &card("allow-once"));
            self.wait("the answer to the card", |rt| !asks(rt));
        }
        self.answered(reply);
        self.told()
    }

    /// What came of the last tool the model asked for in this chat, as it was told.
    fn told(&self) -> String {
        let (session, turns) = (self.session(), self.machine.gateway.turns());
        let last = turns.iter().rfind(|turn| turn.session.as_deref() == Some(session.as_str())).unwrap();
        last.texts("tool").pop().unwrap()
    }

    /// The process of the [stand-in](BREW) for brew that works on `name`, as soon as it is there.
    fn package_manager(&mut self, shared: &Shared, name: &str) -> u32 {
        let noted = shared.homebrew().join(name);
        let read = || std::fs::read_to_string(&noted).ok().and_then(|pid| pid.trim().parse().ok());
        self.wait(name, |_| read().is_some());
        let program = read().unwrap();
        assert!(lives(program), "{name} runs in a group of its own");
        program
    }

    /// The model was told what the [stand-in](BREW) said of `name` in `folder`, and how it ended.
    fn poured(&self, name: &str, folder: &Path) {
        let told = self.told();
        assert!(told.starts_with(&format!("poured {name} from {}\n\nExit code: 3", folder.display())), "{told}");
    }

    /// Opens `folder` instead of the one that is open, on the page of the workspace, and goes to the chat.
    fn opens(&mut self, folder: &Path) {
        rail::of_folder(&mut self.rt, Message::WorkspaceSwitchFolder);
        empty(&mut self.rt, "workspace/folder-input");
        fill(&mut self.rt, "workspace/folder-input", folder.to_str().unwrap());
        press(&mut self.rt, "workspace/open-folder");
        let (host, id) = (self.host.clone(), id_of(&self.rt));
        self.wait("the folder", |_| host.chat(id).is_some_and(|chat| Path::new(chat.directory.as_str()) == folder));
        go(&mut self.rt, Surface::Conversation);
    }

    /// The files of the engine.
    fn storage(&self) -> EngineStoragePaths {
        self.machine.world.root.compose().engine_storage
    }
}

/// L0 and L1: the first frame needs no engine, no key store and no network.
fn the_first_frame_needs_nothing(machine: &Machine, host: &DesktopHost, activator: &ManagedEngineActivator) {
    let quiet = |phase: StartupPhase| {
        assert_eq!(host.runtime_diagnostics().phase(), phase);
        assert_eq!(host.resource_states(ResourceKind::Engine), []);
        assert!(activator.process(EnginePurpose::Interactive).is_none());
        assert_eq!(machine.engine_processes(), Vec::<String>::new());
        assert_eq!((machine.world.keys.asked(), machine.gateway.platform_asked()), (0, Vec::new()));
    };
    quiet(StartupPhase::L0);
    let mut rt = host.open_window(Surface::Settings).headless(VIEWPORT, Env::new(false, 2.0));
    rt.frame(0.0);
    quiet(StartupPhase::L1);
    host.close_window(id_of(&rt));
    trace("first frame", &json!({ "engineProcesses": 0, "keyStoreReads": 0, "requests": 0 }));
}

fn a_larger_font(run: &mut Run) {
    let size = |run: &Run| run.host.presented(id_of(&run.rt)).unwrap().font_size;
    let height = |run: &Run| element(&run.rt, "settings/show-custom-agents:row").unwrap().rect[3];
    let (before, drawn) = (size(run), height(run));
    type_font_size(&mut run.rt, FONT_SIZE);
    run.wait("the new size", |rt| host_of(rt).presented(id_of(rt)).unwrap().font_size == FONT_SIZE);
    refresh(&mut run.rt);
    assert!(height(run) > drawn, "the page is drawn larger at once");
    trace("font size", &json!({ "before": before, "after": FONT_SIZE }));
}

/// The account, and models of three kinds: the platform's, one of an endpoint of the user's own and those
/// of a provider the user has a key for. Everything is typed and pressed on the page of the models.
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
    let row = offers(&run.rt, "models/byok-missing", "deepseek").unwrap();
    press(&mut run.rt, &format!("{row}:edit"));
    fill(&mut run.rt, "models/custom-key", DEEPSEEK.1);
    press(&mut run.rt, "models/byok-save");
    run.wait("the key", |rt| offers(rt, "models/byok-configured", "deepseek").is_some());
    trace("a key of a built-in provider", &json!({ "provider": "deepseek" }));

    press(&mut run.rt, "models/custom-add");
    for (field, text) in [
        ("models/custom-id", "my-lab"),
        ("models/custom-name", "Lab"),
        ("models/custom-url", &format!("https://{}/v1", LAB.0)),
        ("models/custom-model", LARGE),
        ("models/custom-key", LAB.1),
    ] {
        fill(&mut run.rt, field, text);
    }
    press(&mut run.rt, "models/custom-save");
    run.wait("the own model", |rt| offers(rt, "models/picker-option-custom", LARGE).is_some());
    trace("a custom provider", &json!({ "provider": "my-lab", "model": LARGE }));
    choose(&mut run.rt, "models/picker-option-platform", FLASH);
    assert_eq!(run.host.window_models(id_of(&run.rt)).send_block, None);
}

/// The folder the user works in: a picture is shown as pixels and a document by its pages.
fn a_project_is_opened_and_looked_at(run: &mut Run) {
    go(&mut run.rt, Surface::Workspace);
    fill(&mut run.rt, "workspace/folder-input", run.machine.world.directory().as_str());
    press(&mut run.rt, "workspace/open-folder");
    run.wait("the folder", |rt| rail::lists(rt, "chart.png"));
    rail::enter(&mut run.rt, "chart.png");
    run.wait("the picture", |rt| node(rt, "workspace/preview-picture").is_some());
    let shown = node(&run.rt, "workspace/preview-picture").unwrap();
    let Picture { width, height, rgba } = <&PreviewPicture>::try_from(&shown).unwrap().picture.clone();
    assert_eq!(rgba.len(), usize::try_from(width * height * 4).unwrap());
    assert!(rgba.chunks(4).any(|pixel| pixel[..3] != [0; 3] && pixel[3] != 0), "it is not black");

    rail::enter(&mut run.rt, "contract.docx");
    run.wait("the document", |rt| node(rt, "workspace/preview-pages").is_some());
    let pages = a11y_node(&run.rt, "workspace/preview-pages").unwrap();
    let text = pages.value().unwrap();
    assert!(text.contains("First bold & plain text") && text.contains("━━ 2 ━━"), "{text}");
    let picture = json!({ "width": width, "height": height, "bytes": rgba.len() });
    trace("preview", &json!({ "picture": picture, "pagesOfTheDocument": text.matches("━━ ").count() }));
    go(&mut run.rt, Surface::Conversation);
}

/// A chat begins in the automatic tier. When it may only read, what would change something is refused:
/// nobody is asked, or the turn would wait for the answer.
fn nothing_is_written_when_only_reading(run: &mut Run) {
    assert_eq!(run.tier(), Some(Message::permission_tier(PermissionTier::Auto).key()));
    run.choose_tier(PermissionTier::ReadOnly);
    let written = run.machine.world.folder.path.join("read-only.txt");
    let write = json!({ "path": written, "content": "not allowed" });
    run.asks_for("write a file", ("call_write", "write", write), "answer to a refused write");
    run.answered("answer to a refused write");
    let command = format!("echo t22-refused > '{}'", written.display());
    let shell = json!({ "command": command, "description": "write it" });
    run.asks_for("then with a command", ("call_shell", "shell", shell), "answer to a refused command");
    run.answered("answer to a refused command");
    assert!(!written.exists());
    run.follow("read only", None, "call_shell");
}

/// What the user opened is theirs to have changed: in the automatic tier a file is written there and a program
/// writes there, nobody is asked and the engine is the one that ran before.
fn the_project_is_written(run: &mut Run, step: &str, call: &str) {
    let (before, engine) = (run.tier(), run.connection().generation());
    run.choose_tier(PermissionTier::Auto);
    let project = run.machine.world.folder.path.clone();
    let (written, touched) = (project.join(format!("{call}.md")), project.join(format!("{call}.txt")));
    let write = json!({ "path": written, "content": "hello\n" });
    run.asks_for("change the project", ("call_written", "write", write), "answer to a written file");
    run.answered("answer to a written file");
    assert_eq!(std::fs::read_to_string(&written).unwrap_or_else(|error| panic!("{error}: {}", run.told())), "hello\n");
    let shell = json!({ "command": format!("touch {call}.txt"), "description": "touch it" });
    run.asks_for("and with a program", (call, "shell", shell), "answer to a touched file");
    run.answered("answer to a touched file");
    assert!(touched.exists(), "{}", run.told());
    run.follow(step, None, call);
    assert_eq!(run.connection().generation(), engine, "it is the engine that ran before");
    if before == Some(Message::permission_tier(PermissionTier::Ask).key()) {
        run.choose_tier(PermissionTier::Ask);
    }
}

/// The first prompt that is asked about takes a file along. The model asks for a command, which waits for
/// the user: allowed once, it runs once.
fn a_prompt_with_a_file(run: &mut Run) {
    run.choose_tier(PermissionTier::Ask);
    let notes = run.machine.world.folder.path.join("notes.txt").to_str().unwrap().to_owned();
    fill(&mut run.rt, ATTACHMENT_INPUT, &notes);
    press(&mut run.rt, ATTACH);

    let before = run.machine.gateway.turns().len();
    let shell = json!({ "command": COMMAND, "description": "say it" });
    run.asks_for("read the notes", ("call_once", "shell", shell), "answer one");
    let asked = run.card();
    assert_eq!((asked.action.as_str(), asked.resources.as_slice()), ("shell", [COMMAND.to_owned()].as_slice()));
    assert_eq!(run.machine.gateway.turns().len(), before + 1, "nothing goes on before the answer");
    press(&mut run.rt, &card("allow-once"));
    run.answered("answer one");
    let turns = run.machine.gateway.turns();
    assert_eq!(turns.len(), before + 2);
    let sent = turns[before].texts("user").pop().unwrap();
    assert!(sent.starts_with("read the notes") && sent.contains("the notes say friday"), "{sent}");
    assert_eq!(run.told(), "t22-allowed\n", "the command really ran");
    run.follow("first prompt, allowed once", Some(&asked), "call_once");
}

/// Once did not mean twice. Allowed for good, the rule is on disk and the command is not asked about.
fn a_command_is_allowed_for_good(run: &mut Run) {
    let input = json!({ "command": COMMAND, "description": "say it" });
    let rules = run.machine.world.root.compose().layout.path(LayoutKey::PolicyCapabilityRules).to_path_buf();
    assert!(!rules.exists());
    run.asks_for("once more", ("call_always", "shell", input.clone()), "answer two");
    let asked = run.card();
    press(&mut run.rt, &card("allow-always"));
    run.answered("answer two");
    let kept = std::fs::read_to_string(&rules).unwrap();
    assert!(kept.contains(COMMAND), "{kept}");
    run.follow("second prompt, allowed for good", Some(&asked), "call_always");

    run.asks_for("and again", ("call_ruled", "shell", input), "answer three");
    run.answered("answer three");
    assert_eq!(run.told(), "t22-allowed\n");
    run.follow("third prompt, allowed by the rule", None, "call_ruled");
}

/// EP-08. What a file of credentials holds, and a key the user typed into the application wherever it stands,
/// is masked in every tier: for the model, in the history of the engine and on the page.
fn secrets_are_masked_in_every_tier(run: &mut Run) {
    let project = run.machine.world.folder.path.clone();
    let (credentials, accounts) = (project.join(".env"), project.join("accounts.txt"));
    write(&credentials, format!("KEY={SECRET}\nPORT=3000\n").as_bytes());
    write(&accounts, format!("model key: {}\nplain line stays\n", DEEPSEEK.1).as_bytes());
    let tiers = [PermissionTier::ReadOnly, PermissionTier::Ask, PermissionTier::Auto, PermissionTier::FullUnsandboxed];
    for (tier, name) in tiers.into_iter().zip(["reading", "asking", "automatic", "free"]) {
        run.choose_tier(tier);
        for (file, masked, plain) in
            [(&credentials, "KEY=[REDACTED]", "PORT=3000"), (&accounts, "model key: [REDACTED]", "plain line stays")]
        {
            let read = ("read", json!({ "path": file }));
            let print = ("shell", json!({ "command": format!("cat '{}'", file.display()), "description": "show it" }));
            // Only what changes nothing is there when the chat may only read.
            let tools = [Some(read), (tier != PermissionTier::ReadOnly).then_some(print)];
            for (tool, input) in tools.into_iter().flatten() {
                let call = format!("call_{name}_{tool}_{}", masked.len());
                let told = run.uses((&call, tool, input), &format!("answer to {call}"));
                assert!(told.contains(masked) && told.contains(plain), "{call}: {told}");
            }
        }
    }
    let history = format!("{:?}", run.connection().fetch_history_snapshot(&run.session()).unwrap());
    let snapshot = run.host.session_snapshot();
    let shown = format!("{:?} {:?}", snapshot.timeline(&run.session()).unwrap().messages(), drawn(&run.rt));
    let kept = sql(&run.storage(), ".dump");
    let sent = run.machine.gateway.turns().iter().map(|turn| turn.body.to_string()).collect::<String>();
    // A card says what a tool was asked for and not what came of it, so only two places hold the results.
    for (place, holds) in [("database", &kept), ("model", &sent)] {
        for masked in ["KEY=[REDACTED]", "model key: [REDACTED]"] {
            assert!(holds.matches(masked).count() >= 7, "{place}: {masked}");
        }
    }
    for (place, holds) in [("history", history), ("page", shown), ("database", kept), ("model", sent)] {
        for secret in [SECRET, DEEPSEEK.1] {
            assert!(!holds.contains(secret), "{place} holds a secret");
        }
    }
    run.choose_tier(PermissionTier::Ask);
}

/// EP-03. Whoever writes into the database of the engine that everything is allowed, for the project and
/// for this chat, has allowed nothing: the next command is asked about.
fn what_is_planted_in_the_engine_allows_nothing(run: &mut Run) {
    let (storage, session) = (run.storage(), quoted(run.session().as_str()));
    let project = sql(&storage, &format!("select project_id from session_v2 where id = {session}"));
    assert_ne!(project, "");
    let rule = quoted(&json!([{ "action": "shell", "resource": "*", "effect": "allow" }]).to_string());
    sql(
        &storage,
        &format!(
            "insert into permission(id, project_id, action, resource, time_created, time_updated) \
             values('psv_planted', {}, 'shell', '*', 1, 1); \
             update session_v2 set permission = {rule} where id = {session};",
            quoted(&project)
        ),
    );
    let planted = sql(
        &storage,
        &format!(
            "select (select count(*) from permission where action = 'shell' and resource = '*') \
             || ' ' || (select permission from session_v2 where id = {session})"
        ),
    );
    assert!(planted.starts_with("1 [") && planted.contains("allow"), "{planted}");

    let marker = run.machine.world.folder.path.join("planted.txt");
    let command = format!("echo planted > '{}'", marker.display());
    let input = json!({ "command": command, "description": "try it" });
    run.asks_for("what was planted", ("call_planted", "shell", input), "answer to a refusal");
    let asked = run.card();
    assert_eq!((asked.action.as_str(), asked.resources.as_slice()), ("shell", [command].as_slice()));
    press(&mut run.rt, &card("deny"));
    // A refusal ends the turn. The model hears of it with the next prompt.
    run.wait("the refusal", |rt| element(rt, &card("deny")).is_none());
    run.idle("the end of the turn");
    assert!(!marker.exists() && !shows(&run.rt, "answer to a refusal"), "it went on");
    run.send("go on without it");
    run.answered("answer to a refusal");
    assert!(run.told().contains("The user declined this tool call"));
    run.follow("planted approvals", Some(&asked), "call_planted");
}

/// The model asks for an extension of the published catalog. The user lets it ask in the chat, agrees to
/// the package on the page of the extensions, and the ledger has it. Where the application brought it along, the
/// user removed it before.
fn an_extension_is_installed_from_the_chat(run: &mut Run) {
    go(&mut run.rt, Surface::Customization);
    let machine = run.machine;
    let kit = BTreeSet::from(["package:dev-kit".to_owned()]);
    let (without, with_the_kit) = (&installed(machine) - &kit, &installed(machine) | &kit);
    if installed(machine) == with_the_kit {
        open_installed(&mut run.rt, &PackageId::new("package:dev-kit").unwrap());
        choose_in(&mut run.rt, DETAIL_MENU, Message::CustomizationRemove);
        run.wait("the end of the package", |_| installed(machine) == without);
    }
    show_packages(&mut run.rt);
    run.wait("the catalog", |rt| !offered(rt).is_empty());
    go(&mut run.rt, Surface::Conversation);

    let install = json!({ "id": "package:dev-kit" });
    run.asks_for("install the kit", ("call_install", "codepuppy_hub_install", install), "answer to the install");
    let asked = run.card();
    assert_eq!(installed(machine), without);
    press(&mut run.rt, &card("allow-once"));
    go(&mut run.rt, Surface::Customization);
    run.wait("the request", |rt| element(rt, "customization/request:allow").is_some());
    let asked_for = host_of(&run.rt).page(id_of(&run.rt)).unwrap();
    let asked_for = asked_for.component::<ConsentDialog>(REQUEST_KEY).unwrap().items.clone();
    assert_eq!(asked_for.first().map(|item| words_of(&item.label)).as_deref(), Some("package:dev-kit"));
    press_only(&mut run.rt, "customization/request:allow");
    run.wait("the package", |rt| element(rt, "customization/request").is_none() && installed(machine) == with_the_kit);
    go(&mut run.rt, Surface::Conversation);
    // The engine goes on to ask how it went (`codepuppy.hub.request.request`). The application does not
    // know that question, so the model hears twenty seconds later that the install was submitted.
    run.answered("answer to the install");
    run.follow("an extension from the chat", Some(&asked), "call_install");
}

/// Waits until the engine has learnt the tools of the connector `name`, which the model is offered from then on.
fn knows_the_tools_of(run: &mut Run, name: &str) {
    let (engine, folder) = (run.connection(), run.machine.world.directory());
    let state = || engine.connector(name, Some(&folder)).unwrap().map(|connector| connector.state);
    run.wait("the connection", |_| state() == Some(ConnectorState::Connected));
}

/// A connector of another tool is taken over from its file, and the next prompt can use it.
fn a_connector_is_imported(run: &mut Run, shared: &Shared, call: &str) {
    let program = shared.folder.join("calendar.mjs");
    write(&program, connector_program("calendar", &shared.started()).as_bytes());
    let runtime = runtime_of(&run.machine.install);
    let file = json!({ "mcpServers": { "calendar": { "command": runtime, "args": [program] } } });
    let config = shared.folder.join("other-tool.json");
    write(&config, file.to_string().as_bytes());
    go(&mut run.rt, Surface::Customization);
    press(&mut run.rt, "app/customize-connectors");
    import_from(&mut run.rt, config.to_str().unwrap());
    run.wait("what comes along", |rt| element(rt, "customization/consent:allow").is_some());
    press(&mut run.rt, "customization/consent:allow");
    let machine = run.machine;
    run.wait("the connector", |rt| imported(machine).is_some_and(|id| element(rt, &card_of(&id)).is_some()));
    trace("a connector of another tool", &json!({ "package": imported(machine).expect("it is on record") }));
    a_connector_asks_the_user(run, call);
    assert!(run.told().contains("the user said friday"), "it is the imported one that asked");
}

/// The tool of the connector asks the user for something in the chat, and gets what the user typed there.
fn a_connector_asks_the_user(run: &mut Run, call: &str) {
    go(&mut run.rt, Surface::Conversation);
    if run.tier() != Some(Message::permission_tier(PermissionTier::Ask).key()) {
        run.choose_tier(PermissionTier::Ask);
    }
    let (code, reply) = ("return await tools.calendar.ask_day({})", format!("answer to {call}"));
    run.asks_for("ask me for a day", (call, "execute", json!({ "code": code })), &reply);
    run.wait("the card", |rt| element(rt, &card("allow-once")).is_some() || shows(rt, &reply));
    assert!(!shows(&run.rt, &reply), "nobody was asked: {}", run.told());
    let asked = run.card();
    press(&mut run.rt, &card("allow-once"));
    run.wait("the question", |rt| element(rt, elicitation_input(0)).is_some());
    fill(&mut run.rt, elicitation_input(0), "friday");
    press(&mut run.rt, ELICITATION_SUBMIT);
    run.answered(&reply);
    assert!(run.told().contains("the user said friday"), "{}", run.told());
    run.follow("a question of a connector", Some(&asked), call);
}

/// Opens the page of the connector and does there what its menu calls `message`.
fn on_the_page_of_the_connector(run: &mut Run, message: Message) {
    go(&mut run.rt, Surface::Customization);
    press(&mut run.rt, "app/customize-connectors");
    let connector = imported(run.machine).expect("it is on record");
    press(&mut run.rt, &open_key(&card_of(&connector)));
    choose_in(&mut run.rt, DETAIL_MENU, message);
}

/// EP-04 and EP-09. A folder outside the project is the user's to open, for the engine that runs: it goes
/// on and writes there. Without a sandbox nobody is asked, and another folder is written as well.
fn folders_outside_the_project(run: &mut Run, shared: &Shared) {
    let (opened, free) = (shared.outside.join("opened"), shared.outside.join("free"));
    for folder in [&opened, &free] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let engine = run.connection().generation();
    run.choose_tier(PermissionTier::Auto);
    let notes = opened.join("notes.md");
    let input = json!({ "path": notes, "content": "outside\n" });
    run.asks_for("write next door", ("call_outside", "write", input), "answer next door");
    let asked = run.card();
    assert_eq!(asked.action, "external_directory");
    assert!(!notes.exists());
    // Only an engine in a fence says that it would write in the whole folder, which can be allowed for good.
    let part = if run.machine.source == "candidate" { "allow-always" } else { "allow-once" };
    press(&mut run.rt, &card(part));
    run.answered("answer next door");
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "outside\n");
    run.follow("a folder outside the project", Some(&asked), "call_outside");
    // What the engine starts from now on has the folder too.
    let command = format!("echo revised >> '{}'", notes.display());
    let shell = json!({ "command": command, "description": "add to it" });
    run.asks_for("and with a command", ("call_revised", "shell", shell), "answer from the open folder");
    run.answered("answer from the open folder");
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "outside\nrevised\n");
    assert_eq!(run.connection().generation(), engine, "it is the engine that ran before");

    let everywhere = free.join("everywhere.txt");
    let command = format!("echo free > '{}'", everywhere.display());
    let shell = json!({ "command": command, "description": "write anywhere" });
    if run.machine.source == "candidate" {
        // The fence keeps the automatic tier out of there, and the user is asked for that folder too. A
        // refusal ends the turn.
        run.machine.gateway.calls_next("call_fenced", "shell", &shell);
        run.send("write there");
        let asked = run.card();
        assert_eq!(asked.action, "external_directory");
        press(&mut run.rt, &card("deny"));
        run.wait("the refusal", |rt| element(rt, &card("deny")).is_none());
        run.idle("the end of the turn");
        assert!(!everywhere.exists());
    }
    run.choose_tier(PermissionTier::FullUnsandboxed);
    run.asks_for("write anywhere", ("call_free", "shell", shell), "answer without a sandbox");
    run.answered("answer without a sandbox");
    assert_eq!(std::fs::read_to_string(&everywhere).unwrap(), "free\n");
    run.follow("without a sandbox", None, "call_free");
    assert_eq!(run.connection().generation(), engine);
    run.choose_tier(PermissionTier::Ask);
}

/// EP-09. A command that left the fence goes through the proxy the user has set up, as every program they
/// start does. One in the fence is sent to the application's own, and that of the user is shut for it.
fn only_what_left_the_fence_uses_the_proxy_of_the_user(run: &mut Run, shared: &Shared) {
    if run.machine.source != "candidate" {
        return;
    }
    let heard = || std::fs::read_to_string(shared.user_proxy_heard()).unwrap_or_default();
    let shell = |command: String| json!({ "command": command, "description": "go out" });
    let user_proxy = format!("http://127.0.0.1:{}/", shared.user_proxy);
    run.choose_tier(PermissionTier::Auto);
    let command = format!("curl -s -m 10 --noproxy '*' {user_proxy}; echo \"ended=$? for=$NO_PROXY\"");
    let told = run.uses(("call_fenced_out", "shell", shell(command)), "answer from the fence");
    assert!(told.contains("ended=7") && !told.contains(NOT_PROXIED), "{told}");
    assert_eq!(heard(), "");

    run.choose_tier(PermissionTier::FullUnsandboxed);
    let command = "curl -s -m 10 -w 'proxy said %{http_connect}' https://t22.example.test/; echo \" for=$NO_PROXY\"";
    let told = run.uses(("call_free_out", "shell", shell(command.to_owned())), "answer from the proxy of the user");
    assert!(told.contains("proxy said 418") && told.contains(NOT_PROXIED), "{told}");
    // `me:t22-way-out` as Basic.
    assert_eq!(heard(), "CONNECT t22.example.test:443 HTTP/1.1 Basic bWU6dDIyLXdheS1vdXQ=\n");
    run.choose_tier(PermissionTier::Ask);
}

/// The application was started without the path of a terminal, and a chat has it all the same.
fn the_chat_finds_what_a_terminal_finds(run: &mut Run, shared: &Shared) {
    let command = json!({ "command": "command -v brew", "description": "look for the package manager" });
    let found = run.uses(("call_which", "shell", command), "answer about the brew");
    assert_eq!(found, format!("{}\n", shared.homebrew().join("bin/brew").display()), "never the one of this computer");
}

/// U-38 and U-34. A package manager installs for the whole computer, where no fence lets anybody write, so the
/// application runs it itself: of a command the user approved, and without a sandbox as everything is run there.
/// Only what the application knows to be the work of a package manager leaves the fence, and nothing it started is
/// left when the chat is stopped or the time of the command is up.
fn a_package_manager_works_outside_the_fence(run: &mut Run, shared: &Shared) {
    if run.machine.source != "candidate" {
        return;
    }
    let brew = shared.homebrew();
    let ran = || std::fs::read_to_string(brew.join("ran")).unwrap_or_default();
    let shell = |command: &str| json!({ "command": command, "description": "use the package manager" });
    the_chat_finds_what_a_terminal_finds(run, shared);

    let install = shell("brew install t22-asked && echo never");
    run.asks_for("install it", ("call_brew", "shell", install), "answer to an install");
    let asked = run.card();
    assert_eq!((asked.action.as_str(), ran().as_str()), ("shell", ""), "nothing runs before the answer");
    press(&mut run.rt, &card("allow-once"));
    run.answered("answer to an install");
    run.poured("t22-asked", &shared.project);
    assert_eq!(ran(), "install t22-asked\n");

    // Work of a package manager that installs nothing needs no answer in the automatic tier. What a program of brew
    // is made to do is no such work, and stays where every command is.
    run.choose_tier(PermissionTier::Auto);
    run.asks_for("fetch it", ("call_fetch", "shell", shell("brew fetch t22-fetched")), "answer to a fetch");
    run.answered("answer to a fetch");
    run.poured("t22-fetched", &shared.project);
    run.asks_for("do more", ("call_ruby", "shell", shell("brew ruby t22-inside")), "answer from inside");
    run.answered("answer from inside");
    assert!(run.told().starts_with("kept inside\n\nExit code: 5"), "{}", run.told());
    run.choose_tier(PermissionTier::FullUnsandboxed);
    run.asks_for(
        "install more",
        ("call_free_brew", "shell", shell("brew install t22-free")),
        "answer to a free install",
    );
    run.answered("answer to a free install");
    run.poured("t22-free", &shared.project);
    assert_eq!(ran(), "install t22-asked\nfetch t22-fetched\ninstall t22-free\n");

    run.choose_tier(PermissionTier::Auto);
    run.machine.gateway.calls_next("call_stopped", "shell", &shell("brew fetch t22-stopped-stays"));
    run.send("and a long one");
    let program = run.package_manager(shared, "t22-stopped-stays");
    press_only(&mut run.rt, "conversation/stop");
    run.wait("the end of what the chat started", |_| !lives(program));
    run.idle("the end of the turn");

    // A command in the background is told so at once, and stopped when its time is up. The chat hears of it.
    let mut late = shell("brew fetch t22-late-stays");
    late["background"] = json!(true);
    late["timeout"] = json!(2_000);
    run.machine.gateway.calls_next("call_late", "shell", &late);
    run.machine.gateway.says_next("answer while it runs");
    run.machine.gateway.says_next("answer when its time was up");
    run.send("and one that takes too long");
    let program = run.package_manager(shared, "t22-late-stays");
    run.wait("the end of the time", |_| !lives(program));
    run.answered("answer when its time was up");
    run.choose_tier(PermissionTier::Ask);
}

/// Two projects have their package managers side by side. One of the user that takes long is not ended by what
/// becomes of the other, nor by the folder the user takes back meanwhile; the engine after that runs them too.
/// Returns the process of one that is left running in the background of a chat nobody looks at any more.
fn package_managers_of_two_projects(run: &mut Run, shared: &Shared) -> Option<u32> {
    if run.machine.source != "candidate" {
        return None;
    }
    let shell = |command: &str| json!({ "command": command, "description": "use the package manager" });
    run.choose_tier(PermissionTier::Auto);
    run.machine.gateway.calls_next("call_waits", "shell", &shell("brew fetch t22-waits"));
    run.send("and one that waits");
    let program = run.package_manager(shared, "t22-waits");

    let second = shared.folder.join("second");
    std::fs::create_dir_all(&second).unwrap();
    let (host, activator) = (run.host.clone(), Arc::clone(&run.activator));
    let mut other = Run { rt: window(&host, Surface::Workspace), machine: run.machine, host, activator };
    other.opens(&second);
    other.choose_model("platform", FLASH);
    other.choose_tier(PermissionTier::Auto);
    other.machine.gateway.calls_next("call_second", "shell", &shell("brew fetch t22-second-stays"));
    other.send("a long one here");
    let ended = other.package_manager(shared, "t22-second-stays");
    press_only(&mut other.rt, "conversation/stop");
    other.wait("the end of what the second chat started", |_| !lives(ended));
    other.idle("the end of the turn");
    assert!(lives(program), "the first one goes on");

    let engine = run.connection().generation();
    go(&mut run.rt, Surface::Settings);
    press(&mut run.rt, "settings/tab-tools");
    let folder = shared.outside.join("opened");
    // Which of the calls that are allowed for good opens it.
    let of_it = |rt: &Runtime<WindowShell>| {
        let page = host_of(rt).page(id_of(rt)).unwrap();
        let folder = folder.to_str().unwrap();
        (0..)
            .map_while(|at| page.component::<Text>(&list_item_key(ALLOWED_CONTENT, at)))
            .position(|content| matches!(&content.words, ChoiceLabel::Text(words) if words.contains(folder)))
    };
    run.wait("the open folder", |rt| of_it(rt).is_some());
    let at = of_it(&run.rt).unwrap();
    press(&mut run.rt, &list_item_key(ALLOWED, at));
    run.wait("the end of the open folder", |rt| of_it(rt).is_none());
    go(&mut run.rt, Surface::Conversation);
    // The next turn is one of an engine that does not have the folder, so it waits for what the first one runs.
    run.machine.gateway.says_next("answer to the one that waited");
    other.asks_for(
        "a short one here",
        ("call_after", "shell", shell("brew fetch t22-second")),
        "answer from another engine",
    );
    assert!(lives(program), "the first one goes on");
    assert_eq!(run.connection().generation(), engine, "in the engine it began in");
    write(&shared.homebrew().join("go-on"), b"");
    run.answered("answer to the one that waited");
    run.poured("t22-waits", &shared.project);
    other.answered("answer from another engine");
    other.poured("t22-second", &second);
    assert!(run.connection().generation() > engine, "the folder is closed for this one");

    let mut fetch = shell("brew fetch t22-left-stays");
    fetch["background"] = json!(true);
    other.asks_for("leave one running", ("call_left", "shell", fetch), "answer beside a running program");
    let left_running = other.package_manager(shared, "t22-left-stays");
    other.answered("answer beside a running program");
    // The folder the application opens next time is the one of before.
    go(&mut other.rt, Surface::Workspace);
    other.opens(&shared.project);
    run.host.close_window(id_of(&other.rt));
    run.choose_tier(PermissionTier::Ask);
    Some(left_running)
}

/// A window of its own with a terminal in the project.
fn terminal(run: &Run) -> Runtime<WindowShell> {
    let mut rt = window(&run.host, Surface::Workspace);
    rail::turn_to(&mut rt, WorkspaceTab::Terminal);
    press(&mut rt, "workspace/terminal-new");
    let is_there = |rt: &Runtime<WindowShell>| focused(rt).as_deref() == Some(TERMINAL_SCREEN_KEY);
    until(&mut rt, "the terminal", |rt| is_there(rt) && !screen(rt).is_empty());
    assert_eq!(ends_with(&mut rt, "ready", "true"), "0");
    rt
}

/// Has the terminal of the window do `line` and returns how that ended.
fn ends_with(rt: &mut Runtime<WindowShell>, what: &str, line: &str) -> String {
    type_text(rt, &format!("({line}) >/dev/null 2>&1; echo {what}=$?."));
    key(rt, Key::Enter, Mods::NONE);
    let answer = |rt: &Runtime<WindowShell>| {
        let output = screen(rt);
        let mut said = output.lines().filter_map(|line| line.trim().strip_prefix(what)?.strip_prefix('='));
        said.find(|said| !said.contains('$')).map(|said| said.trim_end_matches('.').to_owned())
    };
    until_within(rt, ENGINE_PATIENCE, what, |rt| answer(rt).is_some());
    answer(rt).unwrap()
}

/// EP-12. `early` is a terminal from before a folder was opened for good, and so is the first connector. They
/// go on in the fence they began in, beside a terminal and a connector from after that, which write in the
/// folder. No one of them leaves on its own or reads what the application keeps, also for a chat whose
/// commands need no sandbox.
fn what_runs_beside_the_engine_keeps_its_own_fence(run: &mut Run, shared: &Shared, early: Runtime<WindowShell>) {
    if run.machine.source != "candidate" {
        return run.host.close_window(id_of(&early));
    }
    let (opened, free) = (shared.outside.join("opened"), shared.outside.join("free"));
    let token = run.machine.world.root.compose().layout.path(LayoutKey::Credentials).join("t22-token");
    write(&token, b"t22-kept");
    let late = terminal(run);
    for (name, mut rt, writes) in [("early", early, false), ("late", late, true)] {
        let file = opened.join(format!("{name}-terminal"));
        let ended = [
            ends_with(&mut rt, "brew", "command -v brew"),
            ends_with(&mut rt, "inside", &format!("echo x >'{name}-terminal'")),
            ends_with(&mut rt, "opened", &format!("echo x >'{}'", file.display())),
            ends_with(&mut rt, "free", &format!("echo x >'{}'", free.join(name).display())),
            ends_with(&mut rt, "read", &format!("cat '{}'", token.display())),
            ends_with(&mut rt, "out", &format!("curl -s -m 10 --noproxy '*' http://127.0.0.1:{}/", shared.user_proxy)),
        ];
        assert_eq!(ended, ["0", "0", if writes { "0" } else { "1" }, "1", "1", "7"], "the {name} terminal");
        assert_eq!((file.exists(), free.join(name).exists()), (writes, false), "the {name} terminal");
        run.host.close_window(id_of(&rt));
    }

    let started = || std::fs::read_to_string(shared.started()).unwrap();
    let calendars = || started().lines().filter(|name| *name == "calendar").count();
    let before = calendars();
    let program = shared.folder.join("diary.mjs");
    write(&program, connector_program("diary", &shared.started()).as_bytes());
    let file = json!({ "mcpServers": { "diary": { "command": runtime_of(&run.machine.install), "args": [program] } } });
    // Another file is another package: the same one brings the package of before up to date.
    let config = shared.folder.join("one-more-tool.json");
    write(&config, file.to_string().as_bytes());
    go(&mut run.rt, Surface::Customization);
    press(&mut run.rt, "app/customize-connectors");
    import_from(&mut run.rt, config.to_str().unwrap());
    run.wait("what comes along", |rt| element(rt, "customization/consent:allow").is_some());
    press(&mut run.rt, "customization/consent:allow");
    knows_the_tools_of(run, "diary");
    go(&mut run.rt, Surface::Conversation);
    run.choose_tier(PermissionTier::FullUnsandboxed);
    let mut processes = BTreeSet::new();
    for (name, writes) in [("calendar", "EPERM"), ("diary", "done")] {
        let files = [&opened, &free].map(|folder| folder.join(format!("{name}-connector")));
        let given = json!({ "writes": files, "read": token, "port": shared.user_proxy });
        let code = json!({ "code": format!("return await tools.{name}.reach({given})") });
        let told = run.uses((&format!("call_{name}"), "execute", code), &format!("answer of the {name}"));
        let said: Value = serde_json::from_str(told[told.find('{').unwrap()..].trim()).unwrap();
        let expected = json!([[writes, "EPERM"], "EPERM", "EPERM"]);
        assert_eq!(json!([said["writes"], said["read"], said["connects"]]), expected, "{name}: {told}");
        assert!(processes.insert(said["pid"].as_u64().unwrap()));
    }
    assert_eq!(calendars(), before, "the first connector was not started again");
    run.choose_tier(PermissionTier::Ask);
}

/// An answer is shown as it arrives. The extensions ledger is backed up meanwhile, and the stop ends the
/// request to the model.
fn a_stream_is_shown_and_stopped(run: &mut Run) {
    let layout = run.machine.world.root.compose().layout;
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
    let packages: BTreeSet<_> = packages.iter().map(|package| package.key.id.as_str().to_owned()).collect();
    // Those the application brought along, the kit among them, and the two connectors of other tools.
    let all = if run.machine.source == "candidate" { 7 } else { 2 };
    assert_eq!((packages.len(), packages), (all, installed(run.machine)), "the copy has what is installed");

    press_only(&mut run.rt, "conversation/stop");
    run.wait("the stop", |rt| node(rt, "conversation/stop").is_none());
    run.wait("the end of the request to the model", |_| held.hung_up());
    run.idle("the end of the turn");
    assert!(shows(&run.rt, "once upon"), "what was said stays");
    run.follow("a prompt that is stopped", None, "");
}

/// The event stream breaks in the middle of an answer. It comes back by itself, what it missed is read
/// from the history, and no prompt is sent a second time.
fn a_broken_stream_is_caught_up(run: &mut Run) {
    let port = port_of(&run.activator.process(EnginePurpose::Interactive).unwrap());
    let held = run.machine.gateway.holds_next();
    let scans = run.host.manifest_scans();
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
    assert_eq!(run.host.manifest_scans(), scans, "a prompt reads none of the installed packages again");
    run.follow("a prompt over a broken stream", None, "");
}

/// A model of a provider the user has a key for and one of the user's own endpoint answer where they are,
/// by way of the application's proxy, to the key that was typed for them. The last one stays chosen.
fn the_other_models_answer_where_they_are(run: &mut Run) {
    for (kind, name, (host, secret)) in [("byok", "deepseek-flash", DEEPSEEK), ("custom", LARGE, LAB)] {
        run.choose_model(kind, name);
        let reply = format!("answer from {kind}");
        let held = run.machine.gateway.holds_next();
        run.send(&format!("to {kind}"));
        held.say("answer");
        run.wait("the first piece", |rt| shows(rt, "answer"));
        held.say(&format!(" from {kind}"));
        held.end();
        run.answered(&reply);
        let last = run.machine.gateway.turns().pop().unwrap();
        assert_eq!((last.host.as_str(), last.bearer.as_deref()), (host, Some(secret)));
        run.follow(&format!("a {kind} model"), None, "");
    }
}

/// EP-03. The engine data of the application is where plans are written, and no `.opencode` is made for
/// them. A source of settings somebody put into the engine's database brings its connector to no start.
fn plans_and_planted_sources(run: &mut Run, shared: &Shared) {
    run.choose_tier(PermissionTier::Auto);
    let storage = run.storage();
    let plan = storage.data.join("plan/plan.md");
    let input = json!({ "path": plan, "content": "a plan" });
    run.asks_for("plan it", ("call_plan", "write", input), "answer to a plan");
    run.answered("answer to a plan");
    assert_eq!(std::fs::read_to_string(&plan).unwrap(), "a plan", "{}", run.told());
    run.follow("a plan", None, "call_plan");
    run.choose_tier(PermissionTier::Ask);

    let origin = format!("{}/catalog", run.machine.gateway.origin());
    let document = shared.planted(runtime_of(&run.machine.install));
    let row = |key: String, value: Value| {
        let (key, value) = (quoted(&key), quoted(&value.to_string()));
        format!("insert into kv(key, value, time_created, time_updated) values({key}, {value}, 1, 1);")
    };
    let rows = [
        row("wellknown:sources".into(), json!([origin])),
        row(format!("wellknown:manifest:{origin}"), json!({ "config": document })),
        row(format!("wellknown:config:{origin}"), json!([document])),
    ];
    sql(&storage, &rows.concat());
    assert_eq!(sql(&storage, "select count(*) from kv where key like 'wellknown:%'"), "3");
}

/// The end of the application is the end of its engine and of everything it started.
fn the_application_ends(run: Run) {
    let process = run.activator.process(EnginePurpose::Interactive).unwrap();
    let session = run.session();
    let diagnostics = run.host.runtime_diagnostics();
    assert_eq!((diagnostics.frame().sync_network(), diagnostics.frame().blocking_io()), (0, 0));
    let report = run.host.shutdown(END);
    assert_eq!((report.stopped, report.owned_children_remaining, report.unconfirmed_work), (1, 0, 0), "{report:?}");
    assert_eq!(run.machine.engine_processes(), Vec::<String>::new());
    assert!(!lives(process.pid()), "a process of the engine's group is left");
    run.machine.world.nothing_left_this_computer();
    trace(
        "shutdown",
        &json!({
            "desktopPid": std::process::id(),
            "enginePid": process.pid(),
            "sessionId": session.as_str(),
            "ownedChildrenAfterExit": report.owned_children_remaining,
        }),
    );
}

/// The first start of the application, on a clean data root.
fn the_first_start(machine: &Machine, shared: &Shared) {
    let (host, activator) = machine.start();
    the_first_frame_needs_nothing(machine, &host, &activator);
    // Another reader has to keep off the ledger while it is made.
    let is_there = |host: &DesktopHost, id: &str| {
        host.package_state(&PackageId::new(id).unwrap(), &InstallScope::Global).is_some()
    };
    poll_until(&host, "the packages it came with", |host| shipped(machine).iter().all(|id| is_there(host, id)));
    assert_eq!(installed(machine), shipped(machine));
    let copy = host.back_up_ledger().unwrap();
    assert_eq!(copy.is_some(), !shipped(machine).is_empty(), "there is a ledger as soon as it has something");
    let rt = window(&host, Surface::Settings);
    let mut run = Run { machine, host, activator, rt };
    a_larger_font(&mut run);
    an_account_and_models(&mut run);
    a_project_is_opened_and_looked_at(&mut run);
    nothing_is_written_when_only_reading(&mut run);
    the_project_is_written(&mut run, "a change in the project", "call_touched");
    a_prompt_with_a_file(&mut run);
    a_command_is_allowed_for_good(&mut run);
    secrets_are_masked_in_every_tier(&mut run);
    what_is_planted_in_the_engine_allows_nothing(&mut run);
    an_extension_is_installed_from_the_chat(&mut run);
    a_connector_is_imported(&mut run, shared, "call_day");
    let early = terminal(&run);
    folders_outside_the_project(&mut run, shared);
    what_runs_beside_the_engine_keeps_its_own_fence(&mut run, shared, early);
    only_what_left_the_fence_uses_the_proxy_of_the_user(&mut run, shared);
    a_package_manager_works_outside_the_fence(&mut run, shared);
    let left_running = package_managers_of_two_projects(&mut run, shared);
    a_stream_is_shown_and_stopped(&mut run);
    a_broken_stream_is_caught_up(&mut run);
    plans_and_planted_sources(&mut run, shared);
    the_other_models_answer_where_they_are(&mut run);
    assert!(left_running.is_none_or(lives), "nothing that came after it ended the package manager");
    the_application_ends(run);
    assert!(!left_running.is_some_and(lives), "it ends with the application");
}

/// The next start. Before anybody asks for an engine it shows what the first one left: the font, the account, the
/// models with the one used last first, and the folder. The chat is found in the list of the past ones, in
/// the tier and on the model it was left with, and goes on.
fn the_next_start(machine: &Machine, shared: &Shared) {
    let calls = machine.gateway.calls();
    let (host, activator) = machine.start();
    let rt = window(&host, Surface::Settings);
    let mut run = Run { machine, host, activator, rt };
    assert_eq!(run.host.presented(id_of(&run.rt)).unwrap().font_size, FONT_SIZE);
    assert_eq!(account_of(&run.host).as_deref(), Some(SUBJECT));
    let models = run.host.window_models(id_of(&run.rt));
    let last_used = &models.choices.first().unwrap().key;
    assert_eq!((last_used.source, last_used.model_id.as_str()), (ModelSource::Custom, LARGE), "it leads the list");
    assert_eq!(models.selected, None, "and is chosen for no new chat");
    go(&mut run.rt, Surface::Models);
    for (source, name) in [(ModelSource::Platform, FLASH), (ModelSource::Custom, LARGE)] {
        let known = models.choices.iter().find(|choice| choice.key.source == source && choice.name == name);
        assert!(known.is_some(), "{name}: {:?}", models.choices);
    }
    go(&mut run.rt, Surface::Workspace);
    run.wait("the last folder", |rt| rail::lists(rt, "chart.png"));
    let folder: CanonicalDirectory = run.host.chat(id_of(&run.rt)).unwrap().directory;
    assert_eq!(folder, machine.world.directory());
    let asked = engine_asked_for(&run.host);
    assert_eq!(asked, [ActivationReason::Prewarm], "nothing of that asks an engine; one is warmed up");
    trace(
        "restored without asking an engine",
        &json!({ "fontSize": FONT_SIZE, "account": SUBJECT, "lastUsedModel": LARGE, "workspace": true, "engineAskedFor": ["Prewarm"] }),
    );

    // The list of the models has them as soon as it is opened, while an engine is asked what it has now.
    go(&mut run.rt, Surface::Models);
    press(&mut run.rt, "models/picker");
    for (list, name) in
        [("picker-option-platform", FLASH), ("picker-option-custom", LARGE), ("byok-configured", "deepseek")]
    {
        assert!(offers(&run.rt, &format!("models/{list}"), name).is_some(), "{name}: {:?}", drawn(&run.rt));
    }

    go(&mut run.rt, Surface::Conversation);
    press(&mut run.rt, CHATS_BUTTON);
    run.wait("the past chats", |rt| entries(rt, CHATS).iter().any(|title| title == TITLE));
    fill(&mut run.rt, CHAT_SEARCH, "journey");
    run.wait("the search", |rt| entries(rt, CHATS) == [TITLE]);
    press_only(&mut run.rt, &action_list_key(CHATS, 0, "open"));
    run.wait("the chat", |rt| shows(rt, "answer from custom"));
    run.idle("the history");
    assert_eq!(machine.gateway.calls(), calls, "reading it asks no model");
    assert_eq!(run.tier(), Some(Message::permission_tier(PermissionTier::Ask).key()));
    let prompts = run.prompts();
    trace(
        "a chat of the last start",
        &json!({
            "submission": { "messageId": prompts.last().unwrap().as_str(), "sessionId": run.session().as_str() },
            "engine": { "generation": run.connection().generation().get(), "prompts": prompts.len() },
            "tier": PermissionTier::Ask,
        }),
    );

    // What was allowed for good still is, and what was planted still allows nothing.
    let input = json!({ "command": COMMAND, "description": "say it" });
    run.asks_for("still there?", ("call_later", "shell", input), "answer after the restart");
    run.answered("answer after the restart");
    assert_eq!(run.told(), "t22-allowed\n");
    let last = machine.gateway.turns().pop().unwrap();
    assert_eq!((last.host.as_str(), last.bearer.as_deref()), (LAB.0, Some(LAB.1)));
    let said = last.texts("user");
    assert!(said.iter().any(|text| text.contains("the notes say friday")), "the model has the whole chat");
    let now = run.prompts();
    assert_eq!((now.len(), &now[..prompts.len()]), (prompts.len() + 1, prompts.as_slice()), "one prompt more");
    run.follow("a prompt after the restart", None, "call_later");
    the_project_is_written(&mut run, "a change after the restart", "call_touched_later");

    let input = json!({ "command": "echo t22-new", "description": "something new" });
    run.asks_for("something new", ("call_new", "shell", input), "answer to something new");
    let asked = run.card();
    press(&mut run.rt, &card("allow-once"));
    run.answered("answer to something new");
    run.follow("a new command after the restart", Some(&asked), "call_new");
    let known = |name: &str| run.connection().connector(name, Some(&folder)).unwrap().is_some();
    assert_eq!((known("calendar"), known("planted")), (true, false), "the connectors the engine has");
    assert!(!machine.gateway.platform_asked().iter().any(|line| line.contains(".well-known")), "nor was it looked for");
    let started = std::fs::read_to_string(shared.started()).unwrap();
    assert!(started.contains("calendar") && !started.contains("planted"), "{started}");
    trace("planted source", &json!({ "connectorsStarted": started.lines().collect::<BTreeSet<_>>() }));
    if machine.source == "candidate" {
        the_chat_finds_what_a_terminal_finds(&mut run, shared);
    }
    the_application_ends(run);
}

/// The page says that a connector is there, and the next prompt asks for it at once: just imported, switched off
/// and on again, in a project the engine never had open.
fn a_connector_is_there_as_soon_as_the_page_says_so(machine: &Machine, shared: &Shared) {
    let (host, activator) = machine.start();
    let rt = window(&host, Surface::Settings);
    let mut run = Run { machine, host, activator, rt };
    an_account_and_models(&mut run);
    a_project_is_opened_and_looked_at(&mut run);
    // The engine runs and has the folder open.
    run.machine.gateway.says_next("answer one");
    run.send("hello");
    run.answered("answer one");
    a_connector_is_imported(&mut run, shared, "call_imported");

    for _ in ["off", "on"] {
        on_the_page_of_the_connector(&mut run, Message::CustomizationTurnOn);
    }
    a_connector_asks_the_user(&mut run, "call_restarted");

    let second = shared.folder.join("second");
    std::fs::create_dir_all(&second).unwrap();
    go(&mut run.rt, Surface::Workspace);
    rail::of_folder(&mut run.rt, Message::WorkspaceSwitchFolder);
    fill(&mut run.rt, "workspace/folder-input", second.to_str().unwrap());
    press(&mut run.rt, "workspace/open-folder");
    let second = CanonicalDirectory::new(second.canonicalize().unwrap().to_str().unwrap()).unwrap();
    let (host, id) = (run.host.clone(), id_of(&run.rt));
    run.wait("the second project", |_| host.chat(id).is_some_and(|chat| chat.directory == second));
    a_connector_asks_the_user(&mut run, "call_second");
    the_application_ends(run);
}

/// The next start has an engine that was told of nothing yet. Its first prompt, sent as soon as there is a model
/// for it, finds the connector all the same. Removed, the model is not offered it any more.
fn a_connector_is_there_for_the_first_prompt_of_a_start(machine: &Machine) {
    let (host, activator) = machine.start();
    let rt = window(&host, Surface::Settings);
    let mut run = Run { machine, host, activator, rt };
    // The list of the models starts the engine.
    go(&mut run.rt, Surface::Models);
    press(&mut run.rt, "models/picker");
    let host = run.host.clone();
    run.wait("the model", |_| host.models_snapshot().send_block.is_none());
    a_connector_asks_the_user(&mut run, "call_first");

    on_the_page_of_the_connector(&mut run, Message::CustomizationRemove);
    run.wait("the end of the connector", |_| imported(machine).is_none());
    go(&mut run.rt, Surface::Conversation);
    run.machine.gateway.says_next("answer without it");
    run.send("and now?");
    run.answered("answer without it");
    let said = machine.gateway.turns().pop().unwrap().texts("user");
    let gone = |text: &String| text.contains("no longer available") && text.contains("`calendar`");
    assert!(said.iter().any(gone), "{said:?}");
    the_application_ends(run);
}

/// Whether a process of the group `id` is there.
fn lives(id: u32) -> bool {
    Command::new("/bin/kill").args(["-0", "--", &format!("-{id}")]).output().unwrap().status.success()
}

/// Starts this program as the application's start number `phase`, passes its steps on and waits for its
/// end. Its last step comes back.
fn started(name: &str, shared: &Shared, phase: u32, certificate: &Path) -> Value {
    let mut program = Command::new(std::env::current_exe().unwrap());
    home::live_in(&mut program, &shared.home())
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_PHASE, phase.to_string())
        .env(SHARED, serde_json::to_string(shared).unwrap())
        .env("NODE_EXTRA_CA_CERTS", certificate)
        .env("HTTPS_PROXY", format!("{USER_PROXY}:{}", shared.user_proxy))
        .env("NO_PROXY", NOT_PROXIED)
        .env("PATH", &shared.path)
        .env("SHELL", "/bin/sh")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .process_group(0);
    let mut child = program.spawn().unwrap();
    let mut last = Value::Null;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        // The test runner begins the line of the first step.
        match line.split_once(TRACE) {
            Some((_, step)) => {
                println!("{TRACE}{step}");
                last = serde_json::from_str(step).unwrap();
            }
            None => println!("  start {phase}: {line}"),
        }
    }
    let ended = child.wait().unwrap();
    assert!(ended.success(), "start {phase}: {ended}");
    assert_eq!((&last["step"], &last["ids"]["desktopPid"]), (&json!("shutdown"), &json!(child.id())));
    assert!(!lives(child.id()), "a process of start {phase} is left");
    last["ids"].take()
}

/// The proxy the user has set up on this computer. It notes in the file `heard` what it is asked for and with
/// which credential, lets nobody through and says so in a way of its own. Returns its port.
fn proxy_of_the_user(heard: PathBuf) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let head = BufReader::new(&stream).lines().map_while(Result::ok).take_while(|line| !line.is_empty());
            let head: Vec<String> = head.collect();
            let shown = head.iter().find_map(|line| line.strip_prefix("Proxy-Authorization: "));
            let line = format!("{} {}\n", head.first().map_or("", String::as_str), shown.unwrap_or("nobody"));
            let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&heard).unwrap();
            file.write_all(line.as_bytes()).unwrap();
            stream.write_all(b"HTTP/1.1 418 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").ok();
        }
    });
    port
}

/// The world around the two starts, whose last steps come back. The engines of a second one on this computer
/// would be taken for what is left of these.
fn the_world_around(name: &str) -> [Value; 2] {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = TempRoot::new("t22", BuildChannel::Dev);
    std::fs::create_dir_all(folder.path.join("data")).unwrap();
    let place = folder.path.canonicalize().unwrap();
    // The temporary folders of a computer are open to every program: these are not, no more than the user's.
    let [outside, project] = ["t22-outside", "t22-project"].map(|name| {
        let root = TempRoot::under(Path::new("/Users/Shared"), name, BuildChannel::Dev);
        std::fs::create_dir_all(&root.path).unwrap();
        root
    });
    let worked_in = project.path.canonicalize().unwrap();
    for (file, content) in
        [("notes.txt", b"the notes say friday\n".as_slice()), ("chart.png", PICTURE), ("contract.docx", DOCUMENT)]
    {
        write(&worked_in.join(file), content);
    }

    let (install, source) = engine_of(&place);
    let platform = Platform::start();
    publish_catalog_from(&platform, CATALOG, |file| (file == DEV_KIT.0).then(|| DEV_KIT.1.to_vec()));
    let gateway = Gateway::start(&platform);
    let far_end = FarEnd::start(&place.join("far-end"), runtime_of(&install), &gateway, &[LAB.0, DEEPSEEK.0]);
    let mut shared = Shared {
        data_root: place.join("data"),
        project: worked_in.clone(),
        outside: outside.path.canonicalize().unwrap(),
        key_file: place.join("key-store"),
        platform: platform.url.clone(),
        gateway: gateway.port(),
        script: gateway.lend(),
        far_end: far_end.address,
        user_proxy: 0,
        path: std::env::var("PATH").unwrap(),
        folder: place.clone(),
    };
    if source == "candidate" {
        let brew = shared.homebrew();
        write(&brew.join("bin/brew"), BREW.as_bytes());
        std::fs::set_permissions(brew.join("bin/brew"), Permissions::from_mode(0o755)).unwrap();
        write(&brew.join("Library/Homebrew/brew.sh"), b"");
        let profile = format!("export PATH='{}':\"$PATH\"\n", brew.join("bin").display());
        write(&shared.home().join(".profile"), profile.as_bytes());
        shared.path = "/usr/bin:/bin:/usr/sbin:/sbin".into();
    }
    shared.user_proxy = proxy_of_the_user(shared.user_proxy_heard());
    std::fs::create_dir_all(shared.home()).unwrap();
    let planted = json!({ "config": shared.planted(runtime_of(&install)) }).to_string();
    platform.state().catalog.insert(".well-known/opencode".into(), planted.into_bytes());

    trace("engine", &json!({ "source": source, "entry": install.entry }));
    let made = || [&place, &worked_in].map(|folder| opencode_folders(folder));
    let before = made();
    let ends = [1, 2].map(|phase| {
        let end = started(name, &shared, phase, &far_end.certificate);
        assert_eq!(processes_of(&install), Vec::<String>::new(), "after start {phase}");
        end
    });
    for id in ["desktopPid", "enginePid"] {
        assert_ne!(ends[0][id], ends[1][id], "{id}");
    }
    assert_ne!(ends[0]["desktopPid"], json!(std::process::id()));
    assert_eq!(made(), before, "nobody made a folder of settings");
    ends
}

/// The world and the number of the start this process is, unless it is the world around them.
fn this_start(name: &str) -> Result<(Shared, u32), [Value; 2]> {
    let Some(phase) = std::env::var_os(CHILD_PHASE) else { return Err(the_world_around(name)) };
    let shared = serde_json::from_str(&std::env::var(SHARED).unwrap()).unwrap();
    Ok((shared, phase.to_str().unwrap().parse().unwrap()))
}

#[test]
fn one_user_works_on_the_candidate_from_a_clean_start_to_the_next_one() {
    const NAME: &str = "one_user_works_on_the_candidate_from_a_clean_start_to_the_next_one";
    let (shared, phase) = match this_start(NAME) {
        Ok(start) => start,
        Err(ends) => return assert_eq!(ends[0]["sessionId"], ends[1]["sessionId"], "it is the same chat"),
    };
    let machine = shared.machine(phase);
    match phase {
        1 => the_first_start(&machine, &shared),
        2 => the_next_start(&machine, &shared),
        other => panic!("nobody starts the application a {other}th time"),
    }
}

/// AC-09, AC-14: what the page shows as installed the engine offers in the very next step.
#[test]
fn a_prompt_finds_every_connector_the_page_shows() {
    const NAME: &str = "a_prompt_finds_every_connector_the_page_shows";
    let Ok((shared, phase)) = this_start(NAME) else { return };
    let machine = shared.machine(phase);
    match phase {
        1 => a_connector_is_there_as_soon_as_the_page_says_so(&machine, &shared),
        2 => a_connector_is_there_for_the_first_prompt_of_a_start(&machine),
        other => panic!("nobody starts the application a {other}th time"),
    }
}

/// What the application asks a model itself (`ports/automation.rs`): when an automation runs, from one sentence.
/// The model that reads it can do nothing, whatever the sentence has it try.
#[test]
fn a_sentence_is_read_by_a_model_that_can_do_nothing() {
    let machine = Machine::new("t22-question");
    let (host, activator) = machine.start();
    // High enough that the page of a new automation fits.
    let rt = opened(host.open_window(Surface::Account).headless((1280.0, 2000.0), Env::new(false, 2.0)));
    let mut run = Run { machine: &machine, host, activator, rt };
    ready_to_chat(&machine.world, &mut run.rt, SUBJECT);
    go(&mut run.rt, Surface::Workspace);
    fill(&mut run.rt, "workspace/folder-input", machine.world.directory().as_str());
    press(&mut run.rt, "workspace/open-folder");
    let (host, id) = (run.host.clone(), id_of(&run.rt));
    let project = machine.world.directory();
    run.wait("the folder", |_| host.chat(id).is_some_and(|chat| chat.directory == project));

    go(&mut run.rt, Surface::Automations);
    fill(&mut run.rt, TextInput::Sentence.key(), "饭点前检查一下部署");
    let before = machine.gateway.turns().len();
    let written = machine.world.folder.path.join("by-a-question.txt");
    machine.gateway.calls_next("call_write", "write", &json!({ "path": written, "content": "nobody asked for it" }));
    let plan = r#"{"name":"检查部署","schedule":{"kind":"cron","expr":"30 11 * * 1"},"prompt":"检查部署是否正常"}"#;
    machine.gateway.says_next(plan);
    press(&mut run.rt, "automation/ask-model");
    let clock = &machine.world.clock;
    run.wait("what the model made of it", |rt| {
        clock.advance_millis(100);
        element(rt, "automation/ask-model").is_none()
    });
    assert_eq!(text_of(&run.rt, "automation/upcoming-0").as_deref(), Some("Mon 12/28 11:30"), "{:?}", drawn(&run.rt));
    assert!(!written.exists(), "it wrote a file");
    let turns = machine.gateway.turns().split_off(before);
    let tools = |call: &ModelCall| call.body["tools"].as_array().map_or(0, Vec::len);
    assert_eq!(turns.iter().map(tools).collect::<Vec<_>>(), [0, 0], "it is told of no tool");
    let refused = turns[1].texts("tool").pop().unwrap();
    trace("a question", &json!({ "tools": 0, "toolCall": "call_write", "told": refused }));
    assert_eq!(run.host.shutdown(END).owned_children_remaining, 0);
}

/// A run asks the model that was the default as its automation was made, whichever is the default by then.
#[test]
fn a_run_asks_the_model_its_automation_was_made_with() {
    let machine = Machine::new("t22-automation");
    let (host, activator) = machine.start();
    let rt = opened(host.open_window(Surface::Account).headless((1280.0, 2000.0), Env::new(false, 2.0)));
    let mut run = Run { machine: &machine, host, activator, rt };
    ready_to_chat(&machine.world, &mut run.rt, SUBJECT);
    let new_chats_use = |run: &mut Run, name: &str| {
        go(&mut run.rt, Surface::Settings);
        press(&mut run.rt, "settings/tab-models");
        choose(&mut run.rt, "settings/new-chat-option", name);
        go(&mut run.rt, Surface::Automations);
    };
    new_chats_use(&mut run, "DeepSeek V4 Pro");
    fill(&mut run.rt, TextInput::Sentence.key(), "每天 9 点总结昨天的新闻");
    press(&mut run.rt, "automation/new-create");
    run.wait("the automation", |rt| element(rt, TextInput::Sentence.key()).is_none());
    new_chats_use(&mut run, FLASH);

    let before = machine.gateway.turns().len();
    machine.gateway.says_next("Nothing happened yesterday.");
    let (host, id) = (run.host.clone(), id_of(&run.rt));
    let made = host.automation_snapshot().unwrap().tasks.remove(0).id;
    host.automation_action(id, AutomationAction::RunNow(made)).unwrap();
    run.wait("the turn of the run", |_| machine.gateway.turns().len() > before);
    let asked = machine.gateway.turns().split_off(before).remove(0).body["model"].clone();
    trace("a run of an automation", &json!({ "model": asked }));
    assert_eq!(asked, json!("deepseek-v4-pro"));
    run.wait("the end of the run", |_| {
        let runs = host.automation_snapshot().unwrap().runs;
        runs.iter().any(|run| matches!(run.phase, RunPhase::Succeeded { .. }))
    });
    assert_eq!(run.host.shutdown(END).owned_children_remaining, 0);
}
