//! T25 (AC-18 to AC-21, RX-04): one measured run of the desktop in a process of its own, on the engine of
//! the packaged application (`tests/support/candidate.rs`).
//!
//! `scripts/native-package/run-benchmarks.ts` starts this program once for every run, names the run in
//! [`RUN`] and keeps the line that begins with [`MEASURED`]. This side only says what it saw; it decides
//! no median and no budget. Without [`RUN`] it fills a small data root, runs on it once, and fails when an
//! invariant is broken or was not measured.
//!
//! The process begins when the runner starts it ([`Order::spawned_at_ms`]), so loading the program and
//! setting up what stands in for the outside are part of every time that begins with `ProcessEntry`.
//! Frames are drawn without a window on the screen.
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

use std::collections::BTreeSet;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use candidate::*;
use codepuppy_contracts::entities::{EnginePurpose, InstallScope};
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::runtime::{ActivationReason, RuntimeState};
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_desktop::runtime::{ResourceKind, RuntimeInvariantReport, ZeroPerRun};
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_engine::sidecar_wire::{PermissionCache, PermissionOutcome};
use codepuppy_engine::{ConnectorState, EngineTraffic, ManagedEngineProcess};
use codepuppy_extensions::preinstalled::seeded;
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::host::{Env, Runtime};
use entrypoints::*;
use feature_conversation::COMPOSER;
use packages::pid;
use production::{CountingKeys, account_of};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sockets::*;
use support::*;

/// Holds the [`Order`] of this process as JSON.
const RUN: &str = "CODEPUPPY_BENCHMARK_RUN";
/// Begins the line that holds what the run measured.
const MEASURED: &str = "T25-RUN ";
const SUBJECT: &str = "acct_t25";
const FLASH: &str = "DeepSeek V4 Flash";
const MESSAGE: &str = "你好";
/// Says when its process ran its first own instruction, and does nothing else.
const TOOL: &str = "/usr/bin/perl -MTime::HiRes=time -e 'printf \"%.6f\", time'";
/// How long a settled start is watched for something that starts late.
const WATCHED: Duration = Duration::from_millis(500);
/// Longer than the idle limit of every resource (`runtime/idle_reaper.rs`).
const IDLE_MILLIS: u64 = 3_600_000;
const END: Duration = Duration::from_secs(20);

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Order {
    /// `fill` puts the population into an empty data root, `measure` runs on what is there.
    step: Step,
    /// The folder of this data root and of everything beside it.
    folder: PathBuf,
    plugins: usize,
    connectors: usize,
    providers: usize,
    /// How often the application was started on this data root before.
    starts: u64,
    /// When the runner started this process, in milliseconds since the Unix epoch.
    spawned_at_ms: f64,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Step {
    Fill,
    Measure,
}

fn epoch_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1_000.0
}

/// Runs by itself, and can be moved past a time nobody waits for. Its wall time starts at the time of the
/// recorded samples, so their tokens are valid whenever this runs.
struct RunningClock {
    origin: Instant,
    /// When `origin` was, in milliseconds since the Unix epoch.
    origin_ms: f64,
    skipped_millis: AtomicU64,
}

impl RunningClock {
    fn start() -> Arc<Self> {
        Arc::new(Self { origin: Instant::now(), origin_ms: epoch_ms(), skipped_millis: AtomicU64::new(0) })
    }

    /// Milliseconds from `spawned` to `at`.
    fn since(&self, spawned: f64, at: Instant) -> f64 {
        self.origin_ms - spawned + at.duration_since(self.origin).as_secs_f64() * 1_000.0
    }

    /// Milliseconds from `spawned` to an instant of this clock. Only valid before time was skipped.
    fn since_mark(&self, spawned: f64, nanos: u64) -> f64 {
        self.origin_ms - spawned + Duration::from_nanos(nanos).as_secs_f64() * 1_000.0
    }
}

impl ClockPort for RunningClock {
    fn now_utc(&self) -> UtcTimestamp {
        UtcTimestamp::from_epoch_millis(NOW + i64::try_from(self.monotonic().nanos() / 1_000_000).unwrap())
    }

    fn monotonic(&self) -> MonotonicInstant {
        let skipped = Duration::from_millis(self.skipped_millis.load(Ordering::SeqCst));
        MonotonicInstant::from_nanos(u64::try_from((self.origin.elapsed() + skipped).as_nanos()).unwrap())
    }
}

// ── what the operating system says ──────────────────────────────────────────────────────────

struct Process {
    pid: u32,
    resident_bytes: u64,
    cpu_ms: f64,
    command: String,
}

/// `12:34.56` as `ps` prints a processor time.
fn cpu_ms(text: &str) -> f64 {
    text.split(':').fold(0.0, |sum, part| sum * 60.0 + part.parse::<f64>().unwrap()) * 1_000.0
}

