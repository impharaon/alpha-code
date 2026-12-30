//! Host end of one engine's private pipe: the threads that move its frames and the state they
//! share. A link serves one generation and ends with it.
//!
//! Frames are queued while the multiplexer is locked, so they leave in the order it made them.
//! Nothing here waits for the engine without a limit: a request of the host is settled at the
//! latest when the generation ends.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::process::{ChildStderr, ChildStdin, ChildStdout};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

mod stream;

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::pipe_frame::PipeFrame;
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::Redacted;
use codepuppy_platform::process::ProcessGroupTracker;
use serde::Serialize;

use crate::client::wire::lock;
use crate::multiplexer::{
    DiagnosticRing, InboundControl, MultiplexerLimits, MuxError, MuxEvent, PipeMultiplexer, RequestOutcome,
};
use crate::sidecar_wire::{
    CredentialsReply, CredentialsSnapshot, EngineRuntime, FatalStartupError, FenceRevision, HostNotice, HostReply,
    InboundRequestLedger, PermissionStep, PinnedFileProgress, ProcessGroupNotice, ReplyTicket, SidecarInbound,
    SidecarReady, StartCommand, UnattendedAckError, UnattendedLedger, UnattendedSession, WireError,
    answer_model_suggestion, decode_inbound, decode_permission_step, decode_process_group, kind, passes, send_progress,
    send_reply,
};

use super::SidecarHost;

use self::stream::Inbox;
pub use self::stream::{EngineStreamChannel, StreamEnded};

const READ_CHUNK: usize = 64 * 1024;
/// Engine output lines kept for diagnosis.
const DIAGNOSTIC_LINES: usize = 200;
/// Longest part of one output line that is kept.
const MAX_LINE: usize = 4 * 1024;

/// A request or report of the running engine.
#[derive(Debug)]
pub struct SidecarCall {
    pub generation: EngineGeneration,
    pub message: SidecarInbound,
    /// Present when the engine waits for an answer.
    pub reply: Option<SidecarReply>,
}

/// The one answer an engine request may get. It can be kept and sent later, from any thread.
pub struct SidecarReply {
    shared: Arc<Shared>,
    ticket: ReplyTicket,
}

impl std::fmt::Debug for SidecarReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SidecarReply").field(&self.ticket).finish()
    }
}

impl SidecarReply {
    /// The id of the request, by which the engine takes it back.
    pub const fn request(&self) -> u64 {
        self.ticket.request_id()
    }

    /// Tells the engine how its request for a file goes on. The answer is still to come.
    pub fn progress(&self, progress: &PinnedFileProgress) -> Result<(), WireError> {
        let mut state = self.shared.state();
        let State { mux, ledger, .. } = &mut *state;
        let frame = send_progress(mux, ledger, &self.ticket, progress)?;
        state.queue(&frame);
        Ok(())
    }

    /// Refused when the answer is of another kind than the request, or the engine that asked is
    /// gone.
    pub fn send(self, reply: &HostReply) -> Result<(), WireError> {
        self.queue(reply, None)
    }

    /// [`Self::send`] for an answer whose sender has to know that the engine has it: returns once all of it is in the
    /// pipe. Refused also when the engine goes before that, or takes nothing more.
    ///
    /// Waits for the engine, so never on the thread that reads what it sends.
    pub fn hand_over(self, reply: &HostReply) -> Result<ReplyWritten, WireError> {
        let (written, receipt) = mpsc::channel();
        self.queue(reply, Some(written))?;
        // The writer drops what it could not write, and everything behind it.
        receipt.recv().map(ReplyWritten).map_err(|_| WireError::Mux(MuxError::Retired))
    }

    fn queue(self, reply: &HostReply, written: Option<Sender<()>>) -> Result<(), WireError> {
        if let HostReply::Credentials(CredentialsReply::Current(credentials)) = reply {
            self.shared.keep_out(credentials.secrets());
        }
        let mut state = self.shared.state();
        let State { mux, ledger, .. } = &mut *state;
        let frame = send_reply(mux, ledger, self.ticket, reply)?;
        state.queue_for(&frame, written);
        Ok(())
    }
}

