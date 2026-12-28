//! The packaged application on a computer of its own, with a project outside of the temporary folders, which every fence
//! lets a command write in. The model does what the prompt tells it ([`tools_of`]), so the chats and subagents of a
//! scene need no order among them.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crate::candidate::*;
use crate::entrypoints::*;
use crate::production::CountingKeys;
use crate::support::*;
use codepuppy_contracts::entities::{EnginePurpose, SessionId, WindowId};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::composition::managed_engine::ManagedEngineActivator;
use codepuppy_desktop::runtime::ResourceKind;
use codepuppy_desktop::{DesktopHost, EngineActivatorPort, Surface, WindowShell};
use codepuppy_engine::{EngineApproval, EngineConnectionHandle};
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::Message;
use codepuppy_ui::host::{Env, Key, Mods, Runtime};
use feature_conversation::{COMPOSER, CUT_OFF, HELD, OUT_OF_REACH, READ_AGAIN, RECONCILING, REJECTED, SEND, STOP};
use feature_workspace::{TERMINAL_SCREEN_KEY, WorkspaceTab};
use serde_json::{Value, json};

/// A model that is given `patch` in place of `write` and `edit` (`packages/core/src/tool/model-policy.ts`).
pub const PATCHES: &str = "GPT-6 Luna";
pub const FLASH: &str = "DeepSeek V4 Flash";
pub const TIERS: [PermissionTier; 4] =
    [PermissionTier::ReadOnly, PermissionTier::Ask, PermissionTier::Auto, PermissionTier::FullUnsandboxed];
/// The only folders of this computer where the fence lets every command write.
pub const TEMPORARY: [&str; 4] = ["/tmp", "/private/tmp", "/var/folders", "/private/var/folders"];

/// A computer with the packaged application, a project of the user, and folders beside it nobody opened.
pub struct Bench {
    pub machine: Machine,
    pub beside: PathBuf,
    pub files: AtomicU32,
    time: Cell<Instant>,
    _data: TempRoot,
}

impl Bench {
    pub fn project(&self) -> PathBuf {
        PathBuf::from(self.machine.world.directory().as_str())
    }

    /// How often the model was told the message `text` in the turn it was asked for last with it.
    pub fn told(&self, text: &str) -> usize {
        let turns = self.machine.gateway.turns();
        let with = turns.iter().rfind(|turn| turn.texts("user").iter().any(|said| said.contains(text)));
        with.map_or(0, |turn| turn.texts("user").iter().filter(|said| said.contains(text)).count())
    }

    /// The clock of the computer, which stands still for everything else, goes on by as much time as really passed.
    /// Whoever follows a run of an automation looks at it again after a while.
    pub fn time_passes(&self) {
        let since = self.time.replace(Instant::now()).elapsed();
        self.machine.world.clock.advance_millis(since.as_millis().try_into().unwrap());
    }

    pub fn new(name: &str) -> Self {
        Self::among(name, ToUpstream::start())
    }

    /// The same, using `dialer` for the application's egress proxy so DNS, proxy, and addressing rules run locally.
    pub fn dialing(name: &str, dialer: Arc<dyn codepuppy_platform::proxy::EgressDialer>) -> Self {
        let bench = Self::new(name);
        bench.machine.egress_dialer.set(dialer).ok().unwrap();
        bench
    }

    /// The same, where every connection that is let through ends at `upstream`.
    pub fn among(name: &str, upstream: Arc<ToUpstream>) -> Self {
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
        platform.state().models.push(String::from("gpt-6-luna"));
        let gateway = Gateway::start(&platform);
        let world = World::among(
            TempRoot::borrowed(place.join("data"), BuildChannel::Dev),
            TempRoot::borrowed(project, BuildChannel::Dev),
            CountingKeys::default(),
            platform,
            upstream,
        );
        let clock = world.clock.clone();
        let machine = Machine::behind(gateway, world, &place, clock, 0);
        assert_eq!(machine.source, "candidate", "{CANDIDATE_APP} has to name a packaged application");
        let time = Cell::new(Instant::now());
        Self { machine, beside, time, files: AtomicU32::new(0), _data: data }
    }
}

/// One chat, for what is waited for while its window draws.
pub struct Chat {
    pub host: DesktopHost,
    pub activator: Arc<ManagedEngineActivator>,
    pub window: WindowId,
}

impl Chat {
    pub fn session(&self) -> Option<SessionId> {
        self.host.chat(self.window).and_then(|chat| chat.session)
    }

    pub fn is_idle(&self) -> bool {
        let snapshot = self.host.session_snapshot();
        let status = self.session().and_then(|session| Some(snapshot.timeline(&session)?.status().clone()));
        status == Some(ExecutionStatus::Idle) && self.host.pending_background_jobs() == 0
    }

