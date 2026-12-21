//! Local model stream protocol (design §4.4, T07): route selection and the part-sequence state
//! machine of one model call. Pure data: no I/O.
//!
//! Three routes exist: the platform gateway, a BYOK provider reached directly, and a custom
//! endpoint the user configured. A call runs on exactly the route its model belongs to. A
//! missing credential fails that call; it never falls back to another route, least of all to
//! the paid gateway (BR-03, AC-03). Parts arrive as non-empty batches numbered from 0 without
//! gaps; a gap, a part for another call or a part after the end ends the call. Aborting (or a
//! changed epoch fence) emits one cancellation and drops every later part without inventing a
//! finish.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{RequestId, ServerEndpoint};
use codepuppy_contracts::models::{ModelKey, ModelSource, ProviderId};
use codepuppy_contracts::primitives::{EpochFence, Redacted};
use serde::{Deserialize, Serialize};

use crate::multiplexer::scrub_diagnostic_line;

/// Where a model call goes.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ModelRoute {
    /// CodePuppy's platform gateway; metering and settlement are the platform's.
    PlatformGateway {
        #[serde(rename = "providerId")]
        provider_id: ProviderId,
    },
    /// The user's own provider key, straight to the provider.
    ByokDirect {
        #[serde(rename = "providerId")]
        provider_id: ProviderId,
    },
    /// Only the address the user configured.
    CustomEndpoint {
        #[serde(rename = "providerId")]
        provider_id: ProviderId,
    },
}

/// Route family, for errors and diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouteKind {
    Platform,
    Byok,
    Custom,
}

impl ModelRoute {
    pub fn kind(&self) -> RouteKind {
        match self {
            Self::PlatformGateway { .. } => RouteKind::Platform,
            Self::ByokDirect { .. } => RouteKind::Byok,
            Self::CustomEndpoint { .. } => RouteKind::Custom,
        }
    }

    pub fn provider_id(&self) -> &ProviderId {
        match self {
            Self::PlatformGateway { provider_id }
            | Self::ByokDirect { provider_id }
            | Self::CustomEndpoint { provider_id } => provider_id,
        }
    }

    const fn serves(&self, source: ModelSource) -> bool {
        matches!(
            (self, source),
            (Self::PlatformGateway { .. }, ModelSource::Platform)
                | (Self::ByokDirect { .. }, ModelSource::Byok)
                | (Self::CustomEndpoint { .. }, ModelSource::Custom)
        )
    }
}

/// One model call as the engine prepared it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelCallSpec {
    pub call_id: RequestId,
    pub fence: EpochFence,
    pub route: ModelRoute,
    pub endpoint: ServerEndpoint,
    pub model: ModelKey,
}

/// What the credential owner holds for one route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteCredential {
    Present(Redacted<String>),
    /// The route needs no credential (a custom endpoint configured without one).
    NotRequired,
    Missing,
}

/// Credential lookup. It is asked about the call's own route only.
pub trait RouteCredentials {
    fn credential(&self, route: &ModelRoute) -> RouteCredential;
}

/// A call ready to send: its spec and the one credential for its route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedCall {
    pub spec: ModelCallSpec,
    pub credential: Option<Redacted<String>>,
}

/// Why finishing a model call failed or was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ModelStreamError {
    #[error("the {route:?} route has no credential")]
    MissingCredential { route: RouteKind },
    #[error("the {route:?} route cannot serve a {model_source:?} model")]
    RouteMismatch { route: RouteKind, model_source: ModelSource },
    #[error("the route provider differs from the model provider")]
    ProviderMismatch,
    #[error("expected part {expected}, received part {actual}")]
    StreamGapDetected { expected: u64, actual: u64 },
    #[error("part {seq} arrived after the call ended")]
    PostTerminal { seq: u64 },
    #[error("the part belongs to another call")]
    CallIdMismatch,
    #[error("part {seq} carries no events")]
    EmptyBatch { seq: u64 },
    #[error("tool call {tool_call_id:?} was not started")]
    ToolCallUnknown { tool_call_id: String },
    #[error("tool call {tool_call_id:?} was already started")]
    ToolCallDuplicate { tool_call_id: String },
}

/// Prepares a call on its own route. The route must match the model's source and provider;
/// the credential of that route alone is consulted, and its absence fails the call.
pub fn prepare_call(spec: ModelCallSpec, credentials: &dyn RouteCredentials) -> Result<PreparedCall, ModelStreamError> {
    if !spec.route.serves(spec.model.source) {
        return Err(ModelStreamError::RouteMismatch { route: spec.route.kind(), model_source: spec.model.source });
    }
    if spec.route.provider_id() != &spec.model.provider_id {
        return Err(ModelStreamError::ProviderMismatch);
    }
    let route = spec.route.kind();
    let credential = match (credentials.credential(&spec.route), route) {
        (RouteCredential::Present(secret), _) => Some(secret),
        (RouteCredential::NotRequired, RouteKind::Custom) => None,
        (RouteCredential::NotRequired | RouteCredential::Missing, _) => {
            return Err(ModelStreamError::MissingCredential { route });
        }
    };
    Ok(PreparedCall { spec, credential })
}

/// Why a model stopped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum FinishReason {
    Stop,
    Length,
    ToolCalls,
    ContentFilter,
    /// A reason this protocol does not name, kept verbatim.
    Other {
        raw: String,
    },
}