/// The proof that an answer went into the pipe of the engine, which only [`SidecarReply::hand_over`] gives.
#[derive(Debug)]
pub struct ReplyWritten(());

/// One frame on its way into the pipe, and whoever waits until it is in there.
struct Outgoing {
    bytes: Vec<u8>,
    written: Option<Sender<()>>,
}

/// A request of the host that the engine has not answered yet.
#[derive(Debug)]
pub struct PendingReply {
    shared: Arc<Shared>,
    id: u64,
}

impl PendingReply {
    /// The outcome, or `None` when `limit` passed first. A generation that ends settles every
    /// request it left open as ambiguous.
    pub fn wait(&self, limit: Duration) -> Option<RequestOutcome> {
        let deadline = Instant::now() + limit;
        let mut state = self.shared.state();
        loop {
            if let Some(outcome) = state.outcomes.get(&self.id).and_then(Clone::clone) {
                return Some(outcome);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            state = self.shared.wait(state, left);
        }
    }

    /// Tells the engine that nobody waits for it any more. One that answered already hears nothing.
    pub(crate) fn give_up(&self) {
        let mut state = self.shared.state();
        if state.outcomes.get(&self.id).is_some_and(Option::is_none)
            && let Ok(frame) = (HostNotice::ConnectorGivenUp { request: self.id }).encode(&mut state.mux)
        {
            state.queue(&frame);
        }
    }
}

impl Drop for PendingReply {
    fn drop(&mut self) {
        self.shared.state().outcomes.remove(&self.id);
    }
}

/// What became of a list of unattended sessions that was pushed to an engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnattendedDelivery {
    /// The engine's extension works by this list, or already by a later one.
    Acknowledged,
    /// The extension did not say so in time.
    Unanswered,
    /// No engine took the list, or the one that did ended before it said so.
    NotDelivered,
}

/// A published list of unattended sessions. Dropping it gives up the wait, not the list.
#[derive(Debug)]
pub struct PublishedUnattended {
    shared: Arc<Shared>,
    seq: u64,
}

impl PublishedUnattended {
    /// Waits up to `limit` for the extension to work by the list. A later list does not end the wait.
    /// Never on a thread that [`super::SidecarHost`] is called on: the answer comes over the same pipe.
    pub fn wait(&self, limit: Duration) -> UnattendedDelivery {
        let deadline = Instant::now() + limit;
        let mut state = self.shared.state();
        loop {
            if !state.unattended.is_pending(self.seq) {
                return UnattendedDelivery::Acknowledged;
            }
            if state.ended {
                return UnattendedDelivery::NotDelivered;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return UnattendedDelivery::Unanswered;
            }
            state = self.shared.wait(state, left);
        }
    }
}

impl Drop for PublishedUnattended {
    fn drop(&mut self) {
        self.shared.state().unattended.forget(self.seq);
    }
}

/// What became of a new fence or new credentials that were pushed to an engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevisionDelivery {
    /// The engine works by them.
    Applied,
    /// It goes on with what it had. Its output says why.
    Refused,
    /// It said neither in time, and may still do either.
    Unanswered,
    /// The engine ended before it said so.
    NotDelivered,
}

/// What an engine confirms by the revision it was sent with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Revised {
    Fence,
    Credentials,
}

/// A pushed revision. Dropping it gives up the wait, not the revision.
#[derive(Debug)]
pub struct PushedRevision {
    shared: Arc<Shared>,
    key: (Revised, u64),
}

impl PushedRevision {
    pub const fn revision(&self) -> u64 {
        self.key.1
    }

