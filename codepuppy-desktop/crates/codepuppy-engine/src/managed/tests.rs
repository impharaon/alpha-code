//! Live tests: real child processes, real pipes and real sockets. `fixtures/protocol-engine.mjs`
//! speaks the engine's protocol; `fixtures/tree-engine.ts` runs the engine of this repository.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use codepuppy_automation::{AutomationEnginePort, StageRequest, StagedProbe, TurnOutcome};
use codepuppy_contracts::entities::{
    ApprovalRequestId, AutomationId, AutomationRunId, HostCodeAttemptId, MessageId, PreviewResourceRef, SessionId,
    StagedPromptRef,
};
use codepuppy_contracts::models::{EngineModelFacts, EngineModelRef, ModelId, ProviderId};
use codepuppy_contracts::pipe_frame::{ControlEnvelopeHeader, PipeFrame, StreamCloseReason};
use codepuppy_contracts::primitives::{AmbiguousCause, EpochFence, MutationFailure, Redacted, UtcTimestamp};
use codepuppy_contracts::session::{
    DefiniteSendError, PromptAdmission, PromptDelivery, PromptSubmissionSnapshot, SendFailure,
};
use codepuppy_models::RegistrationSource;
use codepuppy_permissions::unfence::UnfenceRefusal;
use codepuppy_permissions::{ApprovalReplyPort, DomainError as PermissionError};
use codepuppy_platform::{PackageLease, ProcessSpec, SystemClock};
use codepuppy_session::timeline::{PartPayload, TextPart, TimelineEvent};
use codepuppy_session::{
    CallKind, ChatLeft, ChatNews, ChatWaits, EngineControl, EngineControlPort, NewsOfChat, PromptReconcilePort,
    PromptTransportPort, ReconcileOutcome, SlashCall,
};
use serde_json::{Value, json};

use super::*;
use crate::client::{EngineHttpClient, EngineRequest};
use crate::connection::{ConnectionPhase, StopAuthority};
use crate::connector_runtime::{ConnectorFault, ConnectorQuestion, ViewDocument, ViewOwner};
use crate::multiplexer::{MuxError, RequestOutcome, SettleReason};
use crate::ports::LiveEngineRegistrationSource;
use crate::sidecar_wire::tests::{PASS, bootstrap_input, connector_ways, storage};
use crate::sidecar_wire::{
    CloudAccessReply, CloudAccessState, ConnectorWays, CredentialRefEntry, CredentialUse, CredentialsReply,
    CredentialsSnapshot, EgressProxyEnv, EngineHeartbeat, EngineReload, ExtPluginPaths, HostCodeBeginReply,
    HostCodeError, HostReply, HubInstallReply, HubRequestRecord, HubRequestReply, HubView, HubViewReply, JsonDocument,
    NativeFileSyncFailure, NativeFileSyncReply, NetworkActivityReply, PackageManagerReply, PermissionCache,
    PermissionOutcome, ReloadOutcome, ReloadReport, SidecarInbound, SkillConsentCommand, SkillConsentFailure,
    SkillConsentReply, UnattendedSession, UnfenceReply, VideoUnderstandReply, kind,
};
use crate::sse::EngineLiveNotification;
use crate::test_support::{LoopbackServer, Reply, eventually};

const SOON: Duration = Duration::from_secs(30);

// ── the bench ───────────────────────────────────────────────────────────────────────────────

fn on_path(program: &str) -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH");
    let found = std::env::split_paths(&path).map(|folder| folder.join(program)).find(|file| file.is_file());
    found.unwrap_or_else(|| panic!("the live tests need `{program}` on PATH"))
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/managed/fixtures").join(name)
}

/// One inline credential.
fn credentials(value: &str) -> CredentialsTable {
    let value = Redacted::new(value.to_owned());
    CredentialsTable::new(vec![CredentialRefEntry::new("/u/key", value, CredentialUse::Inline).unwrap()]).unwrap()
}

/// A start of the protocol server with everything below `root`.
pub(super) fn spec(root: &str) -> ManagedEngineSpec {
    let mut bootstrap = bootstrap_input();
    bootstrap.paths.user_data = root.to_owned();
    bootstrap.paths.initial_directory = format!("{root}/repo");
    bootstrap.paths.engine_storage = storage(root);
    bootstrap.egress_proxy_port = None;
    ManagedEngineSpec {
        runtime: ManagedNodeRuntime::Node("node".into()),
        entry: fixture("protocol-engine.mjs"),
        root_mark: "codepuppy-root:test".into(),
        home: format!("{root}/home").into(),
        working_directory: root.into(),
        generation: EngineGeneration::new(1),
        account_epoch: AccountEpoch::new(2),
        bootstrap,
        egress_credential: None,
        package_manager_environment: PackageManagerEnvironment::default(),
        connector_ways: ConnectorWays::default(),
        credentials: credentials("first-key"),
        fence_required: false,
        seatbelt_profile: None,
        fence_runtime: None,
        default_directory: Some(CanonicalDirectory::new("/work/repo").unwrap()),
        timeouts: ClientTimeouts { answer: Duration::from_secs(5), ..ClientTimeouts::DEFAULT },
        limits: ManagedLimits { start: Duration::from_secs(20), drain: Duration::from_secs(5) },
    }
}

/// The host side the desktop would provide.
#[derive(Default)]
struct Host {
    /// Keep requests instead of answering them.
    holds: AtomicBool,
    held: Mutex<Vec<SidecarReply>>,
    received: Mutex<Vec<SidecarInbound>>,
    beats: Mutex<Vec<EngineHeartbeat>>,
    streams: Mutex<Vec<EngineStreamChannel>>,
    steps: Mutex<Vec<(EngineGeneration, PermissionStep)>>,
    /// What an engine says, and whether its stream had closed by the time it is known to have ended.
    events: Mutex<Option<EngineEventStream>>,
    ended: Mutex<Vec<(EngineGeneration, bool)>>,
    lost: Mutex<Vec<EngineLost>>,
    printed: Mutex<Vec<(EngineGeneration, String)>>,
    /// The credentials that count now.
    table: Mutex<Option<CredentialsTable>>,
}

impl SidecarHost for Host {
    fn printed(&self, generation: EngineGeneration, line: &str) {
        lock(&self.printed).push((generation, line.to_owned()));
    }

    fn receive(&self, call: SidecarCall) {
        let Some(reply) = call.reply else {
            return match call.message {
                SidecarInbound::Heartbeat(beat) => lock(&self.beats).push(beat),
                message => lock(&self.received).push(message),
            };
        };
        let answer = match &call.message {
            SidecarInbound::Credentials => HostReply::Credentials(
                lock(&self.table).clone().map_or(CredentialsReply::Unavailable, CredentialsReply::Current),
            ),
            SidecarInbound::Unfence(request) => HostReply::Unfence(UnfenceReply(if request.call_id == "call_1" {
                Ok(())
            } else {
                Err(UnfenceRefusal::Undeclared)
            })),
            SidecarInbound::NetworkActivity(report) => {
                HostReply::NetworkActivity(NetworkActivityReply { seq: report.seq, ok: true })
            }
            SidecarInbound::HubInstall(_) => HostReply::HubInstall(HubInstallReply::ACCEPTED),
            SidecarInbound::HubRequest(asked) => {
                let record = HubRequestRecord::submitted(asked.request_id.clone(), "Git".into());
                HostReply::HubRequest(HubRequestReply::Known { record: Some(record) })
            }
            SidecarInbound::SkillConsent(_) => {
                HostReply::SkillConsent(SkillConsentReply::failed(SkillConsentFailure::StoreUnavailable))
            }
            SidecarInbound::VideoUnderstand(_) => {
                HostReply::VideoUnderstand(VideoUnderstandReply::failed("unavailable"))
            }
            SidecarInbound::PackageManager(_) => {
                let lease = PackageLease {
                    execution_id: "e".into(),
                    nodes: Vec::new(),
                    awaited: false,
                    helper_service: "helper".into(),
                    helper: "/helper".into(),
                    proofs: Redacted::new("\0ÿA".into()),
                };
                HostReply::PackageManager(PackageManagerReply::leased(lease, None).unwrap())
            }
            SidecarInbound::HubView(request) => HostReply::HubView(HubViewReply::View {
                view: HubView { directory: request.directory.clone(), rows: Vec::new(), warnings: Vec::new() },
            }),
            SidecarInbound::CloudAccess => {
                HostReply::CloudAccess(CloudAccessReply { state: CloudAccessState::LoggedOut, host: None })
            }
            SidecarInbound::HostCodeBegin(_) => {
                HostReply::HostCodeBegin(HostCodeBeginReply::admitted(HostCodeAttemptId::new("attempt-1").unwrap()))
            }
            // Asked by the extension of the engine of this repository.
            SidecarInbound::PackageSource(_) => HostReply::PackageSource(NativeFileSyncReply::Failed {
                code: NativeFileSyncFailure::Unavailable,
                message: String::from("not served"),
            }),
            other => panic!("unexpected {other:?}"),
        };
        lock(&self.received).push(call.message);
        if self.holds.load(Ordering::SeqCst) {
            lock(&self.held).push(reply);
        } else {
            reply.send(&answer).unwrap();
        }
    }

    fn stream_opened(&self, stream: EngineStreamChannel) {
        lock(&self.streams).push(stream);
    }

    fn step_measured(&self, generation: EngineGeneration, step: PermissionStep) {
        lock(&self.steps).push((generation, step));
    }

    fn engine_ends(&self, generation: EngineGeneration) {
        let has_closed = lock(&self.events).as_ref().is_some_and(closes);
        lock(&self.ended).push((generation, has_closed));
    }

    fn engine_lost(&self, lost: EngineLost) {
        lock(&self.lost).push(lost);
    }
}

/// Whether `events` says by now that it closed.
fn closes(events: &EngineEventStream) -> bool {
    let is_closed = |said| matches!(said, EngineLiveNotification::Closed { .. });
    std::iter::from_fn(|| events.recv_timeout(Duration::ZERO)).any(is_closed)
}

struct Bench {
    root: PathBuf,
    connections: Arc<EngineConnections>,
    host: Arc<Host>,
    supervisor: ManagedEngineSupervisor,
}

impl Bench {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().canonicalize().unwrap();
        let root = root.join(format!("cp-managed-{}-{name}", std::process::id()));
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("repo")).unwrap();
        let (connections, host) = (Arc::new(EngineConnections::new()), Arc::new(Host::default()));
        let supervisor = ManagedEngineSupervisor::new(
            Arc::clone(&connections),
            Arc::clone(&host) as Arc<dyn SidecarHost>,
            Arc::new(SystemClock::new()),
        );
        Self { root, connections, host, supervisor }
    }

    fn spec(&self) -> ManagedEngineSpec {
        ManagedEngineSpec {
            runtime: ManagedNodeRuntime::Node(on_path("node")),
            ..spec(self.root.to_str().expect("a UTF-8 temporary folder"))
        }
    }

    fn start(&self) -> StartedEngine {
        self.supervisor.start(&self.spec()).unwrap()
    }

    /// An entry of its own, written for one test.
    fn entry(&self, source: &str) -> PathBuf {
        let path = self.root.join("entry.mjs");
        std::fs::write(&path, source).unwrap();
        path
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.supervisor.stop_all();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Whether any process of the group `leader` led is left.
fn group_runs(leader: u32) -> bool {
    Command::new("/bin/kill").args(["-0", "--", &format!("-{leader}")]).output().unwrap().status.success()
}

/// The leader of a group nobody else ends: its desktop is gone.
struct EndsWithItsTest(u32);

impl Drop for EndsWithItsTest {
    fn drop(&mut self) {
        if group_runs(self.0) {
            let _ = Command::new("/bin/kill").args(["-KILL", "--", &format!("-{}", self.0)]).output();
        }
    }
}

fn listens(connection: &EngineConnectionHandle) -> bool {
    let port = connection.identity().key.endpoint.as_str().rsplit(':').next().unwrap().parse::<u16>().unwrap();
    std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok()
}

fn in_test(connection: &EngineConnectionHandle, route: &str) -> Value {
    connection.send(&EngineRequest::get(&["test", route])).unwrap().json().unwrap()
}

/// How often the server received `METHOD /path`.
fn received(connection: &EngineConnectionHandle, line: &str) -> usize {
    let log = in_test(connection, "log");
    log["requests"].as_array().unwrap().iter().filter(|known| known.as_str() == Some(line)).count()
}

fn next(events: &EngineEventStream) -> EngineLiveNotification {
    events.recv_timeout(SOON).expect("a notification")
}

fn session() -> SessionId {
    SessionId::new("ses_1").unwrap()
}

fn message(id: &str) -> MessageId {
    MessageId::new(id).unwrap()
}

fn submission(id: &str, text: &str) -> PromptSubmissionSnapshot {
    PromptSubmissionSnapshot {
        message_id: message(id),
        session_id: Some(session()),
        directory: CanonicalDirectory::new("/work/repo").unwrap(),
        delivery: PromptDelivery::Queue,
        text: text.to_owned(),
        parts: Vec::new(),
        agent: None,
        tier: None,
        model: None,
        variant: None,
    }
}

// ── starting ────────────────────────────────────────────────────────────────────────────────

#[test]
fn an_engine_is_ready_once_it_answers_its_password_and_streams_its_events() {
    let bench = Bench::new("ready");
    let generation = EngineGeneration::new(1);
    let started = bench.supervisor.start(&ManagedEngineSpec { generation, ..bench.spec() }).unwrap();
    let connection = &started.connection;
    assert_eq!((started.process.state(), started.info.version.as_str()), (RuntimeState::Ready, "2.2.5"));
    assert_eq!((connection.generation(), connection.stop_authority()), (generation, StopAuthority::OwnsProcess));

    let endpoint = EngineEndpoint::parse(&connection.identity().key.endpoint).unwrap();
    let stranger = EngineHttpClient::new(endpoint, None, ClientTimeouts::DEFAULT);
    assert_eq!(stranger.handshake(), Err(HandshakeError::Unauthorized));

    let others = [connection.subscribe(), connection.clone().subscribe()];
    assert!(others.iter().all(|events| next(events) == EngineLiveNotification::Connected));
    let log = in_test(connection, "log");
    assert_eq!(log["streams"], json!({ "open": 1, "opened": 1 }));

    // Cargo gave this process many variables that no engine asked for.
    let inherited = |name: &str| log["environment"].as_array().unwrap().iter().any(|known| known == name);
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some() && !inherited("CARGO_MANIFEST_DIR"), "{log}");
    assert!(inherited("PATH") && !inherited("ELECTRON_RUN_AS_NODE"), "{log}");

    eventually("a heartbeat", || started.process.heartbeats() == 1);
    assert_eq!(started.process.bridge_checks(), 2, "one before it was ready, one for the heartbeat");
    // All were printed to stdout, which is the pipe.
    let output = started.process.output();
    for line in ["listening with [REDACTED]", "keys [REDACTED]", "printed"] {
        assert!(output.iter().any(|known| known == line), "{line}: {output:?}");
    }
    let told: Vec<_> = output.into_iter().map(|line| (EngineGeneration::new(1), line)).collect();
    assert_eq!(*lock(&bench.host.printed), told, "the host hears the same, and no secret either");
}

/// A clock that moves on by a millisecond at every look, so that two looks never tell the same time.
#[derive(Default)]
struct SteppingClock(AtomicU64);

impl ClockPort for SteppingClock {
    fn monotonic(&self) -> MonotonicInstant {
        MonotonicInstant::from_nanos(self.0.fetch_add(1_000_000, Ordering::SeqCst))
    }

    fn now_utc(&self) -> UtcTimestamp {
        UtcTimestamp::from_epoch_millis(0)
    }
}

