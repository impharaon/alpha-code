//! Account domain: identity, account epoch, endpoint routing and credential use (writers
//! `account-epoch`, `credential-use`, `endpoint-routing`). Design §4.5.
//!
//! [`environments`] holds the locked `EnvironmentsV1` registry and the four-tier endpoint
//! resolver; [`claims`] the typed account models; [`overview`] what the account has, for display;
//! [`credentials`] the purpose-keyed, redacted credential tables; [`service`] the
//! [`AccountService`] state machine with the account-epoch fence and the single-flight renewal
//! coalescer, and `renewal` when credentials are renewed ahead of their end; [`gateway`] the sign-in network need
//! ([`AccountGateway`]) and the PKCE encoding; [`sealing`] the key-store need
//! ([`CredentialSealer`]). The domain performs no I/O: time comes from a `ClockPort`, every
//! durable write goes through [`Ports`], and `codepuppy-platform` implements the two needs.
#![forbid(unsafe_code)]

pub mod claims;
pub mod credentials;
pub mod environments;
pub mod gateway;
pub mod overview;
pub mod reads;
mod renewal;
pub mod sealing;
pub mod service;
pub mod wallet_flow;

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{AccountEpoch, AccountId, CloudAuthMode};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::{MutationFailure, Redacted, Sha256Digest};
use codepuppy_contracts::storage::{Confidentiality, StorageFailure};

pub use claims::{
    AccountIdentity, AccountStatusV1, AccountSummaryV1, ClaimScope, ClaimsError, MembershipState, PlanStatus, PlanTier,
    TokenClaimsV1,
};
pub use credentials::{
    AccessToken, AllowedEnvSecrets, ByokKeyStatus, ByokKeyTable, ChangedKeys, CredentialError, CredentialGeneration,
    CredentialRevision, CredentialTable, EnvSecretName, EnvironmentKey, HeldKey, IssuedCredentials, KeyMark, KeySource,
    KeyStanding, PkceChallengeState, PlatformPurposeScope, ServiceAt, StagedServiceKey, StoredKeys, TokenPurpose,
};
pub use environments::{
    DiscoveredEndpoints, Edition, EndpointError, EndpointInputs, EndpointKey, EndpointSet, EndpointSource, EndpointUrl,
    EnvironmentTier, EnvironmentsError, EnvironmentsV1, GITHUB_RELAY_HOST, ModelRoute, ProcessEndpointOverrides,
    RegistryPolicy, RouteMode, RouteSelection,
};
pub use gateway::{
    AccountGateway, GatewayError, NONCE_BYTES, UnavailableAccountGateway, VERIFIER_BYTES, WalletSession, base64url,
    code_challenge,
};
pub use overview::{AccountOverview, ActivePlan, QuotaWindow};
pub use sealing::{CredentialSealer, SealError, UnavailableSealer};
pub use service::{
    AccountOrigin, AccountReading, AccountService, Applied, CredentialLease, ModelAccess, PkceCallback, PkceExchange,
    PlatformModels, RefreshFailure, RenewalAction, RenewalOutcome, RenewalSettlement, RenewalTicketId, RestoredAccount,
    SignInChange, SignInGrant, SignInLeft, SignInOutcome, SignInStanding, StoredAuth, StoredKeysReader,
};

/// Authentication state of the current identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthState {
    SignedOut,
    SignedIn,
    /// The issuer refused the refresh credential: the identity is still shown, its tokens are
    /// gone, and only a new sign-in restores platform access. BYOK keys are untouched.
    ReauthRequired,
}

/// Immutable view published to windows; it never contains credential material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub account: Option<AccountId>,
    pub epoch: AccountEpoch,
    pub auth_mode: CloudAuthMode,
    pub auth_state: AuthState,
    /// The account's edition when known; endpoint resolution falls back to the registry's.
    pub edition: Option<Edition>,
    pub credential_generation: CredentialGeneration,
    pub configured_purposes: Vec<TokenPurpose>,
    pub byok_providers: Vec<ProviderId>,
    pub env_variable_names: Vec<EnvSecretName>,
    pub summary: Option<AccountSummaryV1>,
    pub sign_in_pending: bool,
}

impl Snapshot {
    pub const fn signed_out(epoch: AccountEpoch) -> Self {
        Self {
            account: None,
            epoch,
            auth_mode: CloudAuthMode::None,
            auth_state: AuthState::SignedOut,
            edition: None,
            credential_generation: CredentialGeneration::new(0),
            configured_purposes: Vec::new(),
            byok_providers: Vec::new(),
            env_variable_names: Vec::new(),
            summary: None,
            sign_in_pending: false,
        }
    }
}