    /// Waits up to `limit` for the engine to say what it made of the revision. Never on a thread that
    /// [`super::SidecarHost`] is called on: the answer comes over the same pipe.
    pub fn wait(&self, limit: Duration) -> RevisionDelivery {
        let deadline = Instant::now() + limit;
        let mut state = self.shared.state();
        loop {
            if let Some(said) = state.revisions.get(&self.key).copied().flatten() {
                return said;
            }
            if state.ended {
                return RevisionDelivery::NotDelivered;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return RevisionDelivery::Unanswered;
            }
            state = self.shared.wait(state, left);
        }
    }
}

impl Drop for PushedRevision {
    fn drop(&mut self) {
        self.shared.state().revisions.remove(&self.key);
    }
}

/// Where the engine's start stands, as far as the pipe tells.
#[derive(Clone, Debug)]
pub(super) enum Startup {
    Waiting,
    Ready(SidecarReady),
    Failed(FatalStartupError),
    /// The host began to stop it.
    Stopping,
    /// The process or its pipe is gone.
    Ended,
}

struct State {
    mux: PipeMultiplexer,
    ledger: InboundRequestLedger,
    /// The lists of unattended sessions the extension was told and has not confirmed.
    unattended: UnattendedLedger,
    /// What the engine said to each revision someone waits for.
    revisions: HashMap<(Revised, u64), Option<RevisionDelivery>>,
    /// `None` once nothing more may be written; the engine then reads the end of its input.
    writer: Option<Sender<Outgoing>>,
    calls: Option<Sender<Arrival>>,
    started: Startup,
    /// Outcomes of the host's requests, for as long as someone waits for them.
    outcomes: HashMap<u64, Option<RequestOutcome>>,
    /// Requests of the host that ended without their answer.
    unconfirmed: usize,
    heartbeats: u64,
    /// Streams someone holds or is about to be given, by channel.
    streams: HashMap<u32, Inbox>,
    next_stream: u32,
    ended: bool,
}

impl State {
    fn queue(&self, frame: &PipeFrame) {
        self.queue_for(frame, None);
    }

    /// Whoever waits for `written` hears of a frame that does not go out by the end of that channel.
    fn queue_for(&self, frame: &PipeFrame, written: Option<Sender<()>>) {
        // Every frame the multiplexer makes is encodable; a closed queue means the engine is gone.
        if let (Some(writer), Ok(bytes)) = (&self.writer, frame.encode()) {
            let _ = writer.send(Outgoing { bytes, written });
        }
    }
}