#[test]
fn the_extension_is_ready_no_sooner_than_the_engine_answers_and_only_in_an_engine_that_has_one() {
    let bench = Bench::new("readiness");
    let supervisor = ManagedEngineSupervisor::new(
        Arc::clone(&bench.connections),
        Arc::clone(&bench.host) as Arc<dyn SidecarHost>,
        Arc::new(SteppingClock::default()),
    );
    let with = bench.spec();
    assert!(with.bootstrap.paths.ext.is_some());
    let started = supervisor.start(&with).unwrap();
    let extension_ready_at = started.extension_ready_at.expect("it was given the extension");
    assert!(started.http_ready_at <= extension_ready_at, "{:?} {extension_ready_at:?}", started.http_ready_at);

    let mut without = ManagedEngineSpec { generation: EngineGeneration::new(2), ..bench.spec() };
    without.bootstrap.paths.ext = None;
    let started = supervisor.start(&without).unwrap();
    assert!(started.http_ready_at > extension_ready_at, "observed anew for every engine");
    assert_eq!(started.extension_ready_at, None);
}

/// The sidecar reports ready with the extension at work, whenever its events begin to arrive.
#[test]
fn an_event_stream_that_opens_late_does_not_make_the_extension_late() {
    // The fixture waits a little longer.
    const SLOW_EVENTS: Duration = Duration::from_millis(300);
    let bench = Bench::new("slow-events");
    let clock = Arc::new(SystemClock::new());
    let supervisor = ManagedEngineSupervisor::new(
        Arc::clone(&bench.connections),
        Arc::clone(&bench.host) as Arc<dyn SidecarHost>,
        Arc::clone(&clock) as Arc<dyn ClockPort>,
    );
    let mut spec = bench.spec();
    let folder = bench.root.join("slow-events");
    std::fs::create_dir_all(&folder).unwrap();
    spec.bootstrap.paths.initial_directory = folder.to_str().unwrap().to_owned();
    let started = supervisor.start(&spec).unwrap();
    let usable_at = clock.monotonic();
    assert_eq!(next(&started.events), EngineLiveNotification::Connected);
    let extension_ready_at = started.extension_ready_at.expect("it was given the extension");
    let waited = Duration::from_nanos(usable_at.saturating_elapsed_since(extension_ready_at));
    assert!(waited >= SLOW_EVENTS, "the extension was at work {waited:?} before the events arrived");
    assert!(started.http_ready_at <= extension_ready_at, "{started:?}");
}

/// An option another version of the runtime has would keep the engine from starting, and one that loads a file
/// would load it into the process that holds the credentials.
#[test]
fn the_options_of_the_users_own_programs_are_for_those_and_not_for_the_engine() {
    let bench = Bench::new("options");
    let mut spec = bench.spec();
    spec.entry = bench.entry(
        "process.parentPort.on('message', () => {
           console.log([process.env.NODE_OPTIONS, 'CODEPUPPY_NODE_OPTIONS' in process.env].join())
           process.exit()
         })",
    );
    for (options, said) in [(Some("--no-such-option"), "--no-such-option,false\n"), (None, ",false\n")] {
        let variable = |name: &str| match name {
            "NODE_OPTIONS" => options.map(Into::into),
            _ => std::env::var_os(name),
        };
        let mut child = ManagedChild::spawn(&environment::process_of(&spec, PARENT_PORT_BRIDGE, variable)).unwrap();
        let start = json!({ "v": 1, "generation": 1, "requestId": 1, "kind": "start" }).to_string();
        let start = PipeFrame::control(start.into_bytes()).unwrap().encode().unwrap();
        let mut stdin = child.take_stdin().unwrap();
        // One that does not start does not read it either.
        io::Write::write_all(&mut stdin, &start).ok();
        let mut printed = String::new();
        io::Read::read_to_string(&mut child.take_stderr().unwrap(), &mut printed).unwrap();
        assert_eq!(printed, said);
    }
}

#[test]
fn a_failed_start_says_why_and_leaves_no_process() {
    let bench = Bench::new("failed");
    let quick = ManagedLimits { start: Duration::from_millis(600), drain: Duration::from_millis(200) };
    let start = |generation: u64, change: &dyn Fn(&mut ManagedEngineSpec)| {
        let mut spec = ManagedEngineSpec { generation: EngineGeneration::new(generation), ..bench.spec() };
        change(&mut spec);
        let failure = bench.supervisor.start(&spec).unwrap_err();
        let process = bench.supervisor.process(EnginePurpose::Interactive).unwrap();
        assert_eq!((process.generation(), process.state()), (spec.generation, RuntimeState::Dormant));
        assert!(!group_runs(process.pid()), "{failure:?}");
        assert!(bench.connections.is_empty(), "{failure:?}");
        failure
    };
    let folder = |name: &'static str| {
        let folder = bench.root.join(name).to_str().unwrap().to_owned();
        move |spec: &mut ManagedEngineSpec| spec.bootstrap.paths.initial_directory.clone_from(&folder)
    };

    let refused = start(1, &folder("refused"));
    let said = FatalStartupError { code: "engine-start-failed".into(), message: "no such folder".into() };
    assert_eq!(refused.cause, StartError::Fatal(said));
    assert!(refused.output.contains(&String::from("printed")), "{refused:?}");

    let missing = start(2, &|spec| spec.entry = bench.root.join("missing.mjs"));
    assert!(matches!(&missing.cause, StartError::Fatal(error) if error.code == "entry-load-failed"), "{missing:?}");

    let silent = bench.entry("process.parentPort.on('message', () => process.exit(7))");
    assert_eq!(start(3, &|spec| spec.entry.clone_from(&silent)).cause, StartError::Exited);

    // Writes its own frame: the bridge announces no address but the one of the start.
    let elsewhere = bench.entry(
        "import { writeSync } from 'node:fs'\n\
         const ready = { v: 1, generation: 4, requestId: 1, kind: 'ready', engineVersion: '1', listenUrl: 'http://127.0.0.1:9', \
         runtime: { node: '1', program: '/node', build: null } }\n\
         const payload = Buffer.from(JSON.stringify(ready))\n\
         const head = Buffer.from([1, 0, 0, 0, payload.length])\n\
         process.parentPort.on('message', () => writeSync(1, Buffer.concat([head, payload])))",
    );
    let other = start(4, &|spec| {
        spec.entry.clone_from(&elsewhere);
        spec.limits.drain = quick.drain;
    });
    assert_eq!(other.cause, StartError::OtherAddress);

    let hanging = folder("hangs");
    let timed_out = start(5, &|spec| {
        hanging(spec);
        spec.limits = quick;
    });
    assert_eq!(timed_out.cause, StartError::TimedOut);

    let dies_on_events = bench.entry(
        "import * as http from 'node:http'\n\
         process.parentPort.on('message', ({ data: message }) => {\n\
           if (message.type !== 'start') return\n\
           const server = http.createServer((req, res) => {\n\
             if (req.url === '/api/info') {\n\
               res.writeHead(200, { 'content-type': 'application/json' })\n\
               return res.end(JSON.stringify({ version: '2.2.5', channel: 'latest' }))\n\
             }\n\
             if (req.url?.startsWith('/api/experimental/job')) {\n\
               res.writeHead(200, { 'content-type': 'application/json' })\n\
               return res.end(JSON.stringify({ data: [] }))\n\
             }\n\
             if (req.url === '/api/event') process.kill(process.pid, 'SIGKILL')\n\
           })\n\
           server.listen(message.port, message.hostname, () => {\n\
             process.parentPort.postMessage({ type: 'ready', prewarmOutcome: 'ready', prewarmMs: 1 })\n\
           })\n\
         })",
    );
    let began = Instant::now();
    let event_exit = start(6, &|spec| {
        spec.entry.clone_from(&dies_on_events);
        spec.limits = ManagedLimits { start: Duration::from_secs(5), drain: quick.drain };
    });
    assert_eq!(event_exit.cause, StartError::Exited);
    assert!(began.elapsed() < Duration::from_secs(2), "waited {:?} instead of seeing exit", began.elapsed());
}

#[test]
fn a_connection_is_not_published_before_the_event_stream_makes_the_engine_ready() {
    let bench = Bench::new("connection-after-events");
    let mut spec = bench.spec();
    let folder = bench.root.join("slow-events");
    std::fs::create_dir_all(&folder).unwrap();
    spec.bootstrap.paths.initial_directory = folder.to_str().unwrap().to_owned();
    thread::scope(|scope| {
        let starting = scope.spawn(|| bench.supervisor.start(&spec));
        eventually("handshake served while events still wait", || {
            bench
                .supervisor
                .process(EnginePurpose::Interactive)
                .is_some_and(|process| process.output().iter().any(|line| line == "served GET /api/event"))
        });
        let process = bench.supervisor.process(EnginePurpose::Interactive).unwrap();
        assert_eq!((process.state(), process.connection().is_some()), (RuntimeState::Starting, false));
        let started = starting.join().unwrap().unwrap();
        assert_eq!((started.process.state(), started.process.connection().is_some()), (RuntimeState::Ready, true));
    });
}

#[test]
fn a_stop_ends_a_start_under_way() {
    let bench = Bench::new("cancelled");
    let mut hanging = bench.spec();
    hanging.bootstrap.paths.initial_directory = bench.root.join("hangs").to_str().unwrap().to_owned();
    thread::scope(|scope| {
        let starting = scope.spawn(|| bench.supervisor.start(&hanging));
        let process = || bench.supervisor.process(EnginePurpose::Interactive);
        eventually("the engine prints", || process().is_some_and(|process| !process.output().is_empty()));
        let asked = Instant::now();
        assert!(bench.supervisor.stop(EnginePurpose::Interactive).unwrap().is_released());
        assert_eq!(starting.join().unwrap().unwrap_err().cause, StartError::Cancelled);
        assert!(asked.elapsed() < Duration::from_secs(3), "{:?}", asked.elapsed());
        assert!(!group_runs(process().unwrap().pid()));
    });
}

#[test]
fn a_late_stop_of_a_replaced_engine_leaves_its_successor_running() {
    let bench = Bench::new("late-stop");
    let first = bench.start().process;
    let second = ManagedEngineSpec { generation: EngineGeneration::new(2), ..bench.spec() };
    let second = bench.supervisor.start(&second).unwrap().process;
    assert!(!group_runs(first.pid()), "the replaced engine ended before its successor started");
    let stop = |generation| {
        bench.supervisor.stop_generation(EnginePurpose::Interactive, EngineGeneration::new(generation), SOON)
    };
    assert_eq!(stop(1), None);
    assert_eq!(second.state(), RuntimeState::Ready);
    assert!(stop(2).unwrap().is_released());
    // What was killed is there until the system has taken it away.
    eventually("nothing of it is left", || !group_runs(second.pid()));
}

// ── working ─────────────────────────────────────────────────────────────────────────────────

#[test]
fn a_prompt_is_sent_once_whatever_becomes_of_its_answer() {
    let bench = Bench::new("prompt");
    let engine = bench.start().connection;
    let prompts = || received(&engine, "POST /api/session/ses_1/prompt");

    assert_eq!(engine.submit(&submission("msg_1", "fix it")), PromptAdmission::Admitted);
    let invalid = SendFailure::definite(DefiniteSendError::InvalidRequest);
    assert_eq!(engine.submit(&submission("wrong_1", "x")), PromptAdmission::Rejected { failure: invalid });
    assert_eq!(prompts(), 2);

    let cut = SendFailure::Ambiguous { correlation_id: "msg_2".into(), cause: AmbiguousCause::Transport };
    let failure = PromptAdmission::Rejected { failure: cut };
    assert_eq!(engine.submit(&submission("msg_2", "drop the answer")), failure);
    assert_eq!(engine.probe_admitted(&session(), &message("msg_2")), ReconcileOutcome::Accepted);
    assert_eq!(engine.probe_admitted(&session(), &message("msg_3")), ReconcileOutcome::Absent);
    assert_eq!(prompts(), 3, "looked up, not sent again");
    let history = engine.fetch_history_snapshot(&session()).unwrap();
    let sent = history.messages.iter().filter(|known| known.id == message("msg_2")).count();
    assert_eq!(sent, 1);
}

#[test]
fn an_approval_is_answered_once_and_only_in_its_own_generation_and_epoch() {
    let bench = Bench::new("approval");
    let StartedEngine { connection: engine, events, .. } = bench.start();
    assert_eq!(engine.submit(&submission("msg_1", "list files")), PromptAdmission::Admitted);
    let request = ApprovalRequestId::new("per_1").unwrap();
    for (decision, answer) in [("once", true), ("reject", false)] {
        in_test(&engine, "ask");
        let asked = loop {
            if let EngineLiveNotification::ApprovalAsked(asked) = next(&events) {
                break asked;
            }
        };
        assert_eq!((&asked.request, &asked.fence), (&request, &engine.fence()));
        for stale in [
            EpochFence { engine_generation: EngineGeneration::new(9), ..engine.fence() },
            EpochFence { account_epoch: AccountEpoch::new(9), ..engine.fence() },
        ] {
            let refused = Err(MutationFailure::definite(PermissionError::StaleFence));
            assert_eq!(engine.reply_once(&request, &stale), refused);
            assert_eq!(engine.reply_reject(&request, &stale), refused);
        }
        let replied = if answer {
            engine.reply_once(&request, &asked.fence)
        } else {
            engine.reply_reject(&request, &asked.fence)
        };
        assert_eq!(replied, Ok(()));
        assert_eq!(in_test(&engine, "log")["decisions"].as_array().unwrap().last().unwrap(), decision);
    }
    assert_eq!(received(&engine, "POST /api/session/ses_1/permission/per_1/reply"), 2, "a stale one never leaves");
}

#[test]
fn an_automation_prompt_waits_until_it_is_steered() {
    let bench = Bench::new("automation");
    let engine = bench.start().connection;
    let staged = StagedPromptRef {
        run_id: AutomationRunId::new("run_1").unwrap(),
        session_id: session(),
        message_id: message("msg_1"),
    };
    let request = StageRequest {
        automation: AutomationId::new("auto_1").unwrap(),
        workspace_directory: None,
        staged: staged.clone(),
        prompt: "report".into(),
        model: None,
        delivery: PromptDelivery::Queue,
        resume: false,
    };
    engine.stage(&request).unwrap();
    assert_eq!(engine.probe(&staged), StagedProbe::Pending { delivery: PromptDelivery::Queue });
    engine.steer(&staged).unwrap();
    let StagedProbe::Finished { outcome: TurnOutcome::Completed { report }, .. } = engine.probe(&staged) else {
        panic!("{:?}", engine.probe(&staged));
    };
    assert!(matches!(report, PreviewResourceRef::RichBlock { .. }), "{report:?}");
    assert_eq!(received(&engine, "POST /api/session/ses_1/prompt"), 1);
}

#[test]
fn a_cut_event_stream_comes_back_with_the_history_to_read() {
    let bench = Bench::new("reconnect");
    let StartedEngine { connection: engine, events, .. } = bench.start();
    assert_eq!(next(&events), EngineLiveNotification::Connected);
    in_test(&engine, "cut");
    assert!(matches!(next(&events), EngineLiveNotification::Disconnected { cursor: Some(_) }));
    // Sent while nobody listened.
    assert_eq!(engine.submit(&submission("msg_1", "fix it")), PromptAdmission::Admitted);
    let reopened = [next(&events), next(&events)];
    assert!(reopened.iter().any(|event| matches!(event, EngineLiveNotification::GapDetected { cursor: Some(_) })));
    let history = engine.fetch_history_snapshot(&session()).unwrap();
    assert!(history.messages.iter().any(|known| known.id == message("msg_1")));
    assert_eq!(in_test(&engine, "log")["streams"], json!({ "open": 1, "opened": 2 }));
}

