//! Engine adapter (writers `engine-config-projection`, `engine-subscription`). It reads
//! raw engine facts and derives per-purpose engine inputs; it decides no product rule.
#![forbid(unsafe_code)]

pub mod catalog;
pub mod jsonc;
pub mod model_stream;
pub mod multiplexer;
pub mod perception;
pub mod projection;
pub mod registration;
pub mod sidecar_wire;
pub mod storage;

pub use catalog::{FileRegistrationSource, LiveModelsFileAdapter, ReplayCatalogAdapter, decode_engine_models};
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
pub use projection::{
    ConfigDiagnostic, EngineConfigFiles, EngineConfigPathError, EngineConfigStore, KeepCause, LastGoodState,
    ProjectionOutcome, ProjectionReport, PurposeLocks, UserConfigError, merge_runtime_overlay,
    project_user_engine_config,
};
pub use registration::ReplayRegistrationSource;
pub use sidecar_wire::{
    DecodedInbound, HostReply, InboundRequestLedger, SidecarInbound, StartCommand, WireError, decode_inbound,
    send_reply,
};
pub use storage::{EngineStorageSet, resolve_engine_storage};