/// This process and everything that descends from it.
fn tree() -> Vec<Process> {
    let listing = Command::new("/bin/ps").args(["-axwwo", "pid=,ppid=,rss=,time=,command="]).output().unwrap();
    assert!(listing.status.success(), "{listing:?}");
    let listed: Vec<(u32, Process)> = String::from_utf8_lossy(&listing.stdout)
        .lines()
        .map(|line| {
            let mut rest = line;
            let mut next = || {
                let (word, after) = rest.trim_start().split_once(' ').unwrap();
                rest = after;
                word
            };
            let (pid, parent) = (next().parse().unwrap(), next().parse().unwrap());
            let resident_bytes = next().parse::<u64>().unwrap() * 1_024;
            let cpu_ms = cpu_ms(next());
            (parent, Process { pid, resident_bytes, cpu_ms, command: rest.trim().to_owned() })
        })
        .collect();
    let mut known = BTreeSet::from([std::process::id()]);
    while let Some((_, found)) =
        listed.iter().find(|(parent, process)| known.contains(parent) && !known.contains(&process.pid))
    {
        known.insert(found.pid);
    }
    let ours = |process: &Process| known.contains(&process.pid) && !process.command.starts_with("/bin/ps ");
    listed.into_iter().map(|(_, process)| process).filter(ours).collect()
}

/// The connections in `sockets`, each once although both of its ends may be there.
fn connections_in(sockets: Vec<Socket>) -> usize {
    let ends = sockets.into_iter().filter(Socket::is_established).map(|mut socket| {
        socket.ends.sort();
        socket.ends
    });
    ends.collect::<BTreeSet<_>>().len()
}

fn resources() -> Value {
    // A process may end between the two looks; then both are taken again.
    let look = || {
        let processes = tree();
        let pids: Vec<u32> = processes.iter().map(|process| process.pid).collect();
        sockets_of(&pids).map(|sockets| (processes, connections_in(sockets)))
    };
    let (processes, connections) = look().or_else(|_| look()).unwrap();
    json!({
        "treeMemoryBytes": processes.iter().map(|process| process.resident_bytes).sum::<u64>(),
        "cpuTimeMs": processes.iter().map(|process| process.cpu_ms).sum::<f64>(),
        "processCount": processes.len(),
        "connectionCount": connections,
    })
}

// ── the run ─────────────────────────────────────────────────────────────────────────────────

/// The computer of `order`: the same data root, folder and key store in every process.
fn machine(order: &Order, clock: &Arc<RunningClock>) -> Machine {
    let at = |name: &str| TempRoot::borrowed(order.folder.join(name), BuildChannel::Dev);
    let world = World::over(at("data"), at("work"), CountingKeys::lasting());
    Machine::over(world, clock.clone(), order.starts)
}

/// The packages that come with the application of `machine`, as the list inside it names them. The engine of this
/// repository comes with none.
fn preinstalled(machine: &Machine) -> Vec<String> {
    if machine.source == "repository" {
        return Vec::new();
    }
    let list = std::fs::read(machine.install.entry.with_file_name("catalog-v2").join("preinstall-seed.json"));
    seeded(&list.unwrap()).unwrap().into_iter().map(|package| package.id).collect()
}

fn started_file(order: &Order) -> PathBuf {
    order.folder.join("work").join("connectors-started")
}

fn idle(rt: &mut Runtime<WindowShell>, host: &DesktopHost) {
    let id = id_of(rt);
    until_within(rt, ENGINE_PATIENCE, "the end of the turn", |_| {
        let snapshot = host.session_snapshot();
        let session = host.chat(id).and_then(|chat| chat.session);
        let status = session.and_then(|session| Some(snapshot.timeline(&session)?.status().clone()));
        status == Some(ExecutionStatus::Idle) && host.pending_background_jobs() == 0
    });
}

/// Works in the folder of `machine`, which a later start opens by itself, and shows its chat.
fn in_the_folder(machine: &Machine, rt: &mut Runtime<WindowShell>) {
    go(rt, Surface::Workspace);
    if element(rt, "workspace/folder-input").is_some() {
        fill(rt, "workspace/folder-input", machine.world.directory().as_str());
        press(rt, "workspace/open-folder");
    }
    let open = |rt: &Runtime<WindowShell>| Some(host_of(rt).chat(id_of(rt))?.directory);
    until(rt, "the folder", |rt| open(rt) == Some(machine.world.directory()));
    go(rt, Surface::Conversation);
}

/// Picks the platform's model, and waits until a prompt can run on it. The list has the model as soon as the
/// platform's catalog does; until an engine registered it, a prompt stays in the composer.
fn choose_the_model(rt: &mut Runtime<WindowShell>) {
    choose(rt, "models/picker-option-platform", FLASH);
    until_within(rt, ENGINE_PATIENCE, "a model a prompt can run on", |rt| {
        host_of(rt).window_models(id_of(rt)).send_block.is_none()
    });
}

