//! Engines this desktop starts, and their end.
//!
//! A managed engine is one Node process running the sidecar entry behind the parent-port bridge
//! (`assets/pipe-parent-port.mjs`). It is started for one generation (ADR-036#generation), is
//! controlled over its private pipe, and serves its API on loopback under a password minted for
//! that launch. It counts as started once it reported ready, answered an authenticated request and
//! opened the event stream.
//!
//! [`ManagedEngineSupervisor`] runs at most one engine per purpose. A new generation starts only
//! after the previous process is confirmed gone, since both would open the same database
//! (ADR-059#runtime). Stopping is bounded: the engine is asked to stop and given the drain time,
//! then its process tree is ended. Whatever was still unanswered is reported as unconfirmed.
//!
//! Servers of others never come here; see [`crate::connection`].

use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, EngineGeneration, EnginePurpose, ServerConnectionKey, ServerEndpoint, ServerOwner,
};
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::Redacted;
use codepuppy_contracts::runtime::{RuntimeEvent, RuntimeState, step_runtime_state};
use codepuppy_extensions::supervisor::TripReason;
use codepuppy_platform::crypto::mint_token;
use codepuppy_platform::{ManagedChild, OsSecretSource, StopOutcome, host_target};
use serde::Serialize;

use crate::client::wire::lock;
use crate::client::{ClientTimeouts, EngineEndpoint, EngineInfo, HandshakeError};
use crate::connection::{ConnectionIdentity, ConnectionSpec, EngineConnectionHandle, EngineConnections, OpenError};
use crate::sidecar_wire::{
    BootstrapInput, CodePuppyBootstrap, ConnectorWays, CredentialsSnapshot, CredentialsTable, EngineLaunch,
    EngineRuntime, FatalStartupError, FenceRevision, FenceRuntime, HostNotice, PackageManagerEnvironment,
    PermissionStep, StartCommand, StartCommandInput, UnattendedSession, WireError,
};
use crate::sse::EngineEventStream;

mod changes;
mod credentials;
mod environment;
mod line;
mod link;
mod tool_policy;

pub use self::changes::{LoadedPackages, PackageChanges};
pub use self::credentials::{Confirmation, CredentialNames, CredentialPipe, EngineCredentials, NoTable};
pub use self::environment::{OutsideVariables, outside_variables};
pub use self::line::{EngineWord, Line, Turn};
pub(crate) use self::link::PipeTo;
pub use self::link::{
    EngineStreamChannel, PendingReply, PublishedUnattended, PushedRevision, ReplyWritten, RevisionDelivery,
    SidecarCall, SidecarReply, StreamEnded, UnattendedDelivery,
};
use self::link::{Link, Pipes, Startup};
pub use self::tool_policy::{ToolSettings, write_tool_policy};

/// The bridge an engine process runs first. It travels on the command line, so there is no copy on
/// disk that could be changed.
const PARENT_PORT_BRIDGE: &str = include_str!("../assets/pipe-parent-port.mjs");

/// Interval between exit checks while an engine starts or stops.
const EXIT_POLL: Duration = Duration::from_millis(10);
/// How often a start looks for a process that exited but whose output pipe is still held.
const START_POLL: Duration = Duration::from_millis(250);
/// Time between asking the process tree to end and killing it, once the drain is over.
const TERMINATE_GRACE: Duration = Duration::from_millis(500);
/// How long the last frames of an ended process are waited for.
const LAST_FRAMES: Duration = Duration::from_millis(500);

/// The Node that runs the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManagedNodeRuntime {
    Node(PathBuf),
    /// An Electron binary, run as plain Node.
    ElectronAsNode(PathBuf),
}

/// Time limits of one managed engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManagedLimits {
    /// From the launch until the engine is usable.
    pub start: Duration,
    /// From the stop request until the process is ended by force.
    pub drain: Duration,
}

