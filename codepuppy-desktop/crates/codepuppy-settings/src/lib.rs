//! Settings domain: sole committer of `UserSettingsV1` (writer `settings-merge`) and of
//! capability edits (`capability-edits`). Design §4.7.
//!
//! Every section of the document goes through one serial queue: each commit re-reads the
//! parent document, applies only the requested section or fields and keeps the others.
#![forbid(unsafe_code)]

mod capability;
mod document;
mod endpoints;
mod jsonc;
mod merge;
mod service;
mod sha256;
mod validate;

pub use capability::{
    CapabilityConfigPorts, CapabilityConfigView, CapabilityDocument, CapabilityEdit, CapabilityEditError,
    CapabilityEditService, CapabilityEditSuccess, CapabilityKey,
};

pub use document::{
    RawUiJson, Sections, SettingsDocument, UiPayload, UnknownSections, decode_settings_document,
    encode_settings_document, ui_revision,
};
pub use endpoints::{InvalidEndpoint, MAX_ENDPOINT_BYTES, apply_endpoint_patch, normalize_endpoint};
pub use merge::rebase;
pub use service::{SettingsReadError, SettingsService};
pub use validate::{FONT_SIZE, InvalidSetting, MEMORY_MAX_ITEMS, checked_ui, decode_ui, normalize_ui, validate_ui};

use codepuppy_contracts::primitives::{MutationFailure, RevisionToken};
use codepuppy_contracts::settings::{
    CodePuppySettings, DesktopSettingsSection, EndpointOverridesV1, SettingsAuthority, SettingsWriteError,
    UpdaterPersistentStateV1, WslServerConfigV1,
};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};

/// Classification of the last document read. A read never repairs or renames the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentState {
    Unread,
    Missing,
    Valid,
    /// The document parses but its `ui` section is invalid; other sections stay editable and
    /// the original `ui` bytes are preserved until the user repairs them explicitly.
    UiInvalid,
    /// The document cannot be parsed at all.
    Corrupt,
}

/// Immutable view published to windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub state: DocumentState,
    pub ui: Option<SettingsAuthority>,
    /// The manual endpoint pins as last read; `None` while the document is unread or corrupt.
    /// The account domain reads them for its endpoint precedence; it never writes them.
    pub endpoints: Option<EndpointOverridesV1>,
}

impl Snapshot {
    pub const fn unread() -> Self {
        Self { state: DocumentState::Unread, ui: None, endpoints: None }
    }
}

/// One field of the `desktop` section, committed by its own requester. Changing one never
/// touches its siblings, whatever they currently hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopFieldPatch {
    /// Server requester; `None` clears the field.
    DefaultServerUrl(Option<String>),
    /// WSL requester; an empty list clears the field.
    WslServers(Vec<WslServerConfigV1>),
    /// Window requester; `None` clears the field.
    PinchZoomEnabled(Option<bool>),
}

/// Requests accepted by the serial queue. Each variant names the only section it may touch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Reload,
    SubmitUi {
        expected: RevisionToken,
        value: Box<CodePuppySettings>,
    },
    /// Present fields replace their requester's field; absent fields are kept.
    PatchDesktop(DesktopSettingsSection),
    /// Exactly one `desktop` field.
    PatchDesktopField(DesktopFieldPatch),
    PatchUpdater(UpdaterPersistentStateV1),
    /// An explicit user edit of the pinned endpoints: absent fields are kept, blank fields clear
    /// their pin, present fields must be `http`/`https` origins.
    PatchEndpoints(EndpointOverridesV1),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("settings submission refused: {0}")]
    Write(SettingsWriteError),
    #[error("the settings document is corrupt and needs explicit repair")]
    DocumentCorrupt,
}

impl DomainError {
    /// The closed code a page explains the refusal with: a document that is corrupt cannot be read.
    pub const fn code(&self) -> SettingsWriteError {
        match self {
            Self::Write(code) => *code,
            Self::DocumentCorrupt => SettingsWriteError::ReadFailed,
        }
    }
}

/// Storage the queue needs: a side-effect-free read, an atomic durable commit and, for an
/// explicit repair, a place to keep the unusable bytes it replaces.
pub trait Ports: Send + Sync {
    fn read_document(&self) -> Result<RawReadOutcome, StorageFailure>;
    fn commit_document(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>>;
    /// Durably keeps `raw` (the exact document an explicit repair is about to replace)
    /// outside the live document. The default refuses, so a store that cannot keep the bytes
    /// fails the repair instead of destroying them.
    fn quarantine_corrupt(&self, _raw: &[u8]) -> Result<(), StorageFailure> {
        Err(StorageFailure::Other)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_starts_unread_without_a_ui_authority() {
        let snapshot = Snapshot::unread();
        assert_eq!(snapshot.state, DocumentState::Unread);
        assert!(snapshot.ui.is_none());
    }

    #[test]
    fn errors_carry_the_closed_write_code() {
        let error = DomainError::Write(SettingsWriteError::RevisionConflict);
        assert_eq!(error.to_string(), "settings submission refused: the expected revision is stale");
        assert_eq!(error.code(), SettingsWriteError::RevisionConflict);
        assert_eq!(DomainError::DocumentCorrupt.code(), SettingsWriteError::ReadFailed);
    }
}
