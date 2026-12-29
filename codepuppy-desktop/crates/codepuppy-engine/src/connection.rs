//! Connections to engines and who may end what.
//!
//! [`EngineConnections`] keeps one connection per engine, account epoch and purpose, so every
//! consumer shares one HTTP client and one event stream (ADR-059#runtime). A connection belongs to
//! exactly one engine generation. Moving to another endpoint or generation retires the old handle:
//! whatever still holds it is refused before anything is sent.
//!
//! Ending a connection only closes this side's sockets. An external server is never asked to stop
//! and never signalled; a managed one is stopped by the supervisor of its process.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, EngineGeneration, EnginePurpose, MessageId, ServerConnectionKey, ServerEndpoint,
    ServerOwner, SessionId, WslPathMapping,
};
use codepuppy_contracts::primitives::{EpochFence, Redacted};
use codepuppy_session::{ChatListing, HistorySnapshot};
use codepuppy_workspace::{ChatWrites, ToolWrite, TurnPatches};
use serde::Serialize;
use serde_json::json;

use crate::client::wire::lock;
use crate::client::{
    ClientTimeouts, EndpointError, EngineEndpoint, EngineHttpClient, EngineInfo, EngineRequest, EngineResponse,
    ExchangeFailure, HandshakeError,
};
use crate::connector_runtime::{AskedConnector, ConnectorQuestion};
use crate::managed::PipeTo;
use crate::multiplexer::MuxError;
use crate::sidecar_wire::{WireError, kind};
use crate::sse::projector::EventProjector;
use crate::sse::{EngineApproval, EngineElicitation, EngineEventStream, EngineSubscription};

mod connector_calls;
mod connector_tools;
mod connector_views;
pub(crate) mod connectors;
pub(crate) mod directories;
mod files;
pub(crate) mod history;
pub(crate) mod left_work;
mod offers;
mod origin;
mod plugins;
mod records;
mod slides;
mod tool_rules;
mod user_files;

pub use self::connector_calls::{CallEnd, ConnectorCall, ConnectorCalls};
pub use self::connector_tools::ConnectorTool;
pub use self::connector_views::ViewedCall;
pub use self::connectors::{
    ConnectorSignIn, ConnectorState, ConnectorTimeouts, EngineConnector, LocalConnector, SignInRefusal, SignInState,
};
pub use self::directories::{DirectoryRefusal, DirectoryTranslator};
pub use self::history::{EngineReadError, Lineage, SessionLine};
pub use self::slides::{SlidesMade, SlidesToDraw};
pub use self::tool_rules::{ToolRulesError, ToolRulesOf};

/// Everything that identifies one connection (RT-07).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ConnectionIdentity {
    pub key: ServerConnectionKey,
    pub account_epoch: AccountEpoch,
    pub purpose: EnginePurpose,
}

/// What a connection is opened with.
#[derive(Clone, Debug)]
pub struct ConnectionSpec {
    pub identity: ConnectionIdentity,
    /// This server's own password. The one of a managed engine never goes to another server.
    pub password: Option<Redacted<String>>,
    /// Host and distribution paths of a WSL engine.
    pub path_mappings: Vec<WslPathMapping>,
    /// Where work that names no directory runs, such as an automation. `None` leaves it to the
    /// engine.
    pub default_directory: Option<CanonicalDirectory>,
    pub timeouts: ClientTimeouts,
}

impl ConnectionSpec {
    pub const fn new(identity: ConnectionIdentity, password: Option<Redacted<String>>) -> Self {
        Self {
            identity,
            password,
            path_mappings: Vec::new(),
            default_directory: None,
            timeouts: ClientTimeouts::DEFAULT,
        }
    }
}

/// What one turn of a chat left.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnLeft {
    /// What it answered last; empty when it answered nothing.
    pub said: String,
    /// What its tools and those of its subagents wrote.
    pub writes: Vec<ToolWrite>,
    /// How many of its subagents could not be read. What they wrote is missing.
    pub unread: usize,
}

/// Why a connection was not opened. None of these sent anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    #[error(transparent)]
    Endpoint(#[from] EndpointError),
    #[error("a managed engine listens on this machine only")]
    ManagedNotLoopback,
    #[error("the engine generation or account epoch was already replaced")]
    Retired,
}

/// Who ends the server behind a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopAuthority {
    /// The desktop started it and stops it.
    OwnsProcess,
    /// Only the connection is this desktop's to end.
    DisconnectOnly,
}

