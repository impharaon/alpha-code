//! Bidirectional multiplexer over the private engine pipe (design §4.3 D4, §4.8 R2, authority
//! `sidecar-stop-drains`).
//!
//! A pure state machine: it consumes frames read from the pipe and returns the frames to write
//! plus the events the host acts on. It performs no I/O and never panics on peer input. Every
//! stream is addressed by `(generation, channel_id)` and carries a credit window in each
//! direction: `StreamOpen.window_bytes` is the opener's receive window, the responder answers
//! with a `StreamCredit` granting its own. Frames of any generation other than the current one
//! are dropped and counted. A peer that breaks a credit window loses only that channel.
//!
//! Control frames carry the version-1 envelope `{ v, generation, requestId, kind }` plus body
//! members. Requests the host sends are correlated by `requestId` until their reply arrives or
//! the generation ends; stopping drains them and settles the rest as ambiguous transport
//! failures, never as success.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::pipe_frame::{
    ControlEnvelopeHeader, ControlEnvelopeVersion, CreditError, CreditWindow, MAX_PIPE_FRAME_BYTES, PipeFrame,
    PipeFrameError, RESERVED_CHANNEL_ID, StreamCloseReason,
};
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::AmbiguousCause;
use serde::Serialize;

/// Bytes of a `StreamData` payload taken by the `(generation, channel_id)` address.
const STREAM_ADDRESS_BYTES: usize = 8;

/// Largest data chunk one `StreamData` frame may carry.
pub const MAX_STREAM_CHUNK_BYTES: usize = MAX_PIPE_FRAME_BYTES as usize - STREAM_ADDRESS_BYTES;

/// Bounds of one multiplexer. Every buffer it keeps is bounded by these numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MultiplexerLimits {
    /// Receive window granted to the peer when a stream opens.
    pub initial_recv_window_bytes: u32,
    /// Bytes buffered for a channel before its local consumer attaches.
    pub max_early_bytes: usize,
    /// Outbound bytes a channel may queue while it waits for the peer's credit.
    pub max_send_queue_bytes: usize,
}

impl MultiplexerLimits {
    pub const DEFAULT: MultiplexerLimits = MultiplexerLimits {
        initial_recv_window_bytes: 256 * 1024,
        max_early_bytes: 256 * 1024,
        max_send_queue_bytes: 1024 * 1024,
    };

    /// Credit is only re-granted once the local consumer has taken bytes, so the early buffer
    /// can never hold more than one receive window. A buffer smaller than the window would make
    /// a well-behaved peer overflow it.
    fn validate(self) -> Result<Self, MuxError> {
        let window = usize::try_from(self.initial_recv_window_bytes).unwrap_or(usize::MAX);
        if window == 0 || window > self.max_early_bytes || self.max_send_queue_bytes == 0 {
            return Err(MuxError::InvalidLimits);
        }
        Ok(self)
    }
}

impl Default for MultiplexerLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Why the multiplexer refused a local call.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MuxError {
    #[error("the receive window must be non-zero and fit the early-byte buffer, and the send queue non-zero")]
    InvalidLimits,
    #[error("no engine generation is attached")]
    NoGeneration,
    #[error("engine generation {0} does not fit the 32-bit wire field")]
    GenerationOutOfRange(u64),
    #[error("engine generation {requested} does not follow the current generation {current}")]
    GenerationNotAdvancing { current: u64, requested: u64 },
    #[error("engine generation {requested} is not the current generation {current}")]
    WrongGeneration { current: u64, requested: u64 },
    #[error("the generation is draining for stop; new requests and streams are refused")]
    Draining,
    #[error("the generation is retired")]
    Retired,
    #[error("channel 0 is reserved")]
    ReservedChannel,
    #[error("channel {0} is already open")]
    ChannelInUse(u32),
    #[error("channel {0} is not open")]
    UnknownChannel(u32),
    #[error("{queued} queued bytes plus {requested} more exceed the {limit}-byte send queue")]
    BackpressureExceeded { queued: usize, requested: usize, limit: usize },
    #[error("the request id space is exhausted")]
    RequestIdsExhausted,
    #[error("the control body does not serialize to a JSON object")]
    ControlBodyNotObject,
    #[error(transparent)]
    Frame(#[from] PipeFrameError),
    #[error(transparent)]
    Credit(#[from] CreditError),
}

/// Why an in-flight request was settled without a reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SettleReason {
    /// The engine process exited or the pipe closed.
    SidecarStopped,
    /// The stop drain deadline passed before the reply arrived.
    DrainDeadlineExpired,
    /// A newer engine generation replaced the one the request was sent to.
    GenerationReplaced,
}

/// How an outbound request ended.
#[derive(Clone, PartialEq, Eq)]
pub enum RequestOutcome {
    /// The reply envelope, verbatim.
    Replied { payload: Vec<u8> },
    /// The sidecar may or may not have acted on the request. The owner reconciles read-only;
    /// it never retries blindly and never treats this as success.
    Ambiguous { cause: AmbiguousCause, reason: SettleReason },
}

impl fmt::Debug for RequestOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Replied { payload } => write!(f, "Replied({} bytes)", payload.len()),
            Self::Ambiguous { cause, reason } => write!(f, "Ambiguous({cause:?}, {reason:?})"),
        }
    }
}

