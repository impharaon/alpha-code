//! AC-06, ADR-059#runtime: a data root has one process that writes it, starts engines on it and runs its
//! schedule. Every other one is a process of its own here, and some of them the real program: one that
//! runs, stands still, goes on, ends or dies, and those that are started meanwhile.
//!
//! A process of these tests that is not the real program is this test binary once more. It makes the
//! application as `launch` does, without a screen, a network or a key store, and says what it is: which
//! windows it has, how many slots of its schedule it took and which engine it runs.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/home.rs"]
mod home;
#[path = "../support/processes.rs"]
mod processes;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use codepuppy_account::CredentialSlot;
use codepuppy_automation::{AutomationTask, CatchUpPolicy, ScheduleSpec, TurnOutcome};
use codepuppy_contracts::entities::{
    AccountEpoch, AutomationId, EngineGeneration, EnginePurpose, IdError, MessageId, PartId, PreviewResourceRef,
    RequestId, SessionId, WindowId, WorkspaceId,
};
use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots};
use codepuppy_contracts::ports::{ClockPort, IdMintPort};
use codepuppy_contracts::primitives::{LeaseId, Sha256Digest};
use codepuppy_contracts::system::SystemFailure;
use codepuppy_desktop::bootstrap::FirstWindow;
use codepuppy_desktop::composition::engine::{EngineActivatorPort, EngineStart};
use codepuppy_desktop::composition::managed_engine::{ManagedEngineActivator, ManagedEngineConfig};
use codepuppy_desktop::runtime::resource_registry::CancelFlag;
use codepuppy_desktop::{
    CompositionProfile, DesktopHost, HostConfig, HostEnvironment, HostError, HostSeams, LaunchMode, LaunchOptions,
    ScheduledWakes, Surface, WaitingWindow, WindowShell, claim_data_root, compose_for_profile, launch_config,
    production_host, run_at, wake,
};
use codepuppy_platform::crypto::sha256;
use codepuppy_platform::system::scheduled_wake::{
    LaunchdWakes, RegisteredWake, ScheduledWakePort, WAKE_LINK, WakeJob, WakeName, WakeState,
};
use codepuppy_platform::{
    ELECTRON_DATA_DIRS, HandedLaunch, InstanceClaim, RunningInstance, SystemClock, claim_instance, claim_root,
    directory_identity,
};
use codepuppy_ui::host::{App, Env};
use codepuppy_workspace::{ClearLevel, ClearPhase, ClearSubsystem, DataClearCoordinator};
use feature_settings::SettingsSectionTab;
use processes::{ENDS_WITHIN, NO_SCREEN, Started, open_application};
use production::*;
use serde_json::{Value, json};
use support::*;

/// The real program.
const PROGRAM: &str = env!("CARGO_BIN_EXE_codepuppy-desktop");

/// Longer than a launch waits for an answer before it says that there is none (`HANDED_OVER_WITHIN`).
const SAYS_SO_WITHIN: Duration = Duration::from_secs(25);

/// How long whatever a test waits for may take on a busy computer.
const PATIENCE: Duration = Duration::from_secs(40);

/// What a process ends with that found the data root taken.
const IN_USE: i32 = 75;

const MEMORY: &str = "codepuppy://settings?section=memory";

// ── a process that is the application ───────────────────────────────────────────────────────

/// Tells this test binary, by a data root, to be the application on it.
const PLAYS_ON: &str = "CODEPUPPY_OWNERSHIP_PLAYS_ON";
const FOLDER: &str = "CODEPUPPY_OWNERSHIP_FOLDER";
const LINK: &str = "CODEPUPPY_OWNERSHIP_LINK";
/// It has an hourly task.
const TASK: &str = "CODEPUPPY_OWNERSHIP_TASK";
/// It runs an engine.
const ENGINE: &str = "CODEPUPPY_OWNERSHIP_ENGINE";
/// While this file is there it stands still where it opens a window, and says so beside it.
const GATE: &str = "CODEPUPPY_OWNERSHIP_GATE";

/// It has the system start it when that task is due: `label|folder`, the jobs of [`JobsHere`].
const JOBS: &str = "CODEPUPPY_OWNERSHIP_JOBS";

/// Tells it to clear its data, as a press on the settings page does. Any other line is an hour that passes.
const CLEAR: &str = "clear";

/// Before each line it says.
const SAYS: &str = "says ";

/// This process as the application, when it was started to be one. Every test that starts some calls it.
fn plays() -> bool {
    let Ok(data_root) = std::env::var(PLAYS_ON) else { return false };
    let told = |name| std::env::var(name).ok();
    let options = LaunchOptions {
        mode: LaunchMode::Window,
        data_root: Some(PathBuf::from(&data_root)),
        workspace: told(FOLDER).map(PathBuf::from),
        deep_links: told(LINK).into_iter().collect(),
    };
    Played::new(options).run();
    true
}

/// Names what it is asked to, once nobody shuts the gate.
struct Gated {
    names: Arc<dyn IdMintPort>,
    gate: PathBuf,
}

impl IdMintPort for Gated {
    fn mint_window_id(&self) -> WindowId {
        if self.gate.exists() {
            std::fs::write(self.gate.with_extension("reached"), "").unwrap();
        }
        while self.gate.exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.names.mint_window_id()
    }
    fn mint_session_id(&self) -> Result<SessionId, IdError> {
        self.names.mint_session_id()
    }
    fn mint_message_id(&self) -> Result<MessageId, IdError> {
        self.names.mint_message_id()
    }
    fn mint_part_id(&self) -> Result<PartId, IdError> {
        self.names.mint_part_id()
    }
    fn mint_request_id(&self) -> Result<RequestId, IdError> {
        self.names.mint_request_id()
    }
    fn mint_lease_id(&self) -> LeaseId {
        self.names.mint_lease_id()
    }
}

/// The application of a test and what is around it.
struct Played {
    root: TempRoot,
    options: LaunchOptions,
    outside: Outside,
    /// How many hosts this process composed.
    hosts: Rc<Cell<usize>>,
    host: Rc<RefCell<Option<DesktopHost>>>,
    engine: RefCell<Option<(Arc<ManagedEngineActivator>, DesktopHost)>>,
    /// What the test tells it.
    asked: Receiver<String>,
    /// It was told to clear its data.
    clears: Cell<bool>,
    said: RefCell<Value>,
}

