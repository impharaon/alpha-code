//! Recovery actions for the closed model reason sets, as frozen in the recovery table
//! (`scripts/native-architecture/baseline/recovery.json`, sections `SelectedVerdict` and
//! `PreflightBlockReason`). Pages show the action; they never derive it from copy.

use codepuppy_contracts::models::{PreflightBlockReason, SelectedInvalidReason};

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
