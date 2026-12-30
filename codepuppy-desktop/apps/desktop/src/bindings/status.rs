//! What a window says of a press, or of the work it queued, that failed.
//!
//! Every kind is named: one that is new has no sentence until somebody gives it the one that is true for it.
//! "Try again" is for what is over with the next press, and says nothing to anybody else.
#![deny(clippy::wildcard_enum_match_arm)]

use codepuppy_account::{CredentialError, DomainError as AccountError, GatewayError, SignInLeft};
use codepuppy_automation::DomainError as AutomationDomainError;
use codepuppy_cloud::{CloudFailure, DomainError as CloudError};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_extensions::DomainError as ExtensionsError;
use codepuppy_extensions::admission::InstallRefusal;
use codepuppy_extensions::archive::ArchiveRefusal;
use codepuppy_extensions::catalog_trust::CatalogTrustError;
use codepuppy_extensions::connection::AuthorizationFailure;
use codepuppy_extensions::host_code::HostCodeRefusal;
use codepuppy_extensions::settings::SettingRefusal;
use codepuppy_extensions::supervisor::SupervisorError;
use codepuppy_models::DomainError as ModelsError;
use codepuppy_models::custom_providers::CustomProviderError;
use codepuppy_permissions::DomainError as PermissionsError;
use codepuppy_permissions::egress_cua::ComputerUseError;
use codepuppy_preview::{DomainError as PreviewError, PreviewReadError};
use codepuppy_session::FileRefusal;
use codepuppy_settings::CapabilityEditError;
use codepuppy_storage::packages_db::PackagesDbError;
use codepuppy_storage::{AppStateWriteError, CustomProvidersDocumentError};
use codepuppy_ui::components::{InlineNotice, Toast, ToastLook, Toasts};
use codepuppy_ui::theme::Tone;
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Message, Node};
use codepuppy_workspace::{
    ClearAbortReason, ClearError, DeepLinkError, MemoryEnd, MemoryError, MemoryPress, MemoryUnread,
};

use crate::application::approval_desk::ApprovalError;
use crate::application::automation_host::AutomationError;
use crate::application::extensions_host::CustomizationError;
use crate::application::{ClearPart, ClearWriterKind, HostError};
use crate::bindings::connector_sign_in::fault_words;
use crate::bindings::workspace;
use crate::runtime::TaskSubmitError;

/// Why the window's last press, or the work it queued, failed.
pub const WINDOW_ERROR_KEY: &str = "app/window-error";

/// What a window says of `failure`.
pub fn view(failure: &HostError, catalog: &I18nCatalog) -> Node {
    match failure_words(failure, catalog) {
        ChoiceLabel::Message(message) => Node::Alert { key: WINDOW_ERROR_KEY, message },
        named => InlineNotice::new(WINDOW_ERROR_KEY, Tone::Danger, named).into(),
    }
}

/// [`window_error`] with the name it is about, when it is about one.
pub(crate) fn failure_words(failure: &HostError, catalog: &I18nCatalog) -> ChoiceLabel {
    let (sep, gap) = match catalog.locale() {
        codepuppy_ui::Locale::ZhCn => ("、", "；"),
        codepuppy_ui::Locale::EnUs => (", ", " "),
    };
    if let HostError::ClearNotStopped(writers) = failure
        && !writers.is_empty()
    {
        let joined = writers.iter().map(|kind| catalog.text(clear_writer(*kind))).collect::<Vec<_>>().join(sep);
        return ChoiceLabel::Text(catalog.filled(Message::SettingsClearWritersRunning, &joined));
    }
    if let HostError::ClearStayed(stayed) = failure {
        let parts = stayed.parts();
        if !parts.is_empty() {
            let joined = parts.into_iter().map(|part| catalog.text(clear_part(part))).collect::<Vec<_>>().join(sep);
            return ChoiceLabel::Text(catalog.filled(Message::SettingsClearPartsStay, &joined));
        }
    }
    if let HostError::ClearStayedAfter(why, stayed) = failure {
        let said =
            [failure_words(why, catalog), failure_words(&HostError::ClearStayed(*stayed), catalog)].map(|said| {
                match said {
                    ChoiceLabel::Message(key) => catalog.text_or_key(key).to_owned(),
                    ChoiceLabel::Text(text) => text,
                }
            });
        return ChoiceLabel::Text(said.join(gap));
    }
    let message = window_error(failure);
    let name = if let HostError::FileRefused(file) = failure {
        &file.name
    } else if let HostError::Automation(AutomationError::Domain(
        AutomationDomainError::OfAnotherAccount(name) | AutomationDomainError::FilesOfAnotherAccount(name),
    )) = failure
    {
        name
    } else {
        return message.into();
    };
    ChoiceLabel::Text(catalog.filled(message, name))
}

const fn clear_part(part: ClearPart) -> Message {
    match part {
        ClearPart::Data => Message::SettingsClearPartData,
        ClearPart::Credentials => Message::SettingsClearPartCredentials,
        ClearPart::Connectors => Message::SettingsClearPartConnectors,
        ClearPart::Wallet => Message::SettingsClearPartWallet,
        ClearPart::Wakes => Message::SettingsClearPartWakes,
    }
}

const fn clear_writer(writer: ClearWriterKind) -> Message {
    match writer {
        ClearWriterKind::Download => Message::SettingsClearWriterDownload,
        ClearWriterKind::Shell => Message::SettingsClearWriterShell,
        ClearWriterKind::Engine => Message::SettingsClearWriterEngine,
        ClearWriterKind::Terminal => Message::SettingsClearWriterTerminal,
        ClearWriterKind::Log => Message::SettingsClearWriterLog,
        ClearWriterKind::Storage => Message::SettingsClearWriterStorage,
    }
}

/// Why a file does not go along with a message, in words around its name.
const fn file_refused(why: FileRefusal) -> Message {
    match why {
        FileRefusal::Gone => Message::ConversationFileGone,
        FileRefusal::NoPermission => Message::ConversationFileNoPermission,
        FileRefusal::TooLarge => Message::ConversationFileTooLarge,
        FileRefusal::Credentials => Message::ConversationFileCredentials,
        FileRefusal::Unusable => Message::ConversationAttachmentUnusable,
        FileRefusal::Unread => Message::ConversationFileUnread,
    }
}