/// An outbound request that ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settlement {
    pub request_id: u64,
    /// Kind of the request that was sent.
    pub kind: String,
    pub outcome: RequestOutcome,
}

/// A control message from the sidecar that is not the reply of a pending host request.
#[derive(Clone, PartialEq, Eq)]
pub struct InboundControl {
    pub generation: EngineGeneration,
    pub request_id: u64,
    pub kind: String,
    /// The whole envelope, verbatim; the message family decodes its body.
    pub payload: Vec<u8>,
}

impl fmt::Debug for InboundControl {
    /// The payload may carry credentials and is never printed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "InboundControl(g{} #{} {} {} bytes)",
            self.generation.get(),
            self.request_id,
            self.kind,
            self.payload.len()
        )
    }
}

/// What the host must do after a multiplexer step.
#[derive(Clone, PartialEq, Eq)]
pub enum MuxEvent {
    /// Write this frame to the pipe.
    Write(PipeFrame),
    Control(InboundControl),
    Settled(Settlement),
    StreamOpened {
        channel_id: u32,
    },
    /// Bytes for an attached local consumer, in arrival order.
    StreamBytes {
        channel_id: u32,
        bytes: Vec<u8>,
    },
    StreamClosed {
        channel_id: u32,
        reason: StreamCloseReason,
    },
}

impl fmt::Debug for MuxEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Write(frame) => write!(f, "Write({frame:?})"),
            Self::Control(control) => write!(f, "{control:?}"),
            Self::Settled(settlement) => write!(f, "{settlement:?}"),
            Self::StreamOpened { channel_id } => write!(f, "StreamOpened(c{channel_id})"),
            Self::StreamBytes { channel_id, bytes } => write!(f, "StreamBytes(c{channel_id} {} bytes)", bytes.len()),
            Self::StreamClosed { channel_id, reason } => write!(f, "StreamClosed(c{channel_id} {reason:?})"),
        }
    }
}

/// Counters of peer input the multiplexer dropped or refused.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MuxDiagnostics {
    /// Frames of a generation other than the current live or draining one.
    pub stale_generation_frames: u64,
    /// Stream frames for a channel that is not open.
    pub unknown_channel_frames: u64,
    /// Credit or framing violations; each closed only the offending channel.
    pub protocol_violations: u64,
    /// Streams the peer tried to open while the generation was draining.
    pub refused_while_draining: u64,
    /// Control payloads whose envelope did not parse.
    pub malformed_control: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Live,
    Draining { deadline: MonotonicInstant },
    Retired,
}

#[derive(Clone, Copy, Debug)]
struct Current {
    generation: EngineGeneration,
    wire: u32,
    phase: Phase,
}

#[derive(Debug)]
struct Channel {
    /// Credit the peer granted us.
    send: CreditWindow,
    /// Credit we granted the peer.
    recv: CreditWindow,
    attached: bool,
    early: VecDeque<Vec<u8>>,
    early_bytes: usize,
    queued: VecDeque<Vec<u8>>,
    queued_bytes: usize,
}

#[derive(Debug)]
struct Pending {
    kind: String,
    reply_kind: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Envelope<'a, B: Serialize> {
    v: ControlEnvelopeVersion,
    generation: u32,
    request_id: u64,
    kind: &'a str,
    #[serde(flatten)]
    body: &'a B,
}

/// A control body without members.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct NoBody {}

/// Encodes one control frame. The body's members sit next to the envelope header.
pub fn encode_control<B: Serialize>(
    generation_wire: u32,
    request_id: u64,
    kind: &str,
    body: &B,
) -> Result<PipeFrame, MuxError> {
    let envelope = Envelope { v: ControlEnvelopeVersion, generation: generation_wire, request_id, kind, body };
    let payload = serde_json::to_vec(&envelope).map_err(|_| MuxError::ControlBodyNotObject)?;
    Ok(PipeFrame::control(payload)?)
}