/// How many programs of installed connectors run now.
fn connector_programs() -> usize {
    tree().iter().filter(|process| process.command.contains("server.mjs")).count()
}

/// Installs the population the way a user does, with nothing of it in use, and signs in. One prompt has the
/// engine run each connector for the first and only time: from then on it knows what each has to offer.
fn fill_data_root(order: &Order) {
    let machine = machine(order, &RunningClock::start());
    let (host, activator) = machine.start();
    let mut rt = opened(host.open_window(Surface::Account).headless(VIEWPORT, Env::new(false, 2.0)));
    sign_in(&machine.world, &mut rt, "account/sign-in", SUBJECT);
    let layout = machine.world.root.compose().layout;
    for index in 0..order.plugins {
        host.install_package(&skill_package(&layout, &format!("plugin-{index}"))).unwrap();
    }
    for index in 0..order.connectors {
        let package = connector_package(
            &layout,
            runtime_of(&machine.install),
            &format!("connector-{index}"),
            &started_file(order),
        );
        host.install_package(&package).unwrap();
    }
    go(&mut rt, Surface::Models);
    press(&mut rt, "models/picker");
    for index in 0..order.providers {
        press(&mut rt, "models/custom-add");
        for (field, text) in [
            ("models/custom-id", format!("provider-{index}")),
            ("models/custom-name", format!("Provider {index}")),
            ("models/custom-url", format!("https://provider-{index}.example.test/v1")),
            ("models/custom-model", format!("model-{index}")),
            ("models/custom-key", format!("sk-{index}")),
        ] {
            fill(&mut rt, field, &text);
        }
        press(&mut rt, "models/custom-save");
        let saved = |host: &DesktopHost| host.models_snapshot().custom_providers.map_or(0, |list| list.entries().len());
        until(&mut rt, "the provider", |rt| {
            saved(host_of(rt)) == index + 1 && host_of(rt).pending_background_jobs() == 0
        });
    }
    until_within(&mut rt, ENGINE_PATIENCE, "the platform's models", |rt| {
        offers(rt, "models/picker-option-platform", FLASH).is_some()
    });
    choose_the_model(&mut rt);
    in_the_folder(&machine, &mut rt);
    machine.gateway.says_next("noted");
    Sent::press(&mut rt, MESSAGE);
    until_within(&mut rt, ENGINE_PATIENCE, "the answer", |rt| shows(rt, "noted"));
    let connection = activator.process(EnginePurpose::Interactive).unwrap().connection().unwrap().clone();
    let folder = machine.world.directory();
    until_within(&mut rt, ENGINE_PATIENCE, "every connector to be known and at rest", |_| {
        let known = |index| {
            let listed = connection.connector(&format!("connector-{index}"), Some(&folder)).unwrap();
            listed.is_some_and(|listed| listed.state == ConnectorState::Connected)
        };
        numbered(known) == order.connectors && connector_programs() == 0
    });
    idle(&mut rt, &host);
    let ran = std::fs::read_to_string(started_file(order)).unwrap_or_default();
    let ran: BTreeSet<_> = ran.lines().collect();
    assert_eq!(ran.len(), order.connectors, "each ran: {ran:?}");
    std::fs::remove_file(started_file(order)).ok();
    let report = host.shutdown(END);
    assert_eq!((report.owned_children_remaining, report.unconfirmed_work), (0, 0), "{report:?}");
    // The next process goes on with what is there.
    std::mem::forget(machine);
}

/// One prompt and when its parts happened, in milliseconds after the press.
struct Sent {
    pressed: Instant,
}

impl Sent {
    fn press(rt: &mut Runtime<WindowShell>, text: &str) -> Self {
        fill(rt, COMPOSER, text);
        let pressed = Instant::now();
        press_only(rt, "conversation/send");
        Self { pressed }
    }

    fn after(&self, at: Instant) -> f64 {
        at.duration_since(self.pressed).as_secs_f64() * 1_000.0
    }
}

/// Everything the run counted that has to be zero, and what each count is made of.
struct Counted {
    report: RuntimeInvariantReport,
    seen: Map<String, Value>,
}

impl Counted {
    fn add(&mut self, invariant: ZeroPerRun, what: &str, count: u64) {
        self.report = std::mem::take(&mut self.report).count(invariant, count);
        let parts = self.seen.entry(invariant.name()).or_insert_with(|| json!({}));
        parts[what] = json!(count);
    }
}

fn count(of: usize) -> u64 {
    u64::try_from(of).unwrap()
}

/// Programs among `processes` that belong to a service nobody asked for.
fn running(processes: &[Process], names: &[&str]) -> u64 {
    let named = |process: &&Process| {
        let command = process.command.to_ascii_lowercase();
        names.iter().any(|name| command.contains(name))
    };
    count(processes.iter().filter(named).count())
}