/// Key of what a window says for a moment.
pub const TOAST_KEY: &str = "app/toast";

/// What a window says of something that went well and shows nowhere else.
pub fn done(message: Message) -> Toast {
    Toast::new(TOAST_KEY, ToastLook::Success, message)
}

/// `toast` in the corner of the window.
pub fn toasts(toast: Toast) -> Node {
    Toasts::new("app/toasts", vec![toast]).into()
}

/// Why a window's press failed, in words that name what to do next. Failures the user gets out of in the
/// same way share theirs.
pub(crate) fn window_error(error: &HostError) -> Message {
    use codepuppy_session::{ControlFailure, DomainError as SessionError};
    use codepuppy_settings::DomainError as SettingsError;
    match error {
        HostError::OperationRefused(message) => *message,
        HostError::ClearNotStopped(writers) if writers.is_empty() => Message::SettingsClearNotStarted,
        HostError::ClearNotStopped(_) => Message::SettingsClearWritersRunning,
        HostError::ClearStayed(_) => Message::SettingsClearPartsStay,
        HostError::ClearStayedAfter(why, _) => window_error(why),
        HostError::FileRefused(file) => file_refused(file.why),
        HostError::Control(ControlFailure::EngineOffline) | HostError::Automation(AutomationError::EngineOffline) => {
            Message::ConversationEngineOffline
        }
        // Nothing was accepted; what was typed or chosen is still there.
        HostError::Busy(TaskSubmitError::QueueFull | TaskSubmitError::Clearing)
        | HostError::DeepLink(DeepLinkError::QueueFull)
        | HostError::Clear(ClearError::AlreadyRunning)
        | HostError::Control(ControlFailure::Busy) => Message::AppBusy,
        HostError::DeepLink(_) => Message::AppLinkUnusable,
        HostError::Busy(TaskSubmitError::WorkerStopped) => Message::AppWorkerStopped,
        // It was accepted, and nobody can say what became of it.
        HostError::Interrupted
        | HostError::Busy(TaskSubmitError::Superseded)
        | HostError::Control(ControlFailure::Unconfirmed) => Message::AppOperationUnconfirmed,
        // The document was read again: the list shows whether the endpoint is in it.
        HostError::CustomProvidersNotSaved(None) => Message::ModelsCustomUnconfirmed,
        HostError::CustomProvidersNotSaved(Some(CustomProvidersDocumentError::Storage(failure))) => {
            storage_error(*failure)
        }
        HostError::CustomProvidersNotSaved(Some(CustomProvidersDocumentError::Invalid(_))) => {
            Message::SettingsErrorInvalidInput
        }
        HostError::Customization(error) => customization_error(error),
        HostError::Approval(error) => approval_error(error),
        HostError::Models(error) => models_error(error),
        HostError::Settings(SettingsError::Write(code)) => Message::settings_error(*code),
        HostError::Settings(SettingsError::DocumentCorrupt) => Message::SettingsErrorNeedsRepair,
        HostError::Settings(SettingsError::Unread(failure)) => read_error(*failure),
        HostError::Settings(SettingsError::Unwritten(failure)) => write_error(failure),
        HostError::Capability(error) => capability_error(error),
        HostError::NoWorkspace => Message::WorkspaceChoose,
        HostError::Workspace(error) => workspace::error_message(error),
        HostError::NoChatSession => Message::ConversationNoChat,
        HostError::PromptRefused(error) => Message::send_rejected(*error),
        HostError::Memory(error) => memory_error(error),
        HostError::Preview(error) => preview_error(error),
        HostError::Account(error) => account_error(error),
        HostError::Gateway(error) => gateway_error(*error),
        HostError::AccountUnavailable | HostError::CloudNotConnected => Message::AppServiceMissing,
        HostError::Cloud(error) => cloud_error(error),
        HostError::CloudOffline => Message::CloudUnreachable,
        HostError::Automation(AutomationError::LedgerUnreadable(_)) => Message::AppRecordUnreadable,
        HostError::Automation(AutomationError::Domain(error)) => automation_error(error),
        HostError::AppState(AppStateWriteError::Corrupt | AppStateWriteError::Read(_)) => Message::AppRecordUnreadable,
        HostError::AppState(AppStateWriteError::Write(failure)) => write_error(failure),
        HostError::Session(
            SessionError::NoDraft
            | SessionError::UnknownSubmission
            | SessionError::UnknownSession
            | SessionError::StaleSnapshot
            | SessionError::Dock(_),
        )
        | HostError::UnknownWindow => Message::AppItemChanged,
        HostError::Control(ControlFailure::Refused) => Message::ConversationControlRefused,
        // The next press asks for the same anew.
        HostError::Session(SessionError::IdMint(_))
        | HostError::AppState(AppStateWriteError::Conflict)
        | HostError::RandomSource
        | HostError::Clear(ClearError::StaleGeneration | ClearError::WrongPhase) => Message::AppOperationFailed,
    }
}

/// What keeps the capability configuration of the user, or an edit of it, from being used.
pub(super) const fn capability_error(error: &CapabilityEditError) -> Message {
    match error {
        CapabilityEditError::ReadFailed(failure) => read_error(*failure),
        CapabilityEditError::NotText { .. } => Message::SettingsCapabilityNoText,
        // The page that has its text says what to do about it.
        CapabilityEditError::Malformed { .. }
        | CapabilityEditError::NotAnObject { .. }
        | CapabilityEditError::InvalidText
        | CapabilityEditError::InvalidValue { .. }
        | CapabilityEditError::AmbiguousKey { .. } => Message::SettingsCapabilityInvalid,
        CapabilityEditError::PluginAdditionRefused { .. } => Message::SettingsCapabilityNoPlugins,
        CapabilityEditError::RevisionConflict { .. } => Message::SettingsErrorRevisionConflict,
        CapabilityEditError::Clash(_) => Message::SettingsCapabilityClash,
        CapabilityEditError::WriteFailed { failure: Some(failure), .. } => write_error(failure),
        CapabilityEditError::WriteFailed { failure: None, .. } => Message::SettingsErrorWriteFailed,
    }
}

