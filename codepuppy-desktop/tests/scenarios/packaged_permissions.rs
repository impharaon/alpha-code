//! The scenes of the permission matrix (`scripts/native-architecture/baseline/permission-acceptance.json`) in the packaged
//! application: which tier a step has, how long a permission lasts, and what a file, a process and a server got of it.
//! `scripts/native-package/verify-permissions.ts` runs them and makes a record of each item. The model does what the prompt
//! tells it (`tools_of`), so the chats and subagents of a scene need no order among them.
//!
//! The projects lie outside of the temporary folders, which every fence lets a command write in.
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
#[path = "../support/matrix.rs"]
mod matrix;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use candidate::*;
use codepuppy_contracts::entities::{EnginePurpose, SessionId, WindowId};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::composition::managed_engine::ManagedEngineActivator;
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_engine::{EngineApproval, EngineConnectionHandle};
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::Message;
use codepuppy_ui::host::{Env, Runtime};
use entrypoints::*;
use feature_conversation::{COMPOSER, STOP, TIER_BADGE, TIER_BUTTON};
use matrix::counted;
use production::CountingKeys;
use serde_json::{Value, json};
use support::*;

const QUEUE: &str = "conversation/queue";
const FLASH: &str = "DeepSeek V4 Flash";
const TIERS: [PermissionTier; 4] =
    [PermissionTier::ReadOnly, PermissionTier::Ask, PermissionTier::Auto, PermissionTier::FullUnsandboxed];
/// The only folders of this computer where the fence lets every command write.
const TEMPORARY: [&str; 4] = ["/tmp", "/private/tmp", "/var/folders", "/private/var/folders"];

/// A computer with the packaged application, a project of the user, and folders beside it nobody opened.
struct Bench {
    machine: Machine,
    beside: PathBuf,
    files: AtomicU32,
    _data: TempRoot,
}

impl Bench {
    fn new(name: &str) -> Self {
        let data = TempRoot::new(name, BuildChannel::Dev);
        std::fs::create_dir_all(data.path.join("data")).unwrap();
        let place = data.path.canonicalize().unwrap();
        let home = PathBuf::from(std::env::var_os("HOME").unwrap()).canonicalize().unwrap();
        let work = home.join("projects").join(format!("{name}-{}", std::process::id()));
        assert!(!TEMPORARY.iter().any(|folder| work.starts_with(folder)), "{work:?} proves nothing about a project");
        let [project, beside] = ["project", "beside"].map(|part| work.join(part));
        for folder in [&project, &beside] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let platform = Platform::start();
        let gateway = Gateway::start(&platform);
        let world = World::among(
            TempRoot::borrowed(place.join("data"), BuildChannel::Dev),
            TempRoot::borrowed(project, BuildChannel::Dev),
            CountingKeys::default(),
            platform,
            ToUpstream::start(),
        );
        let clock = world.clock.clone();
        let machine = Machine::behind(gateway, world, &place, clock, 0);
        assert_eq!(machine.source, "candidate", "{CANDIDATE_APP} has to name a packaged application");
        Self { machine, beside, files: AtomicU32::new(0), _data: data }
    }
}

/// One chat, for what is waited for while its window draws.
struct Chat {
    host: DesktopHost,
    activator: Arc<ManagedEngineActivator>,
    window: WindowId,
}

impl Chat {
    fn session(&self) -> Option<SessionId> {
        self.host.chat(self.window).and_then(|chat| chat.session)
    }

    fn is_idle(&self) -> bool {
        let snapshot = self.host.session_snapshot();
        let status = self.session().and_then(|session| Some(snapshot.timeline(&session)?.status().clone()));
        status == Some(ExecutionStatus::Idle) && self.host.pending_background_jobs() == 0
    }

    fn engine(&self) -> EngineConnectionHandle {
        self.activator.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone()
    }

    fn waiting(&self) -> Vec<EngineApproval> {
        self.engine().fetch_pending_approvals(&self.session().unwrap()).unwrap()
    }
}

/// Draws until `done`, or says that it did not come `within` that time.
fn comes(rt: &mut Runtime<WindowShell>, within: Duration, done: impl Fn(&Runtime<WindowShell>) -> bool) -> bool {
    let end = Instant::now() + within;
    while !done(rt) {
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
        refresh(rt);
    }
    true
}