impl ManagedLimits {
    /// The entry gives its engine five seconds to close, so the drain is a little longer.
    pub const DEFAULT: ManagedLimits = ManagedLimits { start: Duration::from_secs(60), drain: Duration::from_secs(6) };
}

impl Default for ManagedLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Everything one engine is started with.
#[derive(Clone, Debug)]
pub struct ManagedEngineSpec {
    pub runtime: ManagedNodeRuntime,
    /// The sidecar script that hosts the engine.
    pub entry: PathBuf,
    /// What the command line of the process carries, for whoever looks for the engines of its data root.
    pub root_mark: String,
    /// The user's home directory.
    pub home: PathBuf,
    /// Where the process runs. It must exist and, under a fence, be writable: the entry proves its
    /// fence by writing there.
    pub working_directory: PathBuf,
    pub generation: EngineGeneration,
    pub account_epoch: AccountEpoch,
    /// The host's decisions for this engine. The supervisor fills in `sidecar_generation`.
    pub bootstrap: BootstrapInput,
    /// What the engine and the tools it runs show the proxy of `bootstrap`; `None` when it asks for
    /// nothing. It is no part of the bootstrap, which the engine publishes to its extensions.
    pub egress_credential: Option<Redacted<String>>,
    pub package_manager_environment: PackageManagerEnvironment,
    /// To the connectors on this computer that are in its configuration.
    pub connector_ways: ConnectorWays,
    pub credentials: CredentialsTable,
    /// The permissions owner decided this engine must run fenced.
    pub fence_required: bool,
    pub seatbelt_profile: Option<String>,
    pub fence_runtime: Option<FenceRuntime>,
    /// Where work that names no directory runs.
    pub default_directory: Option<CanonicalDirectory>,
    pub timeouts: ClientTimeouts,
    pub limits: ManagedLimits,
}

/// Why an engine did not start.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StartError {
    #[error("a newer engine generation was started or this one was already used")]
    Retired,
    #[error("the start was cancelled")]
    Cancelled,
    #[error("the previous engine process could not be confirmed gone")]
    PredecessorRunning,
    #[error(transparent)]
    Command(#[from] WireError),
    #[error("the engine process could not be launched ({0})")]
    Launch(io::ErrorKind),
    #[error("the engine reported {}: {}", .0.code, .0.message)]
    Fatal(FatalStartupError),
    #[error("the engine process ended while it was starting")]
    Exited,
    #[error("the engine was not ready in time")]
    TimedOut,
    #[error("the engine listens on another address than the one it was given")]
    OtherAddress,
    #[error(transparent)]
    Connection(#[from] OpenError),
    #[error(transparent)]
    Handshake(#[from] HandshakeError),
    #[error("the engine opened no event stream")]
    NoEvents,
}

impl StartError {
    /// What a start that failed is called in the diagnostics; the engine's own words stay out of them.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Retired => "engine-start-superseded",
            Self::Cancelled => "engine-start-cancelled",
            Self::PredecessorRunning => "engine-predecessor-running",
            Self::Command(_) => "engine-start-refused",
            Self::Launch(_) => "engine-spawn-failed",
            Self::Fatal(_) => "engine-startup-failed",
            Self::Exited => "engine-exited",
            Self::TimedOut => "engine-start-timed-out",
            Self::OtherAddress => "engine-other-address",
            Self::Connection(_) | Self::Handshake(_) => "engine-connect-failed",
            Self::NoEvents => "engine-no-events",
        }
    }

    /// How a start that broke counts against what the engine was loading; `None` for a start that did not
    /// happen or that the engine gave up by itself, for a reason it names.
    pub const fn breaks_off_loading(&self) -> Option<TripReason> {
        match self {
            Self::Exited => Some(TripReason::SidecarUnexpectedExit),
            Self::TimedOut => Some(TripReason::HandshakeTimeout),
            _ => None,
        }
    }
}

/// A failed start with what the engine printed. Its process is gone.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{cause}")]
pub struct StartFailure {
    pub cause: StartError,
    /// The engine's last output lines, without credentials.
    pub output: Vec<String>,
}