#[test]
fn requesters_that_all_count_from_one_each_get_their_own_answer() {
    let bench = Bench::new("requests");
    let StartedEngine { process, connection, .. } = bench.start();
    let renewed = CredentialsSnapshot { revision: 1, credentials: credentials("second-key") };
    *lock(&bench.host.table) = Some(renewed.credentials.clone());
    process.notify(&HostNotice::Credentials(renewed)).unwrap();
    let printed = || process.output().iter().filter(|line| *line == "keys [REDACTED]").count();
    eventually("the engine has the renewed credential", || printed() == 2);
    let answered = in_test(&connection, "host");
    let of = |kind: &str| {
        let received = answered["received"].as_array().unwrap();
        received.iter().find(|message| message["type"] == kind).unwrap_or_else(|| panic!("{kind}: {answered}")).clone()
    };
    assert_eq!(
        of("codepuppy.hub.view.reply"),
        json!({ "type": "codepuppy.hub.view.reply", "id": 1,
            "view": { "directory": "/work/repo", "rows": [], "warnings": [] } })
    );
    assert_eq!(
        of("codepuppy.cloud.access"),
        json!({ "type": "codepuppy.cloud.access", "id": 1, "state": "logged-out" })
    );
    assert_eq!(
        of("host-code.begin.reply"),
        json!({ "type": "host-code.begin.reply", "requestId": "begin-1", "result": { "ok": true, "attemptId": "attempt-1" } })
    );
    let current = json!({ "/u/key": { "value": "second-key", "use": { "kind": "inline" } } });
    assert_eq!(of("credentials"), json!({ "type": "credentials", "id": 1, "credentials": current }));
    assert_eq!(of("package-manager-environment.result")["id"], 1);
    assert_eq!(lock(&bench.host.received).len(), 4, "what cannot change is answered beside the engine");

    let probe = json!({ "directory": "/work/repo", "targetPath": "/work/repo" });
    let pending = process.request(kind::WRITE_PROBE, kind::WRITE_PROBE_RESULT, &probe).unwrap();
    let Some(RequestOutcome::Replied { payload }) = pending.wait(SOON) else { panic!("no answer") };
    let answer: Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!((&answer["outcome"], &answer["detail"]), (&json!("writable"), &json!("/work/repo")));
}

/// What the engine printed after `said `, in order.
fn said(process: &ManagedEngineProcess) -> Vec<Value> {
    let lines = process.output();
    lines.iter().filter_map(|line| line.strip_prefix("said ")).map(|line| serde_json::from_str(line).unwrap()).collect()
}

/// The pull of an engine that loads its configuration again reaches the host, whatever was pushed before.
#[test]
fn an_engine_that_loads_again_gets_the_credentials_that_count_then_and_never_a_copy() {
    let bench = Bench::new("pull");
    let process = start_with(
        &bench,
        &bench.supervisor,
        "let asked = 0
         port.on('message', ({ data }) => {
           if (data.type !== 'credentials' || data.id === undefined) return
           const value = data.credentials?.['/u/key'].value
           console.log('said', JSON.stringify([data.id, value?.length, data.error, Object.keys(data).sort().join()]))
         })
         told('load', () => port.postMessage({ type: 'credentials.request', id: ++asked }))
         told('gave up', () => port.postMessage({ type: 'credentials.unavailable', id: asked }))",
    );
    // The host's table moved on and no push said so: `first-key` came with the start.
    *lock(&bench.host.table) = Some(credentials("a-newer-key"));
    tell(&process, "load", None);
    eventually("the first load", || said(&process).len() == 1);
    // A host that cannot tell says so, and the engine is not handed what it had.
    *lock(&bench.host.table) = None;
    tell(&process, "load", None);
    eventually("the second load", || said(&process).len() == 2);
    assert_eq!(
        said(&process),
        [
            json!([1, "a-newer-key".len(), null, "credentials,id,type"]),
            json!([2, null, "credential table unavailable", "error,id,type"]),
        ]
    );
    // What a pull hands over is as secret as what is pushed.
    assert!(!process.output().iter().any(|line| line.contains("a-newer-key")), "{:?}", process.output());

    bench.host.holds.store(true, Ordering::SeqCst);
    tell(&process, "load", None);
    tell(&process, "gave up", None);
    let gave_up = || lock(&bench.host.received).last() == Some(&SidecarInbound::CredentialsUnavailable);
    eventually("the host hears that a load went without", gave_up);
    assert_eq!(process.state(), RuntimeState::Ready, "and nobody ended the engine for it");
}

#[test]
fn a_pushed_revision_counts_once_the_engine_said_so() {
    let bench = Bench::new("revisions");
    let process = start_with(
        &bench,
        &bench.supervisor,
        "port.on('message', ({ data }) => {
           const { type, revision } = data
           if (type === 'credentials' && revision === 2) port.postMessage({ type: 'credentials.published', revision })
           if (type !== 'fence-revision') return
           console.log('said', JSON.stringify(data))
           if (data.profile === 'good') port.postMessage({ type: 'fence-revision-ack', revision })
           if (data.profile === 'bad') port.postMessage({ type: 'fence-revision-failed', revision, detail: 'the probe wrote' })
         })",
    );
    let granted = vec![CanonicalDirectory::new("/w").unwrap()];
    let fence = |revision, profile: &str| FenceRevision { revision, profile: profile.into(), granted: granted.clone() };
    let good = process.revise_fence(fence(1, "good")).unwrap();
    let bad = process.revise_fence(fence(2, "bad")).unwrap();
    let silent = process.revise_fence(fence(3, "silent")).unwrap();
    let first = [good.wait(SOON), bad.wait(SOON)];
    assert_eq!(first, [RevisionDelivery::Applied, RevisionDelivery::Refused], "{:?}", process.output());
    assert_eq!(silent.wait(Duration::from_millis(100)), RevisionDelivery::Unanswered);
    assert_eq!(
        said(&process)[0],
        json!({ "type": "fence-revision", "revision": 1, "profile": "good", "granted": ["/w"] })
    );
    assert!(printed(&process, "fence revision 2 was not taken: the probe wrote") == 1, "{:?}", process.output());

    let table = |revision| CredentialsSnapshot { revision, credentials: credentials("next-key") };
    let first = process.push_credentials(table(1)).unwrap();
    let second = process.push_credentials(table(2)).unwrap();
    // The engine takes the newer table and says nothing about the older one.
    assert_eq!([second.wait(SOON), first.wait(SOON)], [RevisionDelivery::Applied; 2]);
    let third = process.push_credentials(table(3)).unwrap();
    assert_eq!(third.wait(Duration::from_millis(50)), RevisionDelivery::Unanswered);

    assert!(bench.supervisor.stop(EnginePurpose::Interactive).unwrap().is_released());
    assert_eq!([silent.wait(SOON), third.wait(SOON)], [RevisionDelivery::NotDelivered; 2]);
    assert!(process.revise_fence(fence(4, "good")).is_err() && process.push_credentials(table(4)).is_err());
}

/// Messages whose members are named like the envelope's, that correlate by a string or that carry bytes.
#[test]
fn every_message_of_the_extension_comes_back_under_the_name_it_was_sent_under() {
    let bench = Bench::new("names");
    let process = start_with(
        &bench,
        &bench.supervisor,
        "port.on('message', ({ data }) => {
           const kinds = ['unfence.reply', 'network.', 'hub.install.', 'hub.request.', 'skill-consent.', 'video.', 'package-manager.', 'reload.', 'egress-proxy', 'plugin-mcp-proxies']
           if (!kinds.some((kind) => data.type?.includes(kind))) return
           const bytes = data.result?.lease?.shellPrivateInput.data
           const told = JSON.stringify(bytes ? [data.type, data.id, bytes instanceof Uint8Array, [...bytes]] : data)
           if (data.type === 'egress-proxy') console.log(told)
           if (data.type === 'codepuppy.reload.request') port.postMessage({ type: 'codepuppy.reload.report',
             generation: data.generation, scope: data.scope, outcome: 'reloaded', directories: [] })
           console.log('said', told.replaceAll('@', ' at '))
         })
         const session = { generation: 1, sessionID: 'ses_1', directory: '/work/repo' }
         const call = { directory: '/w', sessionID: 'ses_1', agent: 'build', callID: 'c', messageID: 'msg_1' }
         const skill = { scope: { kind: 'global' }, serverKey: 'docs', uri: 'skill://a' }
         const entry = { uri: 'skill://a', frontmatter: { name: 'a', description: '' }, resources: 'dynamic' }
         const install = { directory: '/w', sessionID: 'ses_1', agent: 'build', ref: { kind: 'id', id: 'x' }, scope: 'this-project' }
         const unfence = (id, callID) => port.postMessage({
           type: 'codepuppy.execution.unfence', id, session, messageID: 'msg_1', callID, tool: 'shell',
         })
         told('ask', () => {
           unfence('question-a', 'call_1')
           unfence('question-b', 'call_2')
           port.postMessage({ type: 'codepuppy.network.snapshot', id: 1, generation: 1, seq: 4, activities: [] })
           port.postMessage({ type: 'codepuppy.hub.install.request', id: 1, requestId: 'install_0001', ...install })
           port.postMessage({ type: 'codepuppy.hub.request.request', id: 2, requestId: 'install_0001' })
           port.postMessage({ type: 'codepuppy.skill-consent.request', id: 1, command: {
             action: 'observe', ref: skill, serverName: 'Docs', observation: { entry, skillMdBytes: new Uint8Array([0, 255, 65]) } } })
           port.postMessage({ type: 'codepuppy.video.understand', id: 1, call, action: 'query', requestId: 'vid_1' })
           port.postMessage({ type: 'codepuppy.package-manager.request', id: 1, request: { op: 'finish', executionID: 'e' } })
         })",
    );
    tell(&process, "ask", None);
    eventually("every answer", || said(&process).len() == 8);
    assert_eq!(
        said(&process),
        [
            json!({ "type": "codepuppy.execution.unfence.reply", "id": "question-a", "granted": true }),
            json!({ "type": "codepuppy.execution.unfence.reply", "id": "question-b", "granted": false, "reason": "undeclared" }),
            json!({ "type": "codepuppy.network.activity.reply", "id": 1, "seq": 4, "ok": true }),
            json!({ "type": "codepuppy.hub.install.reply", "id": 1, "accepted": true }),
            json!({ "type": "codepuppy.hub.request.reply", "id": 2,
                "record": { "requestId": "install_0001", "stage": "submitted", "displayName": "Git" } }),
            json!({ "type": "codepuppy.skill-consent.reply", "id": 1, "reply": { "ok": false, "reason": "store-unavailable" } }),
            json!({ "type": "codepuppy.video.understand.reply", "id": 1, "ok": false, "error": "unavailable" }),
            json!(["codepuppy.package-manager.reply", 1, true, [0, 195, 191, 65]]),
        ]
    );
    let observed = lock(&bench.host.received).iter().find_map(|message| match message {
        SidecarInbound::SkillConsent(request) => request.command.clone(),
        _ => None,
    });
    let Some(SkillConsentCommand::Observe { observation, .. }) = observed else { panic!("{observed:?}") };
    assert_eq!(observation.skill_md_bytes.map(|bytes| bytes.0), Some(vec![0, 255, 65]));

    process.notify(&HostNotice::NetworkAttached).unwrap();
    process.notify(&HostNotice::Reload(EngineReload::Packages { change: 4 })).unwrap();
    let proxy = "http://me:t22@127.0.0.1:3128";
    let set_up = EgressProxyEnv::new(Redacted::new(proxy.to_owned()), vec![String::from("intranet.example")]);
    process.notify(&HostNotice::EgressProxy(set_up.unwrap())).unwrap();
    process.notify(&HostNotice::EgressProxy(EgressProxyEnv::default())).unwrap();
    process.notify(&HostNotice::ConnectorWays { revision: 1, ways: connector_ways() }).unwrap();
    eventually("every notice", || said(&process).len() == 13);
    let notices = said(&process).split_off(8);
    // Exactly these members: the extension drops a notice with one more.
    assert_eq!(notices[0], json!({ "type": "codepuppy.network.attached", "generation": 1 }));
    assert_eq!((&notices[1]["generation"], &notices[1]["origin"]), (&json!((1u64 << 32) + 4), &json!("ledger-commit")));
    let request = EngineReload::Packages { change: 4 };
    let report = SidecarInbound::Reloaded(ReloadReport { request, outcome: ReloadOutcome::Reloaded });
    eventually("the report", || lock(&bench.host.received).contains(&report));
    // The proxy of the user, for programs that read its name either way; then the user has none any more. What
    // the engine prints of it is kept out of its output, and so is its pass to a connector on this computer.
    assert!(!process.output().iter().any(|line| line.contains("t22@") || line.contains(PASS)));
    assert_eq!((&notices[4]["type"], &notices[4]["revision"]), (&json!("plugin-mcp-proxies"), &json!(1)));
    assert_eq!(notices[4]["bindings"]["design"][0]["proxyAuthorization"], "[REDACTED]");
    let environment = &notices[2]["environment"];
    let proxy = proxy.replace('@', " at ");
    let proxy = proxy.as_str();
    let direct = "127.0.0.1,localhost,::1,intranet.example";
    for (name, value) in [("HTTPS_PROXY", proxy), ("http_proxy", proxy), ("NO_PROXY", direct), ("no_proxy", direct)] {
        assert_eq!(environment[name], value, "{name}: {environment}");
    }
    let without = json!({ "NO_PROXY": "127.0.0.1,localhost,::1", "no_proxy": "127.0.0.1,localhost,::1" });
    assert_eq!(notices[3], json!({ "type": "egress-proxy", "environment": without }));
}

/// What the application asks of the connectors goes as `packages/ext/host/main/mcp-runtime-message.ts` takes it. It hears
/// why the engine did not do something, also of an answer that is larger than the pipe takes at once, and the engine
/// hears once that nobody waits any more.
#[test]
fn what_is_asked_of_the_connectors_is_answered_refused_or_given_up() {
    let bench = Bench::new("connectors");
    let StartedEngine { process, connection, .. } = started_with(
        &bench,
        &bench.supervisor,
        "port.on('message', ({ data }) => {
           if (!data.type?.startsWith('codepuppy.mcp-runtime.')) return
           console.log('said', JSON.stringify(data))
           const { id, request } = data
           const says = (answer) => port.postMessage({ type: 'codepuppy.mcp-runtime.reply', id, ...answer })
           if (request?.op === 'apps.toolVisibility') says({ ok: false, detail: 'That project is not open in the engine.' })
           if (request?.op === 'servers.isTakenBack') says({ ok: true, value: request.server === 'notes' })
           if (request?.op !== 'apps.resource') return
           const csp = { connectDomains: ['https://a.example', 7] }
           const html = request.uri === 'ui://docs/large' ? 'x'.repeat(8 * 1024 * 1024) : '<p>'
           says({ ok: true, value: { html, serverName: 'Docs', csp } })
         })",
    );
    let view = |uri: &str| ConnectorQuestion::View {
        directory: String::from("/w"),
        server_key: String::from("docs"),
        uri: uri.to_owned(),
    };
    let ask = |question: &ConnectorQuestion| connection.ask_connectors(question).unwrap();
    let answer = |question: &ConnectorQuestion| ask(question).wait(SOON).expect("an answer");

    let page = answer(&view("ui://docs/chart")).unwrap().read_as::<Option<ViewDocument>>().unwrap().unwrap();
    assert_eq!((page.html.as_str(), page.title), ("<p>", None));
    // What is no address is one nobody can go to.
    assert_eq!(
        (page.origins.connect, page.origins.resource),
        (vec!["https://a.example".into(), String::new()], vec![])
    );

    let large = answer(&view("ui://docs/large")).unwrap_err();
    assert!(matches!(&large, ConnectorFault::Refused(why) if why.contains("larger than one frame")), "{large:?}");
    let is_taken_back = ["notes", "docs"].map(|server| {
        let question = ConnectorQuestion::IsTakenBack { directory: String::from("/w"), server: server.to_owned() };
        answer(&question).unwrap().read_as::<bool>().unwrap()
    });
    assert_eq!(is_taken_back, [true, false]);
    let (directory, server_key) = (String::from("/w"), String::from("docs"));
    let whom = ConnectorQuestion::WhoMayCall { directory: directory.clone(), server_key, name: String::from("redraw") };
    let refused = ConnectorFault::Refused(String::from("That project is not open in the engine."));
    assert_eq!(answer(&whom), Err(refused));

    let owner =
        ViewOwner { server_key: String::from("docs"), session: String::from("ses_1"), call: String::from("call_1") };
    let args = JsonDocument::from_json_text(r#"{"points":4}"#).unwrap();
    let call = ask(&ConnectorQuestion::Call { directory, owner, name: String::from("redraw"), args });
    assert_eq!(call.wait(Duration::from_millis(50)), None, "the user is still asked");
    call.give_up();
    eventually("the end of the question", || said(&process).len() == 7);
    let heard = said(&process);
    let (asked, given_up) = (&heard[5], &heard[6]);
    assert_eq!(
        asked["request"],
        json!({ "op": "apps.callTool", "directory": "/w", "name": "redraw", "args": { "points": 4 },
            "owner": { "serverKey": "docs", "sessionID": "ses_1", "toolCallID": "call_1" } })
    );
    assert_eq!(given_up, &json!({ "type": "codepuppy.mcp-runtime.abort", "id": asked["id"] }));

    // Nor does this engine answer this one.
    let left = ask(&ConnectorQuestion::Tasks { session: String::from("ses_1") });
    bench.supervisor.stop_all();
    assert_eq!(left.wait(SOON), Some(Err(ConnectorFault::EngineLost)));
    assert!(connection.ask_connectors(&view("ui://docs/chart")).is_err(), "nothing is asked of an engine that is gone");
}

