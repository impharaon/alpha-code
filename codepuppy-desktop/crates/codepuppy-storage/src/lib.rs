//! Storage adapter: the sole owner of layout path literals (G1), side-effect-free reads and
//! atomic durable writes. It owns no business rules and runs no cross-domain queries.
#![forbid(unsafe_code)]

pub mod account_store;
pub mod app_store;
pub mod approval_journal;
pub mod capability_store;
pub mod chats;
pub mod custom_providers_document;
pub mod data_clear;
pub mod data_wipe;
pub mod domain_stores;
pub mod engine_inputs;
pub mod engine_paths;
pub mod io;
pub mod kept;
pub mod layout;
pub mod memory_store;
pub mod packages_db;
pub mod policy_repository;
pub mod projects_store;
mod quarantine;
pub mod runtime_snapshot;
pub mod settings_store;
#[cfg(test)]
mod test_support;
pub mod workspace_files;
pub mod write_locations_store;

pub use account_store::{CredentialFileStore, CredentialLook, CredentialReadReport};
pub use app_store::{AppStateFileStore, AppStateWriteError};
pub use approval_journal::{
    ApprovalDecisionJournalStore, DecisionJournalError, MissingRejectionDecision, PersistedDecisionKind,
    PersistedDecisionRecord, PersistedDecisionState,
};
pub use capability_store::CapabilityConfigFileStore;
// The key-store need belongs to the account domain; re-exported for the composition root.
pub use codepuppy_account::{CredentialSealer, SealError, UnavailableSealer};
pub use custom_providers_document::{
    CUSTOM_PROVIDERS_VERSION, CustomProviderCompat, CustomProviderRecordV1, CustomProvidersDocumentV1,
    CustomProvidersInvalid,
};
pub use data_clear::{ClearGate, ClearLeftBehind, ClearPart, ClearWriterGuard, ClearWriterKind, DataClearState};
pub use data_wipe::{DataRootWiper, DataWipeError, RootWipeOutcome, RootWipePort, WipeReport};
pub use domain_stores::{
    AutomationRunFile, AutomationsFileStore, CloudStateFileStore, CustomProvidersDocumentError,
    CustomProvidersFileStore, ExtensionRuntimeSnapshotStore, PolicyDocument, PolicyJsonStores,
};
pub use engine_inputs::{EngineInputFiles, PublishedRoute};
pub use engine_paths::{EngineStorageError, EngineStorageInput, resolve_engine_storage_paths};
pub use io::{FileMark, WriteHardening, classify, read_raw, write_durable, written_at};
pub use kept::{Found, Kept, Look, UnsavedFilesStore, UnsentTextsFileStore, WholeStore, Write, WritePace};
pub use layout::{cloud_state_path, is_retired_in_native, relative_path, resolve_data_layout, writable_path};
pub use memory_store::{MemoryFileStore, data_root_memory_dir, user_memory_dir};
pub use packages_db::{
    AfterCommit, Cleanup, CommittedTx, EntryKey, LedgerCommit, PACKAGES_TABLES, PackagesDb, PackagesDbError,
    PreparedTx, RecoveryReport, RuntimeSnapshotInputs, TxId, TxOp,
};
pub use projects_store::ProjectsFileStore;
pub use runtime_snapshot::{
    EnabledSkillDir, ExtensionRuntimeSnapshotV1, HostCodeBinding, RUNTIME_SNAPSHOT_VERSION, RuntimeEntry,
    RuntimePackage, RuntimeProjectTrust, RuntimeScope, SkillDirScope, TargetPlatform,
};
pub use settings_store::SettingsFileStore;
pub use workspace_files::{KeepPermissions, WorkspaceFileStore};
pub use write_locations_store::WriteLocationsStore;