/// The 32-bit wire form of an engine generation.
pub fn wire_generation(generation: EngineGeneration) -> Result<u32, MuxError> {
    u32::try_from(generation.get()).map_err(|_| MuxError::GenerationOutOfRange(generation.get()))
}

/// The multiplexer of one host side of the private pipe.
#[derive(Debug)]
pub struct PipeMultiplexer {
    limits: MultiplexerLimits,
    current: Option<Current>,
    channels: BTreeMap<(u32, u32), Channel>,
    pending: BTreeMap<u64, Pending>,
    next_request_id: u64,
    diagnostics: MuxDiagnostics,
}

impl PipeMultiplexer {
    pub fn new(limits: MultiplexerLimits) -> Result<Self, MuxError> {
        Ok(Self {
            limits: limits.validate()?,
            current: None,
            channels: BTreeMap::new(),
            pending: BTreeMap::new(),
            next_request_id: 1,
            diagnostics: MuxDiagnostics::default(),
        })
    }

    pub fn diagnostics(&self) -> MuxDiagnostics {
        self.diagnostics
    }

    /// The current generation, live, draining or retired.
    pub fn generation(&self) -> Option<EngineGeneration> {
        self.current.map(|current| current.generation)
    }

    pub fn is_live(&self) -> bool {
        matches!(self.current, Some(Current { phase: Phase::Live, .. }))
    }

    pub fn is_draining(&self) -> bool {
        matches!(self.current, Some(Current { phase: Phase::Draining { .. }, .. }))
    }

    pub fn is_retired(&self) -> bool {
        matches!(self.current, Some(Current { phase: Phase::Retired, .. }))
    }

    pub fn pending_requests(&self) -> usize {
        self.pending.len()
    }

    pub fn open_channels(&self) -> usize {
        self.channels.len()
    }

    /// True when `channel_id` is an open stream of the current generation.
    pub fn has_channel(&self, channel_id: u32) -> bool {
        self.channel(channel_id).is_some()
    }

    /// Credit the peer has granted on `channel_id` and not yet been spent.
    pub fn send_credit(&self, channel_id: u32) -> Option<u32> {
        self.channel(channel_id).map(|channel| channel.send.available())
    }

    /// Credit we granted the peer on `channel_id` that it has not yet used.
    pub fn recv_credit(&self, channel_id: u32) -> Option<u32> {
        self.channel(channel_id).map(|channel| channel.recv.available())
    }

    /// Outbound bytes queued on `channel_id` awaiting the peer's credit.
    pub fn queued_bytes(&self, channel_id: u32) -> Option<usize> {
        self.channel(channel_id).map(|channel| channel.queued_bytes)
    }

    fn channel(&self, channel_id: u32) -> Option<&Channel> {
        let wire = self.current?.wire;
        self.channels.get(&(wire, channel_id))
    }

    fn live(&mut self) -> Result<Current, MuxError> {
        match self.current {
            None => Err(MuxError::NoGeneration),
            Some(current @ Current { phase: Phase::Live, .. }) => Ok(current),
            Some(Current { phase: Phase::Draining { .. }, .. }) => Err(MuxError::Draining),
            Some(Current { phase: Phase::Retired, .. }) => Err(MuxError::Retired),
        }
    }

    fn not_retired(&self) -> Result<Current, MuxError> {
        match self.current {
            None => Err(MuxError::NoGeneration),
            Some(Current { phase: Phase::Retired, .. }) => Err(MuxError::Retired),
            Some(current) => Ok(current),
        }
    }

    /// Attaches a new engine generation. Anything still in flight on the previous one is
    /// settled as ambiguous and its streams end; nothing is written, the old pipe is gone.
    pub fn begin_generation(&mut self, generation: EngineGeneration) -> Result<Vec<MuxEvent>, MuxError> {
        let wire = wire_generation(generation)?;
        if let Some(current) = self.current
            && generation <= current.generation
        {
            return Err(MuxError::GenerationNotAdvancing {
                current: current.generation.get(),
                requested: generation.get(),
            });
        }
        let mut events = self.settle_all(SettleReason::GenerationReplaced);
        events.extend(self.drop_all_channels());
        self.current = Some(Current { generation, wire, phase: Phase::Live });
        Ok(events)
    }

