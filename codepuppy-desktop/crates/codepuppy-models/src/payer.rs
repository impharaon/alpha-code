//! Who pays for what a model answers. Nobody but the user changes that.

use codepuppy_contracts::models::ProviderId;

use crate::custom_providers::PLATFORM_PROVIDER_ID;

/// Who pays for what runs on a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Payer {
    /// The balance of the account with Code Puppy.
    Platform,
    /// The user, with a key or a service of their own.
    User,
}

impl Payer {
    pub fn of(provider: &ProviderId) -> Self {
        if provider.as_str() == PLATFORM_PROVIDER_ID { Self::Platform } else { Self::User }
    }
}

/// Whether a model of `named` counts in a chat that runs on one of `chat` when somebody else than the user names
/// it: the model that works, an extension, a project. It does as long as the same one pays. A model the user
/// chose needs no leave.
pub fn suggestion_counts(chat: &ProviderId, named: &ProviderId) -> bool {
    Payer::of(chat) == Payer::of(named)
}