impl<E: Into<StartError>> From<E> for StartFailure {
    fn from(cause: E) -> Self {
        Self { cause: cause.into(), output: Vec::new() }
    }
}

/// How one engine ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StopReport {
    pub generation: EngineGeneration,
    /// [`StopOutcome::AlreadyExited`] when the engine closed itself within the drain time.
    pub process: StopOutcome,
    /// API requests ended before their answer; their callers see an unconfirmed outcome.
    pub unconfirmed_requests: usize,
    /// Requests on the private pipe that ended as [`crate::multiplexer::RequestOutcome::Ambiguous`].
    pub unconfirmed_messages: usize,
}

impl StopReport {
    /// Whether no process of the engine runs any more.
    pub fn is_released(&self) -> bool {
        self.process != StopOutcome::Unreaped
    }
}

/// An engine that went away without being asked to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineLost {
    pub purpose: EnginePurpose,
    pub report: StopReport,
    /// The engine's last output lines, without credentials.
    pub output: Vec<String>,
}

/// The host's side of a running engine. All calls come from one thread per engine and must return
/// quickly; an answer that takes time is sent later through [`SidecarReply`].
pub trait SidecarHost: Send + Sync {
    fn receive(&self, call: SidecarCall);

    /// The process of an engine was started, as the leader of a tree of its own, and was told nothing yet:
    /// until this returns it does nothing.
    fn process_started(&self, pid: u32) {
        let _ = pid;
    }

    /// The engine of `generation` printed `line`, or sent what nobody could take. No secret it was given is in it.
    /// Called from the threads that read its pipes, before anything else it sends is taken: it is only kept here.
    fn printed(&self, _generation: EngineGeneration, _line: &str) {}

    /// The engine opened a stream. A host that takes none cancels it, which dropping it does.
    fn stream_opened(&self, stream: EngineStreamChannel) {
        drop(stream);
    }

    /// The engine of `generation` measured a model step. An engine without that ability never does.
    fn step_measured(&self, _generation: EngineGeneration, _step: PermissionStep) {}

    /// The engine of `generation` ended or broke its pipe after it had been ready. Whoever would use it hears so before
    /// its event stream says that it closed, and before what is left of it was ended, which takes a while: what the user
    /// does from then on is for the next engine. It is only noted here, for the connection is still to be closed.
    fn engine_ends(&self, generation: EngineGeneration);

    /// The engine that [ended](Self::engine_ends) is put away, as far as it could be. Its connection is closed.
    fn engine_lost(&self, lost: EngineLost);
}

struct Running {
    purpose: EnginePurpose,
    generation: EngineGeneration,
    limits: ManagedLimits,
    clock: Arc<dyn ClockPort>,
    connections: Arc<EngineConnections>,
    link: Link,
    pid: u32,
    child: Mutex<ManagedChild>,
    connection: OnceLock<EngineConnectionHandle>,
    state: Mutex<RuntimeState>,
    /// Held while stopping, so everyone who asks gets the one result.
    stopped: Mutex<Option<StopReport>>,
}

/// One started engine process. Clones share it; the supervisor owns its end.
#[derive(Clone)]
pub struct ManagedEngineProcess {
    running: Arc<Running>,
}

impl std::fmt::Debug for ManagedEngineProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManagedEngineProcess")
            .field("purpose", &self.running.purpose)
            .field("generation", &self.running.generation)
            .field("pid", &self.pid())
            .field("runtime_state", &self.state())
            .finish()
    }
}

