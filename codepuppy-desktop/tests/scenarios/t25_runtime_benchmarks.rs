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
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use candidate::*;
use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_contracts::layout::BuildChannel;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::runtime::RuntimeState;
use codepuppy_contracts::telemetry::StartupMilestone;
use codepuppy_desktop::runtime::{ResourceKind, RuntimeInvariantReport, ZeroPerRun};
use codepuppy_desktop::{DesktopHost, Surface, WindowShell};
use codepuppy_session::timeline::ExecutionStatus;
use codepuppy_ui::host::{Env, Runtime};
use entrypoints::*;
use feature_conversation::COMPOSER;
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

/// The connections `processes` hold, each once although both of its ends may be theirs.
fn connections_of(processes: &[Process]) -> BTreeSet<[String; 2]> {
    let pids = processes.iter().map(|process| process.pid.to_string()).collect::<Vec<_>>().join(",");
    let listed = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-a", "-p", &pids, "-iTCP", "-sTCP:ESTABLISHED", "-Fn"])
        .output()
        .unwrap();
    let mut found = BTreeSet::new();
    for line in String::from_utf8_lossy(&listed.stdout).lines() {
        if let Some((from, to)) = line.strip_prefix('n').and_then(|name| name.split_once("->")) {
            let mut ends = [from.to_owned(), to.to_owned()];
            ends.sort();
            found.insert(ends);
        }
    }
    found
}

fn resources() -> Value {
    let processes = tree();
    json!({
        "treeMemoryBytes": processes.iter().map(|process| process.resident_bytes).sum::<u64>(),
        "cpuTimeMs": processes.iter().map(|process| process.cpu_ms).sum::<f64>(),
        "processCount": processes.len(),
        "connectionCount": connections_of(&processes).len(),
    })
}

// ── the run ─────────────────────────────────────────────────────────────────────────────────