struct Shared {
    generation: EngineGeneration,
    state: Mutex<State>,
    changed: Condvar,
    output: Mutex<DiagnosticRing>,
    /// Everything secret this engine was given, kept out of its output that is retained.
    secrets: Mutex<Vec<Redacted<String>>>,
    /// Detached process groups started by this engine process.
    groups: ProcessGroupTracker,
    host: Arc<dyn SidecarHost>,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "EngineLink(g{})", self.generation.get())
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, limit: Duration) -> MutexGuard<'a, State> {
        self.changed.wait_timeout(state, limit).unwrap_or_else(PoisonError::into_inner).0
    }

    fn note(&self, line: &str) {
        let mut line = line.to_owned();
        for secret in lock(&self.secrets).iter() {
            // One of several lines is printed as several lines.
            for part in secret.expose_secret().lines().filter(|part| !part.trim().is_empty()) {
                line = line.replace(part, "[REDACTED]");
            }
        }
        self.host.printed(self.generation, &line);
        lock(&self.output).push(&line);
    }

    fn keep_out<'a>(&self, secrets: impl Iterator<Item = &'a Redacted<String>>) {
        let mut kept = lock(&self.secrets);
        for secret in secrets {
            if !kept.contains(secret) {
                kept.push(secret.clone());
            }
        }
    }

    fn apply(self: &Arc<Self>, state: &mut State, events: Vec<MuxEvent>) {
        for event in events {
            match event {
                MuxEvent::Write(frame) => state.queue(&frame),
                MuxEvent::Control(control) => self.route(state, &control),
                MuxEvent::Settled(settled) => {
                    if matches!(settled.outcome, RequestOutcome::Ambiguous { .. }) {
                        state.unconfirmed += 1;
                    }
                    if let Some(waiting) = state.outcomes.get_mut(&settled.request_id) {
                        *waiting = Some(settled.outcome);
                    }
                }
                MuxEvent::StreamOpened { channel_id } => state.stream_opened(channel_id),
                MuxEvent::StreamBytes { channel_id, bytes } => state.stream_bytes(channel_id, bytes),
                MuxEvent::StreamClosed { channel_id, reason } => state.stream_closed(channel_id, reason),
            }
        }
        self.changed.notify_all();
    }

    fn route(self: &Arc<Self>, state: &mut State, control: &InboundControl) {
        if control.kind == kind::PROCESS_GROUP {
            return match decode_process_group(control) {
                Ok(ProcessGroupNotice::Start { pid, pgid }) => self.groups.observe_start(pid, pgid),
                Ok(ProcessGroupNotice::Exit { pid }) => self.groups.observe_exit(pid),
                Err(error) => self.note(&format!("a process group was not taken: {error}")),
            };
        }
        if control.kind == kind::PERMISSION_STEP {
            return match (decode_permission_step(control), &state.calls) {
                (Ok(step), Some(calls)) => drop(calls.send(Arrival::Step(step))),
                (Ok(_), None) => {}
                (Err(error), _) => self.note(&format!("an engine diagnostic was not taken: {error}")),
            };
        }
        if control.kind == kind::MODEL_SUGGESTION {
            return match answer_model_suggestion(&mut state.mux, control) {
                Ok(frame) => state.queue(&frame),
                Err(error) => self.note(&format!("a suggested model was not judged: {error}")),
            };
        }
        let inbound = match decode_inbound(control) {
            Ok(inbound) => inbound,
            // Its sender gives up on its own; nothing is guessed on its behalf.
            Err(error) => return self.note(&format!("an engine message was not taken: {error}")),
        };
        let waiting = matches!(state.started, Startup::Waiting);
        let reply = match &inbound.message {
            SidecarInbound::Ready(ready) => {
                if waiting {
                    state.started = Startup::Ready(ready.clone());
                }
                return;
            }
            SidecarInbound::FatalStartup(error) => {
                if waiting {
                    state.started = Startup::Failed(error.clone());
                }
                return;
            }
            SidecarInbound::Heartbeat(_) => {
                state.heartbeats += 1;
                None
            }
            SidecarInbound::UnattendedAck(ack) => {
                return match state.unattended.accept_ack(ack) {
                    // Whoever published that list does not wait for the answer.
                    Ok(()) | Err(UnattendedAckError::Settled { .. }) => {}
                    Err(error) => self.note(&format!("an unattended list was not confirmed: {error}")),
                };
            }
            SidecarInbound::FenceRevised(answer) => {
                let said = match &answer.failure {
                    None => RevisionDelivery::Applied,
                    Some(detail) => {
                        self.note(&format!("fence revision {} was not taken: {detail}", answer.revision));
                        RevisionDelivery::Refused
                    }
                };
                if let Some(waiting) = state.revisions.get_mut(&(Revised::Fence, answer.revision)) {
                    *waiting = Some(said);
                }
                return;
            }
            SidecarInbound::CredentialsPublished(published) => {
                for ((revised, revision), waiting) in &mut state.revisions {
                    // The table of a later revision holds everything the earlier one had to bring.
                    if *revised == Revised::Credentials && *revision <= published.revision {
                        *waiting = Some(RevisionDelivery::Applied);
                    }
                }
                return;
            }
            message if message.method().is_some() => match state.ledger.admit(&inbound) {
                Ok(ticket) => Some(SidecarReply { shared: Arc::clone(self), ticket }),
                Err(error) => return self.note(&format!("an engine request was not taken: {error}")),
            },
            _ => None,
        };
        if let Some(calls) = &state.calls {
            let call = SidecarCall { generation: inbound.generation, message: inbound.message, reply };
            let _ = calls.send(Arrival::Call(Box::new(call)));
        }
    }

    /// The process or its pipe is gone: what is still open is settled and nothing more is sent.
    fn end(self: &Arc<Self>) {
        let mut state = self.state();
        if state.ended {
            return;
        }
        let events = state.mux.sidecar_stopped();
        self.apply(&mut state, events);
        state.ended = true;
        state.writer = None;
        state.calls = None;
        if matches!(state.started, Startup::Waiting) {
            state.started = Startup::Ended;
        }
        drop(state);
        self.changed.notify_all();
    }

    fn read_frames(self: &Arc<Self>, mut pipe: impl Read) {
        let mut unread = Vec::new();
        let mut chunk = vec![0u8; READ_CHUNK];
        loop {
            let read = match pipe.read(&mut chunk) {
                Ok(0) => return,
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return,
            };
            unread.extend_from_slice(chunk.get(..read).unwrap_or_default());
            let mut taken = 0;
            loop {
                match PipeFrame::decode_prefix(unread.get(taken..).unwrap_or_default()) {
                    Ok(Some((frame, length))) => {
                        taken += length;
                        let mut state = self.state();
                        let events = state.mux.accept(frame);
                        self.apply(&mut state, events);
                    }
                    Ok(None) => break,
                    // Where the next frame starts is unknown, so the pipe is of no further use.
                    Err(error) => return self.note(&format!("the engine pipe broke: {error}")),
                }
            }
            unread.drain(..taken);
        }
    }

    fn read_output(&self, mut pipe: impl Read) {
        let mut line = Vec::new();
        let mut chunk = vec![0u8; 4096];
        while let Ok(read @ 1..) = pipe.read(&mut chunk) {
            for byte in chunk.get(..read).unwrap_or_default() {
                match byte {
                    b'\n' => {
                        self.note(&String::from_utf8_lossy(&line));
                        line.clear();
                    }
                    _ if line.len() < MAX_LINE => line.push(*byte),
                    _ => {}
                }
            }
        }
        if !line.is_empty() {
            self.note(&String::from_utf8_lossy(&line));
        }
    }
}