/// An engine that is ready, with the event stream that has been open since then.
#[derive(Debug)]
pub struct StartedEngine {
    pub process: ManagedEngineProcess,
    pub connection: EngineConnectionHandle,
    pub info: EngineInfo,
    pub events: EngineEventStream,
    /// When it was known to answer authenticated requests, on the supervisor's clock. The bridge in
    /// front of it asks it one before it passes the report of ready on, so this is never after that.
    pub http_ready_at: MonotonicInstant,
    /// When it was known to work with the desktop's own extension: its sidecar reports ready with the
    /// extension active or not at all. What the host does after that report, like opening the event
    /// stream, is no part of it. `None` for an engine that was given no extension. Never before
    /// `http_ready_at`.
    pub extension_ready_at: Option<MonotonicInstant>,
}

/// What bringing an engine up came to.
struct Up {
    connection: EngineConnectionHandle,
    info: EngineInfo,
    events: EngineEventStream,
    /// Its report of ready arrived: it answers authenticated requests, with its extension active.
    ready_at: MonotonicInstant,
}

impl Running {
    fn after(&self, limit: Duration) -> MonotonicInstant {
        let nanos = u64::try_from(limit.as_nanos()).unwrap_or(u64::MAX);
        MonotonicInstant::from_nanos(self.clock.monotonic().nanos().saturating_add(nanos))
    }

    fn left(&self, deadline: MonotonicInstant) -> Duration {
        Duration::from_nanos(deadline.saturating_elapsed_since(self.clock.monotonic()))
    }

    /// Applies `event` when it is legal in the current state.
    fn step(&self, event: RuntimeEvent) -> bool {
        let mut state = lock(&self.state);
        match step_runtime_state(*state, event) {
            Ok((next, _)) => {
                *state = next;
                true
            }
            Err(_) => false,
        }
    }

    fn has_exited(&self) -> bool {
        matches!(lock(&self.child).try_leader_status(), Ok(Some(_)))
    }

    fn wait_ready(&self, deadline: MonotonicInstant) -> Result<ServerEndpoint, StartError> {
        loop {
            let left = self.left(deadline);
            match self.link.wait_started(left.min(START_POLL)) {
                Startup::Ready(ready) => return Ok(ready.listen_url),
                Startup::Failed(error) => return Err(StartError::Fatal(error)),
                Startup::Stopping => return Err(StartError::Cancelled),
                Startup::Ended => return Err(StartError::Exited),
                Startup::Waiting if left.is_zero() => return Err(StartError::TimedOut),
                Startup::Waiting => {
                    // Seeing the exit also ends what still holds the pipe, so the last frames come.
                    if self.has_exited() {
                        self.link.wait_ended(LAST_FRAMES);
                        self.link.end();
                    }
                }
            }
        }
    }

    fn wait_events(&self, connection: &EngineConnectionHandle, deadline: MonotonicInstant) -> Result<(), StartError> {
        loop {
            let left = self.left(deadline);
            if connection.subscription().wait_connected(left.min(EXIT_POLL)) {
                return Ok(());
            }
            if *lock(&self.state) != RuntimeState::Starting {
                return Err(StartError::Cancelled);
            }
            if self.link.has_ended() {
                return Err(StartError::Exited);
            }
            if self.has_exited() {
                self.link.wait_ended(LAST_FRAMES);
                self.link.end();
                return Err(StartError::Exited);
            }
            if left.is_zero() {
                return Err(StartError::NoEvents);
            }
        }
    }

    fn bring_up(&self, spec: ConnectionSpec) -> Result<Up, StartError> {
        let deadline = self.after(self.limits.start);
        let listening = self.wait_ready(deadline)?;
        let ready_at = self.clock.monotonic();
        // The password goes to the address this launch chose and to no other.
        if EngineEndpoint::parse(&listening) != EngineEndpoint::parse(&spec.identity.key.endpoint) {
            return Err(StartError::OtherAddress);
        }
        let connection = self.connections.open(spec)?;
        connection.is_asked_over(self.link.pipe());
        let connected = (|| {
            let info = connection.handshake()?;
            connection.look_for_left_work(self.clock.now_utc());
            let events = connection.subscribe();
            self.wait_events(&connection, deadline)?;
            // With the lock, a stop or a closed pipe is either seen here or sees a ready engine.
            let _stopping = lock(&self.stopped);
            if self.link.has_ended() || self.has_exited() {
                return Err(StartError::Exited);
            }
            if !self.step(RuntimeEvent::Started { generation_matches_and_demand: true }) {
                return Err(StartError::Cancelled);
            }
            let _ = self.connection.set(connection.clone());
            Ok((info, events))
        })();
        match connected {
            Ok((info, events)) => Ok(Up { connection, info, events, ready_at }),
            Err(cause) => {
                self.connections.disconnect(&connection, Duration::ZERO);
                Err(cause)
            }
        }
    }

