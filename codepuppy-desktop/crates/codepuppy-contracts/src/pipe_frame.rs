//! Private engine pipe framing (design §4.3 D4, §4.8 R2): one versioned physical frame format
//! for the control plane and the multiplexed container streams, with credit-window backpressure.
//!
//! Every frame is a 1-byte kind tag followed by a big-endian `u32` payload length and the
//! payload. Control frames carry one UTF-8 JSON message whose envelope header is
//! `{ "v": 1, "generation", "requestId", "kind" }`. Stream frames are addressed by
//! `(generation, channel_id)`; channel `0` is reserved. Unknown kinds, oversized or truncated
//! frames and malformed payloads are typed errors, never ignored. Pure data: no I/O.

use serde::{Deserialize, Serialize};

/// Bytes of the frame header: kind tag plus payload length.
pub const PIPE_FRAME_HEADER_BYTES: usize = 5;

/// Largest payload one frame may carry. A header announcing more is refused before any of
/// the payload is buffered, so a hostile or broken peer cannot make the reader allocate it.
pub const MAX_PIPE_FRAME_BYTES: u32 = 8 * 1024 * 1024;

/// Version of the control envelope.
pub const CONTROL_ENVELOPE_VERSION: u8 = 1;

/// The channel id no stream may use.
pub const RESERVED_CHANNEL_ID: u32 = 0;

const KIND_CONTROL_JSON: u8 = 0x01;
const KIND_STREAM_OPEN: u8 = 0x02;
const KIND_STREAM_DATA: u8 = 0x03;
const KIND_STREAM_CREDIT: u8 = 0x04;
const KIND_STREAM_CLOSE: u8 = 0x05;

/// Why a stream ended. The wire value is one byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StreamCloseReason {
    /// The writer finished normally.
    Eof,
    /// The reader or writer cancelled the stream.
    Cancelled,
    /// The container was released (`container-release`).
    Released,
    /// The peer broke the stream protocol (credit or framing).
    ProtocolError,
    /// The engine generation that owned the stream ended.
    GenerationEnded,
}

impl StreamCloseReason {
    pub const ALL: [StreamCloseReason; 5] = [
        StreamCloseReason::Eof,
        StreamCloseReason::Cancelled,
        StreamCloseReason::Released,
        StreamCloseReason::ProtocolError,
        StreamCloseReason::GenerationEnded,
    ];

    pub const fn wire(self) -> u8 {
        match self {
            Self::Eof => 0,
            Self::Cancelled => 1,
            Self::Released => 2,
            Self::ProtocolError => 3,
            Self::GenerationEnded => 4,
        }
    }

    pub const fn from_wire(value: u8) -> Option<StreamCloseReason> {
        match value {
            0 => Some(Self::Eof),
            1 => Some(Self::Cancelled),
            2 => Some(Self::Released),
            3 => Some(Self::ProtocolError),
            4 => Some(Self::GenerationEnded),
            _ => None,
        }
    }
}

/// One physical frame of the private pipe.
#[derive(Clone, PartialEq, Eq)]
pub enum PipeFrame {
    /// One UTF-8 JSON control message (the three sidecar message families).
    ControlJson {
        payload: Vec<u8>,
    },
    StreamOpen {
        generation: u32,
        channel_id: u32,
        window_bytes: u32,
    },
    StreamData {
        generation: u32,
        channel_id: u32,
        bytes: Vec<u8>,
    },
    StreamCredit {
        generation: u32,
        channel_id: u32,
        granted_bytes: u32,
    },
    StreamClose {
        generation: u32,
        channel_id: u32,
        reason: StreamCloseReason,
    },
}

impl std::fmt::Debug for PipeFrame {
    /// Payload bytes are never printed: control messages may carry credentials.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ControlJson { payload } => write!(f, "ControlJson({} bytes)", payload.len()),
            Self::StreamOpen { generation, channel_id, window_bytes } => {
                write!(f, "StreamOpen(g{generation} c{channel_id} window {window_bytes})")
            }
            Self::StreamData { generation, channel_id, bytes } => {
                write!(f, "StreamData(g{generation} c{channel_id} {} bytes)", bytes.len())
            }
            Self::StreamCredit { generation, channel_id, granted_bytes } => {
                write!(f, "StreamCredit(g{generation} c{channel_id} +{granted_bytes})")
            }
            Self::StreamClose { generation, channel_id, reason } => {
                write!(f, "StreamClose(g{generation} c{channel_id} {reason:?})")
            }
        }
    }
}