impl Played {
    fn new(options: LaunchOptions) -> Self {
        let (tells, asked) = channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lines().map_while(Result::ok) {
                tells.send(line).ok();
            }
        });
        let outside = Outside::new(CountingEngine::managed());
        outside.give_own_model();
        Self {
            root: TempRoot::borrowed(options.data_root.clone().unwrap(), BuildChannel::Dev),
            options,
            outside,
            hosts: Rc::default(),
            host: Rc::default(),
            engine: RefCell::default(),
            asked,
            clears: Cell::default(),
            said: RefCell::default(),
        }
    }

    fn say(&self, what: Value) {
        if *self.said.borrow() != what {
            println!("{SAYS}{what}");
            *self.said.borrow_mut() = what;
        }
    }

    /// Does what the test asked since: lets hours pass, takes the links it had the system open and clears its
    /// data. `false` once it asked this process to quit.
    fn obeys(&self, mut opened: impl FnMut(&str)) -> bool {
        loop {
            match self.asked.try_recv() {
                Ok(asked) if asked == CLEAR => {
                    self.clears.set(true);
                    let host = self.host.borrow();
                    let host = host.as_ref().unwrap();
                    host.clear_as_asked(host.open_windows()[0].window(), ClearLevel::Data).unwrap();
                }
                Ok(link) if link.starts_with("codepuppy:") => opened(&link),
                Ok(_) => self.outside.clock.advance_millis(3_600_000),
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
    }

    /// What the options ask for.
    fn launch(&self) -> HandedLaunch {
        let workspace = self.options.workspace.as_deref().map(|folder| folder.to_str().unwrap().to_owned());
        HandedLaunch { workspace, deep_links: self.options.deep_links.clone() }
    }

    /// Makes the application out of `instance`, as `launch` does.
    fn opens(&self) -> impl FnOnce(RunningInstance, HandedLaunch, Vec<String>) -> App<WindowShell> + 'static {
        let layout = self.root.layout();
        let mut ids = HostEnvironment::system(|_| None).ids;
        if let Some(gate) = std::env::var_os(GATE) {
            ids = Arc::new(Gated { names: ids, gate: gate.into() });
        }
        let seams = HostSeams { ids, ..self.outside.seams() };
        let (hosts, host) = (Rc::clone(&self.hosts), Rc::clone(&self.host));
        let signed_out = self.outside.config();
        move |instance, launch, later| {
            let roots = EngineStorageRoots::IsolatedUnderDataRoot;
            let composed = compose_for_profile(CompositionProfile::Production, &layout, &roots, seams, instance);
            let workspace = launch_config(launch.workspace.as_deref().map(Path::new)).unwrap().workspace;
            let opened = composed.unwrap().desktop_host(HostConfig { workspace, ..signed_out });
            if let Ok(jobs) = std::env::var(JOBS) {
                opened.wake_by(JobsHere::named(&jobs).wakes(layout.root.as_path()));
            }
            hosts.set(hosts.get() + 1);
            for link in launch.deep_links.iter().chain(&later) {
                opened.ingest_deep_link(link).unwrap();
            }
            let app = opened.open_window(Surface::Models).app("Code Puppy (test)");
            *host.borrow_mut() = Some(opened);
            app
        }
    }

    fn run(&self) {
        let opens = self.opens();
        let (host, window) = match claim_data_root(&self.options).unwrap() {
            InstanceClaim::First(instance) => {
                if std::env::var_os(ENGINE).is_some() {
                    self.start_engine(&instance);
                }
                let app = opens(instance, self.launch(), Vec::new());
                (self.host.borrow().clone().unwrap(), app.headless_runtime(VIEWPORT, Env::new(false, 2.0)))
            }
            InstanceClaim::HandedOver => return self.say(json!({ "ended": "handed over" })),
            InstanceClaim::Unanswered(pending) => {
                let opens = Box::new(|instance, launch, later| Ok(FirstWindow::Ok(opens(instance, launch, later))));
                let waiting = WaitingWindow::new(self.root.path.clone(), self.launch(), pending, opens);
                let waiting = waiting.app("Code Puppy (test)");
                let arrives = waiting.on_open_url.unwrap();
                let mut waiting = waiting.headless_runtime(VIEWPORT, Env::new(false, 2.0));
                let mut links = 0;
                let host = loop {
                    let goes_on = self.obeys(|link| {
                        waiting.update(|window, tx| arrives(window, link, tx));
                        links += 1;
                    });
                    if !goes_on {
                        return;
                    }
                    self.say(json!({ "waits": true, "hosts": self.hosts.get(), "links": links }));
                    waiting.frame(0.1);
                    if let Some(host) = self.host.borrow().clone() {
                        break host;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                };
                let window = host.open_windows().remove(0).headless(VIEWPORT, Env::new(false, 2.0));
                (host, window)
            }
        };
        if std::env::var_os(TASK).is_some() {
            let (schedule, catch_up) = (self.hourly_but_not_now(), CatchUpPolicy::RunOnceOnWake);
            let is_known = std::env::var_os(JOBS).is_some();
            let task = if is_known { AutomationTask { schedule, catch_up, ..self.hourly() } } else { self.hourly() };
            host.upsert_automation(task).unwrap();
        }
        let mut claims = 0;
        let mut windows = vec![(host.open_windows()[0].window(), window)];
        while self.obeys(|link| assert!(host.ingest_deep_link(link).is_ok())) {
            for shell in host.open_windows() {
                let id = shell.window();
                if windows.iter().all(|(drawn, _)| *drawn != id) {
                    windows.push((id, shell.headless(VIEWPORT, Env::new(false, 2.0))));
                }
            }
            windows.iter_mut().for_each(|(_, window)| {
                window.frame(0.1);
            });
            host.schedule_l2_restore();
            // This writes at once, which the application never does by itself: a clear could not keep it away.
            if !self.clears.get() {
                claims += host.tick_automations().unwrap();
            }
            host.run_due_work();
            self.say(self.state(&host, claims));
            std::thread::sleep(Duration::from_millis(5));
        }
        let left = host.shutdown(Duration::from_secs(10)).owned_children_remaining;
        self.say(json!({ "ended": "quit", "left": left }));
    }

    fn state(&self, host: &DesktopHost, claims: usize) -> Value {
        let windows = host.open_windows();
        let windows = windows.iter().map(|shell| {
            let folder = host.chat(shell.window()).map(|chat| chat.directory.as_str().to_owned());
            json!({ "folder": folder, "memory": host.settings_section(shell.window()) == Some(SettingsSectionTab::Memory) })
        });
        let engine = self.engine.borrow().as_ref().and_then(|(engine, _)| engine.process(EnginePurpose::Interactive));
        json!({
            "hosts": self.hosts.get(),
            "windows": windows.collect::<Vec<Value>>(),
            "claims": claims,
            "runs": host.automation_snapshot().map(|snapshot| snapshot.runs.len()),
            "executed": self.outside.engine.inbox.execution_count(),
            "engine": engine.map(|engine| engine.pid()),
            "clear": format!("{:?}", host.clear_phase()),
        })
    }

    fn start_engine(&self, instance: &RunningInstance) {
        use codepuppy_desktop::composition::account_link::AccountLink;
        use codepuppy_desktop::composition::engine::EngineLossWatcher;
        use codepuppy_desktop::runtime::RuntimeDiagnostics;

        struct NoopWatcher;
        impl EngineLossWatcher for NoopWatcher {
            fn engine_lost(&self, _: EngineGeneration) {}
        }

        let layout = codepuppy_storage::resolve_data_layout(&self.root.layout()).unwrap();
        let home = Some(self.outside.folder.path.join("home"));
        let config = ManagedEngineConfig { home, ..ManagedEngineConfig::bundled(&layout) };
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let engine = ManagedEngineActivator::new(&self.root.layout(), &roots, config, instance.ownership()).unwrap();
        let aux_root = TempRoot::new("ownership-aux-ports", BuildChannel::Dev);
        let aux_outside = Outside::new(CountingEngine::managed());
        let aux_composed = compose_for_profile(
            CompositionProfile::Production,
            &aux_root.layout(),
            &roots,
            aux_outside.seams(),
            aux_root.claim(),
        )
        .unwrap();
        let egress = aux_composed.environment.egress.clone().unwrap();
        let aux_host = aux_composed.desktop_host(aux_outside.config());
        engine.watch_losses(Arc::new(NoopWatcher));
        engine.report_to(Arc::new(RuntimeDiagnostics::default()));
        engine.answer_with(aux_host.sidecar_answers());
        engine.leave_through(egress);
        engine.call_models_as(Arc::new(AccountLink::default()));
        let start = EngineStart {
            purpose: EnginePurpose::Interactive,
            account_epoch: AccountEpoch::new(1),
            generation: EngineGeneration::new(1),
            cancel: CancelFlag::default(),
        };
        engine.activate_engine(&start).unwrap();
        *self.engine.borrow_mut() = Some((Arc::new(engine), aux_host));
    }

    fn hourly(&self) -> AutomationTask {
        AutomationTask {
            id: AutomationId::new("brief").unwrap(),
            name: String::from("brief"),
            prompt: String::from("写一份晨报"),
            enabled: true,
            schedule: ScheduleSpec::Interval { every_minutes: 60 },
            catch_up: CatchUpPolicy::SkipMissed,
            anchor: self.outside.clock.now_utc(),
            next_due: None,
        }
    }

    /// Once an hour, at the minute that is the farthest ahead of the system, which starts nothing by itself while a
    /// test runs, and of the clock of the test: whoever is started for one time has ended before the next.
    fn hourly_but_not_now(&self) -> ScheduleSpec {
        let clocks: [&dyn ClockPort; 2] = [&SystemClock::new(), &*self.outside.clock];
        let minutes = clocks.map(|clock| clock.now_utc().epoch_millis() / 60_000);
        let ahead = |minute: &i64| minutes.iter().map(|now| (minute - now).rem_euclid(60)).min();
        let minute = (0..60).max_by_key(ahead).unwrap();
        ScheduleSpec::cron(&format!("{minute} * * * *")).unwrap()
    }
}

// ── the same, seen by the test ──────────────────────────────────────────────────────────────

/// Such a process and what it said last.
struct Player {
    process: Started,
    says: Receiver<Value>,
    last: Value,
}

impl Player {
    /// Starts one on `root` for the test called `test`.
    fn start(test: &str, root: &TempRoot, told: &[(&str, &str)]) -> Self {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args([test, "--exact", "--nocapture"]).env(PLAYS_ON, &root.path).envs(told.iter().copied());
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut process = Started(command.spawn().unwrap());
        let (tells, says) = channel();
        let output = BufReader::new(process.0.stdout.take().unwrap());
        // Read to the end of the test: a process nobody listens to fails to say how it went.
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if let Some((_, said)) = line.split_once(SAYS) {
                    tells.send(serde_json::from_str(said).unwrap()).ok();
                }
            }
        });
        Self { process, says, last: Value::Null }
    }

    /// What it says, once that is `what`.
    fn until(&mut self, what: &str, is: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + PATIENCE;
        while !is(&self.last) {
            if let Ok(said) = self.says.try_recv() {
                self.last = said;
                continue;
            }
            assert!(Instant::now() < deadline, "{what} did not happen: {}", self.last);
            std::thread::sleep(Duration::from_millis(5));
        }
        self.last.clone()
    }

    /// The last thing it said, after a while in which it could have said more.
    fn settled(&mut self) -> Value {
        std::thread::sleep(Duration::from_millis(500));
        while let Ok(said) = self.says.try_recv() {
            self.last = said;
        }
        self.last.clone()
    }

    fn signal(&self, name: &str) {
        signal(self.process.0.id().into(), name);
    }

    fn an_hour_passes(&mut self) {
        writeln!(self.process.0.stdin.as_mut().unwrap(), "an hour").unwrap();
    }

    fn clears(&mut self) {
        writeln!(self.process.0.stdin.as_mut().unwrap(), "{CLEAR}").unwrap();
    }

    /// The system opens `link` in it.
    fn opens(&mut self, link: &str) {
        writeln!(self.process.0.stdin.as_mut().unwrap(), "{link}").unwrap();
    }

    /// Dies as it is, without a word.
    fn dies(&mut self) {
        self.process.0.kill().unwrap();
        self.process.0.wait().unwrap();
    }

    /// The user gives up in the window that says so.
    fn gives_up(&mut self) {
        drop(self.process.0.stdin.take());
        assert!(self.process.ended(ENDS_WITHIN, || {}).unwrap().success());
    }

    fn quits(&mut self) {
        drop(self.process.0.stdin.take());
        self.until("its end", |said| *said == json!({ "ended": "quit", "left": 0 }));
        assert!(self.process.ended(ENDS_WITHIN, || {}).unwrap().success());
    }
}

