//! Engine adapter (writers `engine-config-projection`, `engine-subscription`). It reads
//! raw engine facts and derives per-purpose engine inputs; it decides no product rule.
#![forbid(unsafe_code)]

pub mod registration;
pub mod storage;

pub use registration::ReplayRegistrationSource;
pub use storage::{EngineStorageSet, resolve_engine_storage};