/// Why bytes are not a valid frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PipeFrameError {
    #[error("the buffer ends before the frame does ({needed} more bytes needed)")]
    Truncated { needed: usize },
    #[error("the frame announces {announced} payload bytes, more than the {max} allowed")]
    Oversized { announced: u64, max: u32 },
    #[error("unknown frame kind {0:#04x}")]
    UnknownKind(u8),
    #[error("frame kind {kind:#04x} has a malformed payload of {len} bytes")]
    MalformedPayload { kind: u8, len: usize },
    #[error("unknown stream close reason {0}")]
    UnknownCloseReason(u8),
    #[error("stream frames may not use the reserved channel 0")]
    ReservedChannel,
    #[error("the control payload is not UTF-8")]
    InvalidUtf8,
    #[error("the control payload is not a valid version-1 envelope")]
    InvalidControlEnvelope,
    #[error("{0} bytes follow the frame")]
    TrailingBytes(usize),
}

fn be_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    let array: [u8; 4] = slice.try_into().ok()?;
    Some(u32::from_be_bytes(array))
}

fn stream_address(kind: u8, payload: &[u8]) -> Result<(u32, u32), PipeFrameError> {
    let malformed = PipeFrameError::MalformedPayload { kind, len: payload.len() };
    let generation = be_u32(payload, 0).ok_or(malformed)?;
    let channel_id = be_u32(payload, 4).ok_or(malformed)?;
    if channel_id == RESERVED_CHANNEL_ID {
        return Err(PipeFrameError::ReservedChannel);
    }
    Ok((generation, channel_id))
}

fn fixed_len(kind: u8, payload: &[u8], expected: usize) -> Result<(), PipeFrameError> {
    if payload.len() == expected { Ok(()) } else { Err(PipeFrameError::MalformedPayload { kind, len: payload.len() }) }
}

impl PipeFrame {
    /// A control frame for `payload`, which must already be a valid control envelope.
    pub fn control(payload: Vec<u8>) -> Result<PipeFrame, PipeFrameError> {
        ControlEnvelopeHeader::parse(&payload)?;
        Ok(PipeFrame::ControlJson { payload })
    }

    const fn kind(&self) -> u8 {
        match self {
            Self::ControlJson { .. } => KIND_CONTROL_JSON,
            Self::StreamOpen { .. } => KIND_STREAM_OPEN,
            Self::StreamData { .. } => KIND_STREAM_DATA,
            Self::StreamCredit { .. } => KIND_STREAM_CREDIT,
            Self::StreamClose { .. } => KIND_STREAM_CLOSE,
        }
    }

    /// The `(generation, channel_id)` of a stream frame.
    pub const fn stream_address(&self) -> Option<(u32, u32)> {
        match self {
            Self::ControlJson { .. } => None,
            Self::StreamOpen { generation, channel_id, .. }
            | Self::StreamData { generation, channel_id, .. }
            | Self::StreamCredit { generation, channel_id, .. }
            | Self::StreamClose { generation, channel_id, .. } => Some((*generation, *channel_id)),
        }
    }

    /// Payload length of this frame, computed without building the payload.
    fn payload_len(&self) -> Option<usize> {
        match self {
            Self::ControlJson { payload } => Some(payload.len()),
            Self::StreamOpen { .. } | Self::StreamCredit { .. } => Some(12),
            Self::StreamData { bytes, .. } => bytes.len().checked_add(8),
            Self::StreamClose { .. } => Some(9),
        }
    }

