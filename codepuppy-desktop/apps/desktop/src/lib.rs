//! CodePuppy native desktop composition root (design §6.1). It constructs adapters,
//! registers features, forwards page actions to their owning domain and releases
//! resources. It makes no business decision itself.
#![forbid(unsafe_code)]

pub mod composition;

/// Per-feature read-only projections and action forwarding.
pub mod bindings {
    pub mod models;
    pub mod settings;
}

pub use composition::{Composition, CompositionError, PlatformWriteHardening, compose};

/// Channel of this build.
pub const BUILD_CHANNEL: codepuppy_contracts::layout::BuildChannel = codepuppy_contracts::layout::BuildChannel::Dev;

/// Resolves the data root of this build and composes the adapters. Nothing is written.
pub fn run() -> Result<Composition, CompositionError> {
    let layout = codepuppy_platform::default_data_root(BUILD_CHANNEL)?;
    compose(&layout, &codepuppy_contracts::layout::EngineStorageRoots::IsolatedUnderDataRoot)
}