    /// Starts stopping `generation`: new requests and streams are refused, every open stream is
    /// closed with `GenerationEnded`, and replies to requests already in flight are still taken
    /// until `deadline`. Calling it again keeps the earlier deadline.
    pub fn begin_stop_drain(
        &mut self,
        generation: EngineGeneration,
        deadline: MonotonicInstant,
    ) -> Result<Vec<MuxEvent>, MuxError> {
        let current = self.not_retired()?;
        if current.generation != generation {
            return Err(MuxError::WrongGeneration { current: current.generation.get(), requested: generation.get() });
        }
        let deadline = match current.phase {
            Phase::Draining { deadline: earlier } => earlier.min(deadline),
            _ => deadline,
        };
        self.current = Some(Current { phase: Phase::Draining { deadline }, ..current });
        let mut events = Vec::new();
        let addresses: Vec<(u32, u32)> = self.channels.keys().copied().collect();
        for (generation, channel_id) in addresses {
            self.channels.remove(&(generation, channel_id));
            let reason = StreamCloseReason::GenerationEnded;
            events.push(MuxEvent::Write(PipeFrame::StreamClose { generation, channel_id, reason }));
            events.push(MuxEvent::StreamClosed { channel_id, reason });
        }
        Ok(events)
    }

    /// Settles what the drain could not finish once `deadline` has passed and retires the
    /// generation. Before the deadline, or when not draining, nothing happens.
    pub fn poll_deadline(&mut self, now: MonotonicInstant) -> Vec<MuxEvent> {
        let Some(current @ Current { phase: Phase::Draining { deadline }, .. }) = self.current else {
            return Vec::new();
        };
        if now < deadline {
            return Vec::new();
        }
        self.current = Some(Current { phase: Phase::Retired, ..current });
        let mut events = self.settle_all(SettleReason::DrainDeadlineExpired);
        events.extend(self.drop_all_channels());
        events
    }

    /// The engine process exited or the pipe closed: everything in flight is settled as an
    /// ambiguous transport failure and every stream ends.
    pub fn sidecar_stopped(&mut self) -> Vec<MuxEvent> {
        let Some(current) = self.current else { return Vec::new() };
        if current.phase == Phase::Retired {
            return Vec::new();
        }
        self.current = Some(Current { phase: Phase::Retired, ..current });
        let mut events = self.settle_all(SettleReason::SidecarStopped);
        events.extend(self.drop_all_channels());
        events
    }

    fn settle_all(&mut self, reason: SettleReason) -> Vec<MuxEvent> {
        std::mem::take(&mut self.pending)
            .into_iter()
            .map(|(request_id, pending)| {
                MuxEvent::Settled(Settlement {
                    request_id,
                    kind: pending.kind,
                    outcome: RequestOutcome::Ambiguous { cause: AmbiguousCause::Transport, reason },
                })
            })
            .collect()
    }

    fn drop_all_channels(&mut self) -> Vec<MuxEvent> {
        std::mem::take(&mut self.channels)
            .into_keys()
            .map(|(_, channel_id)| MuxEvent::StreamClosed { channel_id, reason: StreamCloseReason::GenerationEnded })
            .collect()
    }

    fn mint_request_id(&mut self) -> Result<u64, MuxError> {
        let id = self.next_request_id;
        self.next_request_id = id.checked_add(1).ok_or(MuxError::RequestIdsExhausted)?;
        Ok(id)
    }

    /// Sends a request whose reply has kind `reply_kind`; it stays in flight until that reply
    /// arrives or the generation ends. Refused unless the generation is live.
    pub fn request<B: Serialize>(
        &mut self,
        kind: &str,
        reply_kind: &str,
        body: &B,
    ) -> Result<(u64, PipeFrame), MuxError> {
        let current = match self.live() {
            Err(MuxError::Draining) => {
                self.diagnostics.refused_while_draining = self.diagnostics.refused_while_draining.saturating_add(1);
                return Err(MuxError::Draining);
            }
            other => other?,
        };
        let request_id = self.mint_request_id()?;
        let frame = encode_control(current.wire, request_id, kind, body)?;
        self.pending.insert(request_id, Pending { kind: kind.to_owned(), reply_kind: reply_kind.to_owned() });
        Ok((request_id, frame))
    }

    /// Sends a message that expects no reply. Allowed while draining, so the stop command
    /// itself can still go out.
    pub fn notify<B: Serialize>(&mut self, kind: &str, body: &B) -> Result<PipeFrame, MuxError> {
        let current = self.not_retired()?;
        let request_id = self.mint_request_id()?;
        encode_control(current.wire, request_id, kind, body)
    }

