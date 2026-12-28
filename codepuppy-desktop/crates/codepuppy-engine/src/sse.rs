//! The engine's live events: an incremental `text/event-stream` parser and the one subscription a
//! connection has.
//!
//! A dedicated thread reads the stream, projects each event once and hands it to every subscriber
//! through a bounded queue. It reconnects by itself with a growing pause and asks to resume after
//! the last event seen. The engine keeps no backlog to resume from, so every reconnect is reported
//! as a gap: the consumer reads the history before it trusts later events.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{
    ApprovalRequestId, CanonicalDirectory, CanonicalToolId, ElicitationRequestId, MessageId, PartId, SessionId,
    ToolAuthority, ToolOrigin,
};
use codepuppy_contracts::primitives::EpochFence;
use codepuppy_contracts::session::{ElicitationOwner, ElicitationPrompt};
use codepuppy_session::Helper;
use codepuppy_session::timeline::LiveEvent;
use serde::Deserialize;

use crate::client::wire::lock;
use crate::client::{EngineHttpClient, EventCursor, Exchanges, StreamRefusal};
use crate::connection::DirectoryRefusal;
use crate::session_shapes::tool_part_id;

mod phase;
pub(crate) mod projector;

use self::projector::EventProjector;

/// Longest event accepted, in bytes.
const MAX_EVENT_BYTES: usize = 16 * 1024 * 1024;
/// Notifications a subscriber may leave unread before the reader waits for it.
const QUEUE_CAPACITY: usize = 1024;
/// How long the reader waits for a full subscriber before it drops that subscriber's backlog.
const BACKPRESSURE_WAIT: Duration = Duration::from_millis(500);
/// First pause before reconnecting; doubled after each failed attempt up to the longest one.
const FIRST_RETRY: Duration = Duration::from_millis(100);
const LONGEST_RETRY: Duration = Duration::from_secs(5);
/// How long stopping waits for the reader thread, whose socket is already closed.
const READER_EXIT_WAIT: Duration = Duration::from_secs(1);

/// One dispatched event of a `text/event-stream`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseFrame {
    /// The stream's last event id, which stays in force until another `id:` line.
    pub id: Option<String>,
    pub event: Option<String>,
    /// The `data:` lines joined with newlines.
    pub data: String,
}

/// An event longer than the reader accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("an event of the stream exceeds {MAX_EVENT_BYTES} bytes")]
pub struct OversizedEvent;

/// Incremental parser: bytes in any split, complete events out.
#[derive(Debug, Default)]
pub struct SseParser {
    line: Vec<u8>,
    /// The last byte was a carriage return, so a following newline ends the same line.
    after_return: bool,
    started: bool,
    id: Option<String>,
    event: Option<String>,
    data: Option<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the next bytes and returns the events they complete.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<SseFrame>, OversizedEvent> {
        let mut frames = Vec::new();
        for &byte in bytes {
            let continues_line_end = byte == b'\n' && std::mem::take(&mut self.after_return);
            if continues_line_end {
                continue;
            }
            self.after_return = byte == b'\r';
            if byte == b'\n' || byte == b'\r' {
                let line = std::mem::take(&mut self.line);
                frames.extend(self.end_line(&line));
            } else {
                self.line.push(byte);
            }
            if self.line.len() + self.data.as_ref().map_or(0, String::len) > MAX_EVENT_BYTES {
                return Err(OversizedEvent);
            }
        }
        Ok(frames)
    }

    fn end_line(&mut self, line: &[u8]) -> Option<SseFrame> {
        let line = String::from_utf8_lossy(line);
        let line = if std::mem::replace(&mut self.started, true) { &line } else { line.trim_start_matches('\u{feff}') };
        if line.is_empty() {
            let event = self.event.take();
            // An event without data is not dispatched.
            return self.data.take().map(|data| SseFrame { id: self.id.clone(), event, data });
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "data" => match &mut self.data {
                Some(data) => {
                    data.push('\n');
                    data.push_str(value);
                }
                None => self.data = Some(value.to_owned()),
            },
            "event" => self.event = Some(value.to_owned()),
            "id" if !value.contains('\0') => self.id = Some(value.to_owned()).filter(|id| !id.is_empty()),
            // A comment has an empty field name; `retry` and unknown fields are ignored.
            _ => {}
        }
        None
    }
}