/// Category of a model failure, as the provider classified it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ModelFailureCategory {
    Authentication,
    RateLimited,
    InvalidRequest,
    Server,
    Network,
    Other { raw: String },
}

/// A model failure passed through as the provider reported it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelFailure {
    pub category: ModelFailureCategory,
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// Provider diagnostic, scrubbed of credentials when the part is accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<String>,
}

/// Token usage of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
}

/// One event of a model stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum StreamEvent {
    TextDelta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    ToolCallStart {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        #[serde(rename = "toolName")]
        tool_name: String,
    },
    ToolCallDelta {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        #[serde(rename = "inputDelta")]
        input_delta: String,
    },
    ToolCallReady {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
    },
    Usage {
        usage: TokenUsage,
    },
    Finish {
        reason: FinishReason,
    },
    Error {
        error: ModelFailure,
    },
}

/// One batch of events (`Part<Event>`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamPart {
    pub call_id: RequestId,
    pub seq: u64,
    pub events: Vec<StreamEvent>,
}

/// How a call ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamTerminal {
    Finished(FinishReason),
    Failed(ModelFailure),
}

/// The single cancellation of a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CancellationSignal {
    pub call_id: RequestId,
}

/// Result of accepting one part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamAccept {
    /// The part's events, in order; `terminal` is set when the call ended with them.
    Events { events: Vec<StreamEvent>, terminal: Option<StreamTerminal> },
    /// The fence changed: the call is cancelled now, once.
    Cancelled(CancellationSignal),
    /// The call was cancelled earlier; the part is dropped.
    Dropped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StreamState {
    Open,
    Ended,
    Cancelled,
}

/// The part-sequence state machine of one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalModelStream {
    call_id: RequestId,
    fence: EpochFence,
    next_seq: u64,
    state: StreamState,
    open_tool_calls: BTreeSet<String>,
    started_tool_calls: BTreeSet<String>,
}

impl LocalModelStream {
    pub fn new(call: &PreparedCall) -> Self {
        Self {
            call_id: call.spec.call_id.clone(),
            fence: call.spec.fence.clone(),
            next_seq: 0,
            state: StreamState::Open,
            open_tool_calls: BTreeSet::new(),
            started_tool_calls: BTreeSet::new(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.state == StreamState::Open
    }

    /// Cancels the call. The first call while it is open returns the one cancellation; later
    /// calls, or a call that already ended, return `None`.
    pub fn abort(&mut self) -> Option<CancellationSignal> {
        if self.state != StreamState::Open {
            return None;
        }
        self.state = StreamState::Cancelled;
        Some(CancellationSignal { call_id: self.call_id.clone() })
    }

    /// Accepts the next part, checked against the owner's `current` fence.
    pub fn accept(&mut self, part: StreamPart, current: &EpochFence) -> Result<StreamAccept, ModelStreamError> {
        match self.state {
            StreamState::Cancelled => return Ok(StreamAccept::Dropped),
            StreamState::Ended => return Err(ModelStreamError::PostTerminal { seq: part.seq }),
            StreamState::Open => {}
        }
        if !self.fence.admits(current) {
            return Ok(self.abort().map_or(StreamAccept::Dropped, StreamAccept::Cancelled));
        }
        let ended = |stream: &mut Self, error| {
            stream.state = StreamState::Ended;
            Err(error)
        };
        if part.call_id != self.call_id {
            return ended(self, ModelStreamError::CallIdMismatch);
        }
        if part.seq != self.next_seq {
            return ended(self, ModelStreamError::StreamGapDetected { expected: self.next_seq, actual: part.seq });
        }
        if part.events.is_empty() {
            return ended(self, ModelStreamError::EmptyBatch { seq: part.seq });
        }
        let mut events = Vec::with_capacity(part.events.len());
        let mut terminal = None;
        for event in part.events {
            if terminal.is_some() {
                return ended(self, ModelStreamError::PostTerminal { seq: part.seq });
            }
            match &event {
                StreamEvent::ToolCallStart { tool_call_id, .. } => {
                    if !self.started_tool_calls.insert(tool_call_id.clone()) {
                        let tool_call_id = tool_call_id.clone();
                        return ended(self, ModelStreamError::ToolCallDuplicate { tool_call_id });
                    }
                    self.open_tool_calls.insert(tool_call_id.clone());
                }
                StreamEvent::ToolCallDelta { tool_call_id, .. } | StreamEvent::ToolCallReady { tool_call_id }
                    if !self.open_tool_calls.contains(tool_call_id) =>
                {
                    let tool_call_id = tool_call_id.clone();
                    return ended(self, ModelStreamError::ToolCallUnknown { tool_call_id });
                }
                StreamEvent::ToolCallReady { tool_call_id } => {
                    self.open_tool_calls.remove(tool_call_id);
                }
                StreamEvent::Finish { reason } => terminal = Some(StreamTerminal::Finished(reason.clone())),
                StreamEvent::Error { error } => {
                    let mut error = error.clone();
                    error.diagnostic = error.diagnostic.as_deref().map(scrub_diagnostic_line);
                    terminal = Some(StreamTerminal::Failed(error.clone()));
                    events.push(StreamEvent::Error { error });
                    continue;
                }
                _ => {}
            }
            events.push(event);
        }
        self.next_seq = self.next_seq.saturating_add(1);
        if terminal.is_some() {
            self.state = StreamState::Ended;
        }
        Ok(StreamAccept::Events { events, terminal })
    }
}

#[cfg(test)]
mod tests;