    /// Answers a sidecar request received under `generation`. A reply for another generation
    /// is refused: the sidecar that asked is gone.
    pub fn reply<B: Serialize>(
        &mut self,
        generation: EngineGeneration,
        request_id: u64,
        kind: &str,
        body: &B,
    ) -> Result<PipeFrame, MuxError> {
        let current = self.not_retired()?;
        if current.generation != generation {
            return Err(MuxError::WrongGeneration { current: current.generation.get(), requested: generation.get() });
        }
        encode_control(current.wire, request_id, kind, body)
    }

    /// Opens a stream from this side, announcing our receive window. Data can be sent once the
    /// peer grants credit.
    pub fn open_stream(&mut self, channel_id: u32) -> Result<PipeFrame, MuxError> {
        if channel_id == RESERVED_CHANNEL_ID {
            return Err(MuxError::ReservedChannel);
        }
        let current = self.live()?;
        if self.channels.contains_key(&(current.wire, channel_id)) {
            return Err(MuxError::ChannelInUse(channel_id));
        }
        let window = self.limits.initial_recv_window_bytes;
        self.channels.insert((current.wire, channel_id), self.new_channel(current.wire, channel_id, 0));
        Ok(PipeFrame::StreamOpen { generation: current.wire, channel_id, window_bytes: window })
    }

    fn new_channel(&self, wire: u32, channel_id: u32, send_window: u32) -> Channel {
        Channel {
            send: CreditWindow::open(wire, channel_id, send_window),
            recv: CreditWindow::open(wire, channel_id, self.limits.initial_recv_window_bytes),
            attached: false,
            early: VecDeque::new(),
            early_bytes: 0,
            queued: VecDeque::new(),
            queued_bytes: 0,
        }
    }

    fn channel_mut(&mut self, channel_id: u32) -> Result<(u32, &mut Channel), MuxError> {
        let wire = self.not_retired()?.wire;
        self.channels
            .get_mut(&(wire, channel_id))
            .map(|channel| (wire, channel))
            .ok_or(MuxError::UnknownChannel(channel_id))
    }

    /// The local consumer of `channel_id` is ready: bytes that arrived early are handed over.
    pub fn attach(&mut self, channel_id: u32) -> Result<Vec<MuxEvent>, MuxError> {
        let (_, channel) = self.channel_mut(channel_id)?;
        channel.attached = true;
        channel.early_bytes = 0;
        Ok(std::mem::take(&mut channel.early)
            .into_iter()
            .map(|bytes| MuxEvent::StreamBytes { channel_id, bytes })
            .collect())
    }

    /// The local consumer of `channel_id` has taken `bytes`; that much credit goes back to the
    /// peer.
    pub fn consumed(&mut self, channel_id: u32, bytes: u32) -> Result<PipeFrame, MuxError> {
        let (wire, channel) = self.channel_mut(channel_id)?;
        channel.recv.grant(wire, channel_id, bytes)?;
        Ok(PipeFrame::StreamCredit { generation: wire, channel_id, granted_bytes: bytes })
    }

    /// Sends `bytes` on `channel_id`: as much as the peer's credit allows goes out now, the rest
    /// waits in the channel's bounded queue. When the queue cannot take the rest, nothing is
    /// sent or queued and `BackpressureExceeded` is returned.
    pub fn send_data(&mut self, channel_id: u32, bytes: &[u8]) -> Result<Vec<PipeFrame>, MuxError> {
        let current = self.live()?;
        let limit = self.limits.max_send_queue_bytes;
        let channel = self.channels.get_mut(&(current.wire, channel_id)).ok_or(MuxError::UnknownChannel(channel_id))?;
        let available = usize::try_from(channel.send.available()).unwrap_or(usize::MAX);
        let immediate = if channel.queued.is_empty() { available.min(bytes.len()) } else { 0 };
        let (now, later) = bytes.split_at(immediate);
        if !later.is_empty() && channel.queued_bytes.saturating_add(later.len()) > limit {
            return Err(MuxError::BackpressureExceeded { queued: channel.queued_bytes, requested: later.len(), limit });
        }
        let mut frames = Vec::new();
        for chunk in now.chunks(MAX_STREAM_CHUNK_BYTES) {
            channel.send.consume(current.wire, channel_id, chunk.len())?;
            frames.push(PipeFrame::StreamData { generation: current.wire, channel_id, bytes: chunk.to_vec() });
        }
        if !later.is_empty() {
            channel.queued_bytes = channel.queued_bytes.saturating_add(later.len());
            channel.queued.push_back(later.to_vec());
        }
        Ok(frames)
    }