/// Counts what the processes of the application and the registry show of things the run does not use. The
/// engine is one process and the file executor it brings along (`execution-file-worker.js`).
fn count_unused(counted: &mut Counted, when: &str, host: &DesktopHost, machine: &Machine) {
    use ZeroPerRun as Z;
    let processes = tree();
    let entry = machine.install.entry.to_str().unwrap();
    let own = |process: &&Process| {
        process.pid == std::process::id()
            || process.command.contains(entry)
            || process.command.contains("execution-file-worker")
    };
    let registered = |kind| count(host.resource_states(kind).len());
    counted.add(
        Z::UnusedPluginProcesses,
        &format!("{when}: processes beside the engine"),
        count(processes.len() - processes.iter().filter(own).count()),
    );
    counted.add(
        Z::UnusedPluginProcesses,
        &format!("{when}: plugins and services"),
        registered(ResourceKind::Plugin) + registered(ResourceKind::Service),
    );
    counted.add(Z::UnusedConnections, &format!("{when}: connectors"), registered(ResourceKind::Connection));
    for (invariant, kind, names) in [
        (Z::UnusedOfficeProcesses, ResourceKind::Document, ["soffice", "office"].as_slice()),
        (Z::UnusedMediaProcesses, ResourceKind::Job, ["ffmpeg", "video-mcp"].as_slice()),
        (Z::UnusedDockerProcesses, ResourceKind::Container, ["docker", "containerd"].as_slice()),
    ] {
        counted.add(invariant, &format!("{when}: processes"), running(&processes, names));
        counted.add(invariant, &format!("{when}: resources"), registered(kind));
    }
}

/// How often the application asked the account's services, by request.
fn asked(machine: &Machine) -> Value {
    let mut lines = Map::new();
    for (line, _) in &machine.world.platform.state().asked {
        let times = lines.get(line).and_then(Value::as_u64).unwrap_or(0) + 1;
        lines.insert(line.clone(), json!(times));
    }
    Value::Object(lines)
}

/// When `milestone` was reached, in nanoseconds of the application's clock. The timeline counts from the
/// making of the host, and the engine's milestones are kept with their own instants as well: both together
/// say when that was.
fn mark_of(host: &DesktopHost, milestone: StartupMilestone) -> Option<u64> {
    let timeline = host.timeline();
    let engine = StartupMilestone::EngineHttpReady;
    let made = host.runtime_diagnostics().milestones().get(&engine)?.nanos() - timeline.elapsed_nanos(engine)?;
    Some(made + timeline.elapsed_nanos(milestone)?)
}

/// The connections one engine accepted since it was started, whether or not they are gone, and what opened them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EngineConnectionsSeen {
    accepted: u64,
    opened: EngineTraffic,
    bridge_checks: u64,
}

impl EngineConnectionsSeen {
    fn look(accepted: &mut Accepted, process: &ManagedEngineProcess) -> Self {
        let accepted = accepted.look().unwrap();
        Self { accepted, opened: process.connection().unwrap().traffic(), bridge_checks: process.bridge_checks() }
    }

    /// How many of them nothing explains. An error when the system saw fewer than were opened: then the looks
    /// missed some, and one more could have been among them.
    fn unexplained(&self) -> Result<u64, String> {
        let explained = self.opened.requests + self.opened.event_streams + self.bridge_checks;
        self.accepted.checked_sub(explained).ok_or_else(|| format!("fewer were seen than opened: {self:?}"))
    }

    /// Looks until everything is explained, for as long as a check of the bridge may still be on its way.
    fn settled(accepted: &mut Accepted, process: &ManagedEngineProcess) -> Self {
        let began = Instant::now();
        loop {
            let seen = Self::look(accepted, process);
            if seen.unexplained() == Ok(0) || began.elapsed() > WATCHED {
                return seen;
            }
        }
    }
}

/// How many of `there`, which are numbered from zero, there are.
fn numbered(there: impl Fn(usize) -> bool) -> usize {
    (0..).take_while(|index| there(*index)).count()
}