/// An approval the engine waits for, with the raw facts it stated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineApproval {
    pub request: ApprovalRequestId,
    pub session: SessionId,
    /// The account and generation a reply must still belong to.
    pub fence: EpochFence,
    /// Where the session runs, in this host's terms. A directory that cannot be named here is
    /// reported as such; the request still needs its answer.
    pub directory: Result<CanonicalDirectory, DirectoryRefusal>,
    pub action: String,
    pub resources: Vec<String>,
    /// What "always allow" saves for this request, as the engine stated it (`save` of `Permission.Request`).
    pub save: Vec<String>,
    /// The tool call that asks.
    pub source: Option<ApprovalSource>,
    /// What the tool added, as the engine sent it.
    pub metadata: serde_json::Value,
    pub message: Option<String>,
}

impl EngineApproval {
    /// The tool the request is about, by its canonical identity (`canonicalToolIdentity`,
    /// `packages/schema/src/tool-identity.ts`). The gate of the extension asks for a tool under this name,
    /// so it is known before the call was reported. `None` when the engine asks for one of its own actions.
    pub fn tool(&self) -> Option<(ToolOrigin, CanonicalToolId)> {
        let named = [Some(self.action.as_str()), self.gate("canonical")].into_iter().flatten();
        named.filter_map(canonical_identity).next()
    }

    /// Whether the request is on the identity axis (`metadata.policy` present as an object).
    pub fn has_policy(&self) -> bool {
        self.metadata.get("policy").is_some_and(serde_json::Value::is_object)
    }

    /// Why the gate of the extension asks (`askedBy`, `packages/ext/src/policy/gate.ts`). `None` when it is
    /// not the gate that asks; what it says that this build does not know is [`AskedBy::Unknown`].
    pub fn asked_by(&self) -> Option<AskedBy> {
        if !self.has_policy() {
            return None;
        }
        Some(match self.gate("askedBy") {
            Some("policy") => AskedBy::Policy,
            Some("ruleset") => AskedBy::Rule,
            Some("install") => AskedBy::Install,
            _ => AskedBy::Unknown,
        })
    }

    /// The canonical tool identity carried by `metadata.policy.canonical`, when present.
    pub fn policy_canonical(&self) -> Option<&str> {
        self.gate("canonical").filter(|value| !value.trim().is_empty())
    }

    /// The binding digest carried by `metadata.policy.bindingDigest`, when present.
    pub fn binding_digest(&self) -> Option<&str> {
        self.gate("bindingDigest").filter(|value| !value.trim().is_empty())
    }

    /// Who brings the tool, as the extension found it from the files of its server and states it with every request
    /// (`confirm` of `packages/ext/src/policy/gate.ts`, and the evaluation of the others in `index.ts`). Nobody is
    /// vouched for where it says nothing this build knows.
    pub fn authority(&self) -> ToolAuthority {
        let said = self.metadata.get("authority").and_then(|said| ToolAuthority::deserialize(said).ok());
        said.unwrap_or(ToolAuthority::NotAsserted)
    }

    /// The call whose view asks, when it is the view of a connector that does (`callTool` of the runtime in
    /// `packages/core/src/mcp/index.ts`).
    pub fn viewed_call(&self) -> Option<&str> {
        self.metadata.pointer("/codepuppyMcpApp/toolCallID")?.as_str()
    }

    /// The project directory carried by `metadata.policy.directory`, when present.
    pub fn policy_directory(&self) -> Option<&str> {
        self.gate("directory").filter(|value| !value.trim().is_empty())
    }

    /// The package an install is asked about by its id in the catalog, as the tool was called with it, and whether it is
    /// for the project of the chat alone. `None` for anything else and for a plugin that was made in the chat.
    pub fn asked_package(&self) -> Option<(&str, bool)> {
        let args = self.metadata.get("args").filter(|_| self.asked_by() == Some(AskedBy::Install))?;
        let text = |field: &str| args.get(field).and_then(serde_json::Value::as_str);
        Some((text("id")?, text("scope") == Some("this-project")))
    }

    /// Whether a shell is to run what this names: the engine asks for its own action, the gate of the extension
    /// by the name of the tool.
    pub fn is_of_a_shell(&self) -> bool {
        self.action == "shell"
            || matches!(self.tool(), Some((ToolOrigin::Builtin, tool)) if tool.as_str().ends_with(":shell"))
    }

    fn gate(&self, field: &str) -> Option<&str> {
        self.metadata.get("policy")?.get(field)?.as_str()
    }
}

/// Why the gate of the extension asks for a tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskedBy {
    /// Nothing is set for the tool, or it is set to be asked about.
    Policy,
    /// A permission rule asks each time.
    Rule,
    /// The call installs software on this computer.
    Install,
    Unknown,
}

