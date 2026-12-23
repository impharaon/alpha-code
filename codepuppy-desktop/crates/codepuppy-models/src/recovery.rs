//! Recovery actions for the closed model reason sets, as frozen in the recovery table
//! (`scripts/native-architecture/baseline/recovery.json`, sections `SelectedVerdict` and
//! `PreflightBlockReason`). Pages show the action; they never derive it from copy.

use codepuppy_contracts::models::{PreflightBlockReason, SelectedInvalidReason, SendBlockReason};

/// What the user is offered for an unusable selection or a blocked send.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModelRecoveryAction {
    ShowAccountState,
    ShowExistingBillingEntry,
    KeepSelectionShowUnavailable,
    WaitForEngineFacts,
    PromptLoginKeepInput,
    GuideLoginOrByokSetup,
    KeepSelectionExplainUnregistered,
}

impl ModelRecoveryAction {
    /// Wire name used by the recovery table.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ShowAccountState => "show-account-state",
            Self::ShowExistingBillingEntry => "show-existing-billing-entry",
            Self::KeepSelectionShowUnavailable => "keep-selection-show-unavailable",
            Self::WaitForEngineFacts => "wait-for-engine-facts",
            Self::PromptLoginKeepInput => "prompt-login-keep-input",
            Self::GuideLoginOrByokSetup => "guide-login-or-byok-setup",
            Self::KeepSelectionExplainUnregistered => "keep-selection-explain-unregistered",
        }
    }
}

/// The page where the user can do something about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RecoveryPage {
    /// The account and what it can pay for.
    Account,
    SignIn,
}

impl ModelRecoveryAction {
    /// Where the action leads. A reason nothing on another page can change (an engine that is
    /// starting, a model that is gone) leads nowhere.
    pub const fn page(self) -> Option<RecoveryPage> {
        match self {
            Self::ShowAccountState | Self::ShowExistingBillingEntry => Some(RecoveryPage::Account),
            Self::PromptLoginKeepInput | Self::GuideLoginOrByokSetup => Some(RecoveryPage::SignIn),
            Self::KeepSelectionShowUnavailable | Self::WaitForEngineFacts | Self::KeepSelectionExplainUnregistered => {
                None
            }
        }
    }
}

/// Recovery for a kept selection that is not currently usable.
pub const fn selected_recovery(reason: SelectedInvalidReason) -> ModelRecoveryAction {
    match reason {
        SelectedInvalidReason::NeedsLogin => ModelRecoveryAction::ShowAccountState,
        SelectedInvalidReason::NeedsCredit => ModelRecoveryAction::ShowExistingBillingEntry,
        SelectedInvalidReason::ProviderGone => ModelRecoveryAction::KeepSelectionShowUnavailable,
    }
}

/// Recovery for a blocked send.
pub const fn preflight_recovery(reason: PreflightBlockReason) -> ModelRecoveryAction {
    match reason {
        PreflightBlockReason::NotReady => ModelRecoveryAction::WaitForEngineFacts,
        PreflightBlockReason::PlatformNeedsLogin => ModelRecoveryAction::PromptLoginKeepInput,
        PreflightBlockReason::NothingUsable => ModelRecoveryAction::GuideLoginOrByokSetup,
        PreflightBlockReason::ByokNotRegistered => ModelRecoveryAction::KeepSelectionExplainUnregistered,
    }
}

/// Recovery for a blocked send, whichever predicate blocks it. Without any model there is nothing to
/// recover.
pub const fn send_recovery(reason: SendBlockReason) -> Option<ModelRecoveryAction> {
    match reason {
        SendBlockReason::Selected(reason) => Some(selected_recovery(reason)),
        SendBlockReason::Preflight(reason) => Some(preflight_recovery(reason)),
        SendBlockReason::NoModel => None,
    }
}