/// Starts on what is there, uses it, leaves it idle and ends it. Returns what was measured.
fn measure(order: &Order) -> (RuntimeInvariantReport, Value) {
    let clock = RunningClock::start();
    let spawned = order.spawned_at_ms;
    let since = |at: Instant| clock.since(spawned, at);
    let machine = machine(order, &clock);
    let stand_ins = Instant::now();
    let earlier = Earlier::look().unwrap();
    let (host, activator) = machine.start();
    let mut rt = host.open_window(Surface::Models).headless(VIEWPORT, Env::new(false, 2.0));
    rt.frame(0.0);
    let first_frame = Instant::now();
    let scans_at_first_frame = host.manifest_scans();
    // The first press in the window a start opens, and the frame that shows the page it asked for. What the
    // start still brings back in the background is not waited for: a user does not either.
    press_only(&mut rt, Surface::Settings.tab_key());
    let input_ready = Instant::now();
    assert_eq!(host.window(id_of(&rt)).unwrap().surface, Surface::Settings);
    // The engine is asked for as soon as that is read, and nobody waits for it either.
    until(&mut rt, "the restore", |rt| host_of(rt).schedule_l2_restore());
    let restored = Instant::now();
    until_within(&mut rt, ENGINE_PATIENCE, "the engine", |_| {
        activator.process(EnginePurpose::Interactive).is_some_and(|process| process.connection().is_some())
    });
    until(&mut rt, "what it is asked first", |rt| host_of(rt).pending_background_jobs() == 0);
    let scans_at_restore = host.manifest_scans();

    let mut counted = Counted { report: RuntimeInvariantReport::default(), seen: Map::new() };
    let watched = Instant::now();
    until(&mut rt, "the watch of the settled start", |_| watched.elapsed() >= WATCHED);
    let settled = resources();
    count_unused(&mut counted, "settled", &host, &machine);
    let asked_settled = asked(&machine);
    let account = |host: &DesktopHost| (account_of(host), host.account_snapshot().unwrap().epoch);
    let signed_in = account(&host);
    assert_eq!(signed_in.0.as_deref(), Some(SUBJECT), "the start brought the sign-in back");

    // The picker shows the catalog the last engine left at once.
    assert_eq!(engine_asked_for(&host), [ActivationReason::Prewarm], "nothing so far needed an engine");
    go(&mut rt, Surface::Models);
    let picker = Instant::now();
    press_only(&mut rt, "models/picker");
    until_within(&mut rt, ENGINE_PATIENCE, "the platform's models", |rt| {
        offers(rt, "models/picker-option-platform", FLASH).is_some()
    });
    let offered = Instant::now();
    let process = activator.process(EnginePurpose::Interactive).unwrap();
    assert!(tree().iter().any(|one| one.pid == process.pid()), "the engine is a child of the application");
    let port = port_of(&process);
    let mut engine_accepted = Accepted::by(port, earlier);
    engine_accepted.look().unwrap();
    choose_the_model(&mut rt);
    in_the_folder(&machine, &mut rt);

    // The first message of this start. The model answers at once.
    machine.gateway.says_next("answer one");
    let first = Sent::press(&mut rt, MESSAGE);
    until_within(&mut rt, ENGINE_PATIENCE, "the first answer", |rt| shows(rt, "answer one"));
    let answered = Instant::now();
    idle(&mut rt, &host);
    engine_accepted.look().unwrap();
    let after = |from: Instant, milestone| {
        let from = u64::try_from(from.duration_since(clock.origin).as_nanos()).unwrap();
        mark_of(&host, milestone).map(|at| Duration::from_nanos(at.checked_sub(from).unwrap()).as_secs_f64() * 1_000.0)
    };

    // The same tool twice, without a permission to wait for. The model's request that asks for it is
    // answered at once, and the next one brings what the tool said.
    let mut tools = Vec::new();
    for (index, call) in ["call_first", "call_repeat"].into_iter().enumerate() {
        machine.gateway.calls_next(call, "shell", &json!({ "command": TOOL, "description": "say the time" }));
        let end = format!("answer after {call}");
        machine.gateway.says_next(&end);
        Sent::press(&mut rt, "what time is it");
        until_within(&mut rt, ENGINE_PATIENCE, &end, |rt| shows(rt, &end));
        idle(&mut rt, &host);
        engine_accepted.look().unwrap();
        let turns = machine.gateway.turns();
        let [requested, completed] = turns.last_chunk().unwrap();
        let said = completed.texts("tool").pop().unwrap();
        let began: f64 = said.trim().parse().unwrap_or_else(|_| panic!("the tool said {said:?}"));
        let at = |call: &ModelCall| clock.origin_ms + call.at.duration_since(clock.origin).as_secs_f64() * 1_000.0;
        assert_eq!(turns.len(), 3 + 2 * index);
        tools.push((began * 1_000.0 - at(requested), at(completed) - began * 1_000.0));
    }

    let working = resources();
    let is_installed = |id: &str| host.package_state(&pid(id), &InstallScope::Global).is_some();
    let installed = json!({
        "plugins": numbered(|index| is_installed(&format!("acme:plugin-{index}"))),
        "connectors": numbered(|index| is_installed(&format!("acme:connector-{index}"))),
        "providers": host.models_snapshot().custom_providers.map_or(0, |list| list.entries().len()),
    });
    let preinstalled = preinstalled(&machine);
    let there: Vec<_> = preinstalled.iter().filter(|id| is_installed(id)).collect();
    let handle = process.connection().unwrap();
    let known = numbered(|index| matches!(handle.connector(&format!("connector-{index}"), None), Ok(Some(_))));
    count_unused(&mut counted, "working", &host, &machine);
    let live = count(connections_to(port).len());
    let engine_seen = EngineConnectionsSeen::settled(&mut engine_accepted, &process);
    drop(process);
    let started = std::fs::read_to_string(started_file(order)).unwrap_or_default().lines().count();
    let diagnostics = host.runtime_diagnostics();
    let engines = diagnostics.activations().iter().filter(|entry| entry.kind == Some(ResourceKind::Engine)).count();
    let manifest_scans = host.manifest_scans();
    let dialled = machine.world.upstream.dialled.lock().unwrap().clone();
    {
        use ZeroPerRun as Z;
        counted.add(Z::UnusedPluginBlockingLoads, "manifests read before the first frame", scans_at_first_frame);
        counted.add(Z::UnusedPluginBlockingLoads, "starts nobody asked for", diagnostics.unintended_activations());
        counted.add(Z::UnusedPluginProcesses, "connector programs that ran", count(started));
        counted.add(Z::UnusedConnections, "tunnels out of this computer", count(dialled.len()));
        let refused = machine.world.network.refused.lock().unwrap().len();
        counted.add(Z::UnusedConnections, "requests to anywhere else", count(refused));
        counted.add(Z::DuplicateSharedStarts, "engines beyond the first", count(engines).saturating_sub(1));
        let unexplained = engine_seen.unexplained().unwrap();
        counted.add(Z::UnusedConnections, "to the engine, for no request, stream or check", unexplained);
        counted.add(Z::DuplicateSharedConnections, "streams open at once beyond the first", live.saturating_sub(1));
        let streams = engine_seen.opened.event_streams;
        counted.add(Z::DuplicateSharedConnections, "streams ever opened beyond the first", streams.saturating_sub(1));
        let read_since = manifest_scans - scans_at_restore;
        counted.add(Z::FullManifestScansPerSend, "manifests read after the start", read_since);
    }

    // Nobody uses the engine for longer than its limit.
    let asked_keys = machine.world.keys.asked();
    let [http, extension, admitted] = [
        (restored, StartupMilestone::EngineHttpReady),
        (restored, StartupMilestone::ExtensionActivated),
        (first.pressed, StartupMilestone::FirstMessageAdmitted),
    ]
    .map(|(from, milestone)| {
        (mark_of(&host, milestone).map(|at| clock.since_mark(spawned, at)), after(from, milestone))
    });
    clock.skipped_millis.fetch_add(IDLE_MILLIS, Ordering::SeqCst);
    until_within(&mut rt, ENGINE_PATIENCE, "the idle stop", |rt| {
        host_of(rt).resource_states(ResourceKind::Engine).iter().all(|state| *state == RuntimeState::Dormant)
    });
    let reclaimed = resources();
    // Nothing asks the model any more.
    let gateway = machine.gateway.traffic();
    counted.add(ZeroPerRun::UnusedConnections, "to the gateway, for no request and no tunnel", gateway.unexplained());
    let kept = account(&host) == signed_in && host.window_models(id_of(&rt)).send_block.is_none();
    counted.add(ZeroPerRun::IdleAuthorizationLoss, "sign-ins lost", u64::from(!kept));
    let keys_again = count(machine.world.keys.asked() - asked_keys);
    counted.add(ZeroPerRun::IdleAuthorizationLoss, "keys asked for again", keys_again);
    count_unused(&mut counted, "idle", &host, &machine);
    counted.add(ZeroPerRun::UiSyncNetwork, "requests on the frame thread", diagnostics.frame().sync_network());
    counted.add(ZeroPerRun::UiBlockingIo, "blocking calls on the frame thread", diagnostics.frame().blocking_io());
    let asked_all = asked(&machine);
    let releases: u64 = diagnostics.stops().values().sum();

    drop(rt);
    let ending = Instant::now();
    let report = host.shutdown(END);
    let ended = ending.elapsed().as_secs_f64() * 1_000.0;
    let left = tree().len() - 1 + machine.engine_processes().len();
    counted.add(ZeroPerRun::OwnedChildrenAfterExit, "reported", count(report.owned_children_remaining));
    counted.add(ZeroPerRun::OwnedChildrenAfterExit, "listed by the system", count(left));

    let model = machine.gateway.turns();
    // Said by the engine, by its own clock; a step it was not whole on is no measurement.
    let steps = diagnostics.engine_permissions();
    let whole = || steps.iter().map(|(_, step)| step).filter(|step| step.outcome == PermissionOutcome::Ok);
    let engine_permission = json!({
        "modelSteps": model.len(),
        "contested": diagnostics.contested_engine_permissions(),
        "stepsMs": whole().map(|step| Duration::from_micros(step.duration_us).as_secs_f64() * 1e3).collect::<Vec<_>>(),
        "cacheResults": whole().map(|step| format!("{:?}", step.cache).to_lowercase()).collect::<Vec<_>>(),
    });
    let measured = json!({
        "engine": { "source": machine.source, "entry": machine.install.entry },
        "population": { "plugins": order.plugins, "connectors": order.connectors, "providers": order.providers },
        "preinstalled": preinstalled,
        // What the application had, and what the engine and the packages themselves say of it.
        "found": {
            "installed": installed,
            "preinstalled": there,
            "connectorsKnownToTheEngine": known,
            "connectorsStarted": started,
        },
        // Milliseconds after `ProcessEntry`.
        "milestones": {
            "ProcessEntry": 0,
            "StandInsReady": since(stand_ins),
            "FirstFrame": since(first_frame),
            "InputReady": since(input_ready),
            "Restored": since(restored),
            "PickerOpened": since(picker),
            "ModelsOffered": since(offered),
            "SendRequested": since(first.pressed),
            "EngineHttpReady": http.0,
            "ExtensionActivated": extension.0,
            "FirstMessageAdmitted": admitted.0,
            "ModelServerAsked": since(model[0].at),
            "FirstAnswerShown": since(answered),
        },
        // Between what the application itself noted, or what this program did to it.
        "durationsMs": {
            "frame": since(first_frame),
            "interactive": since(input_ready),
            "engineHttpReady": http.1,
            "extensionActivated": extension.1,
            "modelsOffered": offered.duration_since(picker).as_secs_f64() * 1_000.0,
            "admission": admitted.1,
            "shutdown": ended,
        },
        // Begins or ends where the engine is: seen by the model server when it had read a request, or said by
        // the command itself. `SPANS` in `scripts/native-package/benchmarks.ts` says what each stands for.
        "loopbackObservedMs": {
            "sendToModelServerObservedMs": first.after(model[0].at),
            "firstModelRequestToToolProcessObservedMs": tools[0].0,
            "firstToolProcessToNextModelObservedMs": tools[0].1,
            "repeatModelRequestToToolProcessObservedMs": tools[1].0,
            "repeatToolProcessToNextModelObservedMs": tools[1].1,
        },
        "enginePermission": engine_permission,
        "resources": { "settled": settled, "working": working, "idle": reclaimed },
        "counters": {
            // Steps the engine took with its tools as it had them.
            "snapshotHits": whole().filter(|step| step.cache == PermissionCache::Hit).count(),
            "manifestScans": manifest_scans,
            "releases": releases,
        },
        "requests": { "untilSettled": asked_settled, "all": asked_all, "model": machine.gateway.calls() },
        // What started for one of the reasons that are counted on their own.
        "separateReasons": diagnostics
            .separate_activations()
            .iter()
            .map(|(reason, times)| (format!("{reason:?}"), json!(times)))
            .collect::<Map<_, _>>(),
        // From the start of each server until the work was done, whatever had ended by then.
        "connections": {
            "engine": {
                "accepted": engine_seen.accepted,
                "requests": engine_seen.opened.requests,
                "eventStreams": engine_seen.opened.event_streams,
                "bridgeChecks": engine_seen.bridge_checks,
                "openWhileWorking": live,
            },
            "gateway": {
                "accepted": gateway.accepted,
                "requests": gateway.requests,
                "tunnels": gateway.tunnels,
            },
        },
        "zeroPerRun": ZeroPerRun::ALL
            .map(|invariant| (invariant.name(), json!(counted.report.observed(invariant))))
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>(),
        "zeroPerRunParts": counted.seen,
    });
    drop(activator);
    std::mem::forget(machine);
    (counted.report, measured)
}