const fn memory_error(error: &MemoryError) -> Message {
    match error {
        MemoryError::ReadFailed(failure) => memory_unread(&MemoryUnread::Failed(*failure)),
        MemoryError::Changed => Message::SettingsMemoryChanged,
        MemoryError::InvalidInput => Message::SettingsMemoryNameFirst,
        MemoryError::NotFound | MemoryError::NotACandidate => Message::AppItemChanged,
        MemoryError::WriteFailed(Some(failure)) => write_error(failure),
        MemoryError::WriteFailed(None) => Message::SettingsErrorWriteFailed,
    }
}

/// Why nobody knows what a memory file says, or whether there is one.
pub(crate) const fn memory_unread(why: &MemoryUnread) -> Message {
    match why {
        MemoryUnread::NoText => Message::SettingsMemoryNoText,
        MemoryUnread::Failed(StorageFailure::PermissionDenied) => Message::WorkspaceFileNoPermission,
        MemoryUnread::Failed(StorageFailure::NotAFile | StorageFailure::OutsideDataRoot) => Message::AppDataBlocked,
        MemoryUnread::Failed(_) => Message::SettingsMemoryUnavailable,
    }
}

/// What a window says of the end of a press about the memories.
pub fn memory_ended(end: &MemoryEnd<HostError>, catalog: &I18nCatalog) -> Toast {
    let (press, error) = match end {
        MemoryEnd::Deleted(title) => {
            let words = catalog.filled(Message::SettingsMemoryDeleted, title);
            return Toast::new(TOAST_KEY, ToastLook::Success, words);
        }
        MemoryEnd::NotDone(press, error) => (press, error),
    };
    let is_changed = *error == HostError::Memory(MemoryError::Changed);
    let not_done = match press {
        MemoryPress::Save if is_changed => Message::SettingsMemoryChanged,
        MemoryPress::Confirm if is_changed => Message::SettingsMemoryChangedWaits,
        MemoryPress::Delete if is_changed => Message::SettingsMemoryChangedKept,
        MemoryPress::Open => Message::SettingsMemoryNotOpened,
        MemoryPress::Save => Message::SettingsMemoryNotSaved,
        MemoryPress::Confirm => Message::SettingsMemoryNotConfirmed,
        MemoryPress::Delete => Message::SettingsMemoryNotDeleted,
    };
    let toast = Toast::new(TOAST_KEY, ToastLook::Error, not_done);
    if is_changed { toast } else { toast.detail(window_error(error)) }
}

const fn preview_error(error: &PreviewError) -> Message {
    match error {
        PreviewError::NotAuthorised | PreviewError::Unread(PreviewReadError::NotContained) => {
            Message::WorkspacePreviewNotAuthorised
        }
        PreviewError::IntegrityMismatch => Message::WorkspaceIntegrityMismatch,
        PreviewError::TooLarge | PreviewError::Unread(PreviewReadError::TooLarge) => Message::WorkspacePreviewTooLarge,
        PreviewError::UnsupportedProfile | PreviewError::Unread(PreviewReadError::NotAFile) => {
            Message::WorkspacePreviewUnsupported
        }
        // There is nothing to go back to: another file has to be chosen.
        PreviewError::NoHistory => Message::AppItemChanged,
        PreviewError::Unread(PreviewReadError::NotFound) => Message::WorkspaceFileGone,
        PreviewError::Unread(PreviewReadError::NoPermission) => Message::WorkspaceFileNoPermission,
        PreviewError::Unread(PreviewReadError::Io) => Message::WorkspacePreviewFailed,
    }
}

const fn models_error(error: &ModelsError) -> Message {
    match error {
        ModelsError::Catalog(_) => Message::ModelsCatalogFailed,
        ModelsError::StaleAccountEpoch => Message::AccountChanged,
        ModelsError::StaleGeneration => Message::AppItemChanged,
        ModelsError::CustomProvider(error) => match error {
            CustomProviderError::DuplicateProvider(_) | CustomProviderError::UnknownProvider(_) => {
                Message::AppItemChanged
            }
            CustomProviderError::NotLoaded => Message::AppBusy,
            CustomProviderError::Unreadable => Message::ModelsCustomUnreadable,
            CustomProviderError::Damaged => Message::ModelsCustomDamaged,
            CustomProviderError::Changed(clash) if clash.stored.is_none() => Message::ModelsCustomGone,
            CustomProviderError::Changed(_) => Message::ModelsCustomClash,
            CustomProviderError::InvalidId
            | CustomProviderError::ReservedId(_)
            | CustomProviderError::MissingName
            | CustomProviderError::BaseUrl(_)
            | CustomProviderError::NoModels
            | CustomProviderError::DuplicateModel(_) => Message::SettingsErrorInvalidInput,
        },
    }
}

/// How a request whose answer did not settle is settled. While it can be, its card is still there.
const fn approval_error(error: &ApprovalError) -> Message {
    match error {
        ApprovalError::Unknown
        | ApprovalError::Permissions(
            PermissionsError::UnknownRequest | PermissionsError::StaleFence | PermissionsError::DecisionReused,
        )
        | ApprovalError::ComputerUse(ComputerUseError::StaleFence) => Message::ApprovalGone,
        ApprovalError::Permissions(PermissionsError::FingerprintMismatch) => Message::ApprovalChanged,
        ApprovalError::Permissions(PermissionsError::SaveFailed) => Message::ApprovalNotRemembered,
        ApprovalError::Permissions(PermissionsError::ReplyRefused | PermissionsError::FenceGrantFailed) => {
            Message::ApprovalNotDelivered
        }
        // The same answer goes out under the same decision, which finds out what became of the first.
        ApprovalError::Permissions(
            PermissionsError::ReplyUnconfirmed
            | PermissionsError::DecisionPendingReconciliation
            | PermissionsError::FenceGrantUnconfirmed,
        ) => Message::ApprovalUnconfirmed,
        ApprovalError::Permissions(PermissionsError::ProtectedTarget) => Message::ApprovalProtected,
        ApprovalError::Permissions(PermissionsError::TargetUnavailable) => Message::WorkspaceFolderMissing,
        ApprovalError::ComputerUse(ComputerUseError::ScreenUnavailable) => Message::ApprovalScreenUnavailable,
        // The list the rule was taken from is of another account or folder.
        ApprovalError::RuleGone => Message::AppItemChanged,
        ApprovalError::Permissions(
            PermissionsError::NotADirectoryTarget
            | PermissionsError::DirectoryWriteNeedsIdentityCheck
            | PermissionsError::NoFence,
        ) => Message::ApprovalFolderClosed,
        ApprovalError::ComputerUse(
            ComputerUseError::Unattended
            | ComputerUseError::InvalidLifetime
            | ComputerUseError::LeaseInUse
            | ComputerUseError::NoGrant
            | ComputerUseError::Expired,
        ) => Message::ApprovalNotTaken,
        // The next answer gets a decision of its own.
        ApprovalError::NoDecisionId => Message::AppOperationFailed,
    }
}