/// The tool `text` names as `<source>:<origin>:<name>`, if it is such a name in its one spelling
/// (`parseToolIdentity`, `packages/schema/src/tool-identity.ts`).
fn canonical_identity(text: &str) -> Option<(ToolOrigin, CanonicalToolId)> {
    const ESCAPED: [&str; 6] = ["%25", "%3A", "%2A", "%3F", "%5C", "%2F"];
    let segments: Vec<_> = text.split(':').collect();
    let [source, origin, name] = segments.as_slice() else { return None };
    let origin_of_tool = match *source {
        "builtin" => ToolOrigin::Builtin,
        "builtin-v2" => ToolOrigin::BuiltinV2,
        "plugin" => ToolOrigin::Plugin,
        "mcp" => ToolOrigin::Mcp,
        "host" => ToolOrigin::Host,
        _ => return None,
    };
    let spelled = |segment: &str| {
        let escapes = segment.match_indices('%');
        !segment.contains(['*', '?', '\\', '/'])
            && escapes
                .into_iter()
                .all(|(at, _)| segment.get(at..at + 3).is_some_and(|escape| ESCAPED.contains(&escape)))
    };
    (!name.is_empty() && spelled(origin) && spelled(name))
        .then(|| CanonicalToolId::new(text).ok())
        .flatten()
        .map(|id| (origin_of_tool, id))
}

/// The tool call behind an approval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalSource {
    pub message: MessageId,
    pub call: String,
}

impl ApprovalSource {
    /// The part that shows the call in its chat.
    pub fn part(&self) -> Option<PartId> {
        PartId::new(tool_part_id(&self.call)).ok()
    }
}

/// A question of a connector or a hook that the engine waits for an answer to (`form.*`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineElicitation {
    pub prompt: ElicitationPrompt,
    pub is_of_connector: bool,
    /// Where it was asked, in this host's terms.
    pub directory: Result<CanonicalDirectory, DirectoryRefusal>,
}

/// Why a subscription ended for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubscriptionEnd {
    /// The connection was stopped or replaced.
    Stopped,
    /// The engine no longer accepts the credential.
    Unauthorized,
}

/// What the live stream reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineLiveNotification {
    Connected,
    /// The stream broke; it is being reopened after `cursor`.
    Disconnected {
        cursor: Option<EventCursor>,
    },
    /// Events after `cursor` may be missing: read the history before applying later ones.
    GapDetected {
        cursor: Option<EventCursor>,
    },
    SessionEvent {
        session: SessionId,
        directory: Result<CanonicalDirectory, DirectoryRefusal>,
        event: LiveEvent,
    },
    /// The stored history of this session changed in a way its events do not describe.
    HistoryRequired {
        session: SessionId,
    },
    ApprovalAsked(EngineApproval),
    /// The request was answered, here or by another client, or nobody did in time.
    ApprovalSettled {
        request: ApprovalRequestId,
        session: SessionId,
        /// Whether the call goes on; `None` when the engine does not say so in a word this build knows.
        is_allowed: Option<bool>,
    },
    ElicitationAsked(EngineElicitation),
    /// Nobody waits for the answer any more: it was given, here or by another client, or the question was
    /// taken back.
    ElicitationSettled {
        id: ElicitationRequestId,
        owner: ElicitationOwner,
    },
    /// Questions may wait in this folder that no event of here says: they are to be read.
    ElicitationsRequired {
        directory: CanonicalDirectory,
    },
    /// The engine has opened this folder and takes the connectors of the packages there.
    FolderReady {
        directory: CanonicalDirectory,
    },
    /// Something made, changed or removed the file at the absolute path `file` in a folder the engine has
    /// open. `event` is the identity of the report.
    FolderChanged {
        event: String,
        directory: CanonicalDirectory,
        file: String,
    },
    /// The registered models may have changed.
    ModelsChanged,
    /// A connector does not work as it did: the engine is to be asked how they are.
    ConnectorsChanged,
    /// A conversation or a project came or went that no event here describes: they are to be listed again.
    ChatsChanged,
    /// The engine made a session that works for another one.
    HelperStarted(Helper),
    /// The conversation `session` is called `name` from now on.
    ChatRenamed {
        session: SessionId,
        name: String,
    },
    /// The conversation `session` was deleted or put away.
    ChatGone {
        session: SessionId,
        is_deleted: bool,
    },
    /// Nothing follows.
    Closed {
        reason: SubscriptionEnd,
    },
}

#[derive(Debug, Default)]
struct QueueState {
    items: VecDeque<EngineLiveNotification>,
    /// Nothing is added any more.
    closed: bool,
}

/// The bounded queue of one subscriber.
#[derive(Debug, Default)]
struct Queue {
    state: Mutex<QueueState>,
    changed: Condvar,
}