/// What a chat has for the user goes as `parsePackageSessionMessage` (`packages/ext/host/main/codepuppy-sidecar-messages.ts`)
/// takes it. The answer has no `type` (`packages/ext/src/hub-bridge.ts`) and comes back all the same. A chat is deleted
/// once its plugins have ended with it, whatever they say of that.
#[test]
fn the_plugins_hear_what_a_chat_has_for_the_user_and_end_with_one_that_is_deleted() {
    let bench = Bench::new("plugins");
    let StartedEngine { process, connection, .. } = started_with(
        &bench,
        &bench.supervisor,
        "port.on('message', ({ data }) => {
           if (data.type !== 'codepuppy.plugin.session') return
           console.log('said', JSON.stringify(data))
           const answers = () => {
             if (data.sessionId === 'ses_gone') console.log('said', JSON.stringify('ended'))
             port.postMessage({ id: data.id, ok: false, error: 'a hook broke' })
           }
           setTimeout(answers, 100)
         })",
    );
    let news = |title: Option<&str>, news: ChatNews| NewsOfChat {
        session: SessionId::new("ses_1").unwrap(),
        title: title.map(str::to_owned),
        news,
    };
    let waits = |for_what: ChatWaits, called: &str| ChatNews::Waits { for_what, occurrence: called.to_owned() };
    let all = [
        news(Some("The report"), ChatNews::Left(ChatLeft::ForAnother)),
        news(None, ChatNews::Left(ChatLeft::ForNone)),
        news(None, ChatNews::Left(ChatLeft::SignedOut)),
        news(Some("The report"), waits(ChatWaits::Permission(String::from("bash")), "per_1")),
        news(None, waits(ChatWaits::Answer(String::from("Which one?")), "frm_1")),
        news(Some("The report"), waits(ChatWaits::NextMessage, "msg_1")),
        news(None, waits(ChatWaits::NextMessage, "msg_2")),
    ];
    let answers = all.each_ref().map(|news| connection.plugins_hear(news).unwrap());
    for answer in &answers {
        assert!(matches!(answer.wait(SOON), Some(RequestOutcome::Replied { .. })), "{answer:?}");
    }
    let told = |kind: &str, message: &str, called: &str, title: Option<&str>| {
        let mut told = json!({ "notificationType": kind, "message": message, "occurrenceId": called });
        title.into_iter().for_each(|title| told["title"] = json!(title));
        json!({ "action": "notification", "notification": told })
    };
    let heard = [
        json!({ "action": "leave", "reason": "resume" }),
        json!({ "action": "leave", "reason": "clear" }),
        json!({ "action": "leave", "reason": "logout" }),
        told("permission_prompt", "bash", "per_1", Some("The report")),
        told("elicitation_dialog", "Which one?", "frm_1", None),
        told("idle_prompt", "The report", "msg_1", Some("The report")),
        told("idle_prompt", "ses_1", "msg_2", None),
    ];
    let said_of_it = said(&process).into_iter().map(|mut said| {
        let said_by = said.as_object_mut().unwrap();
        assert!(said_by.remove("id").is_some_and(|id| id.is_u64()));
        assert_eq!(said_by.remove("type"), Some(json!("codepuppy.plugin.session")));
        assert_eq!(said_by.remove("sessionId"), Some(json!("ses_1")));
        said
    });
    assert_eq!(said_of_it.collect::<Vec<_>>(), heard);

    let gone = SessionId::new("ses_gone").unwrap();
    connection.control(&EngineControl::Delete { session: gone }).unwrap();
    let [.., asked, ended] = &said(&process)[..] else { panic!() };
    assert_eq!((&asked["reason"], ended), (&json!("clear"), &json!("ended")), "it is deleted behind that");
    bench.supervisor.stop_all();
    assert!(connection.plugins_hear(&all[0]).is_none(), "nobody hears it any more");
}

// ── ending ──────────────────────────────────────────────────────────────────────────────────

#[test]
fn an_unattended_list_is_confirmed_by_its_own_ack_and_by_nothing_else() {
    let bench = Bench::new("unattended");
    let process = start_with(
        &bench,
        &bench.supervisor,
        "const lists = []
         port.on('message', ({ data }) => {
           if (data.type !== 'codepuppy.unattended.live') return
           lists.push(data)
           console.log('list', data.seq, ...data.sessions.map((one) => [one.sessionID, one.agent, one.promptID].join('/')))
         })
         const ack = (seq, nonce) => port.postMessage({ type: 'codepuppy.unattended.ack', seq, nonce })
         told('mistake', () => ack(lists[0].seq, lists[1].nonce))
         told('confirm', () => lists.forEach(({ seq, nonce }) => ack(seq, nonce)))",
    );
    let running = |id: &str| UnattendedSession {
        session_id: format!("ses_{id}"),
        agent: Some("build".into()),
        prompt_id: format!("msg_{id}"),
    };
    let first = process.publish_unattended(vec![running("a")]).unwrap();
    // Published before the first was confirmed, which it is all the same.
    let second = process.publish_unattended(vec![running("a"), running("b")]).unwrap();
    eventually("both lists arrive whole and in order", || {
        printed(&process, "list 1 ses_a/build/msg_a") == 1
            && printed(&process, "list 2 ses_a/build/msg_a ses_b/build/msg_b") == 1
    });
    tell(&process, "mistake", None);
    let refusal = "an unattended list was not confirmed: the ack nonce does not match the list it names";
    eventually("the wrong ack is seen", || printed(&process, refusal) == 1);
    assert_eq!(first.wait(Duration::ZERO), UnattendedDelivery::Unanswered);
    tell(&process, "confirm", None);
    assert_eq!([first.wait(SOON), second.wait(SOON)], [UnattendedDelivery::Acknowledged; 2]);
    assert!(lock(&bench.host.received).is_empty(), "the host is asked nothing");

    let open = process.publish_unattended(Vec::new()).unwrap();
    assert!(bench.supervisor.stop(EnginePurpose::Interactive).unwrap().is_released());
    assert_eq!(open.wait(SOON), UnattendedDelivery::NotDelivered, "nobody is left to confirm it");
    assert!(process.publish_unattended(Vec::new()).is_err());
}

#[test]
fn a_stopped_engine_is_gone_and_its_open_requests_are_not_confirmed() {
    let bench = Bench::new("stop");
    let StartedEngine { process, connection, events, .. } = bench.start();
    assert!(listens(&connection) && group_runs(process.pid()));
    let probe = json!({ "directory": "/work/hangs", "targetPath": "/work/hangs" });
    let open = process.request(kind::WRITE_PROBE, kind::WRITE_PROBE_RESULT, &probe).unwrap();

    let asked = Instant::now();
    let report = bench.supervisor.stop(EnginePurpose::Interactive).unwrap();
    assert!(asked.elapsed() < Duration::from_secs(2), "it closed by itself: {:?}", asked.elapsed());
    assert!(matches!(report.process, StopOutcome::AlreadyExited(status) if status.success()), "{report:?}");
    assert_eq!((report.unconfirmed_requests, report.unconfirmed_messages), (0, 1));
    let ended = RequestOutcome::Ambiguous { cause: AmbiguousCause::Transport, reason: SettleReason::SidecarStopped };
    assert_eq!(open.wait(Duration::ZERO), Some(ended));

    assert!(!group_runs(process.pid()) && !listens(&connection));
    assert_eq!((process.state(), connection.phase()), (RuntimeState::Dormant, ConnectionPhase::Retired));
    assert!(process.request(kind::WRITE_PROBE, kind::WRITE_PROBE_RESULT, &probe).is_err());
    eventually("the stream says so", || {
        matches!(events.recv_timeout(SOON), Some(EngineLiveNotification::Closed { .. })) || events.is_ended()
    });
    let heard = (lock(&bench.host.ended).len(), lock(&bench.host.lost).len());
    assert_eq!(heard, (0, 0), "a stop that was asked for is no loss");
    assert_eq!(bench.supervisor.stop(EnginePurpose::Interactive), Some(report), "stopping again changes nothing");
}

#[test]
fn an_engine_that_ignores_the_stop_is_ended_when_the_drain_time_is_over() {
    let bench = Bench::new("stubborn");
    let entry = bench.entry(&format!(
        "process.on('SIGTERM', () => {{}})\n\
         process.parentPort.setMaxListeners(1)\n\
         const on = process.parentPort.on.bind(process.parentPort)\n\
         process.parentPort.on = (name, listener) =>\n\
           on(name, (event) => {{ if (event.data.type !== 'stop') listener(event) }})\n\
         await import({:?})",
        format!("file://{}", fixture("protocol-engine.mjs").display())
    ));
    let limits = ManagedLimits { drain: Duration::from_millis(300), ..bench.spec().limits };
    let started = bench.supervisor.start(&ManagedEngineSpec { entry, limits, ..bench.spec() }).unwrap();
    let probe = json!({ "directory": "/work/hangs", "targetPath": "/work/hangs" });
    let open = started.process.request(kind::WRITE_PROBE, kind::WRITE_PROBE_RESULT, &probe).unwrap();

    let asked = Instant::now();
    let report = bench.supervisor.stop(EnginePurpose::Interactive).unwrap();
    assert_eq!((report.process, report.unconfirmed_messages), (StopOutcome::Killed, 1));
    assert!(asked.elapsed() < Duration::from_secs(4), "{:?}", asked.elapsed());
    let reason = SettleReason::DrainDeadlineExpired;
    let expired = RequestOutcome::Ambiguous { cause: AmbiguousCause::Transport, reason };
    assert_eq!(open.wait(Duration::ZERO), Some(expired));
    assert!(!group_runs(started.process.pid()));
}

#[test]
fn a_new_generation_starts_after_the_old_one_is_gone_and_refuses_what_the_old_one_held() {
    let bench = Bench::new("replace");
    let old = bench.start();
    bench.host.holds.store(true, Ordering::SeqCst);
    let asking = thread::spawn({
        let connection = old.connection.clone();
        move || connection.send(&EngineRequest::get(&["test", "host"])).is_err()
    });
    eventually("four requests wait", || lock(&bench.host.held).len() == 4);

    let newer = ManagedEngineSpec { generation: EngineGeneration::new(2), ..bench.spec() };
    let new = bench.supervisor.start(&newer).unwrap();
    assert!(!group_runs(old.process.pid()));
    assert!(asking.join().unwrap(), "an unanswered request fails");
    for reply in lock(&bench.host.held).drain(..) {
        let late = reply.send(&HostReply::CloudAccess(CloudAccessReply { state: CloudAccessState::Ready, host: None }));
        assert!(matches!(late, Err(WireError::Mux(MuxError::Retired) | WireError::Ledger(_))), "{late:?}");
    }
    let refused = SendFailure::definite(DefiniteSendError::Conflict);
    let submission = submission("msg_1", "fix it");
    assert_eq!(old.connection.submit(&submission), PromptAdmission::Rejected { failure: refused });
    assert_eq!(received(&new.connection, "POST /api/session/ses_1/prompt"), 0);
    let replied = new.connection.reply_once(&ApprovalRequestId::new("per_1").unwrap(), &old.connection.fence());
    assert_eq!(replied, Err(MutationFailure::definite(PermissionError::StaleFence)));
    assert_eq!(in_test(&new.connection, "log")["streams"], json!({ "open": 1, "opened": 1 }));
    assert_eq!(bench.supervisor.start(&newer).unwrap_err().cause, StartError::Retired, "a generation is used once");
    assert_eq!(new.process.state(), RuntimeState::Ready);
}

/// What the engine was told is what is in its pipe. An answer that waits to be written, and never is, was told to nobody.
#[test]
fn an_answer_is_handed_over_once_it_is_in_the_pipe_and_not_before() {
    let bench = Bench::new("hand-over");
    let entry = bench.entry(&format!(
        "import {{ closeSync }} from 'node:fs'\n\
         await import({:?})\n\
         process.parentPort.on('message', ({{ data }}) => {{\n\
           if (data.type !== 'write-probe') return\n\
           process.parentPort.postMessage({{ type: 'codepuppy.cloud.access.get', id: data.id }})\n\
           if (!data.directory.endsWith('/deaf')) return\n\
           process.stdin.destroy()\n\
           closeSync(0)\n\
           console.log('deaf')\n\
         }})",
        format!("file://{}", fixture("protocol-engine.mjs").display())
    ));
    let started = bench.supervisor.start(&ManagedEngineSpec { entry, ..bench.spec() }).unwrap();
    bench.host.holds.store(true, Ordering::SeqCst);
    let access = HostReply::CloudAccess(CloudAccessReply { state: CloudAccessState::Ready, host: None });
    let asked_in = |directory: &str| {
        let probe = json!({ "directory": directory, "targetPath": directory });
        started.process.request(kind::WRITE_PROBE, kind::WRITE_PROBE_RESULT, &probe).unwrap();
        eventually("the engine asks", || !lock(&bench.host.held).is_empty());
        lock(&bench.host.held).pop().unwrap()
    };
    asked_in("/work/hears").hand_over(&access).unwrap();
    let to_the_deaf = asked_in("/work/deaf");
    eventually("it takes nothing more", || started.process.output().iter().any(|line| line == "deaf"));
    assert_eq!(started.process.state(), RuntimeState::Ready, "it runs on, and could still ask");
    let handed = to_the_deaf.hand_over(&access);
    assert!(matches!(handed, Err(WireError::Mux(MuxError::Retired))), "{handed:?}");
}

#[test]
fn an_engine_that_crashes_is_reported_and_its_connection_closed() {
    let bench = Bench::new("crash");
    let started = bench.start();
    *lock(&bench.host.events) = Some(started.connection.subscribe());
    // The system closes the pipe of a process that ends before anybody can learn that it has ended. The host looks here
    // once it has: what is told is then the engine's own end, never one the host asked for in between.
    let looks = lock(&started.process.running.stopped);
    assert!(started.connection.send(&EngineRequest::get(&["test", "exit"])).is_err());
    eventually("it has ended", || lock(&started.process.running.child).try_leader_status().unwrap().is_some());
    assert!(lock(&bench.host.lost).is_empty(), "the host has not looked yet");
    drop(looks);
    eventually("the loss is reported", || !lock(&bench.host.lost).is_empty());
    let lost = lock(&bench.host.lost).pop().unwrap();
    assert!(matches!(lost.report.process, StopOutcome::AlreadyExited(status) if status.code() == Some(3)), "{lost:?}");
    assert!(lost.output.contains(&String::from("printed")), "{lost:?}");
    let ended = std::mem::take(&mut *lock(&bench.host.ended));
    assert_eq!(ended, [(EngineGeneration::new(1), false)], "it is known before its stream says that it closed");
    assert!(lock(&bench.host.events).as_ref().is_some_and(closes));
    assert_eq!(started.connection.phase(), ConnectionPhase::Retired);
    assert!(bench.connections.is_empty(), "nothing reconnects to a port that may be another program's by now");
    assert!(!group_runs(started.process.pid()));

    let next = ManagedEngineSpec { generation: EngineGeneration::new(2), ..bench.spec() };
    assert_eq!(bench.supervisor.start(&next).unwrap().process.state(), RuntimeState::Ready);
}