/// The three pipes of a started engine process.
pub(super) struct Pipes {
    pub stdin: ChildStdin,
    pub stdout: ChildStdout,
    pub stderr: ChildStderr,
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new().name(name.to_owned()).spawn(work).map(drop)
}

/// See the module documentation. Clones share one link.
#[derive(Clone, Debug)]
pub(super) struct Link {
    shared: Arc<Shared>,
}

/// The link for who may outlive it.
#[derive(Clone, Debug)]
pub(crate) struct PipeTo(Weak<Shared>);

impl PipeTo {
    /// See [`Link::request`]. Refused once the engine is gone.
    pub fn request<B: Serialize>(&self, kind: &str, reply_kind: &str, body: &B) -> Result<PendingReply, WireError> {
        let shared = self.0.upgrade().ok_or(WireError::Mux(MuxError::Retired))?;
        Link { shared }.request(kind, reply_kind, body)
    }
}

/// What the link's own thread hands to the host, in order.
pub(super) struct Calls(Receiver<Arrival>);

enum Arrival {
    Call(Box<SidecarCall>),
    /// By its channel: a stream must not be dropped where the link is locked.
    Stream(u32),
    Step(PermissionStep),
}

impl Link {
    /// Starts pumping `pipes` for `generation`. `host` hears what is printed.
    pub fn open(
        generation: EngineGeneration,
        pipes: Pipes,
        host: Arc<dyn SidecarHost>,
        groups: ProcessGroupTracker,
    ) -> Result<(Self, Calls), WireError> {
        let mut mux = PipeMultiplexer::new(MultiplexerLimits::DEFAULT)?;
        mux.begin_generation(generation)?;
        let mut ledger = InboundRequestLedger::new();
        ledger.begin_generation(generation);
        let (writer, frames) = mpsc::channel::<Outgoing>();
        let (calls, received) = mpsc::channel();
        let shared = Arc::new(Shared {
            generation,
            state: Mutex::new(State {
                mux,
                ledger,
                unattended: UnattendedLedger::default(),
                revisions: HashMap::new(),
                writer: Some(writer),
                calls: Some(calls),
                started: Startup::Waiting,
                outcomes: HashMap::new(),
                unconfirmed: 0,
                heartbeats: 0,
                streams: HashMap::new(),
                next_stream: stream::FIRST_CHANNEL,
                ended: false,
            }),
            changed: Condvar::new(),
            output: Mutex::new(DiagnosticRing::new(DIAGNOSTIC_LINES)),
            secrets: Mutex::default(),
            groups,
            host,
        });
        let link = Self { shared };
        let Pipes { mut stdin, stdout, stderr } = pipes;
        let (reader, output) = (Arc::clone(&link.shared), Arc::clone(&link.shared));
        let pumping = spawn("engine-pipe-write", move || {
            for Outgoing { bytes, written } in frames {
                if stdin.write_all(&bytes).and_then(|()| stdin.flush()).is_err() {
                    return;
                }
                if let Some(written) = written {
                    // Whoever gave up waiting needs no receipt.
                    let _ = written.send(());
                }
            }
        })
        .and_then(|()| {
            spawn("engine-pipe-read", move || {
                reader.read_frames(stdout);
                reader.end();
            })
        })
        .and_then(|()| spawn("engine-output", move || output.read_output(stderr)));
        if pumping.is_err() {
            // Without its threads the pipe is dead from the start.
            link.end();
        }
        Ok((link, Calls(received)))
    }