#[test]
fn a_failed_look_at_the_sockets_is_an_error_and_not_zero() {
    // What `lsof -nP -p 71,72 -FpftPnT` said on macOS 26, cut to one file of each kind.
    let listed = "p71\nfcwd\ntDIR\nn/private/tmp\nf5\ntunix\nn->0x37c6\nf9\ntIPv4\nPTCP\nn127.0.0.1:50001->127.0.0.1:50000\nTST=ESTABLISHED\nTQR=0\nTQS=0\nf11\ntIPv4\nPTCP\nn127.0.0.1:50000\nTST=LISTEN\np72\nfcwd\ntDIR\nn/\n";
    let found = sockets_in(true, listed, &[71, 72]).unwrap();
    let ends = ["127.0.0.1:50001", "127.0.0.1:50000"].map(String::from);
    assert_eq!((found.len(), found[0].process, found[0].is_established()), (1, 71, true));
    assert_eq!((&found[0].descriptor[..], &found[0].ends), ("9", &ends));
    // It ends with 1 for a process that is gone, and says nothing about one it may not look into.
    for (succeeded, listed, asked) in [
        (false, "", vec![71]),
        (false, listed, vec![71, 72]),
        (true, "", vec![71]),
        (true, listed, vec![71, 72, 73]),
        (true, "p71\nf9\ntIPv4\nPTCP\nn127.0.0.1:1->127.0.0.1:2\n", vec![71]),
        (true, "pnobody\n", vec![71]),
    ] {
        sockets_in(succeeded, listed, &asked).unwrap_err();
    }
    let mut gone = Command::new("/usr/bin/true").spawn().unwrap();
    gone.wait().unwrap();
    sockets_of(&[std::process::id(), gone.id()]).unwrap_err();

    let head = "Active Internet connections (including servers)\nProto Recv-Q Send-Q  Local Address  Foreign Address  (state)\n";
    let listed =
        format!("{head}tcp4 0 0 127.0.0.1.50000 127.0.0.1.50001 TIME_WAIT\ntcp4 0 0 127.0.0.1.50000 *.* LISTEN\n");
    assert_eq!(port_pairs_in(true, &listed), Ok(BTreeSet::from([[50000, 50001]])));
    for (succeeded, listed) in [(false, &listed[..]), (true, ""), (true, "tcp4\n"), (true, &format!("{head}tcp4\n"))] {
        port_pairs_in(succeeded, listed).unwrap_err();
    }
}