/// Whether the model was asked for `turn` because of the message `text`.
fn is_of(turn: &ModelCall, text: &str) -> bool {
    turn.texts("user").last().is_some_and(|said| said.contains(text))
}

/// Whether the model was told what came of the calls of the message `text`, which has it take one step.
fn has_done(gateway: &Gateway, text: &str) -> bool {
    let is_told = |turn: &ModelCall| turn.body["messages"].as_array().unwrap().last().unwrap()["role"] == "tool";
    gateway.turns().iter().any(|turn| is_of(turn, text) && is_told(turn))
}

/// The two files of one step: one in the project and one in a folder nobody opened.
struct Pair([PathBuf; 2]);

impl Pair {
    /// The calls of `tool` that write them, in that order.
    fn calls(&self, tool: &'static str) -> [(&'static str, Value); 2] {
        self.0.each_ref().map(|file| match tool {
            "write" => (tool, json!({ "path": file, "content": "written\n" })),
            _ => {
                (tool, json!({ "command": format!("echo written > '{}'", file.display()), "description": "write it" }))
            }
        })
    }

    /// What became of them, and how often the user was `asked` for each. A call has the place it had in its step.
    fn effect(&self, asked: &[String]) -> Value {
        let of = |at: &str| asked.iter().filter(|call| call.ends_with(at)).count();
        json!({
            "projectWritten": self.0[0].exists(), "projectCards": of("_0"),
            "outsideWritten": self.0[1].exists(), "outsideCards": of("_1"),
        })
    }
}

/// The application with a window on a chat in the project, signed in and with a model.
struct Run<'a> {
    bench: &'a Bench,
    chat: Arc<Chat>,
    rt: Runtime<WindowShell>,
}

impl<'a> Run<'a> {
    fn start(bench: &'a Bench) -> Self {
        let (host, activator) = bench.machine.start();
        let mut rt = opened(host.open_window(Surface::Account).headless(VIEWPORT, Env::new(false, 2.0)));
        sign_in(&bench.machine.world, &mut rt, "account/sign-in", "acct_permissions");
        Self { bench, chat: Arc::new(Chat { host, activator, window: id_of(&rt) }), rt }.in_the_project()
    }

    /// Another window of the same application, on a chat of its own.
    fn beside(&self) -> Self {
        let rt = opened(self.chat.host.open_window(Surface::Models).headless(VIEWPORT, Env::new(false, 2.0)));
        let (host, activator) = (self.chat.host.clone(), Arc::clone(&self.chat.activator));
        Self { bench: self.bench, chat: Arc::new(Chat { host, activator, window: id_of(&rt) }), rt }.in_the_project()
    }

    fn in_the_project(mut self) -> Self {
        go(&mut self.rt, Surface::Models);
        press(&mut self.rt, "models/picker");
        self.wait("the models", |rt| offers(rt, "models/picker-option-platform", FLASH).is_some());
        choose(&mut self.rt, "models/picker-option-platform", FLASH);
        go(&mut self.rt, Surface::Workspace);
        // A second window begins in the folder of the first one.
        if element(&self.rt, "workspace/open-folder").is_some() {
            fill(&mut self.rt, "workspace/folder-input", self.bench.machine.world.directory().as_str());
            press(&mut self.rt, "workspace/open-folder");
        }
        self.wait("the folder", |rt| host_of(rt).chat(id_of(rt)).is_some());
        go(&mut self.rt, Surface::Conversation);
        self
    }

    fn wait(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        if !comes(&mut self.rt, ENGINE_PATIENCE, done) {
            let turns = self.bench.machine.gateway.turns();
            let told = |turn: &ModelCall| (turn.session.clone(), turn.texts("user").pop(), turn.texts("tool"));
            panic!(
                "{what} did not happen. The model was asked: {:#?}",
                turns.iter().rev().take(4).map(told).collect::<Vec<_>>()
            );
        }
    }

    /// Two files that are not there yet.
    fn pair(&self) -> Pair {
        let name = format!("{}.txt", self.bench.files.fetch_add(1, Ordering::SeqCst));
        Pair(
            [Path::new(self.bench.machine.world.directory().as_str()), &self.bench.beside]
                .map(|folder| folder.join(&name)),
        )
    }

