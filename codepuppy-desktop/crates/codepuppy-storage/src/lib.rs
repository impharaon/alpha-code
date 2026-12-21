//! Storage adapter: the sole owner of layout path literals (G1), side-effect-free reads and
//! atomic durable writes. It owns no business rules and runs no cross-domain queries.
#![forbid(unsafe_code)]

pub mod engine_paths;
pub mod io;
pub mod layout;
pub mod settings_store;

pub use engine_paths::{EngineStorageError, EngineStorageInput, engine_xdg_roots, resolve_engine_storage_paths};
pub use io::{WriteHardening, read_raw, write_durable};
pub use layout::{
    cloud_state_path, engine_config_path, is_retired_in_native, relative_path, resolve_data_layout, writable_path,
};
pub use settings_store::SettingsFileStore;