/// A signal that says the process is broken comes from the very instruction it goes back to once somebody listened:
/// an engine that lets anybody listen takes a whole core and neither works nor ends.
#[test]
fn a_signal_that_says_the_engine_is_broken_ends_it_whoever_listens() {
    let bench = Bench::new("broken");
    let signals = [("SIGILL", 4), ("SIGTRAP", 5), ("SIGABRT", 6), ("SIGFPE", 8), ("SIGBUS", 10), ("SIGSEGV", 11)];
    for (generation, (name, number)) in (1..).zip(signals.into_iter().chain([("SIGSYS", 12)])) {
        let spec = ManagedEngineSpec { generation: EngineGeneration::new(generation), ..bench.spec() };
        let started = bench.supervisor.start(&spec).unwrap();
        let broken = EngineRequest::post(&["test", "broken"], &json!({ "signal": name }));
        assert!(started.connection.send(&broken).is_err(), "{name}");
        eventually(name, || !lock(&bench.host.lost).is_empty());
        let lost = lock(&bench.host.lost).pop().unwrap();
        let StopOutcome::AlreadyExited(status) = lost.report.process else { panic!("{name}: {lost:?}") };
        let signal = format!("signal: {number} ({name})");
        assert!(status.to_string().starts_with(&signal), "{signal}: {lost:?}");
        assert!(!group_runs(started.process.pid()), "{name}");
    }
}

/// Nothing in it hears a request to stop, and its pipe stays open for as long as it runs.
#[test]
fn an_engine_that_hangs_is_ended_from_outside_and_reported_as_any_other_loss() {
    let bench = Bench::new("hangs");
    let hangs = |started: &StartedEngine| {
        eventually("a heartbeat", || started.process.heartbeats() == 1);
        let asking = thread::spawn({
            let connection = started.connection.clone();
            move || connection.send(&EngineRequest::get(&["test", "hang"])).is_err()
        });
        eventually("it hangs", || started.connection.send(&EngineRequest::get(&["test", "log"])).is_err());
        asking
    };
    let started = bench.start();
    let asking = hangs(&started);
    assert!(lock(&bench.host.lost).is_empty() && group_runs(started.process.pid()), "it does not end by itself");

    let asked = Instant::now();
    started.process.give_up();
    eventually("the loss is reported", || !lock(&bench.host.lost).is_empty());
    assert!(asked.elapsed() < Duration::from_secs(4), "{:?}", asked.elapsed());
    assert!(asking.join().unwrap(), "what it was asked fails");
    assert_eq!(lock(&bench.host.lost).len(), 1);
    assert_eq!(started.connection.phase(), ConnectionPhase::Retired);
    assert!(bench.connections.is_empty() && !group_runs(started.process.pid()));

    // Whoever stops one that was given up gives it no time to end by itself either.
    let next = ManagedEngineSpec { generation: EngineGeneration::new(2), ..bench.spec() };
    let next = bench.supervisor.start(&next).unwrap();
    assert_eq!(next.process.state(), RuntimeState::Ready);
    let asking = hangs(&next);
    let asked = Instant::now();
    next.process.give_up();
    let stopped = bench.supervisor.stop_generation(next.process.purpose(), next.process.generation(), SOON).unwrap();
    assert!(stopped.is_released() && asked.elapsed() < Duration::from_secs(4), "{stopped:?} {:?}", asked.elapsed());
    assert!(asking.join().unwrap() && !group_runs(next.process.pid()));
}

#[test]
fn an_engine_ends_itself_when_the_desktop_is_gone() {
    let bench = Bench::new("orphan");
    let spec = bench.spec();
    let launch = prepare(&spec).unwrap();
    let mut child = ManagedChild::spawn(&environment::process(&spec, PARENT_PORT_BRIDGE)).unwrap();
    let pipes = Pipes {
        stdin: child.take_stdin().unwrap(),
        stdout: child.take_stdout().unwrap(),
        stderr: child.take_stderr().unwrap(),
    };
    let groups = child.group_tracker();
    let (link, _calls) = Link::open(spec.generation, pipes, bench.host.clone(), groups).unwrap();
    link.start(&launch.command).unwrap();
    eventually("it is ready", || matches!(link.wait_started(SOON), Startup::Ready(_)));
    // Closes the engine's input, as the end of this process would.
    link.end();
    eventually("it exits", || matches!(child.try_status(), Ok(Some(status)) if status.success()));
}

/// The desktop was killed while the engine runs a loop of a plugin: no message and no timer of that thread is handled any
/// more, and nobody is left to end it from outside.
#[test]
fn an_engine_that_stands_still_does_not_outlive_the_desktop() {
    let bench = Bench::new("orphan-stands");
    let pid = bench.root.join("pid");
    let entry = bench.entry(&format!(
        "import {{ spawn }} from 'node:child_process'
         import {{ writeFileSync }} from 'node:fs'
         spawn(process.execPath, ['--eval', 'setTimeout(() => {{}}, 600000)'], {{ stdio: 'ignore' }})
         writeFileSync({pid:?}, String(process.pid))
         for (;;);"
    ));
    let mut desktop = RawBridge::under_a_desktop_of_its_own(&entry);
    let leader = || std::fs::read_to_string(&pid).ok()?.parse::<u32>().ok();
    eventually("the engine runs", || leader().is_some());
    let leader = leader().unwrap();
    let _left = EndsWithItsTest(leader);
    // As long as the desktop is there it may stand as long as it likes: only the desktop says when that is too long.
    thread::sleep(HOST_GONE_GRACE * 4);
    assert!(group_runs(leader));

    let killed = Instant::now();
    desktop.child.kill().unwrap();
    desktop.child.wait().unwrap();
    drop(desktop.child.stdin.take());
    eventually("nothing of it is left", || !group_runs(leader));
    assert!(killed.elapsed() >= HOST_GONE_GRACE, "it had its time to end by itself: {:?}", killed.elapsed());
}

#[test]
fn a_server_of_others_is_only_left() {
    let bench = Bench::new("external");
    let port = free_port().unwrap();
    let command = ProcessSpec::new(on_path("node"), &bench.root)
        .arg(fixture("protocol-engine.mjs"))
        .arg(port.to_string())
        .arg("their-password");
    let mut theirs = ManagedChild::spawn(&command).unwrap();
    let identity = ConnectionIdentity {
        key: ServerConnectionKey {
            endpoint: ServerEndpoint::new(format!("http://127.0.0.1:{port}")).unwrap(),
            owner: ServerOwner::External,
            generation: EngineGeneration::new(1),
        },
        account_epoch: AccountEpoch::new(2),
        purpose: EnginePurpose::Interactive,
    };
    let password = || Some(Redacted::new(String::from("their-password")));
    let connection = bench.connections.open(ConnectionSpec::new(identity.clone(), password())).unwrap();
    eventually("their server answers", || connection.handshake().is_ok());
    let _events = connection.subscribe();
    assert!(connection.subscription().wait_connected(SOON));

    // Moving to an engine of this desktop leaves the other server as it is.
    let ours = bench.start();
    let left = bench.connections.disconnect(&connection, SOON);
    assert_eq!((left.authority, left.unconfirmed), (StopAuthority::DisconnectOnly, 0));
    let refused = SendFailure::definite(DefiniteSendError::Conflict);
    let late = connection.submit(&submission("msg_1", "fix it"));
    assert_eq!(late, PromptAdmission::Rejected { failure: refused });
    assert_eq!(bench.supervisor.stop_all().len(), 1);
    assert!(!group_runs(ours.process.pid()));

    assert!(theirs.try_status().unwrap().is_none(), "their process still runs");
    let key = ServerConnectionKey { generation: EngineGeneration::new(2), ..identity.key.clone() };
    let again = ConnectionSpec::new(ConnectionIdentity { key, ..identity }, password());
    let again = bench.connections.open(again).unwrap();
    eventually("the stream is closed on their side", || {
        in_test(&again, "log")["streams"] == json!({ "open": 0, "opened": 1 })
    });
    assert_eq!(received(&again, "POST /api/session/ses_1/prompt"), 0);
}

// ── streams over the pipe ───────────────────────────────────────────────────────────────────

/// The bridge under one entry, with every byte of the host's side written and read by the test.
struct RawBridge {
    child: std::process::Child,
    frames: std::sync::mpsc::Receiver<PipeFrame>,
}

/// How long an engine without a desktop has in [`RawBridge::under_a_desktop_of_its_own`].
const HOST_GONE_GRACE: Duration = Duration::from_millis(200);

impl RawBridge {
    fn start(entry: &Path) -> Self {
        let mut node = Command::new(on_path("node"));
        Self::of(node.args(["--eval", PARENT_PORT_BRIDGE, "--"]).arg(entry))
    }

    /// The same below a process that stands for the desktop: it leads the engine's group no more than the real one does,
    /// and a test can kill it. The engine waits a shorter time than in earnest, and looks for the desktop more often.
    fn under_a_desktop_of_its_own(entry: &Path) -> Self {
        let mut bridge = PARENT_PORT_BRIDGE.to_owned();
        for (name, value) in [("HOST_GONE_GRACE_MS", HOST_GONE_GRACE.as_millis()), ("HOST_LOOK_MS", 20)] {
            let at = bridge.find(&format!("const {name} = ")).unwrap_or_else(|| panic!("the bridge has no {name}"));
            let end = at + bridge[at..].find('\n').unwrap();
            bridge.replace_range(at..end, &format!("const {name} = {value}"));
        }
        let mut shell = Command::new("/bin/sh");
        // With job control what it starts leads a group of its own.
        shell.args(["-c", "set -m; \"$@\" & wait", "desktop"]).arg(on_path("node"));
        Self::of(shell.args(["--eval", &bridge, "--"]).arg(entry))
    }

    fn of(command: &mut Command) -> Self {
        let mut child =
            command.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (sender, frames) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let (mut unread, mut chunk) = (Vec::new(), [0; 4096]);
            while let Ok(read @ 1..) = io::Read::read(&mut stdout, &mut chunk) {
                unread.extend_from_slice(&chunk[..read]);
                while let Some((frame, length)) = PipeFrame::decode_prefix(&unread).unwrap() {
                    unread.drain(..length);
                    let _ = sender.send(frame);
                }
            }
        });
        let bridge = Self { child, frames };
        let start = json!({ "v": 1, "generation": 7, "requestId": 1, "kind": "start" });
        bridge.write(&PipeFrame::control(start.to_string().into_bytes()).unwrap().encode().unwrap());
        bridge
    }

    fn write(&self, bytes: &[u8]) {
        io::Write::write_all(&mut self.child.stdin.as_ref().unwrap(), bytes).unwrap();
    }

    fn send(&self, frame: &PipeFrame) {
        self.write(&frame.encode().unwrap());
    }

    fn next(&self) -> PipeFrame {
        self.frames.recv_timeout(SOON).expect("a frame")
    }
}

impl Drop for RawBridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn data(channel_id: u32, bytes: &[u8]) -> PipeFrame {
    PipeFrame::StreamData { generation: 7, channel_id, bytes: bytes.to_vec() }
}

fn credit(channel_id: u32, granted_bytes: u32) -> PipeFrame {
    PipeFrame::StreamCredit { generation: 7, channel_id, granted_bytes }
}

#[test]
fn the_engine_side_of_a_stream_keeps_to_the_credit_and_ends_only_the_channel_that_breaks_it() {
    const WINDOW: u32 = 256 * 1024;
    let bench = Bench::new("raw-stream");
    let bridge = RawBridge::start(&bench.entry(
        "globalThis.__codepuppyPipeStreams?.onStream((stream) => {
           stream.on('message', ({ data }) => {
             stream.postMessage(data)
             if (data.toString() === 'last!') stream.close()
           })
           stream.start()
         })",
    ));
    let open = |channel_id, window_bytes| PipeFrame::StreamOpen { generation: 7, channel_id, window_bytes };
    let closed = |channel_id, reason| PipeFrame::StreamClose { generation: 7, channel_id, reason };

    // Six bytes over a window of four: the last two wait for more credit.
    bridge.send(&open(1, 4));
    assert_eq!(bridge.next(), credit(1, WINDOW), "the stream is taken, not cancelled");
    bridge.send(&data(1, b"abcdef"));
    assert_eq!([bridge.next(), bridge.next()], [data(1, b"abcd"), credit(1, 6)]);
    bridge.send(&credit(1, 2));
    assert_eq!(bridge.next(), data(1, b"ef"));

    // Closed by the engine while a byte waits: that one still leaves, nothing more is handed on, and
    // the host gets its credit back, for it may be waiting for that before it reads.
    bridge.send(&open(5, 4));
    assert_eq!(bridge.next(), credit(5, WINDOW));
    bridge.send(&data(5, b"last!"));
    assert_eq!([bridge.next(), bridge.next()], [data(5, b"last"), credit(5, 5)]);
    bridge.send(&data(5, b"unwanted"));
    assert_eq!(bridge.next(), credit(5, 8));
    bridge.send(&credit(5, 9));
    assert_eq!([bridge.next(), bridge.next()], [data(5, b"!"), closed(5, StreamCloseReason::Eof)]);

    // Of another generation, or for a channel that is not open: nothing answers.
    bridge.send(&PipeFrame::StreamData { generation: 6, channel_id: 1, bytes: b"old".to_vec() });
    bridge.send(&data(9, b"nobody"));
    // More than was granted, and a channel opened twice: only that channel ends.
    bridge.send(&open(3, 4));
    assert_eq!(bridge.next(), credit(3, WINDOW));
    bridge.send(&data(3, &vec![0; WINDOW as usize + 1]));
    assert_eq!(bridge.next(), closed(3, StreamCloseReason::ProtocolError));
    bridge.send(&credit(1, 1));
    bridge.send(&data(1, b"g"));
    assert_eq!([bridge.next(), bridge.next()], [data(1, b"g"), credit(1, 1)], "the first stream goes on");
    bridge.send(&open(1, 4));
    assert_eq!(bridge.next(), closed(1, StreamCloseReason::ProtocolError));

    // The reserved channel and a frame of the wrong length: the pipe itself is broken.
    for (name, frame) in
        [("reserved", [2, 0, 0, 0, 12, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 4].as_slice()), ("short", &[5, 0, 0, 0, 1, 0])]
    {
        let bridge = RawBridge::start(&bench.entry(""));
        bridge.write(frame);
        assert_eq!(broken_pipe(bridge, name)["code"], "pipe-protocol", "{name}");
    }
}

/// What the engine end reports before it gives up a broken pipe. It ends with exit code 1.
fn broken_pipe(mut bridge: RawBridge, name: &str) -> Value {
    let PipeFrame::ControlJson { payload } = bridge.next() else { panic!("{name}: no report") };
    let header = ControlEnvelopeHeader::parse(&payload).unwrap_or_else(|error| panic!("{name}: {error}"));
    assert_eq!((header.generation, header.kind.as_str()), (7, "fatal-startup-error"), "{name}");
    assert_eq!(bridge.child.wait().unwrap().code(), Some(1), "{name}");
    serde_json::from_slice(&payload).unwrap()
}