    /// Hands what the engine sends to the host, one at a time, until the link ended; then
    /// `ended`.
    pub fn dispatch(&self, calls: Calls, host: Arc<dyn SidecarHost>, ended: impl FnOnce() + Send + 'static) {
        let shared = Arc::clone(&self.shared);
        let dispatching = spawn("engine-calls", move || {
            for arrival in calls.0 {
                match arrival {
                    Arrival::Call(call) => host.receive(*call),
                    Arrival::Stream(channel_id) => host.stream_opened(EngineStreamChannel::new(&shared, channel_id)),
                    Arrival::Step(step) => host.step_measured(shared.generation, step),
                }
            }
            ended();
        });
        if dispatching.is_err() {
            self.end();
        }
    }

    pub fn start(&self, command: &StartCommand) -> Result<(), WireError> {
        self.shared.keep_out(command.secrets());
        let mut state = self.shared.state();
        let frame = command.encode(&mut state.mux)?;
        state.queue(&frame);
        Ok(())
    }

    pub fn notify(&self, notice: &HostNotice) -> Result<(), WireError> {
        match notice {
            HostNotice::Credentials(snapshot) => self.shared.keep_out(snapshot.credentials.secrets()),
            HostNotice::EgressProxy(proxy) => self.shared.keep_out(proxy.secrets()),
            HostNotice::ConnectorWays { ways, .. } => self.shared.keep_out(passes(ways)),
            _ => {}
        }
        let mut state = self.shared.state();
        let frame = notice.encode(&mut state.mux)?;
        state.queue(&frame);
        Ok(())
    }

    /// [`Self::notify`] with a new fence.
    pub fn revise_fence(&self, revision: FenceRevision) -> Result<PushedRevision, WireError> {
        self.push((Revised::Fence, revision.revision), &HostNotice::FenceRevision(revision))
    }