/// Whether a connection still accepts work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionPhase {
    Open,
    /// Answers already due are awaited; nothing new is sent.
    Draining,
    Retired,
}

/// What ending a connection did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisconnectReport {
    pub authority: StopAuthority,
    /// Requests ended before their answer. Their callers see an unconfirmed outcome.
    pub unconfirmed: usize,
}

/// The sockets a connection opened to its engine. Each request and each event stream has one of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineTraffic {
    /// Answered or not.
    pub requests: u64,
    /// The attempts that failed included.
    pub event_streams: u64,
}

struct Connection {
    identity: ConnectionIdentity,
    client: EngineHttpClient,
    directories: DirectoryTranslator,
    default_directory: Option<CanonicalDirectory>,
    projector: Arc<Mutex<EventProjector>>,
    subscription: EngineSubscription,
    phase: Mutex<ConnectionPhase>,
    /// The prompts of automation runs the engine was told to stop.
    stopped: Mutex<BTreeSet<MessageId>>,
    left: left_work::Left,
    /// The private pipe to a managed engine.
    pipe: OnceLock<PipeTo>,
}

/// A shared handle of one connection; the ports are implemented on it.
#[derive(Clone)]
pub struct EngineConnectionHandle {
    inner: Arc<Connection>,
}

impl fmt::Debug for EngineConnectionHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineConnectionHandle")
            .field("identity", &self.inner.identity)
            .field("phase", &self.phase())
            .finish_non_exhaustive()
    }
}

impl EngineConnectionHandle {
    fn open(spec: ConnectionSpec) -> Result<Self, OpenError> {
        let endpoint = EngineEndpoint::parse(&spec.identity.key.endpoint)?;
        let owner = &spec.identity.key.owner;
        if *owner == ServerOwner::Managed && !endpoint.is_loopback() {
            return Err(OpenError::ManagedNotLoopback);
        }
        let client = EngineHttpClient::new(endpoint, spec.password.as_ref(), spec.timeouts);
        let directories = DirectoryTranslator::new(owner, spec.path_mappings);
        let (generation, epoch) = (spec.identity.key.generation, spec.identity.account_epoch);
        let projector = Arc::new(Mutex::new(EventProjector::new(generation, epoch, directories.clone())));
        Ok(Self {
            inner: Arc::new(Connection {
                subscription: EngineSubscription::new(client.clone(), Arc::clone(&projector)),
                identity: spec.identity,
                client,
                directories,
                default_directory: spec.default_directory,
                projector,
                phase: Mutex::new(ConnectionPhase::Open),
                stopped: Mutex::default(),
                left: left_work::Left::default(),
                pipe: OnceLock::new(),
            }),
        })
    }

    /// What no request of the engine's own API can say goes over `pipe`.
    pub(crate) fn is_asked_over(&self, pipe: PipeTo) {
        let _ = self.inner.pipe.set(pipe);
    }