#[test]
fn both_ends_refuse_a_control_message_whose_header_is_not_whole() {
    let bench = Bench::new("raw-header");
    let entry = bench.entry("process.parentPort.on('message', () => {})");
    let whole = json!({ "v": 1, "generation": 7, "requestId": 2, "kind": "note", "secret": "sk-in-the-body" });
    assert!(ControlEnvelopeHeader::parse(whole.to_string().as_bytes()).is_ok());
    let changed = |member: &str, value: Value| {
        let mut message = whole.clone();
        message[member] = value;
        message.to_string()
    };
    let without = |member: &str| {
        let mut message = whole.clone();
        message.as_object_mut().unwrap().remove(member);
        message.to_string()
    };
    let malformed = [
        ("another version", changed("v", json!(2))),
        ("no version", without("v")),
        ("no generation", without("generation")),
        ("a negative generation", changed("generation", json!(-7))),
        ("a fractional generation", changed("generation", json!(7.5))),
        ("a generation as text", changed("generation", json!("7"))),
        ("a generation beyond 32 bits", changed("generation", json!(1u64 << 32))),
        ("no request id", without("requestId")),
        ("a negative request id", changed("requestId", json!(-1))),
        ("a fractional request id", changed("requestId", json!(0.5))),
        ("a request id as text", changed("requestId", json!("2"))),
        ("no kind", without("kind")),
        ("an empty kind", changed("kind", json!(""))),
        ("a kind that is no text", changed("kind", json!(["note"]))),
        ("a kind that is not printable", changed("kind", json!("no\nte"))),
        ("null", "null".to_owned()),
        ("a list", json!([1, 7, 2, "note"]).to_string()),
        ("a number", "7".to_owned()),
        ("text", json!("note").to_string()),
        ("no JSON", "{".to_owned()),
    ];
    thread::scope(|scope| {
        for (name, message) in &malformed {
            assert!(ControlEnvelopeHeader::parse(message.as_bytes()).is_err(), "{name}");
            let bridge = RawBridge::start(&entry);
            // Written by hand: a frame of this side is refused before it could leave.
            let length = u32::try_from(message.len()).unwrap().to_be_bytes();
            bridge.write(&[&[1], length.as_slice(), message.as_bytes()].concat());
            scope.spawn(move || {
                let report = broken_pipe(bridge, name);
                assert_eq!(report["code"], "pipe-protocol", "{name}");
                assert!(!report.to_string().contains("sk-in-the-body"), "{name}: {report}");
            });
        }
    });
}

/// The protocol server with `source` beside it, which finds the bridge's streams as `streams`, the
/// parent port as `port`, and `told(what, act)` for what [`tell`] says.
fn start_with(bench: &Bench, supervisor: &ManagedEngineSupervisor, source: &str) -> ManagedEngineProcess {
    started_with(bench, supervisor, source).process
}

fn started_with(bench: &Bench, supervisor: &ManagedEngineSupervisor, source: &str) -> StartedEngine {
    let entry = bench.entry(&format!(
        "import {:?}
         const [streams, port] = [globalThis.__codepuppyPipeStreams, process.parentPort]
         const told = (what, act) => port.on('message', ({{ data, ports }}) => data.told === what && act(...ports))
         {source}",
        format!("file://{}", fixture("protocol-engine.mjs").display()),
    ));
    supervisor.start(&ManagedEngineSpec { entry, ..bench.spec() }).unwrap()
}

fn tell(process: &ManagedEngineProcess, what: &str, stream: Option<&EngineStreamChannel>) {
    let stream = stream.map(|stream| json!({ "channelId": stream.channel_id() }));
    process.request("codepuppy.test", "none", &json!({ "told": what, "stream": stream })).unwrap();
}

/// The very module the engine measures with, in front of the real end of the pipe.
#[test]
fn an_engine_tells_of_each_model_step_once_and_only_a_host_that_reads_it() {
    let bench = Bench::new("steps");
    let timing = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../packages/util/src/codepuppy-permission-timing.ts");
    let engine = start_with(
        &bench,
        &bench.supervisor,
        &format!(
            "const {{ toolsAssembled, permissionStep, permissionPolicy }} = await import('file://{timing}')
             const said = port.postMessage
             port.postMessage = (message) => {{
               said(message)
               if (message.stepId === 'msg_unsent') throw new Error('the pipe is full')
             }}
             const step = async (id, work, cache = 'hit', interrupted = false) => {{
               const tools = {{}}
               toolsAssembled(tools, performance.now() - 2, cache)
               const over = permissionStep('ses_1', id, tools)
               if (work) await permissionPolicy('ses_1', work).catch(() => {{}})
               over?.(interrupted)
             }}
             told('go', async () => {{
               await step('msg_1', async () => 'hit')
               await step('msg_1', async () => 'miss')
               await step('msg_2', async () => 'hit', 'miss')
               await step('msg_3', async () => 'bypass', 'miss')
               await step('msg_4', async () => {{ throw new Error('the policy is broken') }})
               await step('msg_never', undefined)
               const left = {{}}
               toolsAssembled(left, performance.now(), 'hit')
               const over = permissionStep('ses_2', 'msg_5', left)
               void permissionPolicy('ses_2', () => new Promise(() => {{}}))
               over(true)
               await step('msg_unsent', async () => 'hit')
               said({{ type: 'engine.permission.v1', id: 99, stepId: '/work/site', durationUs: 1, cacheResult: 'hit', outcome: 'ok' }})
               port.diagnostics = undefined
               await step('msg_unread', async () => 'hit')
               port.diagnostics = ['engine.permission.v2']
               await step('msg_unread', async () => 'hit')
               console.log('all steps are over')
             }})"
        ),
    );
    tell(&engine, "go", None);
    eventually("every step is over", || printed(&engine, "all steps are over") == 1);
    eventually("the last step arrives", || lock(&bench.host.steps).len() >= 6);
    let steps = lock(&bench.host.steps).clone();
    let generation = bench.spec().generation;
    assert!(steps.iter().all(|(of, _)| *of == generation), "{steps:?}");
    let seen: Vec<_> = steps.iter().map(|(_, step)| (step.step_id.as_str(), step.cache, step.outcome)).collect();
    let of = |cache, outcome| move |step| (step, cache, outcome);
    let ok = |cache| of(cache, PermissionOutcome::Ok);
    assert_eq!(
        seen,
        [
            ok(PermissionCache::Hit)("msg_1"),
            ok(PermissionCache::Miss)("msg_2"),
            ok(PermissionCache::Bypass)("msg_3"),
            of(PermissionCache::Hit, PermissionOutcome::Failed)("msg_4"),
            of(PermissionCache::Hit, PermissionOutcome::Cancelled)("msg_5"),
            ok(PermissionCache::Hit)("msg_unsent"),
        ]
    );
    assert!(steps.iter().all(|(_, step)| step.duration_us < 1_000_000), "{steps:?}");
    // The two milliseconds of the snapshot are in every one that says it took them.
    assert!(steps.iter().filter(|(_, step)| step.step_id != "msg_5").all(|(_, step)| step.duration_us >= 2_000));
    let mut requests: Vec<_> = steps.iter().map(|(_, step)| step.request_id).collect();
    requests.dedup();
    assert_eq!(requests.len(), steps.len(), "each has a request of its own");
    let refused = engine.output().iter().filter(|line| line.contains("an engine diagnostic was not taken")).count();
    assert_eq!(refused, 1, "{:?}", engine.output());
    assert_eq!(printed(&engine, "[codepuppy] a diagnostic was not sent: the pipe is full"), 1, "{:?}", engine.output());
}

/// The entry says it with every beat (`packages/ext/host/main/sidecar.ts`), and nobody else knows it.
#[test]
fn a_beat_says_which_plugins_the_engine_would_not_run_and_which_list_of_the_packages_it_goes_by() {
    let bench = Bench::new("refusals");
    let process = start_with(
        &bench,
        &bench.supervisor,
        "const refused = { packageId: 'com.example.notes', scopeKey: 'global', entryId: 'main', directory: '/work/repo' }
         const beat = (refusals, revision) => port.postMessage({ type: 'engine.heartbeat', refusals, revision })
         told('refused', () => beat([{ ...refused, code: 'policy-denied' }], 7))
         told('runs again', () => beat([]))",
    );
    let says = |what: &str| {
        let beats = process.heartbeats();
        tell(&process, what, None);
        eventually(what, || process.heartbeats() > beats);
        said_with_life(&bench, &process)
    };
    eventually("a heartbeat", || process.heartbeats() == 1);
    let refused = says("refused");
    assert_eq!(
        refused.refusals.iter().map(|one| (one.package_id.as_str(), one.code)).collect::<Vec<_>>(),
        [("com.example.notes", HostCodeError::PolicyDenied)]
    );
    assert_eq!(refused.revision, Some(7));
    let runs_again = says("runs again");
    assert_eq!((runs_again.refusals, runs_again.revision), (vec![], None));
}

/// What the host was told with the last sign of life of `process`, the only engine of `bench`.
fn said_with_life(bench: &Bench, process: &ManagedEngineProcess) -> EngineHeartbeat {
    eventually("the host is told", || lock(&bench.host.beats).len() as u64 == process.heartbeats());
    lock(&bench.host.beats).last().cloned().unwrap()
}

/// How often the engine printed `line`.
fn printed(process: &ManagedEngineProcess, line: &str) -> usize {
    process.output().iter().filter(|known| *known == line).count()
}

/// No two neighbouring windows of it are alike.
fn long_bytes(length: usize) -> Vec<u8> {
    (0..length).map(|index| u8::try_from((index + index / 251) % 251).unwrap()).collect()
}

/// Like `recv`, but fails when nothing comes.
fn brought(stream: &EngineStreamChannel) -> Result<Vec<u8>, StreamEnded> {
    let mut brought = Ok(None);
    eventually("the stream brings something", || {
        brought = stream.try_recv();
        brought != Ok(None)
    });
    brought.map(Option::unwrap)
}

fn read(stream: &EngineStreamChannel, length: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    while bytes.len() < length {
        bytes.extend(brought(stream).unwrap());
    }
    bytes
}

/// Sends `pieces` from a thread of its own, which the end of the stream ends. Tells how many left.
fn send_all(stream: &Arc<EngineStreamChannel>, pieces: Vec<Vec<u8>>) -> Arc<AtomicUsize> {
    let sent = Arc::new(AtomicUsize::new(0));
    let (stream, counted) = (Arc::clone(stream), Arc::clone(&sent));
    thread::spawn(move || {
        for piece in pieces {
            stream.send(&piece).unwrap();
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });
    sent
}

const PIECE: usize = 64 * 1024;

#[test]
fn a_stream_of_the_host_waits_for_the_engine_and_brings_every_byte_back() {
    let bench = Bench::new("host-stream");
    let engine = start_with(
        &bench,
        &bench.supervisor,
        "streams.onStream((stream) => {
           stream.on('message', ({ data }) => stream.postMessage(data))
           stream.on('close', (reason) => console.log('closed', reason))
           told('start', () => stream.start())
         })",
    );
    let stream = Arc::new(engine.open_stream().unwrap());
    let bytes = long_bytes(16 * PIECE + 13);
    let sent = send_all(&stream, bytes.chunks(PIECE).map(<[u8]>::to_vec).collect());
    // A window of four pieces, which the engine has not begun to read.
    eventually("the window is full", || sent.load(Ordering::SeqCst) == 4);
    thread::sleep(Duration::from_millis(100));
    assert_eq!((sent.load(Ordering::SeqCst), stream.try_recv()), (4, Ok(None)));
    tell(&engine, "start", None);
    assert!(read(&stream, bytes.len()) == bytes, "the bytes came back changed");
    assert_eq!((sent.load(Ordering::SeqCst), stream.try_recv()), (17, Ok(None)));

    stream.close(StreamCloseReason::Eof);
    stream.close(StreamCloseReason::Cancelled);
    let ended = StreamEnded(StreamCloseReason::Eof);
    assert_eq!((stream.recv(), stream.send(b"late")), (Err(ended), Err(ended)));
    drop(stream);
    eventually("the engine sees the end", || printed(&engine, "closed eof") == 1);

    // A stream still open when the engine stops ends with it, for both sides and whoever waits.
    let open = engine.open_stream().unwrap();
    tell(&engine, "start", None);
    open.send(b"x").unwrap();
    assert_eq!(open.recv(), Ok(b"x".to_vec()));
    thread::scope(|scope| {
        let waiting = scope.spawn(|| open.recv());
        bench.supervisor.stop_all();
        assert_eq!(waiting.join().unwrap(), Err(StreamEnded(StreamCloseReason::GenerationEnded)));
    });
    assert_eq!(engine.open_stream().unwrap_err(), WireError::Mux(MuxError::Retired));
    let closes = engine.output().into_iter().filter(|line| line.starts_with("closed")).collect::<Vec<_>>();
    assert_eq!(closes, ["closed eof", "closed generation-ended"]);
}

#[test]
fn a_stream_of_the_engine_keeps_to_its_small_window_and_ends_behind_its_last_byte() {
    let bench = Bench::new("engine-stream");
    let engine = start_with(
        &bench,
        &bench.supervisor,
        "const stream = streams.openStream(5)
         stream.on('message', ({ data }) => console.log('got', data.toString()))
         stream.on('drain', () => console.log('drained'))
         stream.on('close', (reason) => console.log('closed', reason))
         told('start', () => stream.start())
         told('send', () => {
           const bytes = Buffer.from(Array.from({ length: 600_000 }, (_, index) => (index + Math.floor(index / 251)) % 251))
           console.log('all left', stream.postMessage(bytes))
           stream.on('drain', () => { stream.postMessage('end'); stream.close(); stream.close() })
         })",
    );
    eventually("the host is given the stream", || lock(&bench.host.streams).len() == 1);
    let stream = Arc::new(lock(&bench.host.streams).pop().unwrap());
    let sent = send_all(&stream, vec![b"0123456789ab".to_vec()]);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(sent.load(Ordering::SeqCst), 0, "twelve bytes do not fit a window of five");
    tell(&engine, "start", None);
    eventually("the engine reads", || printed(&engine, "got ab") == 1);
    assert_eq!((printed(&engine, "got 01234"), printed(&engine, "got 56789")), (1, 1));

    // More than the host's window, so the engine keeps the rest until the host reads.
    tell(&engine, "send", None);
    eventually("the engine waits", || printed(&engine, "all left false") == 1);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(printed(&engine, "drained"), 0);
    let expected = [long_bytes(600_000), b"end".to_vec()].concat();
    assert!(read(&stream, expected.len()) == expected, "the bytes arrived changed");
    assert_eq!(brought(&stream), Err(StreamEnded(StreamCloseReason::Eof)));
    drop(stream);
    bench.supervisor.stop_all();
    assert_eq!((printed(&engine, "drained"), printed(&engine, "closed eof")), (1, 1));
}

#[test]
fn a_message_brings_the_stream_it_names_and_a_stream_nobody_takes_is_cancelled() {
    /// Takes no streams, as a host that does not mention them.
    struct NoStreams;
    impl SidecarHost for NoStreams {
        fn receive(&self, _: SidecarCall) {}
        fn engine_ends(&self, _: EngineGeneration) {}
        fn engine_lost(&self, _: EngineLost) {}
    }
    let bench = Bench::new("named-stream");
    let clock = Arc::new(SystemClock::new());
    let supervisor = ManagedEngineSupervisor::new(Arc::clone(&bench.connections), Arc::new(NoStreams), clock);
    // The entry uses the port as `portChannel` in `connector-launch-sidecar.ts` does.
    let engine = start_with(
        &bench,
        &supervisor,
        "const refused = streams.openStream()
         refused.on('close', (reason) => console.log('refused', reason))
         refused.start()
         told('take', (lines) => {
           lines.on('message', ({ data }) => data.end ? console.log('ended', JSON.stringify(data)) : lines.postMessage({ message: `<${data.message}>` }))
           lines.on('close', () => console.log('lines closed'))
           lines.start()
         })",
    );
    eventually("the host refuses", || printed(&engine, "refused cancelled") == 1);

    let [unnamed, named] = std::array::from_fn(|_| engine.open_stream().unwrap());
    // Before the message that names it.
    named.send(b"early\r\nin tw").unwrap();
    tell(&engine, "take", Some(&named));
    for part in ["o parts\n\n", "caf\u{e9}\n"] {
        named.send(part.as_bytes()).unwrap();
    }
    let lines = "<early>\n<in two parts>\n<caf\u{e9}>\n";
    assert_eq!(String::from_utf8(read(&named, lines.len())).unwrap(), lines);
    assert_eq!(brought(&unnamed), Err(StreamEnded(StreamCloseReason::Cancelled)));
    // What the host says itself is no message of the connector, nor is what it had begun.
    named.send(b"half a mess\0{\"exitCode\":3,\"stderrTail\":\"no key\"}\n").unwrap();
    named.close(StreamCloseReason::Eof);
    assert_eq!(brought(&named), Err(StreamEnded(StreamCloseReason::Eof)), "the named one was not cancelled");
    let ended = "ended {\"end\":{\"exitCode\":3,\"stderrTail\":\"no key\"}}";
    eventually("the end is told", || printed(&engine, ended) == 1);
    supervisor.stop_all();
    assert_eq!((printed(&engine, "refused cancelled"), printed(&engine, "lines closed")), (1, 1));
}