/// An empty folder that may be opened, as the application names it.
fn folder(name: &str) -> (TempRoot, String) {
    let folder = TempRoot::new(name, BuildChannel::Dev);
    std::fs::create_dir_all(&folder.path).unwrap();
    let named = std::fs::canonicalize(&folder.path).unwrap().to_str().unwrap().to_owned();
    (folder, named)
}

/// Every file of a data root and the digest of what is in it.
fn written(root: &Path) -> Vec<(PathBuf, Sha256Digest)> {
    let mut found = Vec::new();
    let mut left = vec![root.to_path_buf()];
    while let Some(folder) = left.pop() {
        for entry in std::fs::read_dir(folder).unwrap().map(Result::unwrap) {
            let path = entry.path();
            match entry.file_type().unwrap() {
                kind if kind.is_dir() => left.push(path),
                kind if kind.is_file() => {
                    found.push((path.clone(), Sha256Digest::hash_bytes(&std::fs::read(path).unwrap())))
                }
                _ => {}
            }
        }
    }
    found.sort();
    found
}

/// The windows of a process that said `state`, by their folders.
fn opened_on(state: &Value, folder: &str) -> usize {
    state["windows"].as_array().map_or(0, |windows| windows.iter().filter(|window| window["folder"] == folder).count())
}

fn shows_memory(state: &Value) -> bool {
    state["windows"].as_array().is_some_and(|windows| windows.iter().any(|window| window["memory"] == true))
}

/// The real program without a window, on `root`.
fn without_a_window(root: &Path, mode: &str) -> Output {
    let home = TempRoot::new("ownership-home", BuildChannel::Dev);
    std::fs::create_dir_all(&home.path).unwrap();
    let mut command = Command::new(PROGRAM);
    home::live_in(&mut command, &home.path).arg(mode).arg("--data-root").arg(root).output().unwrap()
}

/// Puts an engine into `root` that answers the engine's protocol. Each one notes, when it starts, which of
/// those before it still run. Beside a file `hang` it does nothing more soon after its start, and says so.
fn install_engine(root: &TempRoot) -> PathBuf {
    let engine = root.path.join("runtimes/engine");
    let source =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs");
    let notes = r#"
import { appendFileSync, existsSync, readFileSync } from "node:fs"
const starts = `${import.meta.dirname}/starts`
const before = existsSync(starts) ? readFileSync(starts, "utf8").trim().split("\n").map((line) => JSON.parse(line).pid) : []
const runs = (pid) => { try { return process.kill(pid, 0) } catch { return false } }
appendFileSync(starts, `${JSON.stringify({ pid: process.pid, beside: before.filter(runs) })}\n`)
if (existsSync(`${import.meta.dirname}/hang`)) setTimeout(() => {
  appendFileSync(`${import.meta.dirname}/hangs`, "")
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0)
}, 500)
"#;
    let write = |named: &str, bytes: &[u8]| {
        std::fs::create_dir_all(engine.join(named).parent().unwrap()).unwrap();
        std::fs::write(engine.join(named), bytes).unwrap();
    };
    write("sidecar.js", [std::fs::read(source).unwrap().as_slice(), notes.as_bytes()].concat().as_slice());
    write("package.json", br#"{ "type": "module" }"#);
    for named in ["codepuppy-fence/codepuppy_fence.node", "codepuppy-ext/server.js", "office-mcp/tools.json"] {
        write(named, b"{}");
    }
    let node = Command::new("node").args(["-p", "process.execPath"]).output().expect("an engine runs on node");
    std::fs::create_dir_all(engine.join("node/bin")).unwrap();
    let node = String::from_utf8(node.stdout).unwrap();
    std::os::unix::fs::symlink(node.trim(), engine.join("node/bin/node")).unwrap();
    engine.join("starts")
}

/// The engines that were started, each with those that ran beside it.
fn starts(noted: &Path) -> Vec<(u64, Vec<Value>)> {
    let noted = std::fs::read_to_string(noted).unwrap_or_default();
    let start = |line: &str| {
        let start: Value = serde_json::from_str(line).unwrap();
        (start["pid"].as_u64().unwrap(), start["beside"].as_array().unwrap().clone())
    };
    noted.lines().map(start).collect()
}

fn signal(pid: u64, name: &str) {
    assert!(Command::new("/bin/kill").args([name, &pid.to_string()]).status().unwrap().success());
}