    /// The wire bytes of this frame. The length is checked against [`MAX_PIPE_FRAME_BYTES`]
    /// before any buffer is allocated or any payload byte is copied.
    pub fn encode(&self) -> Result<Vec<u8>, PipeFrameError> {
        if let Some((_, channel_id)) = self.stream_address()
            && channel_id == RESERVED_CHANNEL_ID
        {
            return Err(PipeFrameError::ReservedChannel);
        }
        let len = self.payload_len().unwrap_or(usize::MAX);
        let announced =
            u32::try_from(len).ok().filter(|len| *len <= MAX_PIPE_FRAME_BYTES).ok_or(PipeFrameError::Oversized {
                announced: u64::try_from(len).unwrap_or(u64::MAX),
                max: MAX_PIPE_FRAME_BYTES,
            })?;
        if let Self::ControlJson { payload } = self {
            ControlEnvelopeHeader::parse(payload)?;
        }
        let mut bytes = Vec::with_capacity(len.saturating_add(PIPE_FRAME_HEADER_BYTES));
        bytes.push(self.kind());
        bytes.extend_from_slice(&announced.to_be_bytes());
        match self {
            Self::ControlJson { payload } => bytes.extend_from_slice(payload),
            Self::StreamOpen { generation, channel_id, window_bytes: value }
            | Self::StreamCredit { generation, channel_id, granted_bytes: value } => {
                bytes.extend_from_slice(&generation.to_be_bytes());
                bytes.extend_from_slice(&channel_id.to_be_bytes());
                bytes.extend_from_slice(&value.to_be_bytes());
            }
            Self::StreamData { generation, channel_id, bytes: data } => {
                bytes.extend_from_slice(&generation.to_be_bytes());
                bytes.extend_from_slice(&channel_id.to_be_bytes());
                bytes.extend_from_slice(data);
            }
            Self::StreamClose { generation, channel_id, reason } => {
                bytes.extend_from_slice(&generation.to_be_bytes());
                bytes.extend_from_slice(&channel_id.to_be_bytes());
                bytes.push(reason.wire());
            }
        }
        Ok(bytes)
    }

    /// Decodes the frame at the front of `buffer`. `Ok(None)` means the buffer holds only a
    /// prefix of a well-formed frame (read more); `Ok(Some((frame, consumed)))` returns the
    /// frame and how many bytes it used. An oversized length or unknown kind is refused from
    /// the header alone.
    pub fn decode_prefix(buffer: &[u8]) -> Result<Option<(PipeFrame, usize)>, PipeFrameError> {
        let Some(&kind) = buffer.first() else { return Ok(None) };
        if !matches!(kind, KIND_CONTROL_JSON..=KIND_STREAM_CLOSE) {
            return Err(PipeFrameError::UnknownKind(kind));
        }
        let Some(announced) = be_u32(buffer, 1) else { return Ok(None) };
        if announced > MAX_PIPE_FRAME_BYTES {
            return Err(PipeFrameError::Oversized { announced: u64::from(announced), max: MAX_PIPE_FRAME_BYTES });
        }
        let Ok(len) = usize::try_from(announced) else {
            return Err(PipeFrameError::Oversized { announced: u64::from(announced), max: MAX_PIPE_FRAME_BYTES });
        };
        let Some(end) = PIPE_FRAME_HEADER_BYTES.checked_add(len) else {
            return Err(PipeFrameError::Oversized { announced: u64::from(announced), max: MAX_PIPE_FRAME_BYTES });
        };
        let Some(payload) = buffer.get(PIPE_FRAME_HEADER_BYTES..end) else { return Ok(None) };
        Ok(Some((Self::decode_payload(kind, payload)?, end)))
    }

    /// Decodes `bytes`, which must hold exactly one frame.
    pub fn decode_exact(bytes: &[u8]) -> Result<PipeFrame, PipeFrameError> {
        match Self::decode_prefix(bytes)? {
            Some((frame, consumed)) if consumed == bytes.len() => Ok(frame),
            Some((_, consumed)) => Err(PipeFrameError::TrailingBytes(bytes.len().saturating_sub(consumed))),
            None => {
                let announced = be_u32(bytes, 1).and_then(|len| usize::try_from(len).ok()).unwrap_or(0);
                let needed = PIPE_FRAME_HEADER_BYTES.saturating_add(announced).saturating_sub(bytes.len());
                Err(PipeFrameError::Truncated { needed: needed.max(1) })
            }
        }
    }