const fn ledger_error(error: &PackagesDbError) -> Message {
    match error {
        PackagesDbError::Busy => Message::AppBusy,
        PackagesDbError::Integrity | PackagesDbError::UnsupportedVersion => Message::AppRecordUnreadable,
        PackagesDbError::NotRecovered => Message::CustomizationReopen,
        PackagesDbError::ComponentConflict => Message::CustomizationNameConflict,
        // One that was removed for good is installed like any other: from the list, by the user.
        PackagesDbError::NotInstalled | PackagesDbError::TransactionState | PackagesDbError::Tombstoned => {
            Message::AppItemChanged
        }
        PackagesDbError::ChannelRollback => Message::CustomizationCatalogUntrusted,
        PackagesDbError::Storage(failure) => storage_error(*failure),
        PackagesDbError::InvalidInput | PackagesDbError::Constraint => Message::AppRecordRefused,
    }
}

/// Why nothing changed in the Customization Center.
const fn customization_error(error: &CustomizationError) -> Message {
    match error {
        CustomizationError::LedgerUnavailable(error) | CustomizationError::Ledger(error) => ledger_error(error),
        CustomizationError::FilesUnwritten(failure) => write_error(failure),
        CustomizationError::Domain(ExtensionsError::Ledger(failure)) => storage_error(*failure),
        CustomizationError::Domain(ExtensionsError::LedgerUnconfirmed { .. }) => Message::AppOperationUnconfirmed,
        CustomizationError::SnapshotUnpublished => Message::CustomizationReopen,
        CustomizationError::Domain(ExtensionsError::NotInstalled)
        | CustomizationError::NotOffered
        | CustomizationError::RequestGone
        | CustomizationError::NothingToAuthorize
        | CustomizationError::Changed
        | CustomizationError::Authorization(AuthorizationFailure::Gone)
        | CustomizationError::Setting(SettingRefusal::Unknown)
        | CustomizationError::Supervisor(
            SupervisorError::DuplicateAttempt
            | SupervisorError::UnknownAttempt
            | SupervisorError::InvalidTransition
            | SupervisorError::NotQuarantined,
        ) => Message::AppItemChanged,
        CustomizationError::Supervisor(SupervisorError::Quarantined) => Message::CustomizationQuarantined,
        CustomizationError::Supervisor(SupervisorError::GenerationUnavailable) => Message::ConversationEngineOffline,
        CustomizationError::Withdrawn => Message::CustomizationWithdrawn,
        CustomizationError::Domain(ExtensionsError::Withdrawn) => Message::CustomizationGoneShort,
        CustomizationError::ConsentChanged | CustomizationError::Refused(InstallRefusal::UndeclaredGrant(_)) => {
            Message::CustomizationConsentChanged
        }
        CustomizationError::CatalogUntrusted(CatalogTrustError::PersistenceFailed { ambiguous: true, .. }) => {
            Message::AppOperationUnconfirmed
        }
        CustomizationError::CatalogUntrusted(CatalogTrustError::PersistenceFailed { ambiguous: false, .. }) => {
            Message::SettingsErrorWriteFailed
        }
        CustomizationError::CatalogUntrusted(_) | CustomizationError::CatalogUnreadable(_) => {
            Message::CustomizationCatalogUntrusted
        }
        CustomizationError::HostCode(HostCodeRefusal::Unready(_)) => Message::CustomizationCodeUnready,
        CustomizationError::HostCode(HostCodeRefusal::Unsupported { .. }) => Message::CustomizationCodeUnsupported,
        CustomizationError::HostCode(HostCodeRefusal::LeadsOut { .. }) => Message::CustomizationCodeLeadsOut,
        CustomizationError::HostCode(HostCodeRefusal::MissingTarget { .. }) => Message::CustomizationCodeMissing,
        CustomizationError::WrongSize
        | CustomizationError::WrongContent
        | CustomizationError::HostCode(HostCodeRefusal::Changed { .. }) => Message::CustomizationNotVerified,
        CustomizationError::Refused(_)
        | CustomizationError::HostCode(HostCodeRefusal::SourceUnknown | HostCodeRefusal::TooLarge)
        | CustomizationError::Archive(ArchiveRefusal::Unsupported) => Message::CustomizationCannotRun,
        CustomizationError::Archive(_) => Message::CustomizationNotVerified,
        CustomizationError::AddressRefused | CustomizationError::Unreachable(_) | CustomizationError::Answered(_) => {
            Message::CustomizationConnectorFailed
        }
        CustomizationError::Authorization(AuthorizationFailure::Failed(failure)) => fault_words(failure.fault),
        CustomizationError::NotSignedOut => Message::ConnectorAccountNotLeft,
        CustomizationError::SecretsMissing
        | CustomizationError::AwaitsAuthorization
        | CustomizationError::Authorization(AuthorizationFailure::Cancelled) => Message::CustomizationNeedsAuth,
        CustomizationError::Setting(SettingRefusal::Invalid(_)) => Message::SettingsErrorInvalidInput,
        CustomizationError::ImportUnread(PreviewReadError::NotFound) | CustomizationError::PluginGone => {
            Message::WorkspaceFileGone
        }
        CustomizationError::ProjectUnread => Message::WorkspaceFilesFailed,
        CustomizationError::CodeNotAllowed => Message::CustomizationCodeNotAllowed,
        CustomizationError::ImportUnread(PreviewReadError::NoPermission) => Message::WorkspaceFileNoPermission,
        CustomizationError::ImportUnread(_)
        | CustomizationError::Import(_)
        | CustomizationError::Place(_)
        | CustomizationError::ImportUnfit(_) => Message::CustomizationImportFailed,
        CustomizationError::Untestable => Message::CustomizationCannotTest,
        CustomizationError::NotConnected(_) => Message::AppServiceMissing,
        CustomizationError::ConnectionRecord(_) | CustomizationError::Domain(ExtensionsError::HostCodeSupervised) => {
            Message::AppRecordRefused
        }
    }
}