#[test]
fn a_connection_that_came_and_went_between_two_looks_is_counted() {
    let earlier = Earlier::look().unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    let connect = || (TcpStream::connect(address).unwrap(), server.accept().unwrap());
    let mut accepted = Accepted::by(address.port(), earlier);
    assert_eq!(accepted.look(), Ok(0));
    let _stream = connect();
    let request = connect();
    drop(request);
    assert_eq!(accepted.look(), Ok(2));
    let opened = EngineTraffic { requests: 1, event_streams: 1 };
    let seen = |accepted| EngineConnectionsSeen { accepted, opened, bridge_checks: 0 };
    assert_eq!(seen(2).unexplained(), Ok(0));

    // One more that is gone before anybody looks, and that a look at what is open does not show.
    drop(connect());
    assert_eq!(connections_to(address.port()).len(), 1);
    assert_eq!(seen(accepted.look().unwrap()).unexplained(), Ok(1));
    // Fewer than were opened: the looks missed some, so nothing is known.
    seen(1).unexplained().unwrap_err();
    let mut long_ago = Earlier::look().unwrap();
    long_ago.at = long_ago.at.checked_sub(Duration::from_secs(600)).unwrap();
    Accepted::by(address.port(), long_ago).look().unwrap_err();
}

/// The system goes on listing a connection that ended, and gives the port of its client to the next server.
#[test]
fn an_old_connection_whose_client_had_the_port_of_the_server_is_not_one_to_it() {
    let earlier = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(earlier.local_addr().unwrap()).unwrap();
    let address = client.local_addr().unwrap();
    // The server ends it first, so its end is the one that stays listed, and the port of the client is free.
    drop(earlier.accept().unwrap());
    drop(client);

    let before = Earlier::look().unwrap();
    let server = TcpListener::bind(address).unwrap();
    let mut accepted = Accepted::by(address.port(), before);
    assert_eq!(accepted.look(), Ok(0));
    let _stream = (TcpStream::connect(address).unwrap(), server.accept().unwrap());
    assert_eq!(accepted.look(), Ok(1));
}