    pub fn engine(&self) -> EngineConnectionHandle {
        self.activator.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone()
    }

    /// The engine process, while one is up.
    pub fn pid(&self) -> Option<u32> {
        let process = self.activator.process(EnginePurpose::Interactive)?;
        process.connection().map(|_| process.pid())
    }

    /// The engine dies as a program that crashed does.
    pub fn kills(&self) -> u32 {
        let engine = self.pid().expect("an engine is up");
        assert!(Command::new("/bin/kill").args(["-KILL", &engine.to_string()]).status().unwrap().success());
        engine
    }

    pub fn waiting(&self) -> Vec<EngineApproval> {
        self.engine().fetch_pending_approvals(&self.session().unwrap()).unwrap()
    }
}

/// Draws until `done`, or says that it did not come `within` that time.
pub fn comes(rt: &mut Runtime<WindowShell>, within: Duration, done: impl Fn(&Runtime<WindowShell>) -> bool) -> bool {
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
pub fn is_of(turn: &ModelCall, text: &str) -> bool {
    turn.turn_users().iter().any(|said| said.contains(text))
}

/// Whether the model was told what came of the calls of the message `text`, which has it take one step.
pub fn has_done(gateway: &Gateway, text: &str) -> bool {
    let is_told = |turn: &ModelCall| turn.body["messages"].as_array().unwrap().last().unwrap()["role"] == "tool";
    gateway.turns().iter().any(|turn| is_of(turn, text) && is_told(turn))
}

/// How many lines the commands of [`notes`] wrote in `file`.
pub fn lines_of(file: &Path) -> usize {
    std::fs::read_to_string(file).unwrap_or_default().lines().count()
}

/// A command that does `first` and then notes in `file` that it ran.
pub fn notes(first: &str, file: &Path) -> (&'static str, Value) {
    let command = format!("{first} echo ran >> '{}'", file.display());
    ("shell", json!({ "command": command, "description": "note it" }))
}

/// The two files of one step: one in the project and one in a folder nobody opened.
pub struct Pair(pub [PathBuf; 2]);

impl Pair {
    /// The calls of `tool` that write them, in that order.
    pub fn calls(&self, tool: &'static str) -> [(&'static str, Value); 2] {
        self.0.each_ref().map(|file| match tool {
            "write" => (tool, json!({ "path": file, "content": "written\n" })),
            _ => {
                (tool, json!({ "command": format!("echo written > '{}'", file.display()), "description": "write it" }))
            }
        })
    }

    /// Shell calls that append one line to each file, so a duplicate run leaves two lines.
    pub fn appends(&self) -> [(&'static str, Value); 2] {
        self.0.each_ref().map(|file| notes("", file))
    }

    /// What became of them, and how often the user was `asked` for each. A call has the place it had in its step.
    pub fn effect(&self, asked: &[String]) -> Value {
        let of = |at: &str| asked.iter().filter(|call| call.ends_with(at)).count();
        json!({
            "projectWritten": self.0[0].exists(), "projectCards": of("_0"),
            "outsideWritten": self.0[1].exists(), "outsideCards": of("_1"),
        })
    }
}

/// The application with a window on a chat in the project, signed in and with a model.
pub struct Run<'a> {
    pub bench: &'a Bench,
    pub chat: Rc<Chat>,
    pub rt: Runtime<WindowShell>,
}

impl<'a> Run<'a> {
    pub fn start(bench: &'a Bench) -> Self {
        let (host, activator) = bench.machine.start();
        let mut rt = opened(host.open_window(Surface::Account).headless(VIEWPORT, Env::new(false, 2.0)));
        sign_in(&bench.machine.world, &mut rt, "account/sign-in", "acct_permissions");
        Self { bench, chat: Rc::new(Chat { host, activator, window: id_of(&rt) }), rt }.in_the_project()
    }

    /// Another window of the same application, on a chat of its own.
    pub fn beside(&self) -> Self {
        let rt = opened(self.chat.host.open_window(Surface::Models).headless(VIEWPORT, Env::new(false, 2.0)));
        let (host, activator) = (self.chat.host.clone(), Arc::clone(&self.chat.activator));
        Self { bench: self.bench, chat: Rc::new(Chat { host, activator, window: id_of(&rt) }), rt }.in_the_project()
    }

    /// The application starts once more on the computer, which it left before: the user is still signed in.
    pub fn again(bench: &'a Bench) -> Self {
        let (host, activator) = bench.machine.start();
        let rt = opened(host.open_window(Surface::Conversation).headless(VIEWPORT, Env::new(false, 2.0)));
        Self { bench, chat: Rc::new(Chat { host, activator, window: id_of(&rt) }), rt }
    }

    fn in_the_project(mut self) -> Self {
        self.enters();
        self
    }

