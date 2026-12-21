//! Account domain: identity, account epoch, endpoint routing and credential use (writers
//! `account-epoch`, `credential-use`, `endpoint-routing`). Design §4.5.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::{AccountEpoch, AccountId, CloudAuthMode};
use codepuppy_contracts::primitives::{MutationFailure, Redacted};
use codepuppy_contracts::storage::StorageFailure;

/// Immutable view published to windows; it never contains credential material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub account: Option<AccountId>,
    pub epoch: AccountEpoch,
    pub auth_mode: CloudAuthMode,
}

impl Snapshot {
    pub const fn signed_out(epoch: AccountEpoch) -> Self {
        Self { account: None, epoch, auth_mode: CloudAuthMode::None }
    }
}

/// Credentials issued at sign-in. Raw tokens only ever exist inside `Redacted`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuedCredentials {
    pub access_token: Redacted<String>,
    pub refresh_token: Redacted<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    SignedIn { account: AccountId, credentials: IssuedCredentials },
    Renewed { expected_epoch: AccountEpoch, credentials: IssuedCredentials },
    SignOut,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the account changed while the request was in flight")]
    StaleEpoch,
    #[error("credentials could not be stored")]
    CredentialStore(StorageFailure),
}

/// Credential storage the account domain owns.
pub trait Ports: Send + Sync {
    fn store_credentials(
        &self,
        epoch: AccountEpoch,
        credentials: &IssuedCredentials,
    ) -> Result<(), MutationFailure<StorageFailure>>;
    fn clear_credentials(&self, epoch: AccountEpoch) -> Result<(), MutationFailure<StorageFailure>>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn credentials_never_print_their_tokens() {
        let credentials = IssuedCredentials {
            access_token: Redacted::new(String::from("access-123")),
            refresh_token: Redacted::new(String::from("refresh-456")),
        };
        let shown = format!("{:?}", Command::Renewed { expected_epoch: AccountEpoch::new(1), credentials });
        assert!(!shown.contains("access-123") && !shown.contains("refresh-456"), "{shown}");
    }

    #[test]
    fn signed_out_snapshot_has_no_identity() {
        assert_eq!(Snapshot::signed_out(AccountEpoch::new(4)).account, None);
    }
}