    /// Ends `channel_id` from this side. Queued outbound bytes are discarded.
    pub fn close_stream(&mut self, channel_id: u32, reason: StreamCloseReason) -> Result<PipeFrame, MuxError> {
        let wire = self.not_retired()?.wire;
        self.channels.remove(&(wire, channel_id)).ok_or(MuxError::UnknownChannel(channel_id))?;
        Ok(PipeFrame::StreamClose { generation: wire, channel_id, reason })
    }

    /// Applies one frame read from the pipe. Peer input never makes this fail; violations
    /// are counted and close only the channel they concern.
    pub fn accept(&mut self, frame: PipeFrame) -> Vec<MuxEvent> {
        let mut events = Vec::new();
        match frame {
            PipeFrame::ControlJson { payload } => self.accept_control(payload, &mut events),
            PipeFrame::StreamOpen { generation, channel_id, window_bytes } => {
                self.accept_open(generation, channel_id, window_bytes, &mut events)
            }
            PipeFrame::StreamData { generation, channel_id, bytes } => {
                self.accept_data(generation, channel_id, bytes, &mut events)
            }
            PipeFrame::StreamCredit { generation, channel_id, granted_bytes } => {
                self.accept_credit(generation, channel_id, granted_bytes, &mut events)
            }
            PipeFrame::StreamClose { generation, channel_id, reason } => {
                if self.fenced(generation) {
                    if self.channels.remove(&(generation, channel_id)).is_some() {
                        events.push(MuxEvent::StreamClosed { channel_id, reason });
                    } else {
                        self.diagnostics.unknown_channel_frames =
                            self.diagnostics.unknown_channel_frames.saturating_add(1);
                    }
                }
            }
        }
        events
    }

    /// True when a frame of `wire` belongs to the current live or draining generation.
    fn fenced(&mut self, wire: u32) -> bool {
        let admitted = matches!(self.current, Some(current) if current.wire == wire && current.phase != Phase::Retired);
        if !admitted {
            self.diagnostics.stale_generation_frames = self.diagnostics.stale_generation_frames.saturating_add(1);
        }
        admitted
    }

    fn violation(&mut self, wire: u32, channel_id: u32, events: &mut Vec<MuxEvent>) {
        self.diagnostics.protocol_violations = self.diagnostics.protocol_violations.saturating_add(1);
        self.channels.remove(&(wire, channel_id));
        let reason = StreamCloseReason::ProtocolError;
        events.push(MuxEvent::Write(PipeFrame::StreamClose { generation: wire, channel_id, reason }));
        events.push(MuxEvent::StreamClosed { channel_id, reason });
    }

    fn accept_control(&mut self, payload: Vec<u8>, events: &mut Vec<MuxEvent>) {
        let Ok(header) = ControlEnvelopeHeader::parse(&payload) else {
            self.diagnostics.malformed_control = self.diagnostics.malformed_control.saturating_add(1);
            return;
        };
        if !self.fenced(header.generation) {
            return;
        }
        let Some(current) = self.current else { return };
        let replies_to_pending =
            self.pending.get(&header.request_id).is_some_and(|pending| pending.reply_kind == header.kind);
        if replies_to_pending && let Some(pending) = self.pending.remove(&header.request_id) {
            events.push(MuxEvent::Settled(Settlement {
                request_id: header.request_id,
                kind: pending.kind,
                outcome: RequestOutcome::Replied { payload },
            }));
            return;
        }
        events.push(MuxEvent::Control(InboundControl {
            generation: current.generation,
            request_id: header.request_id,
            kind: header.kind,
            payload,
        }));
    }

    fn accept_open(&mut self, wire: u32, channel_id: u32, window_bytes: u32, events: &mut Vec<MuxEvent>) {
        if !self.fenced(wire) {
            return;
        }
        if channel_id == RESERVED_CHANNEL_ID {
            self.diagnostics.protocol_violations = self.diagnostics.protocol_violations.saturating_add(1);
            return;
        }
        if self.is_draining() {
            self.diagnostics.refused_while_draining = self.diagnostics.refused_while_draining.saturating_add(1);
            let reason = StreamCloseReason::GenerationEnded;
            events.push(MuxEvent::Write(PipeFrame::StreamClose { generation: wire, channel_id, reason }));
            return;
        }
        if self.channels.contains_key(&(wire, channel_id)) {
            self.violation(wire, channel_id, events);
            return;
        }
        let channel = self.new_channel(wire, channel_id, window_bytes);
        let granted_bytes = channel.recv.available();
        self.channels.insert((wire, channel_id), channel);
        events.push(MuxEvent::Write(PipeFrame::StreamCredit { generation: wire, channel_id, granted_bytes }));
        events.push(MuxEvent::StreamOpened { channel_id });
    }

