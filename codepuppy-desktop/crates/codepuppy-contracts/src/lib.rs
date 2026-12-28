//! Zero-I/O contract leaf of the CodePuppy native desktop (design §4.1, D1).
//!
//! This crate holds data only: foundational primitives, the 16 operable entity groups,
//! deterministic clock and id ports, the runtime lifecycle vocabulary (ADR-059) and the shared
//! records that cross module boundaries.
//! It performs no file, network or process calls, keeps no global state and makes no
//! business decisions. Paths for the 68 layout keys are resolved by `codepuppy-storage`.
#![forbid(unsafe_code)]

pub mod entities;
pub mod inventory;
pub mod layout;
pub mod models;
pub mod permissions;
pub mod pipe_frame;
pub mod ports;
pub mod primitives;
pub mod runtime;
pub mod session;
pub mod settings;
pub mod storage;
pub mod system;
pub mod telemetry;
pub mod terminal;
pub mod window;