/// Synchronous requests applied by [`AccountService::apply`]. Sign-in and renewal are
/// two-phase (they wait on the network) and have their own methods.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    SignOut,
    SetByokKey {
        provider: ProviderId,
        api_key: Redacted<String>,
    },
    RemoveByokKey {
        provider: ProviderId,
    },
    /// Stores the key of a service the user added, for that address and no other. A key it has at another one
    /// stays until [`Self::KeepServiceKeys`]: the service may still be stored with that address.
    SetServiceKey {
        service: ServiceAt,
        api_key: Redacted<String>,
    },
    /// The service was not stored with the key `stored`: `before` is its key again, unless it has another by now.
    UndoServiceKey {
        service: ServiceAt,
        stored: Redacted<String>,
        before: Option<Redacted<String>>,
    },
    /// Forgets the keys of all services but these.
    KeepServiceKeys(BTreeSet<ServiceAt>),
    /// Stages a new or moved service key on disk under `op` without exposing it before the endpoint document commits.
    StageServiceKey {
        op: u64,
        service: ServiceAt,
        fingerprint: Sha256Digest,
        api_key: Option<Redacted<String>>,
        move_from: Option<ServiceAt>,
    },
    /// Promotes operation `op`'s staged service key into active `services`, dropping any superseded `replaced` address.
    CommitStagedServiceKey {
        op: u64,
        replaced: Option<ServiceAt>,
    },
    /// Aborts operation `op`'s staged service key without touching active `services`.
    AbortStagedServiceKey {
        op: u64,
    },
    /// Reconciles staged and active service keys against committed `(ServiceAt -> fingerprint)` entries on disk.
    ReconcileServiceKeys(BTreeMap<ServiceAt, Sha256Digest>),
    /// Account status fetched under `expected_epoch`; a stale epoch is dropped.
    RecordAccountStatus {
        expected_epoch: AccountEpoch,
        status: AccountStatusV1,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the account changed while the request was in flight")]
    StaleEpoch,
    #[error("credentials could not be stored")]
    CredentialStore(MutationFailure<StorageFailure>),
    #[error("no signed-in account holds a refresh credential")]
    NotSignedIn,
    #[error("no sign-in is pending")]
    PkceMissing,
    #[error("the sign-in callback does not belong to the pending sign-in")]
    PkceStateMismatch,
    #[error("the pending sign-in expired")]
    PkceExpired,
    #[error("the renewal ticket is not open")]
    UnknownRenewalTicket,
    #[error("the credential could not be renewed now; the current one is kept")]
    RenewalFailed,
    #[error("the issuer no longer accepts this sign-in; the user has to sign in again")]
    ReauthRequired,
    #[error(transparent)]
    Gateway(#[from] GatewayError),
    #[error(transparent)]
    Credential(#[from] CredentialError),
    #[error(transparent)]
    Endpoints(#[from] EnvironmentsError),
}

/// The four credential files this domain owns. Paths are resolved by `codepuppy-storage` from
/// [`CredentialSlot::layout_key`]; this crate never names a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CredentialSlot {
    Auth,
    Pkce,
    ByokKeys,
    EnvAllowlist,
}

/// The authority that commits a slot (`layoutOwners` in the architecture baseline).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CredentialWriter {
    AccountEpoch,
    CredentialUse,
}

impl CredentialSlot {
    pub const ALL: [Self; 4] = [Self::Auth, Self::Pkce, Self::ByokKeys, Self::EnvAllowlist];

    pub const fn layout_key(self) -> LayoutKey {
        match self {
            Self::Auth => LayoutKey::Auth,
            Self::Pkce => LayoutKey::Pkce,
            Self::ByokKeys => LayoutKey::ByokKeys,
            Self::EnvAllowlist => LayoutKey::EnvFile,
        }
    }

    pub const fn writer(self) -> CredentialWriter {
        match self {
            Self::Auth | Self::Pkce => CredentialWriter::AccountEpoch,
            Self::ByokKeys | Self::EnvAllowlist => CredentialWriter::CredentialUse,
        }
    }

    pub const fn confidentiality(self) -> Confidentiality {
        Confidentiality::OwnerOnly
    }
}

/// One durable credential write.
#[derive(Clone, Copy, Debug)]
pub enum CredentialRecord<'a> {
    /// The signed-in identity with its tokens, so a cold start restores the same account.
    Auth {
        epoch: AccountEpoch,
        identity: Option<&'a AccountIdentity>,
        edition: Option<Edition>,
        table: &'a CredentialTable,
    },
    Pkce(&'a PkceChallengeState),
    ByokKeys(&'a ByokKeyTable),
}

impl CredentialRecord<'_> {
    pub const fn slot(&self) -> CredentialSlot {
        match self {
            Self::Auth { .. } => CredentialSlot::Auth,
            Self::Pkce(_) => CredentialSlot::Pkce,
            Self::ByokKeys(_) => CredentialSlot::ByokKeys,
        }
    }
}

/// Outcome of a durable credential write.
pub type Persisted = Result<(), MutationFailure<StorageFailure>>;

/// Credential storage the account domain owns. It only writes; `Any` lets whoever assembles the host
/// recognise the store it handed in and read it back ([`AccountService::read_stored_keys_with`]).
pub trait Ports: Any + Send + Sync {
    /// Atomically replaces the record's slot.
    fn store(&self, record: CredentialRecord<'_>) -> Persisted;
    /// Removes the slot; removing an absent slot succeeds.
    fn clear(&self, slot: CredentialSlot) -> Persisted;
    /// Notes apart from the slot that the sign-in which lies there now is over, for one that could not be removed. It is
    /// about no other one, whatever epochs they have; the next one gets `epoch` or a later one. The note goes with it, or
    /// with the next one that is stored.
    fn note_sign_in_over(&self, epoch: AccountEpoch) -> Persisted;
    /// Keeps the last accepted login discovery for the next start (a rebuildable cache, not a
    /// credential). Best effort: the in-memory discovery stays authoritative when this fails.
    fn store_discovery(&self, discovery: &DiscoveredEndpoints) -> Persisted;
}

#[cfg(test)]
mod tests;