    fn decode_payload(kind: u8, payload: &[u8]) -> Result<PipeFrame, PipeFrameError> {
        match kind {
            KIND_CONTROL_JSON => {
                ControlEnvelopeHeader::parse(payload)?;
                Ok(PipeFrame::ControlJson { payload: payload.to_vec() })
            }
            KIND_STREAM_OPEN => {
                fixed_len(kind, payload, 12)?;
                let (generation, channel_id) = stream_address(kind, payload)?;
                let window_bytes = be_u32(payload, 8).ok_or(PipeFrameError::MalformedPayload { kind, len: 12 })?;
                Ok(PipeFrame::StreamOpen { generation, channel_id, window_bytes })
            }
            KIND_STREAM_DATA => {
                let (generation, channel_id) = stream_address(kind, payload)?;
                let bytes = payload.get(8..).unwrap_or_default().to_vec();
                Ok(PipeFrame::StreamData { generation, channel_id, bytes })
            }
            KIND_STREAM_CREDIT => {
                fixed_len(kind, payload, 12)?;
                let (generation, channel_id) = stream_address(kind, payload)?;
                let granted_bytes = be_u32(payload, 8).ok_or(PipeFrameError::MalformedPayload { kind, len: 12 })?;
                Ok(PipeFrame::StreamCredit { generation, channel_id, granted_bytes })
            }
            KIND_STREAM_CLOSE => {
                fixed_len(kind, payload, 9)?;
                let (generation, channel_id) = stream_address(kind, payload)?;
                let wire = payload.get(8).copied().unwrap_or_default();
                let reason = StreamCloseReason::from_wire(wire).ok_or(PipeFrameError::UnknownCloseReason(wire))?;
                Ok(PipeFrame::StreamClose { generation, channel_id, reason })
            }
            other => Err(PipeFrameError::UnknownKind(other)),
        }
    }
}

/// Envelope version marker; only `1` is accepted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct ControlEnvelopeVersion;

/// The envelope carried a version other than `1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("unsupported control envelope version {0}")]
pub struct UnsupportedEnvelopeVersion(pub u8);

impl TryFrom<u8> for ControlEnvelopeVersion {
    type Error = UnsupportedEnvelopeVersion;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value == CONTROL_ENVELOPE_VERSION { Ok(Self) } else { Err(UnsupportedEnvelopeVersion(value)) }
    }
}

impl From<ControlEnvelopeVersion> for u8 {
    fn from(_: ControlEnvelopeVersion) -> Self {
        CONTROL_ENVELOPE_VERSION
    }
}

/// Typed header of a control message. Other members of the message (its body) are left for
/// the message family's own decoder; the header alone routes and fences it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlEnvelopeHeader {
    pub v: ControlEnvelopeVersion,
    pub generation: u32,
    pub request_id: u64,
    pub kind: String,
}

impl ControlEnvelopeHeader {
    /// Parses and validates the header of a control payload: at most [`MAX_PIPE_FRAME_BYTES`],
    /// a JSON object (never an array), UTF-8, version 1,
    /// non-empty printable `kind`.
    pub fn parse(payload: &[u8]) -> Result<ControlEnvelopeHeader, PipeFrameError> {
        let len = u32::try_from(payload.len()).ok().filter(|len| *len <= MAX_PIPE_FRAME_BYTES).ok_or(
            PipeFrameError::Oversized {
                announced: u64::try_from(payload.len()).unwrap_or(u64::MAX),
                max: MAX_PIPE_FRAME_BYTES,
            },
        )?;
        let text = std::str::from_utf8(payload).map_err(|_| PipeFrameError::InvalidUtf8)?;
        // A JSON array would deserialize positionally into the header; only an object is an envelope.
        let significant = |byte: &&u8| !byte.is_ascii_whitespace();
        let object =
            payload.iter().find(significant) == Some(&b'{') && payload.iter().rev().find(significant) == Some(&b'}');
        if !object {
            return Err(PipeFrameError::MalformedPayload { kind: KIND_CONTROL_JSON, len: len as usize });
        }
        let header: ControlEnvelopeHeader =
            serde_json::from_str(text).map_err(|_| PipeFrameError::InvalidControlEnvelope)?;
        let printable =
            !header.kind.is_empty() && header.kind.len() <= 128 && header.kind.chars().all(|c| c.is_ascii_graphic());
        if !printable {
            return Err(PipeFrameError::InvalidControlEnvelope);
        }
        Ok(header)
    }

    /// A header-only control payload (a message without body members).
    pub fn to_payload(&self) -> Result<Vec<u8>, PipeFrameError> {
        serde_json::to_vec(self).map_err(|_| PipeFrameError::InvalidControlEnvelope)
    }
}