    fn stop(&self) -> StopReport {
        self.stop_within(self.limits.drain)
    }

    fn stop_within(&self, drain: Duration) -> StopReport {
        let mut stopped = lock(&self.stopped);
        if let Some(report) = stopped.filter(StopReport::is_released) {
            return report;
        }
        // One whose pipe is closed hears nothing any more, and gets no time for what it would do then.
        let drain = if self.link.has_ended() { Duration::ZERO } else { drain };
        // A degraded engine is drained instead; one already stopping is tried again.
        let _ = self.step(RuntimeEvent::Invalidate) || self.step(RuntimeEvent::Drain);
        let deadline = self.after(drain);
        self.link.begin_stop(deadline);
        let unconfirmed_requests = self
            .connection
            .get()
            .map_or(0, |connection| self.connections.disconnect(connection, self.left(deadline)).unconfirmed);
        while !self.has_exited() && !self.left(deadline).is_zero() {
            thread::sleep(EXIT_POLL);
        }
        self.link.expire(self.clock.monotonic());
        let report = self.release(unconfirmed_requests);
        *stopped = Some(report);
        report
    }

    /// Ends the process and every process group it started, then takes what it last wrote.
    fn release(&self, unconfirmed_requests: usize) -> StopReport {
        let mut child = lock(&self.child);
        // If the engine already exited, drain final frames from the pipe before stopping its
        // remaining process groups so detached groups reported right before exit are tracked.
        if matches!(child.try_leader_status(), Ok(Some(_))) {
            self.link.wait_ended(LAST_FRAMES);
        }
        let process = child.stop(TERMINATE_GRACE);
        drop(child);
        self.link.wait_ended(LAST_FRAMES);
        self.link.end();
        let report = StopReport {
            generation: self.generation,
            process,
            unconfirmed_requests,
            unconfirmed_messages: self.link.unconfirmed(),
        };
        self.step(match report.is_released() {
            true => RuntimeEvent::Stopped { release_confirmed: true },
            false => RuntimeEvent::StopTimeout,
        });
        report
    }

    /// Called once the pipe is closed. An engine that was ready and was not asked to stop is lost.
    fn pipe_closed(&self, host: &dyn SidecarHost) {
        let mut stopped = lock(&self.stopped);
        if !self.step(RuntimeEvent::Fault) {
            return;
        }
        host.engine_ends(self.generation);
        self.step(RuntimeEvent::Drain);
        // At once: the port may be another program's by now, and the password must not reach it.
        let unconfirmed = self
            .connection
            .get()
            .map_or(0, |connection| self.connections.disconnect(connection, Duration::ZERO).unconfirmed);
        let report = self.release(unconfirmed);
        *stopped = Some(report);
        drop(stopped);
        host.engine_lost(EngineLost { purpose: self.purpose, report, output: self.link.output() });
    }
}

impl ManagedEngineProcess {
    pub fn purpose(&self) -> EnginePurpose {
        self.running.purpose
    }

    pub fn generation(&self) -> EngineGeneration {
        self.running.generation
    }

    pub fn pid(&self) -> u32 {
        self.running.pid
    }

    pub fn state(&self) -> RuntimeState {
        *lock(&self.running.state)
    }

    /// The engine's connection, once it is ready.
    pub fn connection(&self) -> Option<&EngineConnectionHandle> {
        self.running.connection.get()
    }