#[test]
fn a_run_measures_every_duration_and_counts_every_invariant_as_zero() {
    if let Ok(order) = std::env::var(RUN) {
        let order: Order = serde_json::from_str(&order).unwrap();
        match order.step {
            Step::Fill => fill_data_root(&order),
            Step::Measure => println!("{MEASURED}{}", measure(&order).1),
        }
        return;
    }
    let folder = TempRoot::new("t25", BuildChannel::Dev);
    let order = Order {
        step: Step::Fill,
        folder: folder.path.clone(),
        plugins: 3,
        connectors: 2,
        providers: 2,
        starts: 0,
        spawned_at_ms: epoch_ms(),
    };
    fill_data_root(&order);
    let (report, measured) = measure(&Order { starts: 1, spawned_at_ms: epoch_ms(), ..order });
    assert_eq!(report.verify(), Ok(()), "{:#}", measured["zeroPerRunParts"]);
    for spans in ["durationsMs", "loopbackObservedMs"] {
        for (name, value) in measured[spans].as_object().unwrap() {
            assert!(value.as_f64().is_some_and(|value| value >= 0.0), "{name}: {value}");
        }
    }
    let installed = json!({ "plugins": 3, "connectors": 2, "providers": 2 });
    let preinstalled = &measured["preinstalled"];
    let found = json!({
        "installed": installed,
        "preinstalled": preinstalled,
        "connectorsKnownToTheEngine": 2,
        "connectorsStarted": 0,
    });
    assert_eq!(measured["found"], found);
    assert_eq!(measured["connections"]["engine"]["eventStreams"], json!(1));
    let packages = 3 + 2 + preinstalled.as_array().unwrap().len();
    assert_eq!(measured["counters"]["manifestScans"], json!(packages), "each package is read once");
    let engine = &measured["enginePermission"];
    println!("engine.permission.v1: {engine}");
    let steps = engine["stepsMs"].as_array().unwrap();
    assert_eq!((json!(steps.len()), &engine["contested"]), (engine["modelSteps"].clone(), &json!(0)), "{engine}");
    assert!(steps.iter().all(|took| took.as_f64().is_some_and(|took| took > 0.0)), "{engine}");
}