/// What a clear that ended early left behind.
pub const fn clear_error(reason: &ClearAbortReason) -> Message {
    match reason {
        ClearAbortReason::SubsystemFailedToQuiesce(_)
        | ClearAbortReason::QuiesceTimedOut { .. }
        | ClearAbortReason::Cancelled => Message::SettingsClearNotStarted,
        ClearAbortReason::WipeFailed => Message::SettingsClearIncomplete,
        ClearAbortReason::WakesLeft => Message::SettingsClearWakesLeft,
    }
}

/// Nothing was stored.
pub(crate) const fn storage_error(failure: StorageFailure) -> Message {
    match failure {
        StorageFailure::StorageFull => Message::WorkspaceDiskFull,
        StorageFailure::PermissionDenied => Message::AppDataNoPermission,
        StorageFailure::NotAFile | StorageFailure::OutsideDataRoot => Message::AppDataBlocked,
        StorageFailure::Unreadable => Message::AppRecordUnreadable,
        StorageFailure::KeyStoreUnavailable => Message::AppKeychainUnavailable,
        StorageFailure::Interrupted | StorageFailure::Other => Message::SettingsErrorWriteFailed,
    }
}

/// What a window says of a sign-in that holds and was not stored: until when, and what stood in the way.
pub const fn sign_in_not_kept(failure: &MutationFailure<StorageFailure>) -> Message {
    let MutationFailure::Definite { error } = failure else { return Message::AccountNotKept };
    match error {
        StorageFailure::KeyStoreUnavailable => Message::AccountNotKeptKeychain,
        StorageFailure::StorageFull => Message::AccountNotKeptFull,
        StorageFailure::PermissionDenied => Message::AccountNotKeptNoPermission,
        StorageFailure::NotAFile
        | StorageFailure::OutsideDataRoot
        | StorageFailure::Unreadable
        | StorageFailure::Interrupted
        | StorageFailure::Other => Message::AccountNotKept,
    }
}

/// What a window says of a sign-in that is over here and could not be removed from this computer.
pub const fn sign_in_left(left: SignInLeft) -> Message {
    match left {
        SignInLeft::Noted => Message::AccountSignInLeft,
        SignInLeft::Unnoted => Message::AccountSignInMayReturn,
    }
}

/// What is stored was not given, so there is nothing to change either.
const fn read_error(failure: StorageFailure) -> Message {
    match failure {
        StorageFailure::PermissionDenied => Message::SettingsErrorNoReadPermission,
        StorageFailure::NotAFile | StorageFailure::OutsideDataRoot => Message::AppDataBlocked,
        StorageFailure::Unreadable => Message::AppRecordUnreadable,
        StorageFailure::KeyStoreUnavailable => Message::AppKeychainUnavailable,
        StorageFailure::StorageFull | StorageFailure::Interrupted | StorageFailure::Other => {
            Message::SettingsErrorReadFailed
        }
    }
}

pub const fn write_error(failure: &MutationFailure<StorageFailure>) -> Message {
    match failure {
        MutationFailure::Definite { error } => storage_error(*error),
        MutationFailure::Ambiguous { .. } => Message::AppOperationUnconfirmed,
    }
}

const fn gateway_error(error: GatewayError) -> Message {
    match error {
        GatewayError::BrowserFailed => Message::AccountBrowserFailed,
        GatewayError::Refused => Message::AccountSignInIncomplete,
        GatewayError::Unavailable => Message::AppServiceMissing,
        GatewayError::Unreachable => Message::AccountUnreachable,
    }
}

const fn account_error(error: &AccountError) -> Message {
    match error {
        AccountError::NotSignedIn | AccountError::Credential(CredentialError::NotHeld(_)) => {
            Message::AccountSignedOutPrompt
        }
        AccountError::ReauthRequired | AccountError::Credential(CredentialError::Expired(_)) => {
            Message::AccountReauthRequired
        }
        AccountError::StaleEpoch | AccountError::UnknownRenewalTicket => Message::AccountChanged,
        AccountError::RenewalFailed => Message::AccountUnreachable,
        AccountError::Gateway(error) => gateway_error(*error),
        AccountError::CredentialStore(failure) => write_error(failure),
        AccountError::Endpoints(_) => Message::SettingsErrorInvalidInput,
        AccountError::PkceMissing
        | AccountError::PkceStateMismatch
        | AccountError::PkceExpired
        | AccountError::Credential(_) => Message::AccountSignInIncomplete,
    }
}

const fn cloud_error(error: &CloudError) -> Message {
    match error {
        CloudError::Unreachable => Message::CloudUnreachable,
        CloudError::Refused(CloudFailure::Unauthorized) => Message::AccountReauthRequired,
        CloudError::Refused(CloudFailure::PaymentRequired { .. }) => Message::ModelsSelectedNeedsCredit,
        CloudError::Refused(CloudFailure::RateLimited) => Message::CloudRateLimited,
        CloudError::Payload(_) => Message::CloudOverLimit,
        // The limits this build was made with contradict each other.
        CloudError::Limits(_) => Message::AppServiceMissing,
        CloudError::StaleEpoch => Message::AccountChanged,
        CloudError::Storage(failure) => storage_error(*failure),
        CloudError::StorageUnconfirmed => Message::AppOperationUnconfirmed,
        CloudError::CorruptState => Message::AppRecordUnreadable,
        CloudError::UploadChanged
        | CloudError::UnknownRequest
        | CloudError::UnknownJob
        | CloudError::Refused(CloudFailure::NotFound | CloudFailure::Conflict)
        | CloudError::InvalidState
        | CloudError::TicketExpired => Message::AppItemChanged,
        CloudError::Refused(CloudFailure::ContractIncompatible)
        | CloudError::ContractIncompatible
        | CloudError::JobConflict { .. }
        | CloudError::ResultInArtifact { .. } => Message::CloudAnswerUnreadable,
        CloudError::Refused(CloudFailure::Forbidden | CloudFailure::InvalidRequest { .. })
        | CloudError::UploadConsentMissing
        | CloudError::ProjectConsentMissing
        | CloudError::Envelope(_)
        | CloudError::AuthModeMismatch { .. }
        | CloudError::InvalidCall
        | CloudError::InvalidIdentifier(_)
        | CloudError::DuplicateRequestId(_) => Message::CloudRefused,
    }
}