// ── the engine of this repository ───────────────────────────────────────────────────────────

/// An OpenAI-compatible model that answers "done" to everything.
fn model_stub() -> LoopbackServer {
    LoopbackServer::start(|_| {
        let chunk = |delta: Value, finish: Value| {
            let choice = json!({ "index": 0, "delta": delta, "finish_reason": finish });
            let chunk = json!({ "id": "c", "object": "chat.completion.chunk", "created": 1, "model": "m", "choices": [choice] });
            format!("data: {chunk}\n\n")
        };
        let answer = chunk(json!({ "role": "assistant", "content": "done" }), Value::Null)
            + &chunk(json!({}), json!("stop"))
            + "data: [DONE]\n\n";
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        Reply::Raw(format!("{head}{answer}").into_bytes())
    })
}

/// Set to run the engine of this repository, which starts from its sources. The other
/// tests here cover the same ports with the protocol server.
const FULL_ENGINE: &str = "CODEPUPPY_TEST_FULL_ENGINE";

#[test]
fn the_engine_of_this_repository_works_through_every_port() {
    if std::env::var_os(FULL_ENGINE).is_none() {
        // Written past the harness, which keeps what a passing test prints to itself.
        let _ = io::Write::write_all(
            &mut io::stderr(),
            format!("\nNOT RUN: the engine of this repository; set {FULL_ENGINE}=1 to run it\n").as_bytes(),
        );
        return;
    }
    let bench = Bench::new("tree");
    let model = model_stub();
    let mut spec = bench.spec();
    spec.runtime = ManagedNodeRuntime::Node(on_path("bun"));
    spec.entry = fixture("tree-engine.ts");
    spec.limits.start = Duration::from_secs(60);
    spec.default_directory = Some(CanonicalDirectory::new(bench.root.join("repo").to_str().unwrap()).unwrap());
    let place = |path: &str, content: String| {
        let file = bench.root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, content).unwrap();
        file.to_str().unwrap().to_owned()
    };
    // The extension from its sources, as `bootstrap-launch-parity.engine.cases.ts` installs it.
    let plugin =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../packages/ext/src/plugin.ts").canonicalize().unwrap();
    place("ext/server.js", format!("export {{ default }} from {}\n", json!(plugin)));
    // A data root apart from the home, which the extension refuses to share.
    let data_root = bench.root.join("U").to_str().unwrap().to_owned();
    std::fs::create_dir_all(&data_root).unwrap();
    spec.bootstrap.paths.global_root.clone_from(&data_root);
    spec.bootstrap.paths.user_config = Some(format!("{data_root}/config.jsonc"));
    spec.bootstrap.paths.user_data = data_root;
    let ext = |name: &str| bench.root.join("ext").join(name).to_str().unwrap().to_owned();
    spec.bootstrap.paths.ext = Some(ExtPluginPaths {
        plugin: bench.root.join("ext").to_str().unwrap().to_owned(),
        bundled_manifest: ext("bundled-tools.json"),
    });
    // What the engine offers of the platform is the catalog that was applied (`codepuppy-live-allowlist.ts`).
    let offered = json!({
        "id": "m", "pricing": { "input": 1, "output": 1 }, "display": { "name": "M", "brand": "test" },
        "limits": { "context": 128_000, "output": 8_000 }, "imageInput": false,
    });
    let platform = json!({ "fetchedAt": "2026-12-22T00:00:00Z", "pricingBasisModelId": "m", "models": [offered] });
    place(
        "U/cache/models/codepuppy-applied-catalog.json",
        json!({ "generation": 1, "platform": platform }).to_string(),
    );
    let key_file = bench.root.join("U/credentials/secrets/CODEPUPPY_API_KEY").to_str().unwrap().to_owned();
    spec.bootstrap.platform.credential_file.clone_from(&key_file);
    spec.bootstrap.platform.model_proxy_base_url = Some(format!("{}/v1", model.url()));
    let key = Redacted::new(String::from("key-from-the-table"));
    let entry = CredentialRefEntry::new(key_file, key, CredentialUse::Inline).unwrap();
    spec.credentials = CredentialsTable::new(vec![entry]).unwrap();

    // The user's own file (`engine-config-inputs.ts`): a connector of theirs, and another address and another way to
    // sign in for the models of the platform, which are not theirs to say.
    let users = json!({
        "mcp": { "servers": { "mine": { "type": "local", "command": ["/usr/bin/true"] } } },
        "providers": { "codepuppy": {
            "settings": { "baseURL": "http://127.0.0.1:9/v1", "ofTheUser": true },
            "identity": "not-configured",
        } },
    });
    place("U/state/engine/user-last-good.jsonc", users.to_string());

    let directory = spec.default_directory.clone().unwrap();
    let started = bench.supervisor.start(&spec).unwrap_or_else(|failure| panic!("{failure:?}"));
    assert!(started.extension_ready_at.is_some_and(|at| at >= started.http_ready_at), "{started:?}");
    let StartedEngine { process, connection: engine, events, .. } = started;
    // The real extension takes the lists and confirms each, also when the next one is under way already.
    let running = |id: &str| UnattendedSession { session_id: id.into(), agent: None, prompt_id: "msg_1".into() };
    let lists = [vec![running("ses_a")], vec![running("ses_a"), running("ses_b")], Vec::new()];
    let lists = lists.map(|sessions| process.publish_unattended(sessions).unwrap());
    assert_eq!(lists.map(|list| list.wait(SOON)), [UnattendedDelivery::Acknowledged; 3], "{:?}", process.output());
    // Nor does it take a table without saying so. The one it gets when it loads a folder is the same.
    *lock(&bench.host.table) = Some(spec.credentials.clone());
    let table = CredentialsSnapshot { revision: 1, credentials: spec.credentials.clone() };
    let pushed = process.push_credentials(table).unwrap();
    assert_eq!(pushed.wait(SOON), RevisionDelivery::Applied, "{:?}", process.output());
    let registered = LiveEngineRegistrationSource::new(engine.clone(), Some(directory.clone())).snapshot().unwrap();
    let selected =
        EngineModelRef { provider_id: ProviderId::new("codepuppy").unwrap(), model_id: ModelId::new("m").unwrap() };
    assert_eq!(registered.generation, spec.generation);
    eventually("a heartbeat", || process.heartbeats() > 0);
    assert_eq!(said_with_life(&bench, &process).active_turns, 0);
    assert!(
        matches!(&registered.facts, EngineModelFacts::Ready(models) if models.contains(&selected)),
        "{registered:?}"
    );

    // A folder the engine has not opened yet answers for itself at once: it has the user's connector, whose name is
    // not free there, and the models.
    for name in ["second", "third", "fourth"] {
        let folder = bench.root.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let folder = CanonicalDirectory::new(folder.to_str().unwrap()).unwrap();
        match name {
            "second" => {
                let mine = engine.connector("mine", Some(&folder)).unwrap();
                assert!(mine.is_some(), "the connectors of a folder that is just opening");
            }
            // Nobody named the folder before, as when a window opens it.
            "fourth" => assert_eq!(engine.folder_viewed(&folder), Ok(()), "a window that has it open"),
            _ => {}
        }
        let there = LiveEngineRegistrationSource::new(engine.clone(), Some(folder)).snapshot().unwrap();
        assert_eq!(there.facts, registered.facts);
    }

    let provider = EngineRequest::get(&["api", "provider", "codepuppy"]);
    let provider = provider.query("location[directory]", directory.as_str());
    let provider: Value = engine.send(&provider).unwrap().json().unwrap();
    let (settings, ours) = (&provider["data"]["settings"], format!("{}/v1", model.url()));
    assert_eq!(
        (&settings["ofTheUser"], &settings["baseURL"]),
        (&json!(true), &json!(ours)),
        "both files count, in order"
    );

    // The engine must hand back exactly what was typed, or a sent prompt would look like another.
    let typed = "  first line\n\n\u{a0}zweite Zeile 🐶\t\n ";
    let first = PromptSubmissionSnapshot {
        directory: directory.clone(),
        model: Some(selected),
        ..submission("msg_01first", typed)
    };
    assert_eq!(engine.submit(&first), PromptAdmission::Admitted);
    let mut finished = false;
    while !finished {
        finished = matches!(next(&events), EngineLiveNotification::SessionEvent { event, .. }
            if event.event == TimelineEvent::ExecutionIdle);
    }
    // It told how long it took to put the tools of its one model step together, under the message the step answers.
    let steps = lock(&bench.host.steps).clone();
    let [(of, step)] = steps.as_slice() else { panic!("one model step: {steps:?}") };
    assert_eq!((*of, step.step_id.as_str(), step.outcome), (spec.generation, "msg_01first", PermissionOutcome::Ok));
    println!("engine.permission.v1: {step:?}");

    let history = engine.fetch_history_snapshot(&session()).unwrap();
    let texts: Vec<_> = history.messages.iter().flat_map(|message| &message.parts).map(|part| &part.payload).collect();
    let text = |text: &str| PartPayload::Text(TextPart { text: text.to_owned() });
    assert!(texts.contains(&&text(typed)) && texts.contains(&&text("done")), "{texts:?}");
    let asked = model.requests();
    assert!(asked.iter().all(|request| request.header("authorization") == Some("Bearer key-from-the-table")));
    assert!(!asked.is_empty());

    let reused = PromptSubmissionSnapshot { text: "something else".into(), ..first.clone() };
    let conflict = SendFailure::definite(DefiniteSendError::Conflict);
    assert_eq!(engine.submit(&reused), PromptAdmission::Rejected { failure: conflict });
    let wrong = PromptSubmissionSnapshot { message_id: message("wrong_1"), ..first };
    let invalid = SendFailure::definite(DefiniteSendError::InvalidRequest);
    assert_eq!(engine.submit(&wrong), PromptAdmission::Rejected { failure: invalid });
    assert_eq!(engine.probe_admitted(&session(), &message("msg_01first")), ReconcileOutcome::Accepted);
    assert_eq!(engine.probe_admitted(&session(), &message("msg_01other")), ReconcileOutcome::Absent);

    // A command has no id of ours. What it made is known by not having been there, a message as well as a notice.
    let command = |text: &str| PromptSubmissionSnapshot {
        directory: directory.clone(),
        ..submission("msg_01a2961cce80_000000000000001f_000000000009", text)
    };
    let run = |name: &str, said: &str| {
        let sent = command(&format!("/{name} {said}"));
        assert_eq!(engine.called(&directory, name, None), Ok(Some(CallKind::Command)), "{name}");
        let before = engine.before_command(&sent, name).unwrap();
        assert_eq!(engine.probe_command(&sent, &before), ReconcileOutcome::Absent, "{name}");
        let admission = engine.call(&sent, &SlashCall { kind: CallKind::Command, name, said });
        (admission, engine.probe_command(&sent, &before))
    };
    let invalid = PromptAdmission::Rejected { failure: SendFailure::definite(DefiniteSendError::InvalidRequest) };
    assert_eq!(run("goal", "pause"), (invalid, ReconcileOutcome::Absent), "there is none, says the engine");
    assert_eq!(run("init", ""), (PromptAdmission::Admitted, ReconcileOutcome::Accepted));
    let idle = || {
        while !matches!(next(&events), EngineLiveNotification::SessionEvent { event, .. }
        if event.event == TimelineEvent::ExecutionIdle)
        {}
    };
    idle();
    assert_eq!(run("goal", "tidy up"), (PromptAdmission::Admitted, ReconcileOutcome::Accepted));
    assert_eq!(run("goal", "clear").0, PromptAdmission::Admitted);
    idle();

    let staged = StagedPromptRef {
        run_id: AutomationRunId::new("run_1").unwrap(),
        session_id: SessionId::new("ses_automation").unwrap(),
        message_id: message("msg_02staged"),
    };
    let request = StageRequest {
        automation: AutomationId::new("auto_1").unwrap(),
        workspace_directory: None,
        staged: staged.clone(),
        prompt: "report".into(),
        model: None,
        delivery: PromptDelivery::Queue,
        resume: false,
    };
    engine.stage(&request).unwrap();
    assert_eq!(engine.probe(&staged), StagedProbe::Pending { delivery: PromptDelivery::Queue });
    engine.steer(&staged).unwrap();
    eventually("the automation's turn ends", || {
        matches!(engine.probe(&staged), StagedProbe::Finished { outcome: TurnOutcome::Completed { .. }, .. })
    });

    let nobody = engine.reply_reject(&ApprovalRequestId::new("per_nobody").unwrap(), &engine.fence());
    assert!(matches!(nobody, Err(MutationFailure::Definite { .. })), "{nobody:?}");

    let report = bench.supervisor.stop(EnginePurpose::Interactive).unwrap();
    assert!(matches!(report.process, StopOutcome::AlreadyExited(status) if status.success()), "{report:?}");
    assert!(!group_runs(process.pid()) && !listens(&engine));
}

struct NodeProcessGuard {
    node: PathBuf,
    pid: u32,
}

impl Drop for NodeProcessGuard {
    fn drop(&mut self) {
        if self.pid > 0 {
            let script = format!(
                "try {{ process.kill(-{}, 'SIGKILL') }} catch {{}} try {{ process.kill({}, 'SIGKILL') }} catch {{}}",
                self.pid, self.pid
            );
            let _ = Command::new(&self.node).args(["--eval", &script]).output();
        }
    }
}

fn port_open(port: u16) -> bool {
    std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok()
}