    /// Picks the model `name` of the platform and goes back to the chat.
    pub fn asks(&mut self, name: &str) {
        go(&mut self.rt, Surface::Models);
        press(&mut self.rt, "models/picker");
        self.wait("the models", |rt| offers(rt, "models/picker-option-platform", name).is_some());
        choose(&mut self.rt, "models/picker-option-platform", name);
        go(&mut self.rt, Surface::Conversation);
    }

    /// Picks a model, opens the project and goes to a new chat.
    pub fn enters(&mut self) {
        self.asks(FLASH);
        go(&mut self.rt, Surface::Workspace);
        // A second window begins in the folder of the first one.
        if element(&self.rt, "workspace/open-folder").is_some() {
            fill(&mut self.rt, "workspace/folder-input", self.bench.machine.world.directory().as_str());
            press(&mut self.rt, "workspace/open-folder");
        }
        self.wait("the folder", |rt| host_of(rt).chat(id_of(rt)).is_some());
        go_to_chat_alone(&mut self.rt);
    }

    pub fn wait(&mut self, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
        if !comes(&mut self.rt, ENGINE_PATIENCE, done) {
            let turns = self.bench.machine.gateway.turns();
            let told = |turn: &ModelCall| (turn.session.clone(), turn.texts("user").pop(), turn.texts("tool"));
            let (asked, turns) = (self.chat.host.pending_approvals(), turns.iter().rev().take(4).map(told));
            panic!(
                "{what} did not happen. The user is asked: {asked:#?}. The model was asked: {:#?}. {}",
                turns.collect::<Vec<_>>(),
                self.stands()
            );
        }
    }

    /// What the page shows of the message in the composer, and what the host knows of the engine and of the messages
    /// that are not with one yet.
    fn stands(&self) -> String {
        let rt = &self.rt;
        let shown = [WINDOW_ERROR_KEY, HELD, RECONCILING, REJECTED, SEND, STOP, CUT_OFF, OUT_OF_REACH, READ_AGAIN]
            .map(|key| (key, node(rt, key)));
        let shown = shown.into_iter().filter(|(_, node)| node.is_some()).collect::<Vec<_>>();
        let input = node(rt, COMPOSER).is_some().then(|| value(rt, COMPOSER));
        let known = self.chat.host.session_snapshot();
        format!(
            "The page shows {shown:#?}, in the input {input:?}, waiting {:?}. The host has the engines {:?} with {:?} of \
             them, and {:#?} on their way. The engine: {}. Its process: {:?}. Of the ones before: {:?}",
            waiting(rt),
            self.chat.host.resource_states(ResourceKind::Engine),
            known.engines,
            known.outgoing,
            self.chat.host.engine_facts(),
            self.chat.pid(),
            self.chat.activator.left_over(),
        )
    }

    /// Opens the chat that is first in the list, once it is there.
    pub fn opens_the_last_chat(&mut self) {
        self.wait("the chats", |rt| !chats(rt).is_empty());
        let (_, last) = chats(&self.rt).remove(0);
        press(&mut self.rt, &last);
        let chat = Rc::clone(&self.chat);
        self.wait("the chat", |_| chat.session().is_some());
    }

    /// The window goes to the chat of `other`.
    pub fn joins(&mut self, other: &Run) {
        self.opens_the_last_chat();
        let (chat, session) = (Rc::clone(&self.chat), other.chat.session());
        self.wait("the chat of the other window", |_| chat.session() == session);
    }

    /// Waits for an engine that is not `gone`, which nobody asks for by a message.
    pub fn is_back(&mut self, gone: u32) {
        let (chat, bench) = (Rc::clone(&self.chat), self.bench);
        self.wait("the next engine", |_| {
            // It comes after a pause, and that is over only when the clock of the computer goes on.
            bench.time_passes();
            chat.pid().is_some_and(|pid| pid != gone)
        });
    }

    /// Opens `folder` in place of the one that is open, and goes to a chat in it.
    pub fn opens(&mut self, folder: &Path) {
        go(&mut self.rt, Surface::Workspace);
        crate::rail::of_folder(&mut self.rt, Message::WorkspaceSwitchFolder);
        empty(&mut self.rt, "workspace/folder-input");
        fill(&mut self.rt, "workspace/folder-input", folder.to_str().unwrap());
        press(&mut self.rt, "workspace/open-folder");
        let (host, window) = (self.chat.host.clone(), self.chat.window);
        self.wait("the folder", |_| host.chat(window).is_some_and(|chat| Path::new(chat.directory.as_str()) == folder));
        go_to_chat_alone(&mut self.rt);
    }

    /// The first message of a chat, which the model answers without a tool.
    pub fn greets(&mut self) {
        let said = format!("good morning {}", self.bench.machine.gateway.turns().len());
        self.bench.machine.gateway.says_next(&said);
        self.types("hello", "conversation/send");
        let chat = Rc::clone(&self.chat);
        self.wait("the greeting", |rt| shows(rt, &said) && chat.is_idle());
    }