    /// Asks a managed engine about its connectors, or has it do something at one. Another has no pipe for it.
    pub fn ask_connectors(&self, question: &ConnectorQuestion) -> Result<AskedConnector, WireError> {
        #[derive(Serialize)]
        struct Asked<'a> {
            #[serde(rename = "type")]
            message_type: &'static str,
            request: &'a ConnectorQuestion,
        }
        let pipe = self.inner.pipe.get().ok_or(WireError::Mux(MuxError::Retired))?;
        let asked = Asked { message_type: kind::CONNECTOR_REQUEST, request: question };
        pipe.request(kind::CONNECTOR_REQUEST, kind::CONNECTOR_REPLY, &asked).map(AskedConnector::new)
    }

    pub fn identity(&self) -> &ConnectionIdentity {
        &self.inner.identity
    }

    pub fn generation(&self) -> EngineGeneration {
        self.inner.identity.key.generation
    }

    pub fn account_epoch(&self) -> AccountEpoch {
        self.inner.identity.account_epoch
    }

    pub fn owner(&self) -> &ServerOwner {
        &self.inner.identity.key.owner
    }

    /// The fence receipts of this connection carry.
    pub fn fence(&self) -> EpochFence {
        EpochFence { account_epoch: self.account_epoch(), engine_generation: self.generation(), workspace_id: None }
    }

    pub fn phase(&self) -> ConnectionPhase {
        *lock(&self.inner.phase)
    }

    pub fn stop_authority(&self) -> StopAuthority {
        match self.owner() {
            ServerOwner::Managed => StopAuthority::OwnsProcess,
            // Started inside its distribution or by someone else: no process here to end.
            ServerOwner::External | ServerOwner::Wsl { .. } => StopAuthority::DisconnectOnly,
        }
    }

    pub fn directories(&self) -> &DirectoryTranslator {
        &self.inner.directories
    }

    /// The folder the engine works in when a request names none.
    pub fn default_directory(&self) -> Option<&CanonicalDirectory> {
        self.inner.default_directory.as_ref()
    }

    pub(crate) fn projector(&self) -> &Mutex<EventProjector> {
        &self.inner.projector
    }

    pub(crate) fn run_was_stopped(&self, message: &MessageId) {
        lock(&self.inner.stopped).insert(message.clone());
    }

    pub(crate) fn was_stopped(&self, message: &MessageId) -> bool {
        lock(&self.inner.stopped).contains(message)
    }

    /// Sends one request once. The client refuses it when this connection is ending.
    pub(crate) fn send(&self, request: &EngineRequest) -> Result<EngineResponse, ExchangeFailure> {
        self.inner.client.send(request)
    }

    /// Ends the request that lasts as `name`, or keeps it from being sent.
    pub(crate) fn end(&self, name: &str) {
        self.inner.client.end(name);
    }

    /// Proves the address, the protocol and the credential.
    pub fn handshake(&self) -> Result<EngineInfo, HandshakeError> {
        self.inner.client.handshake()
    }

    /// Joins this connection's one event stream; see [`EngineSubscription::subscribe`].
    pub fn subscribe(&self) -> EngineEventStream {
        self.inner.subscription.subscribe()
    }

    pub fn subscription(&self) -> &EngineSubscription {
        &self.inner.subscription
    }

    /// What this connection has opened to its engine since it was made, whatever has ended by now.
    pub fn traffic(&self) -> EngineTraffic {
        EngineTraffic {
            requests: self.inner.client.requests_begun(),
            event_streams: self.inner.subscription.streams_begun(),
        }
    }

    /// The engine's stored history of a session, its queued prompts and whether it runs, to
    /// reconcile a timeline after events were missed.
    pub fn fetch_history_snapshot(&self, session: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
        history::fetch(self, session)
    }

    /// Every project the engine keeps with the conversations in it, the latest first.
    pub fn list_chats(&self) -> Result<ChatListing, EngineReadError> {
        history::list(self)
    }

    /// What the last turn of `session` changed in the files of its folder.
    pub fn turn_changes(&self, session: &SessionId) -> Result<TurnPatches, EngineReadError> {
        history::turn_changes(self, session)
    }

    /// What the tools of `session` and of the subagents it sent out wrote.
    pub fn tool_writes(&self, session: &SessionId) -> Result<ChatWrites, EngineReadError> {
        history::tool_writes(self, session)
    }

    /// What the turn left that the prompt `opened` of `session` began; `None` when that prompt is not there any more.
    pub fn turn_left(&self, session: &SessionId, opened: &MessageId) -> Result<Option<TurnLeft>, EngineReadError> {
        history::turn_left(self, session, opened)
    }

    /// The approvals a session waits for, as after events were missed.
    pub fn fetch_pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
        history::fetch_approvals(self, session)
    }

    /// The sessions that run now and those of `asked`, each with whom it works for, as after events were missed.
    pub fn session_lines(&self, asked: &BTreeSet<SessionId>) -> Result<Vec<SessionLine>, EngineReadError> {
        history::lines(self, asked)
    }

    /// The questions that wait for an answer in `directory`, as after events were missed.
    pub fn fetch_pending_elicitations(
        &self,
        directory: &CanonicalDirectory,
    ) -> Result<Vec<EngineElicitation>, EngineReadError> {
        history::fetch_elicitations(self, directory)
    }

    /// Tells the engine that somebody looks at `directory`, which it then keeps open for a while
    /// (`packages/util/src/codepuppy-location-view.ts`).
    pub fn folder_viewed(&self, directory: &CanonicalDirectory) -> Result<(), EngineReadError> {
        let directory = self.directories().to_engine(directory).map_err(|_| EngineReadError::Refused)?;
        let viewing = EngineRequest::post(&["api", "rpc", "codepuppy.location-view", "viewing"], &json!({}));
        let viewing = viewing.query("location[directory]", &directory);
        match self.done(&viewing) {
            // A plugin of the folder takes it, and the first to name the folder may be this report.
            Err(EngineReadError::Refused) => {
                history::await_plugins(self, Some(&directory))?;
                self.done(&viewing)
            }
            said => said,
        }
    }

    /// Refuses new work and keeps waiting for answers already due.
    pub(crate) fn begin_drain(&self) {
        let mut phase = lock(&self.inner.phase);
        if *phase == ConnectionPhase::Open {
            *phase = ConnectionPhase::Draining;
        }
        drop(phase);
        self.inner.client.close();
    }

    /// Ends this connection: no new request, the event stream closed, answers due awaited for up to
    /// `grace`. Never sends anything to the server and never touches its process.
    pub fn disconnect(&self, grace: Duration) -> DisconnectReport {
        self.begin_drain();
        self.inner.subscription.stop();
        let unconfirmed = self.inner.client.drain(grace);
        *lock(&self.inner.phase) = ConnectionPhase::Retired;
        DisconnectReport { authority: self.stop_authority(), unconfirmed }
    }
}