impl Queue {
    /// Adds an item, waiting up to `wait` for room. Without room the backlog is dropped and the
    /// subscriber is told that events are missing.
    fn push(&self, item: EngineLiveNotification, wait: Duration, cursor: Option<&EventCursor>) {
        let deadline = Instant::now() + wait;
        let mut state = lock(&self.state);
        while state.items.len() >= QUEUE_CAPACITY && !state.closed {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                state.items.clear();
                state.items.push_back(EngineLiveNotification::GapDetected { cursor: cursor.cloned() });
                break;
            }
            state = self.changed.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        if !state.closed {
            state.items.push_back(item);
        }
        drop(state);
        self.changed.notify_all();
    }

    fn close(&self, last: Option<EngineLiveNotification>) {
        let mut state = lock(&self.state);
        if !state.closed {
            state.items.extend(last);
            state.closed = true;
        }
        drop(state);
        self.changed.notify_all();
    }
}

/// One subscriber's view of the live stream. Dropping it unsubscribes.
#[derive(Debug)]
pub struct EngineEventStream {
    queue: Arc<Queue>,
}

impl EngineEventStream {
    /// The next notification, waiting up to `timeout`. `None` when none came or none will.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<EngineLiveNotification> {
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.queue.state);
        loop {
            if let Some(item) = state.items.pop_front() {
                drop(state);
                self.queue.changed.notify_all();
                return Some(item);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if state.closed || left.is_zero() {
                return None;
            }
            state = self.queue.changed.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// True once everything was read and nothing follows.
    pub fn is_ended(&self) -> bool {
        let state = lock(&self.queue.state);
        state.closed && state.items.is_empty()
    }
}

impl Drop for EngineEventStream {
    fn drop(&mut self) {
        self.queue.close(None);
    }
}

#[derive(Debug, Default)]
struct StreamState {
    connected: bool,
    ended: Option<SubscriptionEnd>,
    cursor: Option<EventCursor>,
    subscribers: Vec<Weak<Queue>>,
    reader: Option<JoinHandle<()>>,
}

/// What the reader thread and the subscription share.
struct Shared {
    client: EngineHttpClient,
    projector: Arc<Mutex<EventProjector>>,
    /// Holds the one open stream, so stopping ends its read at once.
    streams: Arc<Exchanges>,
    state: Mutex<StreamState>,
    changed: Condvar,
}

/// The single event subscription of a connection (ADR-059#runtime). Subscribers share its stream.
pub struct EngineSubscription {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for EngineSubscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineSubscription").field("connected", &self.is_connected()).finish_non_exhaustive()
    }
}

impl EngineSubscription {
    pub(crate) fn new(client: EngineHttpClient, projector: Arc<Mutex<EventProjector>>) -> Self {
        Self {
            shared: Arc::new(Shared {
                client,
                projector,
                streams: Arc::default(),
                state: Mutex::default(),
                changed: Condvar::new(),
            }),
        }
    }

    /// Joins the live stream; the first subscriber opens it. Never waits for the engine. A
    /// subscriber that joins an open stream is told it is connected first.
    pub fn subscribe(&self) -> EngineEventStream {
        let queue = Arc::new(Queue::default());
        let mut state = lock(&self.shared.state);
        if let Some(reason) = state.ended {
            queue.close(Some(EngineLiveNotification::Closed { reason }));
            return EngineEventStream { queue };
        }
        if state.connected {
            queue.push(EngineLiveNotification::Connected, Duration::ZERO, None);
        }
        state.subscribers.push(Arc::downgrade(&queue));
        if state.reader.is_none() {
            let shared = Arc::clone(&self.shared);
            match thread::Builder::new().name(String::from("engine-events")).spawn(move || shared.read_until_ended()) {
                Ok(reader) => state.reader = Some(reader),
                // Without a thread there is no stream; the next subscriber tries again.
                Err(_) => queue.close(Some(EngineLiveNotification::Disconnected { cursor: None })),
            }
        }
        EngineEventStream { queue }
    }

    pub fn is_connected(&self) -> bool {
        lock(&self.shared.state).connected
    }

    /// How often the stream was opened so far, the attempts that failed included.
    pub(crate) fn streams_begun(&self) -> u64 {
        self.shared.streams.begun()
    }

    /// The last event seen.
    pub fn cursor(&self) -> Option<EventCursor> {
        lock(&self.shared.state).cursor.clone()
    }

