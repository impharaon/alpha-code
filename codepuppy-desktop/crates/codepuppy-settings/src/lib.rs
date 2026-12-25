//! Settings domain: sole committer of `UserSettingsV1` (writer `settings-merge`) and of
//! capability edits (`capability-edits`). Design §4.7.
//!
//! Every section of the document goes through one serial queue: each commit re-reads the
//! parent document, applies only the requested section or fields and keeps the others.
//!
//! [`runtimes`] is what the page 运行环境 says of the parts the application fetches.
#![forbid(unsafe_code)]

/// What `tests/support` plays names this crate as others do.
#[cfg(test)]
extern crate self as codepuppy_settings;

mod capability;
mod document;
mod jsonc;
mod merge;
pub mod runtimes;
mod service;
mod sha256;
mod validate;

pub use capability::{
    CapabilityClash, CapabilityConfigPorts, CapabilityConfigView, CapabilityDocument, CapabilityEdit,
    CapabilityEditError, CapabilityEditService, CapabilityEditSuccess, CapabilityKey, ClashingPlace,
};

pub use document::{
    RawUiJson, Sections, SettingsDocument, UiPayload, decode_settings_document, encode_settings_document, ui_revision,
};
pub use merge::rebase;
pub use service::{SettingsReadError, SettingsService, ShownTo};
pub use validate::{FONT_SIZE, InvalidSetting, MEMORY_MAX_ITEMS, checked_ui, decode_ui, validate_ui};

use codepuppy_contracts::primitives::{MutationFailure, RevisionToken};
use codepuppy_contracts::settings::{
    CodePuppySettings, DesktopSettingsSection, EndpointOverridesV1, SettingsAuthority, SettingsWriteError,
    SettingsWriteRejection, UpdaterPersistentStateV1, WslServerConfigV1,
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
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("settings submission refused: {0}")]
    Write(SettingsWriteError),
    #[error("the settings document is corrupt and needs explicit repair")]
    DocumentCorrupt,
    #[error("the settings document could not be read: {0}")]
    Unread(StorageFailure),
    #[error("the settings document could not be written: {0:?}")]
    Unwritten(MutationFailure<StorageFailure>),
}

impl DomainError {
    /// What the refusal comes to while the document is in the state `now`. One that was to be repaired may be whole
    /// again, repaired in another window: then it is one that changed.
    pub fn while_it_is(&self, now: DocumentState) -> Self {
        let is_whole = matches!(now, DocumentState::Missing | DocumentState::Valid);
        match self {
            Self::DocumentCorrupt if is_whole => Self::Write(SettingsWriteError::RevisionConflict),
            as_it_was => as_it_was.clone(),
        }
    }
}

impl From<SettingsWriteRejection> for DomainError {
    /// The kind behind the closed code of a refused submission.
    fn from(rejection: SettingsWriteRejection) -> Self {
        let SettingsWriteRejection { code, revision, failure, .. } = rejection;
        match (code, failure) {
            (SettingsWriteError::ReadFailed, Some(MutationFailure::Definite { error })) => Self::Unread(error),
            (_, Some(failure)) => Self::Unwritten(failure),
            // Something is stored, and it is no settings.
            (SettingsWriteError::ReadFailed, None) if revision.is_some() => Self::DocumentCorrupt,
            (code, None) => Self::Write(code),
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
    fn a_refused_submission_keeps_the_kind_behind_its_code() {
        use codepuppy_contracts::primitives::AmbiguousCause;
        let error = DomainError::Write(SettingsWriteError::RevisionConflict);
        assert_eq!(error.to_string(), "settings submission refused: the expected revision is stale");

        let unconfirmed = MutationFailure::Ambiguous {
            correlation_id: String::from("settings"),
            cause: AmbiguousCause::DurabilityUnconfirmed,
        };
        let full = MutationFailure::definite(StorageFailure::StorageFull);
        let closed = MutationFailure::definite(StorageFailure::PermissionDenied);
        let stored = Some(RevisionToken::of_bytes(b"0"));
        let (read, write) = (SettingsWriteError::ReadFailed, SettingsWriteError::WriteFailed);
        for (code, revision, failure, kind) in [
            (read, None, Some(closed), DomainError::Unread(StorageFailure::PermissionDenied)),
            (read, stored.clone(), None, DomainError::DocumentCorrupt),
            (read, None, None, DomainError::Write(read)),
            (write, None, Some(full.clone()), DomainError::Unwritten(full)),
            (write, stored.clone(), Some(unconfirmed.clone()), DomainError::Unwritten(unconfirmed)),
            (write, stored.clone(), None, DomainError::Write(write)),
            (SettingsWriteError::RevisionConflict, stored, None, error),
        ] {
            let rejection = SettingsWriteRejection { code, authoritative: None, revision, failure };
            assert_eq!(DomainError::from(rejection), kind);
        }
    }
}