/// The engine a slot is for, whatever its generation.
type Slot = (ServerEndpoint, ServerOwner, EnginePurpose);

struct Entry {
    generation: EngineGeneration,
    account_epoch: AccountEpoch,
    /// `None` once the connection was ended.
    handle: Option<EngineConnectionHandle>,
}

/// The authority over all connections of this application.
#[derive(Default)]
pub struct EngineConnections {
    entries: Mutex<HashMap<Slot, Entry>>,
}

impl fmt::Debug for EngineConnections {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineConnections").field("open", &self.len()).finish()
    }
}

fn slot_of(identity: &ConnectionIdentity) -> Slot {
    (identity.key.endpoint.clone(), identity.key.owner.clone(), identity.purpose)
}

impl EngineConnections {
    pub fn new() -> Self {
        Self::default()
    }

    /// The connection of `spec.identity`: the existing one, or a new one. A newer generation or
    /// account epoch of the same engine replaces the connection it had; an older one is refused.
    /// Nothing is sent yet.
    pub fn open(&self, spec: ConnectionSpec) -> Result<EngineConnectionHandle, OpenError> {
        let slot = slot_of(&spec.identity);
        let (generation, account_epoch) = (spec.identity.key.generation, spec.identity.account_epoch);
        let mut entries = lock(&self.entries);
        if let Some(entry) = entries.get(&slot) {
            if generation == entry.generation && account_epoch == entry.account_epoch {
                return entry.handle.clone().ok_or(OpenError::Retired);
            }
            if generation < entry.generation || account_epoch < entry.account_epoch {
                return Err(OpenError::Retired);
            }
        }
        let handle = EngineConnectionHandle::open(spec)?;
        let replaced = entries.insert(slot, Entry { generation, account_epoch, handle: Some(handle.clone()) });
        drop(entries);
        if let Some(old) = replaced.and_then(|entry| entry.handle) {
            old.disconnect(Duration::ZERO);
        }
        Ok(handle)
    }

    /// Moves from one engine to another: the old connection accepts nothing from here on, then the
    /// new one is opened. An outcome the old one left unconfirmed is looked up read-only on the new
    /// one; nothing is sent again.
    pub fn switch(
        &self,
        from: &EngineConnectionHandle,
        spec: ConnectionSpec,
        grace: Duration,
    ) -> Result<EngineConnectionHandle, OpenError> {
        // Opened first, so an endpoint that cannot be used leaves the old connection in place.
        let next = self.open(spec)?;
        if next.identity() != from.identity() {
            self.disconnect(from, grace);
        }
        Ok(next)
    }

    /// Ends one connection; its identity cannot be opened again.
    pub fn disconnect(&self, handle: &EngineConnectionHandle, grace: Duration) -> DisconnectReport {
        if let Some(entry) = lock(&self.entries).get_mut(&slot_of(handle.identity()))
            && entry.handle.as_ref().is_some_and(|known| known.identity() == handle.identity())
        {
            entry.handle = None;
        }
        handle.disconnect(grace)
    }

    /// Connections open now.
    pub fn len(&self) -> usize {
        lock(&self.entries).values().filter(|entry| entry.handle.is_some()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Drop for EngineConnections {
    fn drop(&mut self) {
        let entries = std::mem::take(&mut *lock(&self.entries));
        for handle in entries.into_values().filter_map(|entry| entry.handle) {
            handle.disconnect(Duration::ZERO);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