    fn accept_data(&mut self, wire: u32, channel_id: u32, bytes: Vec<u8>, events: &mut Vec<MuxEvent>) {
        if !self.fenced(wire) {
            return;
        }
        let max_early = self.limits.max_early_bytes;
        let Some(channel) = self.channels.get_mut(&(wire, channel_id)) else {
            self.diagnostics.unknown_channel_frames = self.diagnostics.unknown_channel_frames.saturating_add(1);
            return;
        };
        if channel.recv.consume(wire, channel_id, bytes.len()).is_err() {
            self.violation(wire, channel_id, events);
            return;
        }
        if channel.attached {
            events.push(MuxEvent::StreamBytes { channel_id, bytes });
            return;
        }
        let early_bytes = channel.early_bytes.saturating_add(bytes.len());
        if early_bytes > max_early {
            self.violation(wire, channel_id, events);
            return;
        }
        channel.early_bytes = early_bytes;
        channel.early.push_back(bytes);
    }

    fn accept_credit(&mut self, wire: u32, channel_id: u32, granted: u32, events: &mut Vec<MuxEvent>) {
        if !self.fenced(wire) {
            return;
        }
        let Some(channel) = self.channels.get_mut(&(wire, channel_id)) else {
            self.diagnostics.unknown_channel_frames = self.diagnostics.unknown_channel_frames.saturating_add(1);
            return;
        };
        if channel.send.grant(wire, channel_id, granted).is_err() {
            self.violation(wire, channel_id, events);
            return;
        }
        // Queued bytes only flush while the generation is live; a draining channel is closed.
        while let Some(front) = channel.queued.front_mut() {
            let available = usize::try_from(channel.send.available()).unwrap_or(usize::MAX);
            let take = available.min(front.len()).min(MAX_STREAM_CHUNK_BYTES);
            if take == 0 {
                break;
            }
            let rest = front.split_off(take);
            let chunk = std::mem::replace(front, rest);
            if channel.send.consume(wire, channel_id, chunk.len()).is_err() {
                break;
            }
            channel.queued_bytes = channel.queued_bytes.saturating_sub(chunk.len());
            if front.is_empty() {
                channel.queued.pop_front();
            }
            events.push(MuxEvent::Write(PipeFrame::StreamData { generation: wire, channel_id, bytes: chunk }));
        }
    }
}

/// Members whose value is a secret wherever they appear (`key=value`, `key: value`, JSON).
const SECRET_KEYS: [&str; 13] = [
    "authorization",
    "proxy-authorization",
    "api_key",
    "apikey",
    "api-key",
    "x-api-key",
    "access_token",
    "refresh_token",
    "id_token",
    "client_secret",
    "password",
    "passwd",
    "secret",
];

/// Replacement for a redacted value.
pub const REDACTED: &str = "[REDACTED]";

/// Shortest tail after `sk-` treated as a key.
const MIN_SK_TAIL: usize = 6;

const fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

/// Index after a value starting at `start`: a quoted value runs to its closing quote, an
/// unquoted one to the next separator. `authorization` values keep their scheme word.
fn value_end(bytes: &[u8], start: usize, multi_word: bool) -> usize {
    let Some(&first) = bytes.get(start) else { return start };
    if first == b'"' || first == b'\'' {
        let mut index = start + 1;
        while let Some(&byte) = bytes.get(index) {
            if byte == b'\\' {
                index += 2;
                continue;
            }
            if byte == first {
                return index + 1;
            }
            index += 1;
        }
        return bytes.len();
    }
    let stop = |byte: u8| matches!(byte, b'&' | b',' | b';' | b'}' | b')' | b']' | b'"' | b'\'');
    let mut index = start;
    while let Some(&byte) = bytes.get(index) {
        if stop(byte) || (!multi_word && byte.is_ascii_whitespace()) {
            break;
        }
        index += 1;
    }
    index
}