/// Why a stream frame violates the credit window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CreditError {
    #[error("the frame belongs to generation {frame}, not the current generation {current}")]
    StaleGeneration { frame: u32, current: u32 },
    #[error("the frame addresses channel {frame}, not channel {channel}")]
    WrongChannel { frame: u32, channel: u32 },
    #[error("{requested} bytes exceed the {available} bytes of credit")]
    InsufficientCredit { available: u32, requested: u64 },
    #[error("granting {granted} bytes on top of {available} overflows the window")]
    CreditOverflow { available: u32, granted: u32 },
    #[error("the stream is closed")]
    Closed,
    #[error("the frame is not a data, credit or close frame of a stream")]
    NotAStreamFrame,
}

/// Credit-window backpressure of one stream `(generation, channel_id)`. Data may only be
/// sent or accepted up to the credit granted so far; credit is replenished by `StreamCredit`
/// frames. Frames of another generation are stale and change nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreditWindow {
    generation: u32,
    channel_id: u32,
    available: u32,
    closed: bool,
}

impl CreditWindow {
    /// The window a `StreamOpen` frame establishes.
    pub const fn open(generation: u32, channel_id: u32, window_bytes: u32) -> CreditWindow {
        CreditWindow { generation, channel_id, available: window_bytes, closed: false }
    }

    pub const fn generation(&self) -> u32 {
        self.generation
    }

    pub const fn channel_id(&self) -> u32 {
        self.channel_id
    }

    pub const fn available(&self) -> u32 {
        self.available
    }

    pub const fn is_closed(&self) -> bool {
        self.closed
    }

    fn admit(&self, generation: u32, channel_id: u32) -> Result<(), CreditError> {
        if generation != self.generation {
            return Err(CreditError::StaleGeneration { frame: generation, current: self.generation });
        }
        if channel_id != self.channel_id {
            return Err(CreditError::WrongChannel { frame: channel_id, channel: self.channel_id });
        }
        if self.closed {
            return Err(CreditError::Closed);
        }
        Ok(())
    }

    /// Spends credit for `len` data bytes; refused (and nothing spent) beyond the credit.
    pub fn consume(&mut self, generation: u32, channel_id: u32, len: usize) -> Result<(), CreditError> {
        self.admit(generation, channel_id)?;
        let requested = u64::try_from(len).unwrap_or(u64::MAX);
        let fits = u32::try_from(len).ok().filter(|len| *len <= self.available);
        match fits {
            Some(len) => {
                self.available -= len;
                Ok(())
            }
            None => Err(CreditError::InsufficientCredit { available: self.available, requested }),
        }
    }

    /// Adds `granted` bytes of credit; refused (and nothing added) when it would overflow.
    pub fn grant(&mut self, generation: u32, channel_id: u32, granted: u32) -> Result<(), CreditError> {
        self.admit(generation, channel_id)?;
        self.available = self
            .available
            .checked_add(granted)
            .ok_or(CreditError::CreditOverflow { available: self.available, granted })?;
        Ok(())
    }

    /// Ends the stream; later frames of it are refused.
    pub fn close(&mut self, generation: u32, channel_id: u32) -> Result<(), CreditError> {
        self.admit(generation, channel_id)?;
        self.closed = true;
        self.available = 0;
        Ok(())
    }

    /// Applies a received stream frame to this window.
    pub fn apply(&mut self, frame: &PipeFrame) -> Result<(), CreditError> {
        match frame {
            PipeFrame::StreamData { generation, channel_id, bytes } => {
                self.consume(*generation, *channel_id, bytes.len())
            }
            PipeFrame::StreamCredit { generation, channel_id, granted_bytes } => {
                self.grant(*generation, *channel_id, *granted_bytes)
            }
            PipeFrame::StreamClose { generation, channel_id, .. } => self.close(*generation, *channel_id),
            PipeFrame::ControlJson { .. } | PipeFrame::StreamOpen { .. } => Err(CreditError::NotAStreamFrame),
        }
    }

    /// The engine moved to `current`: a window of an older generation is closed and its
    /// credit released.
    pub fn retire_unless(&mut self, current: u32) -> bool {
        if self.generation != current {
            self.closed = true;
            self.available = 0;
        }
        self.closed
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