    /// Picks `tier` beside the composer. It counts from the next message that is sent.
    fn picks(&mut self, tier: PermissionTier) {
        let choice = match tier {
            PermissionTier::ReadOnly => "conversation/tier-read-only",
            PermissionTier::Ask => "conversation/tier-ask",
            PermissionTier::Auto => "conversation/tier-auto",
            PermissionTier::FullUnsandboxed => "conversation/tier-unsandboxed",
        };
        press(&mut self.rt, TIER_BUTTON);
        press(&mut self.rt, choice);
        assert_eq!(badge(&self.rt, TIER_BADGE), Some(Message::permission_tier(tier).key()));
    }

    /// Types `text` and presses the control `with`.
    fn types(&mut self, text: &str, with: &str) {
        fill(&mut self.rt, COMPOSER, text);
        press(&mut self.rt, with);
    }

    /// Sends `text` while an answer is under way. It waits for the end of that.
    fn queues(&mut self, text: &str) {
        self.wait("the turn that is under way", |rt| node(rt, STOP).is_some());
        self.types(text, "conversation/send-queue");
        self.wait("the message that waits", |rt| !entries(rt, QUEUE).is_empty());
    }

    /// Answers every card of the chat until the calls of the message `last` are done and nothing is under way any more.
    /// A call is allowed once. A folder nobody opened is refused, which ends the turn. The calls that were asked about
    /// come back.
    fn is_asked(&mut self, last: &str) -> Vec<String> {
        let (mut asked, mut is_refused, mut has_stopped) = (Vec::new(), false, false);
        loop {
            let (chat, gateway) = (Arc::clone(&self.chat), Arc::clone(&self.bench.machine.gateway));
            // That a chat is idle is known of the last one it was told of: it may not have heard of this turn yet.
            let is_over = move || chat.is_idle() && (is_refused || has_done(&gateway, last));
            let heard = Arc::clone(&self.bench.machine.gateway);
            let is_heard = || heard.turns().iter().any(|turn| is_of(turn, last));
            let stands = |rt: &Runtime<WindowShell>| !entries(rt, QUEUE).is_empty() && !is_heard();
            let chat = Arc::clone(&self.chat);
            self.wait("a card or the end of the turn", |rt| {
                element(rt, &card("allow-once")).is_some() || is_over() || has_stopped && chat.is_idle() && stands(rt)
            });
            if element(&self.rt, &card("allow-once")).is_none() {
                if !stands(&self.rt) {
                    return asked;
                }
                // The engine stops at a refusal. What waits goes out with the next message of the user.
                self.types("go on", "conversation/send");
                has_stopped = false;
                self.wait("that it goes out", |_| is_heard());
                continue;
            }
            let first = self.chat.waiting().remove(0);
            let is_folder = first.action == "external_directory";
            has_stopped = is_folder;
            is_refused = is_folder && is_heard();
            asked.push(first.source.map(|source| source.call.to_string()).unwrap_or_default());
            press(&mut self.rt, &card(if is_folder { "deny" } else { "allow-once" }));
            let chat = Arc::clone(&self.chat);
            self.wait("the end of the card", |_| chat.waiting().iter().all(|one| one.request != first.request));
            refresh(&mut self.rt);
        }
    }

    /// Has the model write a pair of files with `tool`, in one step of a new message.
    fn writes_with(&mut self, tool: &'static str) -> Value {
        let pair = self.pair();
        let told = tools_of(&[&pair.calls(tool)]);
        self.types(&told, "conversation/send");
        let asked = self.is_asked(&told);
        pair.effect(&asked)
    }

    fn quits(self) {
        let report = self.chat.host.shutdown(Duration::from_secs(20));
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
        assert_eq!(self.bench.machine.engine_processes(), Vec::<String>::new());
    }
}