const fn automation_error(error: &AutomationDomainError) -> Message {
    match error {
        AutomationDomainError::AlreadyRunning => Message::AutomationAlreadyRunning,
        AutomationDomainError::UnattendedUnconfirmed => Message::AutomationNotStarted,
        AutomationDomainError::BlankTask => Message::AutomationTaskBlank,
        AutomationDomainError::InvalidSchedule | AutomationDomainError::InvalidIdentifier(_) => {
            Message::SettingsErrorInvalidInput
        }
        AutomationDomainError::Storage(failure) => storage_error(*failure),
        AutomationDomainError::StorageUnconfirmed => Message::AppOperationUnconfirmed,
        AutomationDomainError::CorruptState => Message::AppRecordUnreadable,
        AutomationDomainError::OfAnotherAccount(_) => Message::AutomationCloudElsewhere,
        AutomationDomainError::FilesOfAnotherAccount(_) => Message::AutomationCloudFilesElsewhere,
        AutomationDomainError::UnknownAutomation
        | AutomationDomainError::UnknownRun
        | AutomationDomainError::InvalidState
        | AutomationDomainError::NoReport => Message::AppItemChanged,
    }
}

#[cfg(test)]
mod tests {
    use codepuppy_contracts::primitives::AmbiguousCause;
    use codepuppy_contracts::settings::SettingsWriteError;
    use codepuppy_extensions::sign_in::SignInFault;
    use codepuppy_session::RefusedFile;
    use codepuppy_settings::DomainError as SettingsError;

    use super::*;

    #[test]
    fn a_refusal_shows_the_text_its_use_case_chose_and_a_settings_failure_its_own() {
        let refused = HostError::OperationRefused(Message::WorkspaceAuthorizationRequired);
        assert_eq!(window_error(&refused), Message::WorkspaceAuthorizationRequired);
        let conflict = HostError::from(SettingsError::Write(SettingsWriteError::RevisionConflict));
        assert_eq!(window_error(&conflict), Message::SettingsErrorRevisionConflict);
        assert_eq!(window_error(&SettingsError::DocumentCorrupt.into()), Message::SettingsErrorNeedsRepair);
    }

