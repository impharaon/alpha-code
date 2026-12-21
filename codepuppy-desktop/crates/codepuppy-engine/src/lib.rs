//! Engine adapter (writers `engine-config-projection`, `engine-subscription`). It reads
//! raw engine facts and derives per-purpose engine inputs; it decides no product rule.
#![forbid(unsafe_code)]

pub mod catalog;
pub mod jsonc;
pub mod projection;
pub mod registration;
pub mod storage;

pub use catalog::{FileRegistrationSource, LiveModelsFileAdapter, ReplayCatalogAdapter, decode_engine_models};
pub use projection::{
    ConfigDiagnostic, EngineConfigFiles, EngineConfigPathError, EngineConfigStore, KeepCause, LastGoodState,
    ProjectionOutcome, ProjectionReport, PurposeLocks, UserConfigError, merge_runtime_overlay,
    project_user_engine_config,
};
pub use registration::ReplayRegistrationSource;
pub use storage::{EngineStorageSet, resolve_engine_storage};