    /// Has the model do `steps` and waits until it said that it is done.
    pub fn does(&mut self, steps: &[&[(&str, Value)]]) -> Vec<String> {
        let told = tools_of(steps);
        self.types(&told, "conversation/send");
        self.is_asked(&told)
    }

    /// Two files that are not there yet.
    pub fn pair(&self) -> Pair {
        let name = format!("{}.txt", self.bench.files.fetch_add(1, Ordering::SeqCst));
        Pair(
            [Path::new(self.bench.machine.world.directory().as_str()), &self.bench.beside]
                .map(|folder| folder.join(&name)),
        )
    }

    /// Picks `tier` beside the composer. It counts from the next message that is sent.
    pub fn picks(&mut self, tier: PermissionTier) {
        choose_tier(&mut self.rt, tier);
    }

    /// Types `text` and presses the control `with`.
    pub fn types(&mut self, text: &str, with: &str) {
        fill(&mut self.rt, COMPOSER, text);
        press(&mut self.rt, with);
    }

    /// Sends `text` while an answer is under way. It waits for the end of that.
    pub fn queues(&mut self, text: &str) {
        self.wait("the turn that is under way", |rt| node(rt, STOP).is_some());
        fill(&mut self.rt, COMPOSER, text);
        key(&mut self.rt, Key::Enter, Mods::NONE);
        self.wait("the message that waits", |rt| !waiting(rt).is_empty());
    }

    /// Answers every card of the chat until the calls of the message `last` are done and nothing is under way any more.
    /// A call is allowed once. A folder nobody opened is refused, which ends the turn. The calls that were asked about
    /// come back.
    pub fn is_asked(&mut self, last: &str) -> Vec<String> {
        let (mut asked, mut is_refused, mut has_stopped) = (Vec::new(), false, false);
        loop {
            let (chat, gateway) = (Rc::clone(&self.chat), Arc::clone(&self.bench.machine.gateway));
            // That a chat is idle is known of the last one it was told of: it may not have heard of this turn yet.
            let is_over = move || chat.is_idle() && (is_refused || has_done(&gateway, last));
            let heard = Arc::clone(&self.bench.machine.gateway);
            let is_heard = || heard.turns().iter().any(|turn| is_of(turn, last));
            let stands = |rt: &Runtime<WindowShell>| !waiting(rt).is_empty() && !is_heard();
            let chat = Rc::clone(&self.chat);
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
            let chat = Rc::clone(&self.chat);
            self.wait("the end of the card", |_| chat.waiting().iter().all(|one| one.request != first.request));
            refresh(&mut self.rt);
        }
    }

    /// Has the model write a pair of files with `tool`, in one step of a new message.
    pub fn writes_with(&mut self, tool: &'static str) -> Value {
        let pair = self.pair();
        let told = tools_of(&[&pair.calls(tool)]);
        self.types(&told, "conversation/send");
        let asked = self.is_asked(&told);
        pair.effect(&asked)
    }

    pub fn quits(self) {
        let report = self.chat.host.shutdown(Duration::from_secs(20));
        assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
        assert_eq!(self.bench.machine.engine_processes(), Vec::<String>::new());
    }
}

/// A window of its own with a terminal in the project of `run`.
pub fn a_terminal(run: &Run) -> Runtime<WindowShell> {
    let mut rt = opened(run.chat.host.open_window(Surface::Workspace).headless(VIEWPORT, Env::new(false, 2.0)));
    crate::rail::turn_to(&mut rt, WorkspaceTab::Terminal);
    press(&mut rt, "workspace/terminal-new");
    let is_there = |rt: &Runtime<WindowShell>| focused(rt).as_deref() == Some(TERMINAL_SCREEN_KEY);
    until(&mut rt, "the terminal", |rt| is_there(rt) && !screen(rt).is_empty());
    assert!(ends_well(&mut rt, "ready", "true"));
    rt
}

/// Has the terminal of the window do `line`, and says whether that ended well. `what` is a word of its own for it.
pub fn ends_well(rt: &mut Runtime<WindowShell>, what: &str, line: &str) -> bool {
    type_text(rt, &format!("({line}) >/dev/null 2>&1; echo {what}=$?."));
    key(rt, Key::Enter, Mods::NONE);
    let answer = |rt: &Runtime<WindowShell>| {
        let output = screen(rt);
        let mut said = output.lines().filter_map(|line| line.trim().strip_prefix(what)?.strip_prefix('='));
        said.find(|said| !said.contains('$')).map(|said| said.trim_end_matches('.') == "0")
    };
    until_within(rt, ENGINE_PATIENCE, what, |rt| answer(rt).is_some());
    answer(rt).unwrap()
}