/// The computer of `order`: the same data root, folder and key store in every process.
fn machine(order: &Order, clock: &Arc<RunningClock>) -> Machine {
    let at = |name: &str| TempRoot { path: order.folder.join(name), channel: BuildChannel::Dev };
    let world = World::over(at("data"), at("work"), CountingKeys::lasting());
    Machine::over(world, clock.clone(), order.starts)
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

/// Installs the population the way a user does, with nothing of it in use, and signs in.
fn fill_data_root(order: &Order) {
    let machine = machine(order, &RunningClock::start());
    let (host, _activator) = machine.start();
    let mut rt = opened(host.open_window(Surface::Account).headless(VIEWPORT, Env::new(false, 2.0)));
    sign_in(&machine.world, &mut rt, "account/sign-in", SUBJECT);
    let layout = machine.world.root.compose().layout;
    for index in 0..order.plugins {
        host.install_package(&skill_package(&layout, &format!("plugin-{index}"))).unwrap();
    }
    for index in 0..order.connectors {
        let package = connector_package(&layout, &format!("connector-{index}"), &started_file(order));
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

/// Starts on what is there, uses it, leaves it idle and ends it. Returns what was measured.
fn measure(order: &Order) -> (RuntimeInvariantReport, Value) {
    let clock = RunningClock::start();
    let spawned = order.spawned_at_ms;
    let since = |at: Instant| clock.since(spawned, at);
    let machine = machine(order, &clock);
    let stand_ins = Instant::now();
    let (host, activator) = machine.start();
    let mut rt = host.open_window(Surface::Models).headless(VIEWPORT, Env::new(false, 2.0));
    rt.frame(0.0);
    let first_frame = Instant::now();
    let scans_at_first_frame = host.capability_counters().manifest_scans;
    // The first press in the window a start opens, and the frame that shows the page it asked for. What the
    // start still brings back in the background is not waited for: a user does not either.
    press_only(&mut rt, Surface::Settings.tab_key());
    let input_ready = Instant::now();
    assert_eq!(host.window(id_of(&rt)).unwrap().surface, Surface::Settings);
    until(&mut rt, "the restore", |rt| host_of(rt).schedule_l2_restore() && host_of(rt).pending_background_jobs() == 0);
    let restored = Instant::now();

    let mut counted = Counted { report: RuntimeInvariantReport::default(), seen: Map::new() };
    let watched = Instant::now();
    until(&mut rt, "the watch of the settled start", |_| watched.elapsed() >= WATCHED);
    let settled = resources();
    count_unused(&mut counted, "settled", &host, &machine);
    let asked_settled = asked(&machine);
    let account = |host: &DesktopHost| (account_of(host), host.account_snapshot().unwrap().epoch);
    let signed_in = account(&host);
    assert_eq!(signed_in.0.as_deref(), Some(SUBJECT), "the start brought the sign-in back");

    // A start remembers neither the chosen model nor the last folder. The picker is what needs the engine
    // first: only an engine says which models there are, so opening it bears the engine's start.
    assert_eq!(host.resource_states(ResourceKind::Engine), [], "nothing so far needed an engine");
    go(&mut rt, Surface::Models);
    let picker = Instant::now();
    press_only(&mut rt, "models/picker");
    until_within(&mut rt, ENGINE_PATIENCE, "the platform's models", |rt| {
        offers(rt, "models/picker-option-platform", FLASH).is_some()
    });
    let offered = Instant::now();
    choose(&mut rt, "models/picker-option-platform", FLASH);
    go(&mut rt, Surface::Workspace);
    fill(&mut rt, "workspace/folder-input", machine.world.directory().as_str());
    press(&mut rt, "workspace/choose");
    until(&mut rt, "the folder", |rt| host_of(rt).chat(id_of(rt)).is_some());
    go(&mut rt, Surface::Conversation);

    // The first message of this start. The model answers at once.
    machine.gateway.says_next("answer one");
    let first = Sent::press(&mut rt, MESSAGE);
    until_within(&mut rt, ENGINE_PATIENCE, "the first answer", |rt| shows(rt, "answer one"));
    let answered = Instant::now();
    idle(&mut rt, &host);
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
        let turns = machine.gateway.turns();
        let [requested, completed] = turns.last_chunk().unwrap();
        let said = completed.texts("tool").pop().unwrap();
        let began: f64 = said.trim().parse().unwrap_or_else(|_| panic!("the tool said {said:?}"));
        let requested_ms = clock.origin_ms + requested.at.duration_since(clock.origin).as_secs_f64() * 1_000.0;
        let completed_ms = completed.at.duration_since(requested.at).as_secs_f64() * 1_000.0;
        assert_eq!(turns.len(), 3 + 2 * index);
        tools.push((began * 1_000.0 - requested_ms, completed_ms));
    }

    let working = resources();
    let process = activator.process(EnginePurpose::Interactive).unwrap();
    assert!(tree().iter().any(|one| one.pid == process.pid()), "the engine is a child of the application");
    let port = port_of(&process);
    let handle = process.connection().unwrap().clone();
    let known = (0..order.connectors)
        .filter(|index| matches!(handle.connector(&format!("connector-{index}"), None), Ok(Some(_))))
        .count();
    drop((handle, process));
    count_unused(&mut counted, "working", &host, &machine);
    let started = std::fs::read_to_string(started_file(order)).unwrap_or_default().lines().count();
    let diagnostics = host.runtime_diagnostics();
    let engines = diagnostics.activations().iter().filter(|entry| entry.kind == Some(ResourceKind::Engine)).count();
    let counters = host.capability_counters();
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
        let streams = count(connections_to(port).len());
        counted.add(Z::DuplicateSharedConnections, "event streams beyond the first", streams.saturating_sub(1));
        counted.add(Z::FullManifestScansPerSend, "full scans in sends", counters.full_scans_in_sends);
        let read_by_sends = counters.manifest_scans - count(order.plugins + order.connectors);
        counted.add(Z::FullManifestScansPerSend, "manifests read more than once", read_by_sends);
    }

    // Nobody uses the engine for longer than its limit.
    let asked_keys = machine.world.keys.asked();
    let [http, extension, admitted] = [
        (picker, StartupMilestone::EngineHttpReady),
        (picker, StartupMilestone::ExtensionActivated),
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
    let kept = account(&host) == signed_in && host.models_snapshot().send_block.is_none();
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

    let contexts: Vec<f64> = diagnostics
        .permission_contexts()
        .iter()
        .map(|nanos| Duration::from_nanos(*nanos).as_secs_f64() * 1e3)
        .collect();
    let model = machine.gateway.turns();
    let measured = json!({
        "engine": { "source": machine.source, "entry": machine.install.entry },
        "population": { "plugins": order.plugins, "connectors": order.connectors, "providers": order.providers },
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
            "BeforeModelDispatch": since(model[0].at),
            "FirstAnswerShown": since(answered),
        },
        "durationsMs": {
            "frame": since(first_frame),
            "interactive": since(input_ready),
            "engineHttpReady": http.1,
            "extensionActivated": extension.1,
            "modelsOffered": offered.duration_since(picker).as_secs_f64() * 1_000.0,
            "admission": admitted.1,
            "localBeforeModel": first.after(model[0].at),
            "permissionContext": contexts[0],
            "firstToolAcquire": tools[0].0,
            "firstTool": tools[0].1,
            "repeatToolAcquire": tools[1].0,
            "repeatTool": tools[1].1,
            "shutdown": ended,
        },
        "permissionContextsMs": contexts,
        "resources": { "settled": settled, "working": working, "idle": reclaimed },
        "counters": {
            "snapshotHits": counters.snapshot_hits,
            "manifestScans": counters.manifest_scans,
            "releases": releases,
        },
        "requests": { "untilSettled": asked_settled, "all": asked_all, "model": machine.gateway.calls() },
        // What started for one of the reasons that are counted on their own.
        "separateReasons": diagnostics
            .separate_activations()
            .iter()
            .map(|(reason, times)| (format!("{reason:?}"), json!(times)))
            .collect::<Map<_, _>>(),
        "connectorsKnownToTheEngine": known,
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
    for (name, value) in measured["durationsMs"].as_object().unwrap() {
        assert!(value.as_f64().is_some_and(|value| value >= 0.0), "{name}: {value}");
    }
    assert_eq!(measured["counters"]["manifestScans"], json!(5), "each package is read once");
}