    /// What it runs in and is, as it said itself when it got ready.
    pub fn runtime(&self) -> Option<EngineRuntime> {
        self.running.link.runtime()
    }

    /// How often the bridge in front of the engine asked it something over a socket of its own so far
    /// (`assets/pipe-parent-port.mjs`): once before it called the engine ready, and once for each heartbeat.
    pub fn bridge_checks(&self) -> u64 {
        u64::from(self.connection().is_some()) + self.heartbeats()
    }

    /// How often it gave a sign of life so far, which it does only while it answers requests. The host is told what
    /// it says with each.
    pub fn heartbeats(&self) -> u64 {
        self.running.link.heartbeats()
    }

    /// Gives up an engine that hangs, which would not hear that it is to stop: its pipe counts as closed. It is ended
    /// with everything it started, and the host is told of it as of any engine that is lost.
    pub fn give_up(&self) {
        self.running.link.end();
    }

    /// The engine's last output lines, without credentials.
    pub fn output(&self) -> Vec<String> {
        self.running.link.output()
    }

    /// Fences everything the engine starts from now on by a new profile. What it runs already goes on as
    /// it is, and so does everything else until it confirmed the revision ([`PushedRevision::wait`]).
    pub fn revise_fence(&self, revision: FenceRevision) -> Result<PushedRevision, WireError> {
        self.running.link.revise_fence(revision)
    }

    /// Gives the engine new credentials. It confirms them once its extension works by them.
    pub fn push_credentials(&self, snapshot: CredentialsSnapshot) -> Result<PushedRevision, WireError> {
        self.running.link.push_credentials(snapshot)
    }

    /// Tells the engine something nobody waits for an answer to.
    pub fn notify(&self, notice: &HostNotice) -> Result<(), WireError> {
        self.running.link.notify(notice)
    }

    /// Asks the engine something over the private pipe. Sent once and never again; when the engine
    /// ends first the outcome is ambiguous.
    pub fn request<B: Serialize>(&self, kind: &str, reply_kind: &str, body: &B) -> Result<PendingReply, WireError> {
        self.running.link.request(kind, reply_kind, body)
    }

    /// Tells the engine's extension every session that now runs without anybody to ask, in place of the
    /// list before. The extension counts one as unattended only once it confirmed the list
    /// ([`PublishedUnattended::wait`]). Refused once the engine ended.
    pub fn publish_unattended(&self, sessions: Vec<UnattendedSession>) -> Result<PublishedUnattended, WireError> {
        let nonce = mint_token(&OsSecretSource).map_err(|_| WireError::InvalidField("unattended nonce"))?;
        self.running.link.publish_unattended(nonce.expose_secret().to_owned(), sessions)
    }

    /// Opens a stream to the engine. A message of a `codepuppy.` kind whose body carries
    /// `stream.channelId` hands it to the engine's entry; the engine cancels one that nobody
    /// takes within a second.
    pub fn open_stream(&self) -> Result<EngineStreamChannel, WireError> {
        self.running.link.open_stream()
    }
}

#[derive(Default)]
struct Slot {
    /// The newest generation a start was asked for.
    newest: Option<EngineGeneration>,
    /// The generation that may run; a stop takes it away from a start under way.
    wanted: Option<EngineGeneration>,
    process: Option<ManagedEngineProcess>,
}

/// Starts and ends the engines of this desktop.
pub struct ManagedEngineSupervisor {
    connections: Arc<EngineConnections>,
    host: Arc<dyn SidecarHost>,
    clock: Arc<dyn ClockPort>,
    slots: Mutex<HashMap<EnginePurpose, Slot>>,
}

impl std::fmt::Debug for ManagedEngineSupervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let running: Vec<_> = lock(&self.slots).values().filter_map(|slot| slot.process.clone()).collect();
        f.debug_struct("ManagedEngineSupervisor").field("processes", &running).finish()
    }
}