fn within(limit: Duration, what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen within {limit:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn node_pid_alive(node: &Path, pid: u32) -> bool {
    let script = format!(
        "try {{ process.kill({pid}, 0); process.exit(0) }} catch (e) {{ process.exit(e && e.code === 'ESRCH' ? 1 : 0) }}"
    );
    Command::new(node).args(["--eval", &script]).status().is_ok_and(|s| s.success())
}

/// Connectors, plug-in hosts and shell commands run in detached process groups below the engine.
/// Across planned end (including a launcher that already exited leaving a grandchild in its own
/// group), crash and silence they are asked first and killed after the engine's own grace period
/// if they ignore it, while unrelated processes stay untouched. Uses cross-platform Node doubles.
#[test]
fn an_engine_ending_ends_its_detached_child_and_grandchild_first_asked_then_killed() {
    let bench = Bench::new("descendants");
    let node = on_path("node");
    let is_unix = std::env::consts::FAMILY == "unix";
    let mut bystander = Command::new(&node).args(["--eval", "setInterval(() => {}, 60_000)"]).spawn().unwrap();

    // First prove a launcher that spawns a grandchild in its own group and exits before stop.
    {
        let case_dir = bench.root.join("launcher-exited-first");
        std::fs::create_dir_all(&case_dir).unwrap();
        let pids_path = case_dir.join("pids.json");
        let grand_term = case_dir.join("grand-term");
        let grand_file = case_dir.join("grand.mjs");
        std::fs::write(
            &grand_file,
            format!(
                "import {{ createServer }} from 'node:net'\n\
                 import {{ renameSync, writeFileSync }} from 'node:fs'\n\
                 process.on('SIGTERM', () => {{ writeFileSync({grand_term:?}, 'term'); process.exit(0) }})\n\
                 const srv = createServer()\n\
                 srv.listen(0, '127.0.0.1', () => {{\n\
                   const tmp = {pids_path:?} + '.tmp'\n\
                   writeFileSync(tmp, JSON.stringify({{ child: Number(process.env.CHILD_PID), grand: process.pid, grandPort: srv.address().port }}))\n\
                   renameSync(tmp, {pids_path:?})\n\
                 }})\n\
                 setInterval(() => {{}}, 60_000)"
            ),
        )
        .unwrap();
        let child_file = case_dir.join("child.mjs");
        std::fs::write(
            &child_file,
            format!(
                "import {{ existsSync }} from 'node:fs'\n\
                 import {{ spawn }} from 'node:child_process'\n\
                 spawn(process.execPath, [{grand_file:?}], {{ detached: true, stdio: 'ignore', env: {{ ...process.env, CHILD_PID: String(process.pid) }} }}).unref()\n\
                 const poll = () => existsSync({pids_path:?}) ? process.exit(0) : setTimeout(poll, 10)\n\
                 poll()"
            ),
        )
        .unwrap();
        let entry = bench.entry(&format!(
            "import {:?}\n\
             import {{ spawn }} from 'node:child_process'\n\
             process.parentPort.on('message', ({{ data }}) => {{\n\
               if (data.told === 'spawn-tree') spawn(process.execPath, [{child_file:?}], {{ detached: true, stdio: 'ignore' }}).unref()\n\
             }})",
            format!("file://{}", fixture("protocol-engine.mjs").display()),
        ));
        let spec = ManagedEngineSpec { generation: EngineGeneration::new(100), entry, ..bench.spec() };
        let started = bench.supervisor.start(&spec).unwrap();
        tell(&started.process, "spawn-tree", None);
        eventually("grandchild listening", || pids_path.is_file());
        let pids: Value = serde_json::from_slice(&std::fs::read(&pids_path).unwrap()).unwrap();
        let child_pid = pids["child"].as_u64().unwrap() as u32;
        let grand_pid = pids["grand"].as_u64().unwrap() as u32;
        let grand_port = pids["grandPort"].as_u64().unwrap() as u16;
        let _child_guard = NodeProcessGuard { node: node.clone(), pid: child_pid };
        let _grand_guard = NodeProcessGuard { node: node.clone(), pid: grand_pid };
        eventually("launcher exited before stop", || !node_pid_alive(&node, child_pid));
        assert!(port_open(grand_port), "grandchild still runs after launcher exited");

        let report = bench.supervisor.stop(EnginePurpose::Interactive).unwrap();
        assert!(report.is_released(), "launcher-exited-first: {report:?}");
        within(Duration::from_secs(5), "grandchild ended", || {
            !port_open(grand_port) && !node_pid_alive(&node, grand_pid)
        });
        if is_unix {
            assert_eq!(std::fs::read_to_string(&grand_term).unwrap_or_default(), "term");
        }
        assert!(bystander.try_wait().unwrap().is_none(), "bystander untouched");
    }

    let mut generation = 100u64;
    for ending in ["planned", "crash", "silent"] {
        for stubborn in [false, true] {
            generation += 1;
            let case_dir = bench.root.join(format!("{ending}-{stubborn}"));
            std::fs::create_dir_all(&case_dir).unwrap();
            let pids_path = case_dir.join("pids.json");
            let child_term = case_dir.join("child-term");
            let grand_term = case_dir.join("grand-term");
            let grand_js = format!(
                "import {{ createServer }} from 'node:net'\n\
                 import {{ renameSync, writeFileSync }} from 'node:fs'\n\
                 process.on('SIGTERM', () => {{ writeFileSync({grand_term:?}, 'term'); if (!{stubborn}) process.exit(0) }})\n\
                 const srv = createServer()\n\
                 srv.listen(0, '127.0.0.1', () => {{\n\
                   const tmp = {pids_path:?} + '.tmp'\n\
                   writeFileSync(tmp, JSON.stringify({{\n\
                     child: Number(process.env.CHILD_PID),\n\
                     childPort: Number(process.env.CHILD_PORT),\n\
                     grandchild: process.pid,\n\
                     grandPort: srv.address().port,\n\
                   }}))\n\
                   renameSync(tmp, {pids_path:?})\n\
                 }})\n\
                 setInterval(() => {{}}, 60_000)"
            );
            let grand_file = case_dir.join("grand.mjs");
            std::fs::write(&grand_file, grand_js).unwrap();
            let child_js = format!(
                "import {{ createServer }} from 'node:net'\n\
                 import {{ spawn }} from 'node:child_process'\n\
                 import {{ writeFileSync }} from 'node:fs'\n\
                 process.on('SIGTERM', () => {{ writeFileSync({child_term:?}, 'term'); if (!{stubborn}) process.exit(0) }})\n\
                 const srv = createServer()\n\
                 srv.listen(0, '127.0.0.1', () => {{\n\
                   spawn(process.execPath, [{grand_file:?}], {{\n\
                     stdio: 'ignore',\n\
                     env: {{ ...process.env, CHILD_PID: String(process.pid), CHILD_PORT: String(srv.address().port) }},\n\
                   }})\n\
                 }})\n\
                 setInterval(() => {{}}, 60_000)"
            );
            let child_file = case_dir.join("child.mjs");
            std::fs::write(&child_file, child_js).unwrap();
            let entry = bench.entry(&format!(
                "import {:?}\n\
                 import {{ spawn }} from 'node:child_process'\n\
                 process.parentPort.on('message', ({{ data }}) => {{\n\
                   if (data.told === 'spawn-tree') spawn(process.execPath, [{child_file:?}], {{ detached: true, stdio: 'ignore' }}).unref()\n\
                 }})",
                format!("file://{}", fixture("protocol-engine.mjs").display()),
            ));
            let spec = ManagedEngineSpec { generation: EngineGeneration::new(generation), entry, ..bench.spec() };
            let started = bench.supervisor.start(&spec).unwrap();
            tell(&started.process, "spawn-tree", None);
            eventually("child and grandchild wrote pids", || pids_path.is_file());
            let pids: Value = serde_json::from_slice(&std::fs::read(&pids_path).unwrap()).unwrap();
            let child_pid = pids["child"].as_u64().unwrap() as u32;
            let child_port = pids["childPort"].as_u64().unwrap() as u16;
            let grand_pid = pids["grandchild"].as_u64().unwrap() as u32;
            let grand_port = pids["grandPort"].as_u64().unwrap() as u16;
            let _child_guard = NodeProcessGuard { node: node.clone(), pid: child_pid };
            let _grand_guard = NodeProcessGuard { node: node.clone(), pid: grand_pid };
            assert_ne!(child_pid, started.process.pid());
            assert!(port_open(child_port) && port_open(grand_port), "{ending}/{stubborn}: both run");

            let before_lost = lock(&bench.host.lost).len();
            let begun = Instant::now();
            match ending {
                "planned" => {
                    let report = bench.supervisor.stop(EnginePurpose::Interactive).unwrap();
                    assert!(report.is_released(), "{ending}/{stubborn}: {report:?}");
                }
                "crash" => {
                    assert!(started.connection.send(&EngineRequest::get(&["test", "exit"])).is_err());
                    eventually("crash reported", || lock(&bench.host.lost).len() > before_lost);
                }
                "silent" => {
                    let asking = thread::spawn({
                        let connection = started.connection.clone();
                        move || connection.send(&EngineRequest::get(&["test", "hang"])).is_err()
                    });
                    eventually("it hangs", || started.connection.send(&EngineRequest::get(&["test", "log"])).is_err());
                    started.process.give_up();
                    eventually("silence reported", || lock(&bench.host.lost).len() > before_lost);
                    assert!(asking.join().unwrap());
                }
                _ => unreachable!(),
            }
            let elapsed = begun.elapsed();
            assert!(!listens(&started.connection), "{ending}/{stubborn}: engine gone");
            eventually("detached child ended", || !port_open(child_port) && !node_pid_alive(&node, child_pid));
            eventually("grandchild ended", || !port_open(grand_port) && !node_pid_alive(&node, grand_pid));
            if is_unix {
                assert_eq!(
                    std::fs::read_to_string(&child_term).unwrap_or_default(),
                    "term",
                    "{ending}/{stubborn}: child must receive SIGTERM first"
                );
                assert_eq!(
                    std::fs::read_to_string(&grand_term).unwrap_or_default(),
                    "term",
                    "{ending}/{stubborn}: grandchild must receive SIGTERM first"
                );
                if stubborn {
                    assert!(
                        elapsed >= TERMINATE_GRACE,
                        "{ending}/{stubborn}: stubborn descendants must get engine grace ({elapsed:?})"
                    );
                }
            }
            assert!(bystander.try_wait().unwrap().is_none(), "{ending}/{stubborn}: unrelated process untouched");
        }
    }
    let _ = bystander.kill();
    let _ = bystander.wait();
}

#[test]
fn when_the_desktop_dies_detached_descendants_are_asked_first_whether_the_engine_stops_or_stands_still() {
    if std::env::consts::FAMILY != "unix" {
        return;
    }
    let bench = Bench::new("desktop-dies-descendants");
    let node = on_path("node");

    for mode in ["responsive-exit", "frozen-loop"] {
        let dir = bench.root.join(mode);
        std::fs::create_dir_all(&dir).unwrap();
        let pids_file = dir.join("pids.json");
        let polite_note = dir.join("polite-note");
        let stubborn_note = dir.join("stubborn-note");
        let polite_js = dir.join("polite.mjs");
        std::fs::write(
            &polite_js,
            format!(
                "import {{ createServer }} from 'node:net'\n\
                 import {{ writeFileSync }} from 'node:fs'\n\
                 process.on('SIGTERM', () => setTimeout(() => {{ writeFileSync({polite_note:?}, 'drained'); process.exit(0) }}, 60))\n\
                 const srv = createServer()\n\
                 srv.listen(0, '127.0.0.1', () => console.log(srv.address().port))\n\
                 setInterval(() => {{}}, 60_000)"
            ),
        )
        .unwrap();
        let stubborn_js = dir.join("stubborn.mjs");
        std::fs::write(
            &stubborn_js,
            format!(
                "import {{ createServer }} from 'node:net'\n\
                 import {{ writeFileSync }} from 'node:fs'\n\
                 process.on('SIGTERM', () => writeFileSync({stubborn_note:?}, 'asked'))\n\
                 const srv = createServer()\n\
                 srv.listen(0, '127.0.0.1', () => console.log(srv.address().port))\n\
                 setInterval(() => {{}}, 60_000)"
            ),
        )
        .unwrap();
        let body = if mode == "responsive-exit" {
            "process.parentPort.on('message', ({ data }) => { if (data?.type === 'stop') setImmediate(() => process.exit(0)) })\n\
             setInterval(() => {}, 60_000)"
        } else {
            "for (;;);"
        };
        let entry = bench.entry(&format!(
            "import {{ spawn }} from 'node:child_process'\n\
             import {{ renameSync, writeFileSync }} from 'node:fs'\n\
             function start(script) {{\n\
               return new Promise((resolve) => {{\n\
                 const c = spawn(process.execPath, [script], {{ detached: true, stdio: ['ignore', 'pipe', 'ignore'] }})\n\
                 c.stdout.once('data', (chunk) => {{ c.stdout.destroy(); c.unref(); resolve({{ pid: c.pid, port: Number(String(chunk).trim()) }}) }})\n\
               }})\n\
             }}\n\
             const polite = await start({polite_js:?})\n\
             const stubborn = await start({stubborn_js:?})\n\
             writeFileSync({pids_file:?} + '.tmp', JSON.stringify({{ leader: process.pid, polite, stubborn }}))\n\
             renameSync({pids_file:?} + '.tmp', {pids_file:?})\n\
             {body}"
        ));
        let mut desktop = RawBridge::under_a_desktop_of_its_own(&entry);
        eventually("engine spawned detached groups", || pids_file.is_file());
        let pids: Value = serde_json::from_slice(&std::fs::read(&pids_file).unwrap()).unwrap();
        let leader = pids["leader"].as_u64().unwrap() as u32;
        let polite_pid = pids["polite"]["pid"].as_u64().unwrap() as u32;
        let polite_port = pids["polite"]["port"].as_u64().unwrap() as u16;
        let stubborn_pid = pids["stubborn"]["pid"].as_u64().unwrap() as u32;
        let stubborn_port = pids["stubborn"]["port"].as_u64().unwrap() as u16;
        let _g_leader = NodeProcessGuard { node: node.clone(), pid: leader };
        let _g_polite = NodeProcessGuard { node: node.clone(), pid: polite_pid };
        let _g_stubborn = NodeProcessGuard { node: node.clone(), pid: stubborn_pid };
        assert!(port_open(polite_port) && port_open(stubborn_port));

        let _ = desktop.child.kill();
        let _ = desktop.child.wait();
        drop(desktop.child.stdin.take());

        within(Duration::from_secs(5), &format!("{mode}: polite child drained"), || !node_pid_alive(&node, polite_pid));
        within(Duration::from_secs(5), &format!("{mode}: stubborn child killed after grace"), || {
            !node_pid_alive(&node, stubborn_pid)
        });
        within(Duration::from_secs(5), &format!("{mode}: engine ended"), || !node_pid_alive(&node, leader));
        assert_eq!(
            std::fs::read_to_string(&polite_note).unwrap_or_default(),
            "drained",
            "{mode}: polite detached child must finish draining on SIGTERM before cleaner exits"
        );
        assert_eq!(
            std::fs::read_to_string(&stubborn_note).unwrap_or_default(),
            "asked",
            "{mode}: stubborn detached child must be asked with SIGTERM before SIGKILL"
        );
    }
}

#[test]
fn more_than_256_detached_groups_are_tracked_and_ended_groups_leave_the_record() {
    if std::env::consts::FAMILY != "unix" {
        return;
    }
    let bench = Bench::new("over-256-groups");
    let node = on_path("node");
    let pids_file = bench.root.join("pids.json");
    let entry = bench.entry(&format!(
        "import {{ spawn }} from 'node:child_process'\n\
         import {{ renameSync, writeFileSync }} from 'node:fs'\n\
         for (let i = 0; i < 40; i += 1) {{\n\
           const transient = spawn('/usr/bin/true', [], {{ detached: true, stdio: 'ignore' }})\n\
           await new Promise((resolve) => transient.once('close', resolve))\n\
         }}\n\
         const live = []\n\
         for (let i = 0; i < 265; i += 1) {{\n\
           const c = spawn('/bin/sleep', ['30'], {{ detached: true, stdio: 'ignore' }})\n\
           c.unref()\n\
           live.push(c.pid)\n\
         }}\n\
         writeFileSync({pids_file:?} + '.tmp', JSON.stringify({{ leader: process.pid, live }}))\n\
         renameSync({pids_file:?} + '.tmp', {pids_file:?})\n\
         for (;;);"
    ));
    let mut desktop = RawBridge::under_a_desktop_of_its_own(&entry);
    eventually("265 detached groups running", || pids_file.is_file());
    let pids: Value = serde_json::from_slice(&std::fs::read(&pids_file).unwrap()).unwrap();
    let leader = pids["leader"].as_u64().unwrap() as u32;
    let live: Vec<u32> = pids["live"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u32).collect();
    assert_eq!(live.len(), 265);
    let _g_leader = NodeProcessGuard { node: node.clone(), pid: leader };
    let _guards: Vec<_> = live.iter().map(|&pid| NodeProcessGuard { node: node.clone(), pid }).collect();

    let _ = desktop.child.kill();
    let _ = desktop.child.wait();
    drop(desktop.child.stdin.take());

    within(Duration::from_secs(5), "all 265 detached groups ended with desktop", || {
        !node_pid_alive(&node, leader) && live.iter().all(|&pid| !node_pid_alive(&node, pid))
    });
}

/// Red where a start that nobody let happen, or that its engine gave up for a reason it names, counts against a package that
/// was loading: the package would be switched off for that.
#[test]
fn only_a_start_that_broke_counts_against_what_was_loading_and_each_failure_has_its_own_name() {
    let broke = [StartError::Exited, StartError::TimedOut];
    let reasons = broke.each_ref().map(StartError::breaks_off_loading);
    assert_eq!(reasons, [Some(TripReason::SidecarUnexpectedExit), Some(TripReason::HandshakeTimeout)]);
    let others = [
        StartError::Retired,
        StartError::Cancelled,
        StartError::PredecessorRunning,
        StartError::Launch(io::ErrorKind::NotFound),
        StartError::OtherAddress,
        StartError::NoEvents,
    ];
    assert!(others.iter().all(|cause| cause.breaks_off_loading().is_none()));
    let named: std::collections::BTreeSet<_> = broke.iter().chain(&others).map(StartError::code).collect();
    assert_eq!(named.len(), broke.len() + others.len(), "{named:?}");
}