    /// Both files of the user fail for the same kinds of reasons, each with its way out.
    #[test]
    fn a_settings_document_says_what_the_disk_said_of_it() {
        let read = |failure| {
            let (settings, config) = (SettingsError::Unread(failure), CapabilityEditError::ReadFailed(failure));
            [HostError::from(settings), config.into()]
        };
        let written = |failure: MutationFailure<StorageFailure>| {
            let config = CapabilityEditError::WriteFailed { persisted: None, failure: Some(failure.clone()) };
            [HostError::from(SettingsError::Unwritten(failure)), config.into()]
        };
        let unconfirmed =
            MutationFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousCause::DurabilityUnconfirmed };
        for (errors, said) in [
            (read(StorageFailure::PermissionDenied), Message::SettingsErrorNoReadPermission),
            (read(StorageFailure::NotAFile), Message::AppDataBlocked),
            (read(StorageFailure::Other), Message::SettingsErrorReadFailed),
            (written(MutationFailure::definite(StorageFailure::PermissionDenied)), Message::AppDataNoPermission),
            (written(MutationFailure::definite(StorageFailure::NotAFile)), Message::AppDataBlocked),
            (written(MutationFailure::definite(StorageFailure::StorageFull)), Message::WorkspaceDiskFull),
            (written(MutationFailure::definite(StorageFailure::Other)), Message::SettingsErrorWriteFailed),
            (written(unconfirmed), Message::AppOperationUnconfirmed),
        ] {
            for error in errors {
                assert_eq!(window_error(&error), said, "{error:?}");
            }
        }
    }

    /// Per domain, failures the user gets out of in different ways: each line has words of its own.
    #[test]
    fn failures_with_another_next_step_have_other_words_and_none_only_says_failed() {
        use codepuppy_session::ControlFailure;
        use codepuppy_workspace::{DomainError as WorkspaceError, FileError, FileFailure, GitError};
        let unconfirmed = || MutationFailure::Ambiguous {
            correlation_id: String::new(),
            cause: AmbiguousCause::DurabilityUnconfirmed,
        };
        let file = |error: FileError| HostError::Workspace(error.into());
        let git = |error: GitError| HostError::Workspace(error.into());
        let domains: [Vec<HostError>; 13] = [
            vec![
                file(FileError::Protected),
                file(FileError::NotInFolder),
                file(FileError::NoText),
                file(FileError::ChangedOutside),
                file(FileError::Gone),
                file(FileError::FolderGone),
                file(FileError::NoPermission),
                file(FileError::Full),
                file(FileError::Device),
                file(FileError::Unconfirmed),
                WorkspaceError::NotListed(FileFailure::NoPermission).into(),
                git(GitError::Missing),
                git(GitError::Refused),
                git(GitError::TimedOut),
                git(GitError::TooLarge),
                git(GitError::Changed),
                WorkspaceError::TerminalNotStarted.into(),
                WorkspaceError::UnknownLease.into(),
                WorkspaceError::ReleaseFailed.into(),
                HostError::NoWorkspace,
            ],
            vec![
                PreviewError::NotAuthorised.into(),
                PreviewError::IntegrityMismatch.into(),
                PreviewError::TooLarge.into(),
                PreviewError::UnsupportedProfile.into(),
                PreviewError::NoHistory.into(),
                PreviewError::Unread(PreviewReadError::NotFound).into(),
                PreviewError::Unread(PreviewReadError::NoPermission).into(),
                PreviewError::Unread(PreviewReadError::Io).into(),
            ],
            vec![
                HostError::CustomProvidersNotSaved(None),
                HostError::CustomProvidersNotSaved(Some(CustomProvidersDocumentError::Storage(
                    StorageFailure::StorageFull,
                ))),
                HostError::CustomProvidersNotSaved(Some(CustomProvidersDocumentError::Storage(StorageFailure::Other))),
                ModelsError::CustomProvider(CustomProviderError::Unreadable).into(),
                ModelsError::CustomProvider(CustomProviderError::Damaged).into(),
                ModelsError::CustomProvider(CustomProviderError::NotLoaded).into(),
                ModelsError::CustomProvider(CustomProviderError::NoModels).into(),
                ModelsError::StaleGeneration.into(),
                ModelsError::StaleAccountEpoch.into(),
                ModelsError::Catalog(codepuppy_models::CatalogError::Unavailable).into(),
            ],
            vec![
                ApprovalError::Unknown.into(),
                PermissionsError::FingerprintMismatch.into_host(),
                PermissionsError::SaveFailed.into_host(),
                PermissionsError::ReplyRefused.into_host(),
                PermissionsError::ReplyUnconfirmed.into_host(),
                PermissionsError::ProtectedTarget.into_host(),
                PermissionsError::TargetUnavailable.into_host(),
                ApprovalError::ComputerUse(ComputerUseError::ScreenUnavailable).into(),
            ],
            vec![
                CustomizationError::Ledger(PackagesDbError::Busy).into(),
                CustomizationError::Ledger(PackagesDbError::Integrity).into(),
                CustomizationError::Ledger(PackagesDbError::ComponentConflict).into(),
                CustomizationError::FilesUnwritten(MutationFailure::definite(StorageFailure::PermissionDenied)).into(),
                CustomizationError::FilesUnwritten(MutationFailure::definite(StorageFailure::Other)).into(),
                CustomizationError::FilesUnwritten(unconfirmed()).into(),
                CustomizationError::SnapshotUnpublished.into(),
                CustomizationError::RequestGone.into(),
                CustomizationError::Supervisor(SupervisorError::Quarantined).into(),
                CustomizationError::Supervisor(SupervisorError::GenerationUnavailable).into(),
                CustomizationError::Withdrawn.into(),
                CustomizationError::Domain(ExtensionsError::Withdrawn).into(),
                CustomizationError::ConsentChanged.into(),
                CustomizationError::Ledger(PackagesDbError::ChannelRollback).into(),
                CustomizationError::Archive(ArchiveRefusal::Unsupported).into(),
                CustomizationError::WrongContent.into(),
                CustomizationError::AddressRefused.into(),
                CustomizationError::Authorization(AuthorizationFailure::Cancelled).into(),
                CustomizationError::Authorization(SignInFault::StillWanted.into()).into(),
                CustomizationError::NotSignedOut.into(),
                CustomizationError::ImportUnread(PreviewReadError::Io).into(),
                CustomizationError::ImportUnread(PreviewReadError::NotFound).into(),
                CustomizationError::Untestable.into(),
                CustomizationError::CodeNotAllowed.into(),
                CustomizationError::ProjectUnread.into(),
            ],
            vec![
                HostError::OperationRefused(clear_error(&ClearAbortReason::Cancelled)),
                HostError::OperationRefused(clear_error(&ClearAbortReason::WipeFailed)),
                HostError::OperationRefused(clear_error(&ClearAbortReason::WakesLeft)),
                ClearError::AlreadyRunning.into(),
            ],
            vec![DeepLinkError::QueueFull.into(), DeepLinkError::UnknownRoute.into()],
            vec![
                AccountError::NotSignedIn.into(),
                AccountError::ReauthRequired.into(),
                AccountError::RenewalFailed.into(),
                AccountError::PkceExpired.into(),
                AccountError::StaleEpoch.into(),
                AccountError::CredentialStore(MutationFailure::definite(StorageFailure::StorageFull)).into(),
                AccountError::CredentialStore(MutationFailure::definite(StorageFailure::Other)).into(),
                AccountError::CredentialStore(unconfirmed()).into(),
                GatewayError::BrowserFailed.into(),
            ],
            vec![
                CloudError::Unreachable.into(),
                CloudError::Refused(CloudFailure::Unauthorized).into(),
                CloudError::Refused(CloudFailure::PaymentRequired { code: None }).into(),
                CloudError::Refused(CloudFailure::RateLimited).into(),
                CloudError::Refused(CloudFailure::Forbidden).into(),
                CloudError::StaleEpoch.into(),
                CloudError::UnknownJob.into(),
                CloudError::StorageUnconfirmed.into(),
                CloudError::CorruptState.into(),
            ],
            vec![
                AutomationError::EngineOffline.into(),
                AutomationDomainError::AlreadyRunning.into_host(),
                AutomationDomainError::UnattendedUnconfirmed.into_host(),
                AutomationDomainError::BlankTask.into_host(),
                AutomationDomainError::InvalidSchedule.into_host(),
                AutomationDomainError::Storage(StorageFailure::Other).into_host(),
                AutomationDomainError::StorageUnconfirmed.into_host(),
                AutomationDomainError::CorruptState.into_host(),
                AutomationDomainError::UnknownAutomation.into_host(),
                AutomationDomainError::OfAnotherAccount(String::from("138****0000")).into_host(),
                AutomationDomainError::FilesOfAnotherAccount(String::from("138****0000")).into_host(),
            ],
            [
                FileRefusal::Gone,
                FileRefusal::NoPermission,
                FileRefusal::TooLarge,
                FileRefusal::Credentials,
                FileRefusal::Unusable,
                FileRefusal::Unread,
            ]
            .map(|why| HostError::FileRefused(RefusedFile { name: String::from("a.txt"), why }))
            .to_vec(),
            vec![
                HostError::Busy(TaskSubmitError::QueueFull),
                HostError::Busy(TaskSubmitError::WorkerStopped),
                HostError::Interrupted,
                HostError::RandomSource,
            ],
            vec![
                ControlFailure::EngineOffline.into(),
                ControlFailure::Unconfirmed.into(),
                ControlFailure::Refused.into(),
                ControlFailure::Busy.into(),
                HostError::NoChatSession,
                codepuppy_session::DomainError::UnknownSession.into(),
            ],
        ];
        for failures in domains {
            let words: std::collections::BTreeSet<&str> =
                failures.iter().map(|failure| window_error(failure).key()).collect();
            assert_eq!(words.len(), failures.len(), "{failures:?}: {words:?}");
            assert!(!words.contains(Message::AutomationRunFailed.key()), "{failures:?}");
        }
    }

    /// A memory that was changed since the user saw it: one sentence says so, and what was not done.
    #[test]
    fn a_press_on_a_memory_that_was_changed_meanwhile_says_what_stayed() {
        use codepuppy_workspace::MemoryError;
        let ended = |press| {
            let end = MemoryEnd::NotDone(press, HostError::Memory(MemoryError::Changed));
            memory_ended(&end, &I18nCatalog::new(codepuppy_ui::Locale::ZhCn))
        };
        for (press, words) in [
            (MemoryPress::Save, Message::SettingsMemoryChanged),
            (MemoryPress::Confirm, Message::SettingsMemoryChangedWaits),
            (MemoryPress::Delete, Message::SettingsMemoryChangedKept),
        ] {
            assert_eq!(ended(press), Toast::new(TOAST_KEY, ToastLook::Error, words), "{press:?}");
        }
    }

    /// What trying again does not mend never says so, and each of it has the sentence that is true for it.
    #[test]
    fn only_what_is_over_with_the_next_press_is_to_be_tried_again() {
        use codepuppy_session::ControlFailure;
        use codepuppy_workspace::MemoryError;
        let definite = MutationFailure::<StorageFailure>::definite;
        let mended: Vec<(HostError, Message)> = vec![
            (ApprovalError::RuleGone.into(), Message::AppItemChanged),
            (PermissionsError::NoFence.into_host(), Message::ApprovalFolderClosed),
            (PermissionsError::NotADirectoryTarget.into_host(), Message::ApprovalFolderClosed),
            (PermissionsError::DirectoryWriteNeedsIdentityCheck.into_host(), Message::ApprovalFolderClosed),
            (ApprovalError::ComputerUse(ComputerUseError::Unattended).into(), Message::ApprovalNotTaken),
            (ApprovalError::ComputerUse(ComputerUseError::InvalidLifetime).into(), Message::ApprovalNotTaken),
            (ApprovalError::ComputerUse(ComputerUseError::LeaseInUse).into(), Message::ApprovalNotTaken),
            (ApprovalError::ComputerUse(ComputerUseError::NoGrant).into(), Message::ApprovalNotTaken),
            (ApprovalError::ComputerUse(ComputerUseError::Expired).into(), Message::ApprovalNotTaken),
            (CustomizationError::Ledger(PackagesDbError::Tombstoned).into(), Message::AppItemChanged),
            (CustomizationError::Authorization(AuthorizationFailure::Gone).into(), Message::AppItemChanged),
            (CustomizationError::Ledger(PackagesDbError::InvalidInput).into(), Message::AppRecordRefused),
            (CustomizationError::Ledger(PackagesDbError::Constraint).into(), Message::AppRecordRefused),
            (CustomizationError::Domain(ExtensionsError::HostCodeSupervised).into(), Message::AppRecordRefused),
            (CustomizationError::NotConnected("connector sign-in").into(), Message::AppServiceMissing),
            (HostError::AccountUnavailable, Message::AppServiceMissing),
            (HostError::CloudNotConnected, Message::AppServiceMissing),
            (GatewayError::Unavailable.into(), Message::AppServiceMissing),
            (ControlFailure::Refused.into(), Message::ConversationControlRefused),
            (HostError::UnknownWindow, Message::AppItemChanged),
            (CloudError::ContractIncompatible.into(), Message::CloudAnswerUnreadable),
            (CloudError::Refused(CloudFailure::ContractIncompatible).into(), Message::CloudAnswerUnreadable),
            (
                AccountError::CredentialStore(definite(StorageFailure::KeyStoreUnavailable)).into(),
                Message::AppKeychainUnavailable,
            ),
            (AccountError::CredentialStore(definite(StorageFailure::NotAFile)).into(), Message::AppDataBlocked),
            (
                AccountError::CredentialStore(definite(StorageFailure::PermissionDenied)).into(),
                Message::AppDataNoPermission,
            ),
            (CloudError::Storage(StorageFailure::Unreadable).into(), Message::AppRecordUnreadable),
            (MemoryError::ReadFailed(StorageFailure::PermissionDenied).into(), Message::WorkspaceFileNoPermission),
            (MemoryError::ReadFailed(StorageFailure::NotAFile).into(), Message::AppDataBlocked),
            (MemoryError::NotACandidate.into(), Message::AppItemChanged),
            (MemoryError::WriteFailed(Some(definite(StorageFailure::StorageFull))).into(), Message::WorkspaceDiskFull),
        ];
        for (failure, said) in mended {
            assert_eq!(window_error(&failure), said, "{failure:?}");
        }
        let over: Vec<HostError> = vec![
            HostError::RandomSource,
            ApprovalError::NoDecisionId.into(),
            HostError::AppState(AppStateWriteError::Conflict),
            ClearError::StaleGeneration.into(),
            ClearError::WrongPhase.into(),
        ];
        for failure in over {
            assert_eq!(window_error(&failure), Message::AppOperationFailed, "{failure:?}");
        }
    }

    trait IntoHost {
        fn into_host(self) -> HostError;
    }

    impl IntoHost for PermissionsError {
        fn into_host(self) -> HostError {
            ApprovalError::from(self).into()
        }
    }

    impl IntoHost for AutomationDomainError {
        fn into_host(self) -> HostError {
            AutomationError::from(self).into()
        }
    }

    #[test]
    fn clear_stayed_names_every_part_in_one_sentence() {
        use crate::application::ClearLeftBehind;
        let stayed = HostError::ClearStayed(ClearLeftBehind {
            data: true,
            credentials: true,
            connectors: false,
            wallet: true,
            wakes: true,
        });
        for (locale, sep) in [(codepuppy_ui::Locale::ZhCn, "、"), (codepuppy_ui::Locale::EnUs, ", ")] {
            let catalog = I18nCatalog::new(locale);
            let expected_list = [
                Message::SettingsClearPartData,
                Message::SettingsClearPartCredentials,
                Message::SettingsClearPartWallet,
                Message::SettingsClearPartWakes,
            ]
            .map(|msg| catalog.text(msg))
            .join(sep);
            assert_eq!(
                failure_words(&stayed, &catalog),
                ChoiceLabel::Text(catalog.filled(Message::SettingsClearPartsStay, &expected_list))
            );
        }
    }
}