/// A loopback port nothing listens on. The engine binds it a moment later and fails its start
/// loudly if another program was faster.
fn free_port() -> io::Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?.port())
}

/// What a start needs, decided before anything of the previous engine is touched.
struct Launch {
    command: StartCommand,
    connection: ConnectionSpec,
}

fn prepare(spec: &ManagedEngineSpec) -> Result<Launch, StartError> {
    let port = free_port().map_err(|error| StartError::Launch(error.kind()))?;
    let password = mint_token(&OsSecretSource).map_err(|error| StartError::Launch(error.kind()))?;
    let hostname = Ipv4Addr::LOCALHOST.to_string();
    let endpoint = ServerEndpoint::new(format!("http://{hostname}:{port}"))
        .map_err(|_| StartError::Command(WireError::InvalidField("listen address")))?;
    let bootstrap = BootstrapInput { sidecar_generation: Some(spec.generation), ..spec.bootstrap.clone() };
    let command = StartCommand::build(StartCommandInput {
        host_target: host_target(),
        fence_required: spec.fence_required,
        seatbelt_profile: spec.seatbelt_profile.clone(),
        hostname,
        port,
        password: password.clone(),
        credentials: spec.credentials.clone(),
    })
    .map_err(WireError::from)?
    .with_launch(EngineLaunch {
        bootstrap: CodePuppyBootstrap::new(bootstrap)?,
        package_manager_environment: spec.package_manager_environment.clone(),
        connector_ways: spec.connector_ways.clone(),
        fence_runtime: spec.fence_runtime.clone(),
    })
    .map_err(WireError::from)?;
    let identity = ConnectionIdentity {
        key: ServerConnectionKey { endpoint, owner: ServerOwner::Managed, generation: spec.generation },
        account_epoch: spec.account_epoch,
        purpose: spec.bootstrap.purpose,
    };
    let connection = ConnectionSpec {
        default_directory: spec.default_directory.clone(),
        timeouts: spec.timeouts,
        ..ConnectionSpec::new(identity, Some(password))
    };
    Ok(Launch { command, connection })
}

impl ManagedEngineSupervisor {
    pub fn new(connections: Arc<EngineConnections>, host: Arc<dyn SidecarHost>, clock: Arc<dyn ClockPort>) -> Self {
        Self { connections, host, clock, slots: Mutex::default() }
    }

    /// The engine process of `purpose`, whatever its state.
    pub fn process(&self, purpose: EnginePurpose) -> Option<ManagedEngineProcess> {
        lock(&self.slots).get(&purpose).and_then(|slot| slot.process.clone())
    }

    /// Starts an engine and waits until it is usable. It replaces the engine its purpose had, which
    /// is stopped first. A generation that is not newer than the last one is refused.
    pub fn start(&self, spec: &ManagedEngineSpec) -> Result<StartedEngine, StartFailure> {
        let (purpose, generation) = (spec.bootstrap.purpose, spec.generation);
        let launch = prepare(spec)?;
        let previous = {
            let mut slots = lock(&self.slots);
            let slot = slots.entry(purpose).or_default();
            if slot.newest.is_some_and(|newest| generation <= newest) {
                return Err(StartError::Retired.into());
            }
            slot.newest = Some(generation);
            slot.wanted = Some(generation);
            slot.process.clone()
        };
        if previous.is_some_and(|previous| !previous.running.stop().is_released()) {
            return Err(StartError::PredecessorRunning.into());
        }
        let process = {
            let mut slots = lock(&self.slots);
            let slot = slots.entry(purpose).or_default();
            if slot.newest != Some(generation) {
                return Err(StartError::Retired.into());
            }
            if slot.wanted != Some(generation) {
                return Err(StartError::Cancelled.into());
            }
            let process = self.launch(spec, &launch.command)?;
            slot.process = Some(process.clone());
            process
        };
        match process.running.bring_up(launch.connection) {
            Ok(Up { connection, info, events, ready_at }) => Ok(StartedEngine {
                process,
                connection,
                info,
                events,
                http_ready_at: ready_at,
                extension_ready_at: spec.bootstrap.paths.ext.is_some().then_some(ready_at),
            }),
            Err(cause) => {
                process.running.step(RuntimeEvent::StartFailed);
                process.running.stop();
                // A stop that came first may not have seen the connection yet.
                if let Some(connection) = process.connection() {
                    self.connections.disconnect(connection, Duration::ZERO);
                }
                Err(StartFailure { cause, output: process.output() })
            }
        }
    }