fn runs(pid: u64) -> bool {
    Command::new("/bin/kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().unwrap().success()
}

/// The engine a test left running on purpose. It ends with the test, whatever that came to.
struct Leftover(u64);

impl Drop for Leftover {
    fn drop(&mut self) {
        if runs(self.0) {
            signal(self.0, "-KILL");
        }
    }
}

/// Lets a process of `test` start one of the `engines` on `root` and die. That engine does not find out that
/// nobody runs it any more.
fn leave_an_engine(test: &str, root: &TempRoot, engines: &Path) -> Leftover {
    std::fs::write(engines.with_file_name("hang"), "").unwrap();
    let mut owner = Player::start(test, root, &[(ENGINE, "real")]);
    let left = Leftover(owner.until("its engine", |said| said["engine"].is_u64())["engine"].as_u64().unwrap());
    let deadline = Instant::now() + PATIENCE;
    while !engines.with_file_name("hangs").exists() {
        assert!(Instant::now() < deadline, "the engine does not hang");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::fs::remove_file(engines.with_file_name("hang")).unwrap();
    owner.dies();
    assert!(runs(left.0), "the engine ended by itself and this test shows nothing");
    left
}

// ── the tests ───────────────────────────────────────────────────────────────────────────────

/// The process that has the data root stands still for longer than a launch waits, and goes on later. No
/// second host is composed meanwhile, the slot that falls due is taken once, and every launch acts once.
#[test]
fn launches_beside_a_process_that_stands_still_reach_it_once_it_goes_on() {
    if plays() {
        return;
    }
    let test = "launches_beside_a_process_that_stands_still_reach_it_once_it_goes_on";
    let root = TempRoot::new("ownership-still", BuildChannel::Dev);
    let ((_one, first), (_other, second)) = (folder("ownership-first"), folder("ownership-second"));
    let mut owner = Player::start(test, &root, &[(TASK, "hourly")]);
    owner.until("the first host", |said| said["runs"] == 0 && said["hosts"] == 1);
    owner.settled();
    owner.signal("-STOP");
    let before = written(&root.path);

    let mut waits = Player::start(test, &root, &[(FOLDER, &first)]);
    let mut program =
        open_application(Path::new(PROGRAM), root.path.to_str().unwrap(), &["--workspace", &second, MEMORY]);
    let said = waits.until("the window that says so", |said| said["waits"] == true);
    assert_eq!(said["hosts"], 0);
    // The slot falls due in both. Only the one of the data root may take it, and it stands still.
    owner.an_hour_passes();
    waits.an_hour_passes();
    assert_eq!(program.ended(SAYS_SO_WITHIN, || {}), None, "nobody took the launch of the program");
    assert_eq!(waits.settled(), said, "it became an application beside the one that runs");
    assert_eq!(written(&root.path), before, "something wrote into the data root of another process");

    owner.signal("-CONT");
    let ended = program.ended(ENDS_WITHIN, || {});
    assert!(ended.is_some_and(|status| status.success()), "the launch of the program was not taken: {ended:?}");
    owner.until("both launches and the slot", |said| {
        opened_on(said, &first) > 0 && opened_on(said, &second) > 0 && shows_memory(said) && said["runs"] == 1
    });
    let state = owner.settled();
    assert_eq!((opened_on(&state, &first), opened_on(&state, &second)), (1, 1), "{state}");
    assert_eq!(state["windows"].as_array().unwrap().len(), 3, "{state}");
    let once = json!(1);
    assert_eq!([&state["hosts"], &state["claims"], &state["runs"], &state["executed"]], [&once; 4], "{state}");
    assert_eq!(waits.settled(), said, "it became an application once its launch was taken");
    owner.quits();
}

/// The process that has the data root dies while a launch waits for it. That launch becomes the
/// application, with its folder and its link, takes no slot a second time, and is reached by the next one.
#[test]
fn a_waiting_launch_takes_the_place_of_a_process_that_died() {
    if plays() {
        return;
    }
    let test = "a_waiting_launch_takes_the_place_of_a_process_that_died";
    let root = TempRoot::new("ownership-died", BuildChannel::Dev);
    let (_folder, asked) = folder("ownership-asked");
    let mut owner = Player::start(test, &root, &[(TASK, "hourly")]);
    owner.until("the first host", |said| said["runs"] == 0 && said["hosts"] == 1);
    owner.an_hour_passes();
    owner.until("the run of the slot", |said| said["claims"] == 1 && said["runs"] == 1 && said["executed"] == 1);
    owner.signal("-STOP");

    let mut next = Player::start(test, &root, &[(FOLDER, &asked), (LINK, MEMORY)]);
    next.until("the window that says so", |said| said["waits"] == true);
    // Its clock is where the one of the other was.
    next.an_hour_passes();
    assert_eq!(next.settled(), json!({ "waits": true, "hosts": 0, "links": 0 }));
    owner.dies();
    next.until("the application in its place", |said| {
        said["hosts"] == 1 && opened_on(said, &asked) == 1 && shows_memory(said) && said["runs"] == 1
    });
    let state = next.settled();
    assert_eq!(state["windows"].as_array().unwrap().len(), 1, "{state}");
    assert_eq!(
        (&state["claims"], &state["executed"]),
        (&json!(0), &json!(0)),
        "the slot was run a second time: {state}"
    );

    let (_another, later) = folder("ownership-later");
    let mut third = open_application(Path::new(PROGRAM), root.path.to_str().unwrap(), &["--workspace", &later]);
    assert!(third.ended(ENDS_WITHIN, || {}).is_some_and(|status| status.success()), "it reaches the one that runs");
    next.until("its window", |said| opened_on(said, &later) == 1);
    next.quits();
    assert!(claim_root(&root.path).unwrap().is_some(), "a process that ended still has the data root");
}

/// What the process that has the data root took is done there, and what it did not take stays with the launch
/// that brings it: whoever takes its place acts on that and on nothing else.
#[test]
fn a_waiting_launch_that_takes_the_place_acts_on_what_was_not_taken_yet() {
    if plays() {
        return;
    }
    let root = TempRoot::new("ownership-partly", BuildChannel::Dev);
    std::fs::create_dir_all(&root.path).unwrap();
    let (_folder, asked) = folder("ownership-partly-asked");
    let InstanceClaim::First(owner) = claim_instance(&root.path, &HandedLaunch::default(), PATIENCE).unwrap() else {
        panic!("another process has the data root")
    };
    let (arrives, arrived) = channel();
    owner.on_launch(move || {
        arrives.send(()).ok();
    });
    let test = "a_waiting_launch_that_takes_the_place_acts_on_what_was_not_taken_yet";
    let mut next = Player::start(test, &root, &[(FOLDER, &asked)]);
    next.until("the window that says so", |said| said["waits"] == true);
    arrived.recv_timeout(PATIENCE).expect("its folder is on its way");
    next.opens(MEMORY);
    // The window ends with what is acted on, unless it has something else to bring by then.
    next.until("its link", |said| said["links"] == 1);
    let taken = owner.take_launches().pop().expect("it arrived");
    assert_eq!(taken.launch, HandedLaunch { workspace: Some(asked.clone()), deep_links: Vec::new() });
    taken.receipt.acted();

    arrived.recv_timeout(PATIENCE).expect("its link is on its way");
    drop(owner);
    next.until("the application in its place", |said| said["hosts"] == 1 && !said["windows"].is_null());
    let state = next.settled();
    assert!(shows_memory(&state), "the link nobody took is lost: {state}");
    assert_eq!(opened_on(&state, &asked), 0, "the folder that was opened already opens again: {state}");
    next.quits();
}

/// Whoever brought a launch hears that it was taken once it was acted on, and not before: with the process that
/// dies in between it is not lost, and the next one acts on it.
#[test]
fn a_launch_is_on_its_way_until_it_was_acted_on() {
    if plays() {
        return;
    }
    let (root, (_folder, asked)) = (TempRoot::new("ownership-between", BuildChannel::Dev), folder("ownership-asked"));
    let (_gates, gates) = folder("ownership-gate");
    let gate = Path::new(&gates).join("window");
    let test = "a_launch_is_on_its_way_until_it_was_acted_on";
    let mut owner = Player::start(test, &root, &[(GATE, gate.to_str().unwrap())]);
    owner.until("the first host", |said| said["hosts"] == 1);
    std::fs::write(&gate, "").unwrap();
    let mut next = Player::start(test, &root, &[(FOLDER, &asked), (LINK, MEMORY)]);
    let deadline = Instant::now() + PATIENCE;
    while !gate.with_extension("reached").exists() {
        assert!(Instant::now() < deadline, "the launch was not taken");
        std::thread::sleep(Duration::from_millis(5));
    }
    let ended = next.process.ended(Duration::from_secs(2), || {});
    assert_eq!(ended, None, "it was told that its launch was acted on, and nothing was opened yet");
    owner.dies();
    next.until("the application in its place", |said| {
        said["hosts"] == 1 && opened_on(said, &asked) == 1 && shows_memory(said)
    });
    assert_eq!(next.settled()["windows"].as_array().unwrap().len(), 1);
    next.quits();
}

/// Who gives up on a launch does not want it any more: the process that stood still goes on without it, and
/// takes the one after it.
#[test]
fn a_launch_somebody_gave_up_on_is_not_acted_on() {
    if plays() {
        return;
    }
    let test = "a_launch_somebody_gave_up_on_is_not_acted_on";
    let root = TempRoot::new("ownership-gave-up", BuildChannel::Dev);
    let ((_one, given_up), (_other, after)) = (folder("ownership-given-up"), folder("ownership-after"));
    let mut owner = Player::start(test, &root, &[]);
    owner.until("the first host", |said| said["hosts"] == 1);
    owner.signal("-STOP");
    let mut waits = Player::start(test, &root, &[(FOLDER, &given_up), (LINK, MEMORY)]);
    waits.until("the window that says so", |said| said["waits"] == true);
    waits.gives_up();
    owner.signal("-CONT");
    let mut next = open_application(Path::new(PROGRAM), root.path.to_str().unwrap(), &["--workspace", &after]);
    assert!(next.ended(ENDS_WITHIN, || {}).is_some_and(|status| status.success()), "it reaches the one that runs");
    owner.until("the launch after it", |said| opened_on(said, &after) == 1);
    let state = owner.settled();
    assert_eq!((opened_on(&state, &given_up), shows_memory(&state)), (0, false), "{state}");
    owner.quits();
}

/// The real program, from its window that says so to the application: it opens once the process that stood
/// still has died, and answers the launches after its own.
#[test]
fn the_program_opens_once_a_process_that_stood_still_has_died() {
    if plays() {
        return;
    }
    let root = TempRoot::new("ownership-program", BuildChannel::Dev);
    let mut owner = Player::start("the_program_opens_once_a_process_that_stood_still_has_died", &root, &[]);
    owner.until("the first host", |said| said["hosts"] == 1);
    owner.signal("-STOP");
    let mut program = open_application(Path::new(PROGRAM), root.path.to_str().unwrap(), &[]);
    assert_eq!(program.ended(SAYS_SO_WITHIN, || {}), None, "nobody took the launch");
    owner.dies();

    let launch = HandedLaunch { workspace: None, deep_links: vec![MEMORY.to_owned()] };
    let deadline = Instant::now() + PATIENCE;
    // Nobody has the data root for as long as the program takes to notice.
    while claim_root(&root.path).unwrap().is_some() {
        assert!(Instant::now() < deadline, "the program did not take the place");
        std::thread::sleep(Duration::from_millis(50));
    }
    let answered = claim_instance(&root.path, &launch, PATIENCE).unwrap();
    assert!(matches!(answered, InstanceClaim::HandedOver), "the program has no application: {answered:?}");
    assert_eq!(program.ended(Duration::ZERO, || {}), None);
}

/// Where a path leads can change while the application runs. It stays with the data root it claimed.
#[test]
fn the_application_writes_in_the_data_root_it_claimed_wherever_the_path_leads_by_then() {
    let [root, other, link] =
        ["ownership-root", "ownership-other", "ownership-link"].map(|name| TempRoot::new(name, BuildChannel::Dev));
    for folder in [&root, &other] {
        std::fs::create_dir_all(&folder.path).unwrap();
    }
    std::os::unix::fs::symlink(&root.path, &link.path).unwrap();
    let host = production_host(None, link.claim()).unwrap();
    std::fs::remove_file(&link.path).unwrap();
    std::os::unix::fs::symlink(&other.path, &link.path).unwrap();

    let window = host.open_window(Surface::Settings).window();
    host.settings_action(window, feature_settings::FeatureAction::SetLanguage(codepuppy_ui::Locale::ZhCn)).unwrap();
    host.flush_background();
    let app = root.path.join(codepuppy_storage::relative_path(codepuppy_contracts::layout::LayoutKey::App));
    let written = |root: &TempRoot| std::fs::read_dir(&root.path).unwrap().count();
    assert!(app.is_file(), "the write landed in the claimed data root");
    assert_eq!(written(&other), 0, "nothing was written where the symlink was moved");
}

/// What stands at the path of the data root by the time of a clear may be somebody else's, logins and all.
#[test]
fn a_clear_takes_no_login_of_another_directory_at_the_data_root() {
    for level in [ClearLevel::Data, ClearLevel::Credentials] {
        let root = TempRoot::new("ownership-cleared", BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let host = outside.compose(&root, CompositionProfile::Production).unwrap().desktop_host(outside.config());
        let (window, _drawn) = open_drawn(&host, Surface::Settings);
        after_the_warm_up(&host, &outside);
        let (aside, credentials) = (root.path.with_extension("aside"), root.path.join("credentials"));
        std::fs::remove_dir_all(&aside).ok();
        std::fs::rename(&root.path, &aside).unwrap();
        std::fs::create_dir_all(&credentials).unwrap();
        std::fs::write(credentials.join("auth.json"), b"of somebody else").unwrap();

        host.clear_as_asked(window, level).unwrap();
        poll_until(&host, "the clear", |host| {
            matches!(host.clear_phase(), ClearPhase::Completed { .. } | ClearPhase::Aborted { .. })
        });
        std::fs::remove_dir_all(&aside).unwrap();
        let there: Vec<_> = std::fs::read_dir(&credentials).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(there, ["auth.json"], "{level:?}");
        assert!(matches!(host.clear_phase(), ClearPhase::Aborted { .. }), "{level:?} {:?}", host.clear_phase());
        let refused = HostError::OperationRefused(codepuppy_ui::Message::AppDataBlocked);
        assert_eq!(host.job_error(window), Some(refused), "{level:?}");
    }
}

/// A link in the data root is ours, and what it points to is not: a clear takes the one and leaves the other.
#[test]
fn a_clear_takes_a_link_in_the_data_root_and_nothing_it_points_to() {
    for level in [ClearLevel::Data, ClearLevel::Credentials] {
        let root = TempRoot::new("ownership-linked", BuildChannel::Dev);
        let elsewhere = TempRoot::new("ownership-elsewhere", BuildChannel::Dev);
        let outside = Outside::new(CountingEngine::managed());
        let host = outside.compose(&root, CompositionProfile::Production).unwrap().desktop_host(outside.config());
        let (window, _drawn) = open_drawn(&host, Surface::Settings);
        after_the_warm_up(&host, &outside);
        let credentials = root.path.join("credentials");
        std::fs::remove_dir_all(&credentials).ok();
        std::fs::create_dir_all(elsewhere.path.join("packages")).unwrap();
        for own in ["auth.json", "byok-keys.json", "packages/TOKEN"] {
            std::fs::write(elsewhere.path.join(own), b"of somebody else").unwrap();
        }
        std::os::unix::fs::symlink(&elsewhere.path, &credentials).unwrap();
        let before = written(&elsewhere.path);

        host.clear_as_asked(window, level).unwrap();
        poll_until(&host, "the clear", |host| {
            matches!(host.clear_phase(), ClearPhase::Completed { .. } | ClearPhase::Aborted { .. })
        });
        assert_eq!(written(&elsewhere.path), before, "{level:?}");
        assert!(credentials.symlink_metadata().is_err(), "{level:?}: the link itself goes");
        assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{level:?} {:?}", host.job_error(window));
    }
}

/// So it is for every credential by itself, and for the database of the engine.
#[test]
fn no_credential_is_removed_through_a_link() {
    let root = TempRoot::new("ownership-link-slots", BuildChannel::Dev);
    let elsewhere = TempRoot::new("ownership-link-target", BuildChannel::Dev);
    std::fs::create_dir_all(elsewhere.path.join("packages")).unwrap();
    std::fs::create_dir_all(&root.path).unwrap();
    let (credentials, wiper) = (root.path.join("credentials"), root.compose().wiper);
    let mut clear = DataClearCoordinator::default();
    let now = SystemClock::new().monotonic();
    let generation = clear.begin(ClearLevel::Credentials, now, 5_000).unwrap();
    for part in ClearSubsystem::ALL {
        clear.report_drained(generation, part, now).unwrap();
    }
    let leave = clear.authorize_wipe(generation).unwrap();
    let own = ["auth.json", "pkce.json", "byok-keys.json", "codepuppy.env", "packages/TOKEN"];
    own.iter().for_each(|own| std::fs::write(elsewhere.path.join(own), own).unwrap());
    let before = written(&elsewhere.path);
    let slots = || CredentialSlot::ALL.into_iter().for_each(|slot| wiper.wipe_credential(&leave, slot).unwrap());
    for removes in [&slots as &dyn Fn(), &|| wiper.wipe_package_keys(&leave).unwrap()] {
        std::fs::remove_dir_all(&credentials).ok();
        std::os::unix::fs::symlink(&elsewhere.path, &credentials).unwrap();
        removes();
        assert_eq!(written(&elsewhere.path), before);
        assert!(credentials.symlink_metadata().is_err(), "the link is what goes");
    }

    // The same names in the data root itself are ours.
    std::fs::create_dir_all(credentials.join("packages")).unwrap();
    own.iter().for_each(|own| std::fs::write(credentials.join(own), own).unwrap());
    slots();
    let left: Vec<_> = std::fs::read_dir(&credentials).unwrap().map(|left| left.unwrap().file_name()).collect();
    assert_eq!(left, ["packages"], "each has a file of its own");

    let database = root.path.join("opencode/data/opencode/opencode.db");
    let (folder, wiper) = (database.parent().unwrap(), wiper.with_engine_database(&database));
    std::fs::remove_dir_all(folder).ok();
    assert_eq!(wiper.holds_engine_database(), None);
    std::fs::write(elsewhere.path.join("opencode.db"), b"").unwrap();
    std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&elsewhere.path, folder).unwrap();
    assert_eq!(wiper.holds_engine_database(), Some(false));
    std::fs::remove_file(folder).unwrap();
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(&database, b"").unwrap();
    assert_eq!(wiper.holds_engine_database(), Some(true));
}

/// A run without a window that writes or starts an engine does neither on the data root of another process,
/// however that one is spelled, and tells it by what it ends with. Reading is nobody's business, and
/// another data root is not affected.
#[test]
fn a_run_without_a_window_leaves_the_data_root_of_another_process_alone() {
    if plays() {
        return;
    }
    let test = "a_run_without_a_window_leaves_the_data_root_of_another_process_alone";
    let (root, other) =
        (TempRoot::new("ownership-taken", BuildChannel::Dev), TempRoot::new("ownership-free", BuildChannel::Dev));
    let (engines, free) = (install_engine(&root), install_engine(&other));
    let mut owner = Player::start(test, &root, &[]);
    owner.until("the first host", |said| said["hosts"] == 1);
    owner.settled();
    let link = TempRoot::new("ownership-link", BuildChannel::Dev);
    std::os::unix::fs::symlink(&root.path, &link.path).unwrap();
    let shouted = root.path.with_file_name(root.path.file_name().unwrap().to_str().unwrap().to_uppercase());
    let mut spellings = vec![root.path.clone(), link.path.clone()];
    // Where the letter case does not matter.
    spellings.extend(Some(shouted).filter(|path| path.is_dir()));

    // It answers in the first round and stands still in the second.
    for still in [false, true] {
        if still {
            owner.signal("-STOP");
        }
        let before = written(&root.path);
        for (spelled, mode) in spellings.iter().flat_map(|path| [(path, "--headless-smoke"), (path, "--engine-smoke")])
        {
            let run = without_a_window(spelled, mode);
            let error = String::from_utf8_lossy(&run.stderr);
            assert_eq!(run.status.code(), Some(IN_USE), "{mode} on {}, still={still}: {error}", spelled.display());
            assert!(error.contains("the data root is in use by another process") && run.stdout.is_empty(), "{run:?}");
        }
        assert_eq!(starts(&engines), [], "an engine beside the application");
        // The one that stands still writes nothing itself.
        assert!(!still || written(&root.path) == before, "a run without a window wrote there");
        assert_eq!(run_at(Some(&root.path)).unwrap().layout.root(), root.path);
    }

    for mode in ["--headless-smoke", "--engine-smoke"] {
        let run = without_a_window(&other.path, mode);
        assert!(run.status.success(), "{mode}: {}", String::from_utf8_lossy(&run.stderr));
    }
    assert_eq!(starts(&free).len(), 1);
    let mut beside = Player::start(test, &other, &[]);
    beside.until("an application on the other data root", |said| said["hosts"] == 1);
    beside.quits();

    owner.signal("-CONT");
    owner.quits();
    let run = without_a_window(&root.path, "--engine-smoke");
    assert!(run.status.success(), "it has ended: {}", String::from_utf8_lossy(&run.stderr));
    assert_eq!(starts(&engines).len(), 1);
}

/// Starts an engine on `root`, and none runs beside it.
fn starts_the_only_engine(root: &TempRoot, engines: &Path, Leftover(left): &Leftover) {
    let run = without_a_window(&root.path, "--engine-smoke");
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    assert!(!runs(*left), "the engine of the process that died still runs");
    let started = starts(engines);
    assert_eq!(started.len(), 2);
    assert_eq!((started[0].0, &started[1].1), (*left, &Vec::new()), "two engines ran on one data root");
    assert!(!runs(started[1].0));
}

/// The engine of a process that died may stay, as one that hangs does. It has ended before the next process
/// starts one.
#[test]
fn the_engine_of_a_process_that_died_ends_before_another_starts() {
    if plays() {
        return;
    }
    let root = TempRoot::new("ownership-engine", BuildChannel::Dev);
    let engines = install_engine(&root);
    let left = leave_an_engine("the_engine_of_a_process_that_died_ends_before_another_starts", &root, &engines);
    starts_the_only_engine(&root, &engines, &left);
}

/// The same when nobody could note that it was started: neither did that keep it from starting.
#[test]
fn an_engine_nobody_could_note_ends_before_another_starts() {
    if plays() {
        return;
    }
    let root = TempRoot::new("ownership-unnoted", BuildChannel::Dev);
    let engines = install_engine(&root);
    let of = directory_identity(&root.path).unwrap();
    let name = sha256(format!("{}:{}", of.device, of.inode).as_bytes()).to_hex();
    let user = std::fs::metadata(&root.path).unwrap().uid();
    let note = Path::new("/tmp").join(format!("codepuppy-{user}/{}.children", &name[..32]));
    // Nothing can be written there, and that is where a note is written first.
    let in_its_way = note.with_extension("next");
    std::fs::create_dir_all(&in_its_way).unwrap();
    let left = leave_an_engine("an_engine_nobody_could_note_ends_before_another_starts", &root, &engines);
    assert!(!note.exists(), "it was noted and this test shows nothing");
    starts_the_only_engine(&root, &engines, &left);
    std::fs::remove_dir(in_its_way).unwrap();
}

/// It ends with the next window on that data root as well, though nobody asks for an engine there: it would
/// write what it still has.
#[test]
fn the_engine_of_a_process_that_died_ends_once_a_window_took_its_place() {
    if plays() {
        return;
    }
    let root = TempRoot::new("ownership-taken-over", BuildChannel::Dev);
    let engines = install_engine(&root);
    let test = "the_engine_of_a_process_that_died_ends_once_a_window_took_its_place";
    let left = leave_an_engine(test, &root, &engines);
    let mut program = open_application(Path::new(PROGRAM), root.path.to_str().unwrap(), &[]);
    let deadline = Instant::now() + PATIENCE;
    while runs(left.0) {
        assert_eq!(program.ended(Duration::ZERO, || {}), None, "the program does not run");
        assert!(Instant::now() < deadline, "the engine of the process that died still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(starts(&engines).len(), 1, "nobody asked for one");
}

/// The next process never needs an engine and clears its data: the one that was left writes there no more
/// by the time anything goes.
#[test]
fn the_engine_of_a_process_that_died_ends_before_its_data_is_cleared() {
    if plays() {
        return;
    }
    let root = TempRoot::new("ownership-clear", BuildChannel::Dev);
    let engines = install_engine(&root);
    let test = "the_engine_of_a_process_that_died_ends_before_its_data_is_cleared";
    let left = leave_an_engine(test, &root, &engines);

    let mut next = Player::start(test, &root, &[]);
    next.until("the next process", |said| said["hosts"] == 1);
    next.settled();
    next.clears();
    next.until("the clear", |said| said["clear"].as_str().is_some_and(|phase| phase.starts_with("Completed")));
    assert!(!runs(left.0), "the data is gone and the engine of the process that died still runs");
    assert_eq!(written(&root.path), [], "nothing of it is written again");
    next.quits();
}

/// Opens the program on `root`, which it refuses, and returns what it says of it at once. It goes on running,
/// for its window tells whoever opened it, too, and is left by them.
fn refused_with_a_window(root: &Path) -> String {
    let mut confined = Command::new("/usr/bin/sandbox-exec");
    confined.args(["-p", NO_SCREEN, PROGRAM, "--data-root"]).arg(root);
    confined.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut program = Started(confined.spawn().unwrap());
    let mut said = BufReader::new(program.0.stderr.take().unwrap()).lines();
    let line = said.next().expect("it ended without a word").unwrap();
    assert_eq!(program.ended(Duration::ZERO, || {}), None, "nobody saw the window: {line}");
    line
}

/// The data of the released client is not this application's. It is refused with a window and without one, by
/// its name and through a link, before anything there is taken over, and stays as it is.
#[test]
fn the_data_root_of_the_released_client_is_never_taken_over() {
    let computer = TempRoot::new("ownership-released", BuildChannel::Dev);
    let released = ELECTRON_DATA_DIRS.map(|name| computer.path.join(name));
    for root in &released {
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("default.dat"), "its settings").unwrap();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let link = computer.path.join("link");
    std::os::unix::fs::symlink(&released[0], &link).unwrap();
    let seen = || {
        let modes =
            released.iter().map(|root| std::fs::metadata(root).unwrap().permissions().mode()).collect::<Vec<_>>();
        (written(&computer.path), modes, std::fs::read_dir(&released[0]).unwrap().count())
    };
    let before = seen();
    let below = [released[1].join("nested"), link.clone(), link.join("not-there-yet")];
    for root in released.iter().chain(&below) {
        for mode in ["--headless-smoke", "--engine-smoke"] {
            let run = without_a_window(root, mode);
            let error = String::from_utf8_lossy(&run.stderr);
            assert_eq!(run.status.code(), Some(1), "{mode} on {}: {error}", root.display());
            assert!(error.contains("the data root lies inside the live Electron client's root"), "{mode}: {error}");
        }
        let said = refused_with_a_window(root);
        assert!(said.contains("the data root lies inside the live Electron client's root"), "{said}");
        assert_eq!(seen(), before, "{} was changed", root.display());
    }
}

/// A place that cannot be told from another is not opened: nobody knows who else writes there.
#[test]
fn a_data_root_that_cannot_be_told_from_another_does_not_open() {
    let folder = TempRoot::new("ownership-unknown", BuildChannel::Dev);
    std::fs::create_dir_all(&folder.path).unwrap();
    std::fs::write(folder.path.join("file"), "not a folder").unwrap();
    let below = folder.path.join("file/data");
    let said = refused_with_a_window(&below);
    assert!(said.contains("the data root cannot be used: "), "{said}");
    for mode in ["--headless-smoke", "--engine-smoke"] {
        let run = without_a_window(&below, mode);
        let error = String::from_utf8_lossy(&run.stderr);
        assert_eq!(run.status.code(), Some(1), "{mode}: {error}");
        assert!(error.contains("the data root cannot be used: "), "{mode}: {error}");
    }
    assert_eq!(written(&folder.path).len(), 1);
}

// ── a start by the system ───────────────────────────────────────────────────────────────────

/// The real program as a job of the system starts it, on data roots nobody has, somebody has, and somebody
/// has who stands still: it ends by itself, it hands over, or it says that it may be tried again. It opens
/// no window and becomes no second host.
#[test]
fn the_program_of_a_wake_goes_to_the_one_that_runs_or_ends_by_itself() {
    if plays() {
        return;
    }
    let test = "the_program_of_a_wake_goes_to_the_one_that_runs_or_ends_by_itself";
    let root = TempRoot::new("ownership-woken", BuildChannel::Dev);
    let ends = |within: Duration| {
        let mut program = open_application(Path::new(PROGRAM), root.path.to_str().unwrap(), &[WAKE_LINK]);
        program.ended(within, || {}).expect("a wake stays without anything to do").code()
    };
    assert_eq!(ends(ENDS_WITHIN), Some(0), "nothing is due and nobody runs");
    assert!(claim_root(&root.path).unwrap().is_some(), "it left the data root taken");

    let mut owner = Player::start(test, &root, &[]);
    let before = owner.until("the first host", |said| said["hosts"] == 1);
    assert_eq!(ends(ENDS_WITHIN), Some(0));
    assert_eq!(owner.settled(), before, "a wake asks for nothing the user sees");
    owner.signal("-STOP");
    assert_eq!(ends(SAYS_SO_WITHIN), Some(IN_USE));
    owner.signal("-CONT");
    owner.quits();
}

/// The jobs of an application of one test. They are written down in a folder of the test and not where the
/// system looks for those of the user, so it tells nobody of them, and it forgets them with the test.
#[cfg(target_os = "macos")]
struct JobsHere {
    label: String,
    folder: PathBuf,
}

/// Before the argument that tells this test binary that a job started it.
#[cfg(target_os = "macos")]
const WOKEN: &str = "woken-on:";

#[cfg(target_os = "macos")]
impl JobsHere {
    fn named(jobs: &str) -> Self {
        let (label, folder) = jobs.split_once('|').unwrap();
        Self { label: label.to_owned(), folder: PathBuf::from(folder) }
    }

    fn name(&self) -> String {
        format!("{}|{}", self.label, self.folder.display())
    }

    fn launchd(&self) -> LaunchdWakes {
        LaunchdWakes::new(&self.label, self.folder.join("agents"))
    }

    /// The seam of the application on `root`, whose jobs start [`what_a_job_of_the_system_starts`].
    fn wakes(&self, root: &Path) -> ScheduledWakes {
        struct ThisTest {
            wakes: LaunchdWakes,
            arguments: Vec<String>,
        }
        impl ScheduledWakePort for ThisTest {
            fn register(&self, job: &WakeJob) -> Result<(), SystemFailure> {
                assert_eq!(job.arguments, [WAKE_LINK]);
                self.wakes.register(&WakeJob { arguments: self.arguments.clone(), ..job.clone() })
            }
            fn remove(&self, name: &WakeName) -> Result<(), SystemFailure> {
                self.wakes.remove(name)
            }
            fn registered(&self) -> Result<Vec<RegisteredWake>, SystemFailure> {
                self.wakes.registered()
            }
        }
        let told = format!("{WOKEN}{}|{}", self.name(), root.display());
        let arguments = ["--exact", "what_a_job_of_the_system_starts", &told].map(String::from).to_vec();
        let port = Arc::new(ThisTest { wakes: self.launchd(), arguments });
        ScheduledWakes { port, program: std::env::current_exe().unwrap() }
    }

    fn registered(&self) -> Vec<(String, WakeState)> {
        let registered = self.launchd().registered().unwrap().into_iter();
        registered.map(|wake| (wake.name.as_str().to_owned(), wake.state)).collect()
    }

    /// Has the system start the job `name` now, as it does when it is due.
    fn is_due(&self, name: &str) {
        let user = Command::new("/bin/launchctl").arg("manageruid").output().unwrap().stdout;
        let service = format!("gui/{}/{}.wake.{name}", String::from_utf8(user).unwrap().trim(), self.label);
        assert!(Command::new("/bin/launchctl").args(["kickstart", &service]).status().unwrap().success());
    }

    /// What the processes of the jobs said at their end.
    fn ended(&self) -> Vec<Value> {
        let notes = std::fs::read_dir(self.folder.join("ended")).unwrap();
        let read = |note: std::io::Result<std::fs::DirEntry>| std::fs::read(note.unwrap().path()).unwrap();
        notes.map(read).filter_map(|note| serde_json::from_slice(&note).ok()).collect()
    }

    /// The one that `is` so, once there is one.
    fn until(&self, what: &str, is: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let ended = self.ended();
            if let Some(ended) = ended.iter().find(|ended| is(ended)) {
                return ended.clone();
            }
            assert!(Instant::now() < deadline, "{what} did not happen: {ended:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Forgets the jobs of a test, however that ends.
#[cfg(target_os = "macos")]
struct Forgets<'a>(&'a JobsHere);

#[cfg(target_os = "macos")]
impl Drop for Forgets<'_> {
    fn drop(&mut self) {
        let wakes = self.0.launchd();
        for wake in wakes.registered().unwrap_or_default() {
            wakes.remove(&wake.name).ok();
        }
    }
}

/// No test by itself: what the jobs of the test below start. It is the application as `launch` makes it for a
/// wake, but for the engine, which ends every turn it starts, and a clock that is an hour on.
#[cfg(target_os = "macos")]
#[test]
fn what_a_job_of_the_system_starts() {
    let Some(told) = std::env::args().find_map(|word| word.strip_prefix(WOKEN).map(str::to_owned)) else { return };
    let (jobs, data_root) = told.rsplit_once('|').unwrap();
    let (jobs, root) = (JobsHere::named(jobs), TempRoot::borrowed(PathBuf::from(data_root), BuildChannel::Dev));
    let options = LaunchOptions {
        mode: LaunchMode::Wake,
        data_root: Some(root.path.clone()),
        workspace: None,
        deep_links: Vec::new(),
    };
    let outside = Outside::new(CountingEngine::managed());
    outside.give_own_model();
    outside.clock.advance_millis(3_600_000);
    let (inbox, clock) = (outside.engine.inbox.clone(), outside.clock.clone());
    std::thread::spawn(move || {
        loop {
            let workspace_id = WorkspaceId::new("wrk_reports").unwrap();
            let report = PreviewResourceRef::WorkspaceFile { workspace_id, relative_path: String::from("brief.md") };
            let staged: Vec<_> = inbox.stages.lock().unwrap().iter().map(|stage| stage.staged.clone()).collect();
            // One that was staged ends once it was started as well.
            if inbox.execution_count() == staged.len() {
                staged.iter().for_each(|run| inbox.finish(run, TurnOutcome::Completed { report: report.clone() }));
            }
            clock.advance_millis(100);
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    let hosts = Cell::new(0);
    let in_the_job = std::env::var("XPC_SERVICE_NAME").is_ok_and(|job| job.starts_with(&jobs.label));
    let woken = wake(&options, |instance| {
        hosts.set(hosts.get() + 1);
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let composed =
            compose_for_profile(CompositionProfile::Production, &root.layout(), &roots, outside.seams(), instance)?;
        let host = composed.desktop_host(outside.config());
        host.wake_by(jobs.wakes(&root.path));
        Ok(host)
    });
    let said = json!({
        "in_the_job": in_the_job,
        "hosts": hosts.get(),
        "executed": outside.engine.inbox.execution_count(),
        "window": woken.as_ref().is_ok_and(Option::is_some),
        "error": woken.err().map(|error| error.to_string()),
    });
    std::fs::write(jobs.folder.join("ended").join(std::process::id().to_string()), said.to_string()).unwrap();
}

/// A task is made, the application is closed, and the system starts it when the task is due: that process
/// runs it to its end without a window and ends. While the application is open the same job goes to it.
#[cfg(target_os = "macos")]
#[test]
fn a_task_runs_while_the_application_is_closed() {
    if plays() {
        return;
    }
    let test = "a_task_runs_while_the_application_is_closed";
    let root = TempRoot::new("ownership-closed", BuildChannel::Dev);
    let folder = TempRoot::new("ownership-jobs", BuildChannel::Dev);
    std::fs::create_dir_all(folder.path.join("ended")).unwrap();
    std::fs::create_dir_all(folder.path.join("agents")).unwrap();
    let label = format!("com.tide.codepuppy.wake-check.{}", std::process::id());
    let jobs = JobsHere { label, folder: folder.path.clone() };
    let _forgets = Forgets(&jobs);
    let told = jobs.name();
    let armed = [(String::from("automations"), WakeState::Armed)];

    let mut first = Player::start(test, &root, &[(TASK, "1"), (JOBS, &told)]);
    first.until("the task", |said| said["hosts"] == 1);
    // Whether the system heard of it by now or only while the application quits.
    first.quits();
    assert_eq!(jobs.registered(), armed);

    jobs.is_due("automations");
    let woken = jobs.until("the process of the job", |ended| ended["hosts"] == 1);
    assert_eq!(woken, json!({ "in_the_job": false, "hosts": 1, "executed": 1, "window": false, "error": null }));
    let left = || claim_root(&root.path).unwrap().is_some();
    let deadline = Instant::now() + PATIENCE;
    while !left() {
        assert!(Instant::now() < deadline, "it stays on the data root");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(jobs.registered(), armed, "the next time comes as well");

    // The run is in the ledger, and the application does not run it again.
    let mut second = Player::start(test, &root, &[(JOBS, &told)]);
    let open = second.until("the run", |said| said["runs"] == 1);
    assert_eq!((&open["hosts"], &open["executed"]), (&json!(1), &json!(0)));
    jobs.is_due("automations");
    let handed_over = |ended: &Value| ended["hosts"] == 0 && ended["in_the_job"] == false;
    let brought = jobs.until("the job beside the application", handed_over);
    assert_eq!((&brought["executed"], &brought["error"]), (&json!(0), &Value::Null));
    assert_eq!(second.settled(), open, "a wake asks for nothing the user sees");
    second.quits();
}
