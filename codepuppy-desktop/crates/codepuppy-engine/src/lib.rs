//! Engine adapter (writers `engine-config-projection`, `engine-subscription`). It reads
//! raw engine facts and derives per-purpose engine inputs. What follows when something is wrong with
//! an engine is decided here too, in [`life`] alone, and what an engine that runs still has to be given, in [`managed`]
//! (its credentials, the packages that changed) and [`connector_runtime`], how long a turn keeps it, in [`turns`], what
//! is heard of a run nobody attends, in [`unattended`], and how it tries out an office program, in [`office_trial`], for
//! the checks that wait for one ([`sidecar_wire::DeferredDocumentCheck`]); it decides no other product rule.
#![forbid(unsafe_code)]

mod attached;
pub mod catalog;
pub mod client;
pub mod configuration;
pub mod connection;
pub mod connector_runtime;
pub mod instructions;
pub mod jsonc;
pub mod life;
pub mod managed;
pub mod model_stream;
pub mod multiplexer;
pub mod office_trial;
pub mod perception;
pub mod permission_rules;
pub mod ports;
pub mod project;
pub mod projection;
pub mod registration;
mod session_shapes;
pub mod sidecar_wire;
pub mod sse;
pub mod storage;
#[cfg(test)]
mod test_support;
pub mod turns;
pub mod unattended;

pub use attached::{
    SentFile, copy_as_pressed, is_copied, is_still_at, read_as_pressed, reader_of, reader_states, version_now,
};
pub use catalog::{FileRegistrationSource, LiveModelsFileAdapter, RegistersFor, ReplayCatalogAdapter, pin_catalog};
pub use client::{
    ClientTimeouts, EndpointError, EngineEndpoint, EngineHttpClient, EngineInfo, EventCursor, ExchangeFailure,
    HandshakeError, NotSentReason,
};
pub use connection::{
    ConnectionIdentity, ConnectionPhase, ConnectionSpec, ConnectorCalls, ConnectorSignIn, ConnectorState,
    ConnectorTimeouts, ConnectorTool, DirectoryRefusal, DirectoryTranslator, DisconnectReport, EngineConnectionHandle,
    EngineConnections, EngineConnector, EngineReadError, EngineTraffic, Lineage, LocalConnector, OpenError,
    SessionLine, SignInRefusal, SignInState, SlidesMade, SlidesToDraw, StopAuthority, ToolRulesError, ToolRulesOf,
    TurnLeft, ViewedCall,
};
pub use instructions::{SessionCapabilities, factory_commands, plan_instructions};
pub use managed::{
    EngineLost, EngineStreamChannel, ManagedEngineProcess, ManagedEngineSpec, ManagedEngineSupervisor, ManagedLimits,
    ManagedNodeRuntime, PendingReply, PublishedUnattended, ReplyWritten, SidecarCall, SidecarHost, SidecarReply,
    StartError, StartFailure, StartedEngine, StopReport, StreamEnded, UnattendedDelivery,
};
pub use model_stream::{
    LocalModelStream, ModelCallSpec, ModelRoute, ModelStreamError, PreparedCall, RouteCredential, RouteCredentials,
    StreamAccept, StreamEvent, StreamPart, prepare_call,
};
pub use multiplexer::{
    DiagnosticRing, MultiplexerLimits, MuxError, MuxEvent, PipeMultiplexer, RequestOutcome, SettleReason,
    scrub_diagnostic_line,
};
pub use perception::{
    PerceptionBudgets, PerceptionError, PerceptionFiles, PerceptionInputs, PerceptionPlan, ReloadDecision,
    plan_perception,
};
pub use permission_rules::{PermissionRule, PermissionRules, PermissionRulesError};
pub use ports::LiveEngineRegistrationSource;
pub use project::{project_of, project_opened_by};
pub use projection::{
    ConfigDiagnostic, ConfigLayers, EngineConfigFiles, EngineConfigPathError, EngineConfigStore, KeepCause,
    LastGoodState, ProjectionOutcome, ProjectionReport, UserConfigError, merge_runtime_overlay,
    project_user_engine_config, retired_spellings,
};
pub use registration::ReplayRegistrationSource;
pub use session_shapes::file_part;
pub use sidecar_wire::{
    DecodedInbound, HostReply, InboundRequestLedger, SidecarInbound, StartCommand, WireError, decode_inbound,
    send_reply,
};
pub use sse::{
    ApprovalSource, AskedBy, EngineApproval, EngineElicitation, EngineEventStream, EngineLiveNotification,
    EngineSubscription, OversizedEvent, SseFrame, SseParser, SubscriptionEnd,
};
pub use storage::{prepare_engine_directory, resolve_engine_storage};