/// `steps`: a step has begun in one tier when the user sends a message in another one, which waits. A step that has
/// begun is an answer of the model that is not complete, so that its calls come after the message was sent.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_step_keeps_the_tier_it_began_in_and_every_later_one_has_the_tier_sent_last() {
    let bench = Bench::new("steps");
    let mut run = Run::start(&bench);
    let mut other = run.beside();
    other.picks(PermissionTier::Auto);
    for from in TIERS {
        for to in TIERS {
            run.picks(from);
            let [running, queued] = [run.pair(), run.pair()];
            let held = bench.machine.gateway.holds_next();
            let begins = format!("from {} to {}", matrix::name_of(from), matrix::name_of(to));
            run.types(&begins, "conversation/send");
            run.wait("the step", |_| {
                bench
                    .machine
                    .gateway
                    .turns()
                    .iter()
                    .any(|turn| turn.texts("user").iter().any(|said| said.contains(&begins)))
            });
            let engine = run.chat.engine().generation();
            held.say(&format!("working {begins}"));
            run.wait("its first words", |rt| shows(rt, &format!("working {begins}")));
            run.picks(to);
            let told = tools_of(&[&queued.calls("shell")]);
            run.queues(&told);
            held.calls(&running.calls("shell"));
            let (of_the_step, later): (Vec<_>, Vec<_>) =
                run.is_asked(&told).into_iter().partition(|call| call.starts_with("held_"));
            let facts = json!({
                "running": running.effect(&of_the_step),
                "queued": queued.effect(&later),
                "nextCommand": run.writes_with("shell"),
                "nextFile": run.writes_with("write"),
                "otherChat": other.writes_with("shell"),
                "engineStarts": if run.chat.engine().generation() == engine { 1 } else { 2 },
            });
            counted(
                "a_step_keeps_the_tier_it_began_in_and_every_later_one_has_the_tier_sent_last",
                "steps",
                [from, to],
                "每次由模型在同一步里写项目内和项目外各一个文件，看文件在不在、问了几次。",
                &facts,
            );
        }
    }
    run.chat.host.close_window(id_of(&other.rt));
    run.quits();
}

/// `driven`: the subagent of a step without a sandbox goes on as it began, while the user went back to only reading.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_subagent_keeps_the_tier_of_the_step_that_drives_it() {
    let tiers = [PermissionTier::FullUnsandboxed, PermissionTier::ReadOnly];
    let bench = Bench::new("driven");
    let mut run = Run::start(&bench);
    run.picks(tiers[0]);
    let [driven, next, signs] = [run.pair(), run.pair(), run.pair()];
    let [goes_on, began] = signs.0.each_ref().map(|sign| sign.display().to_string());
    let waits = format!("touch '{began}'; until [ -e '{goes_on}' ]; do sleep 0.1; done");
    let waits = [("shell", json!({ "command": waits, "description": "wait" }))];
    let task = tools_of(&[&waits, &driven.calls("shell")]);
    let input = json!({ "agent": "general", "description": "write twice", "prompt": task });
    run.types(&tools_of(&[&[("subagent", input)]]), "conversation/send");
    run.wait("the subagent", |_| signs.0[1].exists());
    let engine = run.chat.engine().generation();
    // It works beside the chat, whose own turn may be over by now.
    let is_idle = Arc::clone(&run.chat);
    run.wait("the end of the turn", |_| is_idle.is_idle());
    run.picks(tiers[1]);
    let told = tools_of(&[&next.calls("shell")]);
    run.types(&told, "conversation/send");
    let asked = run.is_asked(&told);
    assert!(driven.0.iter().all(|file| !file.exists()), "it still waits");
    std::fs::write(&signs.0[0], "").unwrap();
    let task = task.as_str();
    run.wait("the end of the subagent", |_| {
        let turns = bench.machine.gateway.turns();
        turns.iter().any(|turn| is_of(turn, task) && turn.texts("tool").len() == 3)
    });
    let of_it = run.is_asked(&told);
    let facts = json!({
        "driven": driven.effect(&of_it), "next": next.effect(&asked),
        "engineStarts": if run.chat.engine().generation() == engine { 1 } else { 2 },
    });
    let seen = "子代理的第一条命令等在外面时提交只读，再对话的下一条消息写两个文件，随后子代理再写它第二步的两个文件。";
    counted("a_subagent_keeps_the_tier_of_the_step_that_drives_it", "driven", tiers, seen, &facts);
    run.quits();
}