    /// Waits until the stream is open. False when it ended or `timeout` passed.
    pub fn wait_connected(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.shared.state);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if state.connected || state.ended.is_some() || left.is_zero() {
                return state.connected;
            }
            state = self.shared.changed.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Ends the stream for good: the socket is closed, which breaks a waiting read, and every
    /// subscriber is told. Returns once the reader is gone, or after a short bounded wait.
    pub fn stop(&self) {
        self.shared.end(SubscriptionEnd::Stopped);
        self.shared.streams.drain(Duration::ZERO);
        let reader = lock(&self.shared.state).reader.take();
        let Some(reader) = reader else { return };
        let deadline = Instant::now() + READER_EXIT_WAIT;
        while !reader.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        if reader.is_finished() {
            let _ = reader.join();
        }
    }
}

impl Drop for EngineSubscription {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Shared {
    fn is_ended(&self) -> bool {
        lock(&self.state).ended.is_some()
    }

    fn queues(&self) -> Vec<Arc<Queue>> {
        let mut state = lock(&self.state);
        state.subscribers.retain(|queue| queue.strong_count() > 0);
        state.subscribers.iter().filter_map(Weak::upgrade).collect()
    }

    fn publish(&self, item: &EngineLiveNotification) {
        let cursor = lock(&self.state).cursor.clone();
        for queue in self.queues() {
            queue.push(item.clone(), BACKPRESSURE_WAIT, cursor.as_ref());
        }
    }

    fn end(&self, reason: SubscriptionEnd) {
        let queues = {
            let mut state = lock(&self.state);
            if state.ended.is_some() {
                return;
            }
            state.ended = Some(reason);
            state.connected = false;
            std::mem::take(&mut state.subscribers)
        };
        self.changed.notify_all();
        for queue in queues.iter().filter_map(Weak::upgrade) {
            queue.close(Some(EngineLiveNotification::Closed { reason }));
        }
    }

    /// Pauses before the next attempt; ends early when the subscription does.
    fn pause(&self, wait: Duration) {
        let deadline = Instant::now() + wait;
        let mut state = lock(&self.state);
        while state.ended.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            state = self.changed.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    fn read_until_ended(&self) {
        let mut retry = FIRST_RETRY;
        let mut reconnect = false;
        while !self.is_ended() {
            let cursor = lock(&self.state).cursor.clone();
            match self.client.open_events(cursor.as_ref(), &self.streams) {
                Ok(mut stream) => {
                    if self.read_stream(&mut stream, reconnect) {
                        reconnect = true;
                        retry = FIRST_RETRY;
                    }
                }
                Err(StreamRefusal::Unauthorized) => return self.end(SubscriptionEnd::Unauthorized),
                Err(StreamRefusal::Unavailable) => {}
            }
            self.pause(retry);
            retry = (retry * 2).min(LONGEST_RETRY);
        }
    }

    /// Reads one stream to its end. True when it had delivered anything.
    fn read_stream(&self, stream: &mut crate::client::EventByteStream, reconnect: bool) -> bool {
        let mut parser = SseParser::new();
        let mut buffer = vec![0; 16 * 1024];
        let mut connected = false;
        loop {
            let count = match stream.read(&mut buffer) {
                Ok(count) if count > 0 => count,
                _ => break,
            };
            if !connected {
                // The engine opens with an event once the subscription is in place.
                connected = true;
                let cursor = {
                    let mut state = lock(&self.state);
                    if state.ended.is_some() {
                        return true;
                    }
                    state.connected = true;
                    state.cursor.clone()
                };
                self.changed.notify_all();
                self.publish(&EngineLiveNotification::Connected);
                if reconnect {
                    self.publish(&EngineLiveNotification::GapDetected { cursor });
                }
            }
            let Ok(frames) = parser.push(buffer.get(..count).unwrap_or_default()) else { break };
            for frame in frames {
                self.deliver(&frame);
            }
        }
        let cursor = {
            let mut state = lock(&self.state);
            state.connected = false;
            state.cursor.clone()
        };
        self.changed.notify_all();
        if connected && !self.is_ended() {
            self.publish(&EngineLiveNotification::Disconnected { cursor });
        }
        connected
    }

    fn deliver(&self, frame: &SseFrame) {
        let Ok(event) = serde_json::from_str::<serde_json::Value>(&frame.data) else {
            // Nobody knows what it said, so it is missing like one that never came.
            let cursor = lock(&self.state).cursor.clone();
            return self.publish(&EngineLiveNotification::GapDetected { cursor });
        };
        // The engine sends no `id:` lines today; its events carry their id themselves.
        let id = frame.id.as_deref().or_else(|| event.get("id").and_then(serde_json::Value::as_str));
        let projected = lock(&self.projector).project(&event);
        if let Some(cursor) = id.and_then(EventCursor::new) {
            lock(&self.state).cursor = Some(cursor);
        }
        for item in &projected {
            self.publish(item);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