    fn launch(&self, spec: &ManagedEngineSpec, command: &StartCommand) -> Result<ManagedEngineProcess, StartError> {
        let failed = |error: io::Error| StartError::Launch(error.kind());
        let mut child =
            ManagedChild::spawn(&environment::process(spec, PARENT_PORT_BRIDGE).with_tree_mark()).map_err(failed)?;
        let (Some(stdin), Some(stdout), Some(stderr)) = (child.take_stdin(), child.take_stdout(), child.take_stderr())
        else {
            return Err(StartError::Launch(io::ErrorKind::BrokenPipe));
        };
        self.host.process_started(child.pid());
        let groups = child.group_tracker();
        let (link, calls) =
            Link::open(spec.generation, Pipes { stdin, stdout, stderr }, Arc::clone(&self.host), groups)?;
        // Before anyone else can see the process, so nothing reaches the engine ahead of its start.
        link.start(command)?;
        let running = Arc::new(Running {
            purpose: spec.bootstrap.purpose,
            generation: spec.generation,
            limits: spec.limits,
            clock: Arc::clone(&self.clock),
            connections: Arc::clone(&self.connections),
            link,
            pid: child.pid(),
            child: Mutex::new(child),
            connection: OnceLock::new(),
            state: Mutex::new(RuntimeState::Starting),
            stopped: Mutex::new(None),
        });
        let lost_host = Arc::clone(&self.host);
        let watched = Arc::downgrade(&running);
        running.link.dispatch(calls, Arc::clone(&self.host), move || {
            if let Some(running) = watched.upgrade() {
                running.pipe_closed(lost_host.as_ref());
            }
        });
        Ok(ManagedEngineProcess { running })
    }

    /// Stops the engine of `purpose`, a start under way included. `None` when there was none.
    pub fn stop(&self, purpose: EnginePurpose) -> Option<StopReport> {
        let process = {
            let mut slots = lock(&self.slots);
            let slot = slots.get_mut(&purpose)?;
            slot.wanted = None;
            slot.process.clone()
        };
        process.map(|process| process.running.stop())
    }

    /// Stops the engine of `purpose` within `within` if it is the one of `generation`, a start under
    /// way included, and never the one that replaced it. `None` when that engine has no process
    /// here: it was replaced, which stopped it, or it never had one.
    pub fn stop_generation(
        &self,
        purpose: EnginePurpose,
        generation: EngineGeneration,
        within: Duration,
    ) -> Option<StopReport> {
        let process = {
            let mut slots = lock(&self.slots);
            let slot = slots.get_mut(&purpose)?;
            slot.wanted = slot.wanted.filter(|wanted| *wanted != generation);
            slot.process.clone().filter(|process| process.generation() == generation)?
        };
        let forced = TERMINATE_GRACE.saturating_add(LAST_FRAMES);
        Some(process.running.stop_within(process.running.limits.drain.min(within.saturating_sub(forced))))
    }

    /// Stops every engine, all at the same time.
    pub fn stop_all(&self) -> Vec<StopReport> {
        thread::scope(|scope| {
            let stopping = EnginePurpose::ALL.map(|purpose| scope.spawn(move || self.stop(purpose)));
            stopping.into_iter().filter_map(|stopping| stopping.join().ok().flatten()).collect()
        })
    }
}

impl Drop for ManagedEngineSupervisor {
    /// No engine outlives the supervisor that started it.
    fn drop(&mut self) {
        self.stop_all();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