/// `key<sep>value` redaction; returns the redacted text.
fn scrub_key_values(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut index = 0;
    while index < bytes.len() {
        let starts_word = is_word_byte(bytes[index]) && (index == 0 || !is_word_byte(bytes[index - 1]));
        if !starts_word {
            index += 1;
            continue;
        }
        let mut end = index;
        while end < bytes.len() && is_word_byte(bytes[end]) {
            end += 1;
        }
        let word = &input[index..end];
        let secret = SECRET_KEYS.iter().any(|key| key.eq_ignore_ascii_case(word));
        if !secret {
            index = end;
            continue;
        }
        let mut cursor = end;
        if matches!(bytes.get(cursor), Some(b'"' | b'\'')) {
            cursor += 1;
        }
        while matches!(bytes.get(cursor), Some(byte) if *byte == b' ' || *byte == b'\t') {
            cursor += 1;
        }
        if !matches!(bytes.get(cursor), Some(b'=' | b':')) {
            index = end;
            continue;
        }
        cursor += 1;
        while matches!(bytes.get(cursor), Some(byte) if *byte == b' ' || *byte == b'\t') {
            cursor += 1;
        }
        if input[cursor..].starts_with(REDACTED) {
            index = cursor + REDACTED.len();
            continue;
        }
        let multi_word = word.to_ascii_lowercase().ends_with("authorization");
        let stop = value_end(bytes, cursor, multi_word);
        if stop == cursor {
            index = end;
            continue;
        }
        let quote = bytes.get(cursor).copied().filter(|byte| *byte == b'"' || *byte == b'\'');
        out.push_str(&input[copied..cursor]);
        match quote {
            Some(quote) => {
                out.push(char::from(quote));
                out.push_str(REDACTED);
                out.push(char::from(quote));
            }
            None => out.push_str(REDACTED),
        }
        copied = stop;
        index = stop;
    }
    out.push_str(&input[copied..]);
    out
}

/// `Bearer <token>` anywhere: the token is redacted, the scheme kept.
fn scrub_bearer(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut index = 0;
    while index + 6 <= bytes.len() {
        let boundary = index == 0 || !is_word_byte(bytes[index - 1]);
        let is_bearer = boundary && bytes[index..index + 6].eq_ignore_ascii_case(b"bearer");
        if !is_bearer {
            index += 1;
            continue;
        }
        let mut cursor = index + 6;
        let gap_start = cursor;
        while matches!(bytes.get(cursor), Some(byte) if *byte == b' ' || *byte == b'\t') {
            cursor += 1;
        }
        if cursor == gap_start {
            index += 6;
            continue;
        }
        if input[cursor..].starts_with(REDACTED) {
            index = cursor + REDACTED.len();
            continue;
        }
        let mut stop = cursor;
        while let Some(&byte) = bytes.get(stop) {
            if byte.is_ascii_whitespace() || matches!(byte, b'"' | b'\'' | b',' | b';' | b'}' | b')' | b']') {
                break;
            }
            stop += 1;
        }
        if stop == cursor {
            index = cursor;
            continue;
        }
        out.push_str(&input[copied..cursor]);
        out.push_str(REDACTED);
        copied = stop;
        index = stop;
    }
    out.push_str(&input[copied..]);
    out
}

/// `sk-…` provider keys anywhere.
fn scrub_sk_keys(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut index = 0;
    while index + 3 <= bytes.len() {
        let boundary = index == 0 || !is_word_byte(bytes[index - 1]);
        if !(boundary && &bytes[index..index + 3] == b"sk-") {
            index += 1;
            continue;
        }
        let mut stop = index + 3;
        while stop < bytes.len() && is_word_byte(bytes[stop]) {
            stop += 1;
        }
        if stop - (index + 3) < MIN_SK_TAIL {
            index = stop;
            continue;
        }
        out.push_str(&input[copied..index]);
        out.push_str("sk-");
        out.push_str(REDACTED);
        copied = stop;
        index = stop;
    }
    out.push_str(&input[copied..]);
    out
}

/// Redacts credentials from one engine diagnostic line before it is kept or shown (`#881`):
/// `Authorization` headers, `Bearer` tokens, `sk-…` keys and the values of secret-named members
/// in `key=value`, `key: value` and JSON form. Idempotent; never truncates the rest of the line.
pub fn scrub_diagnostic_line(input: &str) -> String {
    scrub_sk_keys(&scrub_bearer(&scrub_key_values(input)))
}

/// Bounded buffer of recent engine diagnostic lines. Every line is scrubbed on the way in, so
/// a credential never reaches the buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticRing {
    capacity: usize,
    lines: VecDeque<String>,
}

impl DiagnosticRing {
    pub fn new(capacity: usize) -> Self {
        Self { capacity, lines: VecDeque::with_capacity(capacity) }
    }

    pub fn push(&mut self, line: &str) {
        if self.capacity == 0 {
            return;
        }
        if self.lines.len() == self.capacity {
            self.lines.pop_front();
        }
        self.lines.push_back(scrub_diagnostic_line(line));
    }

    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().map(String::as_str)
    }
}

#[cfg(test)]
mod tests;