    /// [`Self::notify`] with a new table of credentials.
    pub fn push_credentials(&self, snapshot: CredentialsSnapshot) -> Result<PushedRevision, WireError> {
        self.push((Revised::Credentials, snapshot.revision), &HostNotice::Credentials(snapshot))
    }

    fn push(&self, key: (Revised, u64), notice: &HostNotice) -> Result<PushedRevision, WireError> {
        self.shared.state().revisions.insert(key, None);
        // From here on dropped with its entry, also when nothing could be sent.
        let pushed = PushedRevision { shared: Arc::clone(&self.shared), key };
        self.notify(notice)?;
        Ok(pushed)
    }

    pub fn pipe(&self) -> PipeTo {
        PipeTo(Arc::downgrade(&self.shared))
    }

    /// Asks the engine something; it is sent once.
    pub fn request<B: Serialize>(&self, kind: &str, reply_kind: &str, body: &B) -> Result<PendingReply, WireError> {
        let mut state = self.shared.state();
        let (id, frame) = state.mux.request(kind, reply_kind, body)?;
        state.outcomes.insert(id, None);
        state.queue(&frame);
        Ok(PendingReply { shared: Arc::clone(&self.shared), id })
    }

    /// Tells the engine's extension every session that runs unattended, under a `nonce` of its own.
    pub fn publish_unattended(
        &self,
        nonce: String,
        sessions: Vec<UnattendedSession>,
    ) -> Result<PublishedUnattended, WireError> {
        let mut state = self.shared.state();
        let State { mux, unattended, .. } = &mut *state;
        let (live, frame) = unattended.publish(mux, nonce, sessions)?;
        state.queue(&frame);
        Ok(PublishedUnattended { shared: Arc::clone(&self.shared), seq: live.seq })
    }

    /// Waits up to `limit` for the start to move on from [`Startup::Waiting`].
    pub fn wait_started(&self, limit: Duration) -> Startup {
        let state = self.shared.state();
        let state = if matches!(state.started, Startup::Waiting) { self.shared.wait(state, limit) } else { state };
        state.started.clone()
    }

    /// Refuses new requests and asks the engine to stop. Answers already due are taken until
    /// `deadline`.
    pub fn begin_stop(&self, deadline: MonotonicInstant) {
        let mut state = self.shared.state();
        // A pipe that already ended has nothing to drain.
        if let Ok(events) = state.mux.begin_stop_drain(self.shared.generation, deadline) {
            self.shared.apply(&mut state, events);
            if let Ok(frame) = HostNotice::Stop.encode(&mut state.mux) {
                state.queue(&frame);
            }
        }
        state.started = Startup::Stopping;
        drop(state);
        self.shared.changed.notify_all();
    }

    /// Settles what the drain left open once its deadline has passed.
    pub fn expire(&self, now: MonotonicInstant) {
        let mut state = self.shared.state();
        let events = state.mux.poll_deadline(now);
        self.shared.apply(&mut state, events);
    }

    /// Waits up to `limit` until everything the engine wrote was read.
    pub fn wait_ended(&self, limit: Duration) {
        let deadline = Instant::now() + limit;
        let mut state = self.shared.state();
        while !state.ended {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            state = self.shared.wait(state, left);
        }
    }

    pub fn has_ended(&self) -> bool {
        self.shared.state().ended
    }

    pub fn end(&self) {
        self.shared.end();
    }

    pub fn unconfirmed(&self) -> usize {
        self.shared.state().unconfirmed
    }

    pub fn heartbeats(&self) -> u64 {
        self.shared.state().heartbeats
    }

    /// What the engine said it runs in as it got ready.
    pub fn runtime(&self) -> Option<EngineRuntime> {
        match &self.shared.state().started {
            Startup::Ready(ready) => Some(ready.runtime.clone()),
            _ => None,
        }
    }

    /// The last lines the engine printed, without credentials.
    pub fn output(&self) -> Vec<String> {
        lock(&self.shared.output).lines().map(str::to_owned).collect()
    }
}
