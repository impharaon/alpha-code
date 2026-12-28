//! Purpose-keyed tokens and the redacted credential tables (writer `credential-use`).
//!
//! Every secret lives only inside [`Redacted`]. A platform token is reachable only through its
//! own [`TokenPurpose`], and the archive token is a separate purpose: an archive upload can
//! never be sent with a gateway token, nor a gateway call with the archive token.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use codepuppy_contracts::entities::CloudAuthMode;
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::storage::Unread;
use serde::{Deserialize, Serialize};

/// Platform access purposes (`TokenClaimsV1.purpose` for `token_use: platform_access`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PlatformPurposeScope {
    #[serde(rename = "model.invoke")]
    ModelInvoke,
    #[serde(rename = "cloud.dispatch")]
    CloudDispatch,
    #[serde(rename = "cloud.read")]
    CloudRead,
    #[serde(rename = "artifact.read")]
    ArtifactRead,
    #[serde(rename = "account.read")]
    AccountRead,
    #[serde(rename = "account.keys.manage")]
    AccountKeysManage,
}

impl PlatformPurposeScope {
    /// The exact purpose set of a login or renewal bundle (`ROUTE_PURPOSES`). The claim
    /// vocabulary may grow; the bundle may not.
    pub const ROUTE_BUNDLE: [Self; 5] =
        [Self::ModelInvoke, Self::CloudDispatch, Self::CloudRead, Self::ArtifactRead, Self::AccountRead];

    pub const fn wire(self) -> &'static str {
        match self {
            Self::ModelInvoke => "model.invoke",
            Self::CloudDispatch => "cloud.dispatch",
            Self::CloudRead => "cloud.read",
            Self::ArtifactRead => "artifact.read",
            Self::AccountRead => "account.read",
            Self::AccountKeysManage => "account.keys.manage",
        }
    }

    pub fn parse_wire(text: &str) -> Option<Self> {
        [
            Self::ModelInvoke,
            Self::CloudDispatch,
            Self::CloudRead,
            Self::ArtifactRead,
            Self::AccountRead,
            Self::AccountKeysManage,
        ]
        .into_iter()
        .find(|scope| scope.wire() == text)
    }
}

/// What a credential may be used for. Closed: no other purpose can hold a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TokenPurpose {
    PlatformAccess {
        scope: PlatformPurposeScope,
    },
    /// Chat archive uploads; never interchangeable with a platform token.
    ArchiveAccess,
}

impl TokenPurpose {
    pub const fn platform(scope: PlatformPurposeScope) -> Self {
        Self::PlatformAccess { scope }
    }

    pub const fn cloud_auth_mode(self) -> CloudAuthMode {
        match self {
            Self::PlatformAccess { .. } => CloudAuthMode::PlatformAccess,
            Self::ArchiveAccess => CloudAuthMode::ArchiveAccess,
        }
    }
}

/// Validation failures of credential material. No variant carries a secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum CredentialError {
    #[error("the access token is empty")]
    EmptyAccessToken,
    #[error("the refresh token is empty")]
    EmptyRefreshToken,
    #[error("the platform bundle is missing {0:?}")]
    MissingPurpose(PlatformPurposeScope),
    #[error("the platform bundle may not carry {0:?}")]
    UnexpectedPurpose(PlatformPurposeScope),
    #[error("no credential is held for {0:?}")]
    NotHeld(TokenPurpose),
    #[error("the credential for {0:?} has expired")]
    Expired(TokenPurpose),
    #[error("the provider key is empty")]
    EmptyProviderKey,
    #[error("the environment variable name is malformed")]
    EnvNameMalformed,
    #[error("the environment variable name would change how processes start or verify TLS")]
    EnvNameDenied,
    #[error("the PKCE state nonce is empty")]
    EmptyPkceNonce,
    #[error("the PKCE code verifier must be 43 to 128 unreserved characters")]
    MalformedPkceVerifier,
    #[error("the PKCE lifetime overflows the clock range")]
    PkceLifetimeOverflow,
}

/// Generation of the committed credentials; every committed sign-in or renewal increments it.
/// A caller that saw a 401 passes the generation it used, so a renewal that already completed
/// is not repeated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CredentialGeneration(u64);

impl CredentialGeneration {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(&self) -> u64 {
        self.0
    }

    pub const fn next(&self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// Counts every committed change of what models are called with: a sign-in or its end, a renewal, a
/// saved or removed provider key. Whoever holds what an earlier revision gave out asks again. Unlike
/// [`CredentialGeneration`] it moves with the provider keys, which no renewal replaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CredentialRevision(u64);

impl CredentialRevision {
    pub const fn get(&self) -> u64 {
        self.0
    }

    pub(crate) const fn next(&self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// One access token and the instant it stops being usable: by the clock of its issuer as it is issued, and by that
/// of this machine once it is held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessToken {
    pub access_token: Redacted<String>,
    pub expires_at: UtcTimestamp,
}

impl AccessToken {
    pub fn new(access_token: Redacted<String>, expires_at: UtcTimestamp) -> Result<Self, CredentialError> {
        if access_token.expose_secret().trim().is_empty() {
            return Err(CredentialError::EmptyAccessToken);
        }
        Ok(Self { access_token, expires_at })
    }

    /// Fail-closed expiry (`isTokenExpired`): usable strictly before `expires_at`.
    pub fn is_expired_at(&self, now: UtcTimestamp) -> bool {
        now >= self.expires_at
    }
}

/// Credentials issued at sign-in or renewal. Raw tokens only ever exist inside `Redacted`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuedCredentials {
    /// When they were issued. This and the ends of the tokens are told by the clock of the issuer, and the clock of
    /// this machine may show another time.
    pub issued_at: UtcTimestamp,
    /// The platform bundle: exactly [`PlatformPurposeScope::ROUTE_BUNDLE`].
    pub platform: BTreeMap<PlatformPurposeScope, AccessToken>,
    /// The archive credential, when the issuer granted one; absent means none is held.
    pub archive: Option<AccessToken>,
    pub refresh_token: Redacted<String>,
}

/// The committed credential table, keyed by purpose, plus the long-lived refresh token.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CredentialTable {
    tokens: BTreeMap<TokenPurpose, AccessToken>,
    refresh_token: Option<Redacted<String>>,
    /// When they were received, by the clock of this machine at that time.
    received_at: Option<UtcTimestamp>,
}

impl CredentialTable {
    /// Validates an issued bundle as a whole; on any error nothing is accepted. Each token is good for as long as
    /// the issuer gave it, counted from `received_at` on the clock of this machine.
    pub fn from_issued(issued: IssuedCredentials, received_at: UtcTimestamp) -> Result<Self, CredentialError> {
        let ends_at = |told: UtcTimestamp| {
            let lifetime_ms = told.epoch_millis().saturating_sub(issued.issued_at.epoch_millis());
            UtcTimestamp::from_epoch_millis(received_at.epoch_millis().saturating_add(lifetime_ms))
        };
        if issued.refresh_token.expose_secret().trim().is_empty() {
            return Err(CredentialError::EmptyRefreshToken);
        }
        if let Some(extra) = issued.platform.keys().find(|scope| !PlatformPurposeScope::ROUTE_BUNDLE.contains(scope)) {
            return Err(CredentialError::UnexpectedPurpose(*extra));
        }
        if let Some(missing) =
            PlatformPurposeScope::ROUTE_BUNDLE.into_iter().find(|scope| !issued.platform.contains_key(scope))
        {
            return Err(CredentialError::MissingPurpose(missing));
        }
        let mut tokens = BTreeMap::new();
        for (scope, token) in issued.platform {
            tokens.insert(
                TokenPurpose::platform(scope),
                AccessToken::new(token.access_token, ends_at(token.expires_at))?,
            );
        }
        if let Some(archive) = issued.archive {
            tokens.insert(
                TokenPurpose::ArchiveAccess,
                AccessToken::new(archive.access_token, ends_at(archive.expires_at))?,
            );
        }
        Ok(Self { tokens, refresh_token: Some(issued.refresh_token), received_at: Some(received_at) })
    }

    /// The token for exactly `purpose`, refused when absent or expired at `now`.
    pub fn token_for(&self, purpose: TokenPurpose, now: UtcTimestamp) -> Result<&AccessToken, CredentialError> {
        let token = self.tokens.get(&purpose).ok_or(CredentialError::NotHeld(purpose))?;
        if token.is_expired_at(now) {
            return Err(CredentialError::Expired(purpose));
        }
        Ok(token)
    }

    pub const fn refresh_token(&self) -> Option<&Redacted<String>> {
        self.refresh_token.as_ref()
    }

    pub fn purposes(&self) -> Vec<TokenPurpose> {
        self.tokens.keys().copied().collect()
    }

    pub fn holds_platform_access(&self) -> bool {
        self.tokens.keys().any(|purpose| matches!(purpose, TokenPurpose::PlatformAccess { .. }))
    }

    /// When the first of the platform tokens ends.
    pub(crate) fn platform_ends_at(&self) -> Option<UtcTimestamp> {
        let platform = self.tokens.iter().filter(|(purpose, _)| matches!(purpose, TokenPurpose::PlatformAccess { .. }));
        platform.map(|(_, token)| token.expires_at).min()
    }

    pub const fn received_at(&self) -> Option<UtcTimestamp> {
        self.received_at
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty() && self.refresh_token.is_none()
    }

    /// Every held token with its purpose, for the adapter that seals the table to storage.
    pub fn entries(&self) -> impl Iterator<Item = (TokenPurpose, &AccessToken)> {
        self.tokens.iter().map(|(purpose, token)| (*purpose, token))
    }

    /// A table read back from storage. It was a validated bundle when it was written; here every
    /// token and the refresh credential must still be non-empty, and nothing else is required
    /// (an expired token is kept: the refresh credential renews it).
    pub fn from_stored(
        tokens: BTreeMap<TokenPurpose, AccessToken>,
        refresh_token: Redacted<String>,
        received_at: Option<UtcTimestamp>,
    ) -> Result<Self, CredentialError> {
        if refresh_token.expose_secret().trim().is_empty() {
            return Err(CredentialError::EmptyRefreshToken);
        }
        let mut checked = BTreeMap::new();
        for (purpose, token) in tokens {
            checked.insert(purpose, AccessToken::new(token.access_token, token.expires_at)?);
        }
        Ok(Self { tokens: checked, refresh_token: Some(refresh_token), received_at })
    }
}

fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

/// A pending browser sign-in (PKCE S256). Persisted so a callback that cold-starts the
/// application still finds it (ADR-017); single use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PkceChallengeState {
    /// The `state` parameter sent to the authorize page; public, compared on callback.
    pub state_nonce: String,
    pub code_verifier: Redacted<String>,
    pub created_at: UtcTimestamp,
    /// `None` keeps the challenge valid until it is used or replaced.
    pub expires_at: Option<UtcTimestamp>,
}

impl PkceChallengeState {
    pub fn new(
        state_nonce: String,
        code_verifier: Redacted<String>,
        created_at: UtcTimestamp,
        lifetime_ms: Option<u32>,
    ) -> Result<Self, CredentialError> {
        if state_nonce.trim().is_empty() {
            return Err(CredentialError::EmptyPkceNonce);
        }
        let verifier = code_verifier.expose_secret().as_bytes();
        if !(43..=128).contains(&verifier.len()) || !verifier.iter().copied().all(is_unreserved) {
            return Err(CredentialError::MalformedPkceVerifier);
        }
        let expires_at = lifetime_ms
            .map(|millis| created_at.checked_add_millis(i64::from(millis)).ok_or(CredentialError::PkceLifetimeOverflow))
            .transpose()?;
        Ok(Self { state_nonce, code_verifier, created_at, expires_at })
    }

    pub fn is_expired_at(&self, now: UtcTimestamp) -> bool {
        self.expires_at.is_some_and(|expires_at| now >= expires_at)
    }
}

/// A service the user added, at the address a key of it was given for. The key goes to no other address.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ServiceAt {
    pub provider: ProviderId,
    pub address: String,
}

/// A service key staged before its endpoint entry is written to the custom-providers document.
/// Invisible to active credential queries until committed by its operation or reconciled on restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedServiceKey {
    pub service: ServiceAt,
    pub fingerprint: Sha256Digest,
    pub api_key: Redacted<String>,
}

/// Bring-your-own keys. Only whom they are for leaves this table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ByokKeyTable {
    /// Of the providers the application knows, with their addresses.
    providers: BTreeMap<ProviderId, Redacted<String>>,
    /// Of the services the user added and committed across both stores.
    services: BTreeMap<ServiceAt, Redacted<String>>,
    /// Staged service keys awaiting endpoint-document commit, keyed by operation id.
    staged: BTreeMap<u64, StagedServiceKey>,
    /// Where the store has more keys, which it could not read. This table says nothing of those.
    unread: Unread,
}

/// The trimmed key; an empty one is refused.
fn provider_key(api_key: &Redacted<String>) -> Result<Redacted<String>, CredentialError> {
    let trimmed = api_key.expose_secret().trim();
    if trimmed.is_empty() { Err(CredentialError::EmptyProviderKey) } else { Ok(Redacted::new(trimmed.to_owned())) }
}

impl ByokKeyTable {
    /// Stores the trimmed key; an empty key is refused.
    pub fn set(&mut self, provider: ProviderId, api_key: Redacted<String>) -> Result<(), CredentialError> {
        self.providers.insert(provider, provider_key(&api_key)?);
        Ok(())
    }

    pub fn remove(&mut self, provider: &ProviderId) -> bool {
        self.providers.remove(provider).is_some()
    }

    pub fn key(&self, provider: &ProviderId) -> Option<&Redacted<String>> {
        self.providers.get(provider)
    }

    pub fn configured_providers(&self) -> Vec<ProviderId> {
        self.providers.keys().cloned().collect()
    }

    /// Stores the key of a service the user added, on the terms of [`Self::set`].
    pub fn set_service(&mut self, service: ServiceAt, api_key: Redacted<String>) -> Result<(), CredentialError> {
        self.services.insert(service, provider_key(&api_key)?);
        Ok(())
    }

    /// The key that was given for `service` at its address.
    pub fn service_key(&self, service: &ServiceAt) -> Option<&Redacted<String>> {
        self.services.get(service)
    }

    /// The keys of the services the user added.
    pub fn services(&self) -> impl Iterator<Item = (&ServiceAt, &Redacted<String>)> {
        self.services.iter()
    }

    /// Forgets the keys of all services but those of `kept`.
    pub fn keep_services(&mut self, kept: &BTreeSet<ServiceAt>) {
        self.services.retain(|service, _| kept.contains(service));
    }

    /// Puts `before` back where `service` still has `stored`.
    pub fn undo_service(&mut self, service: ServiceAt, stored: &Redacted<String>, before: Option<Redacted<String>>) {
        if self.services.get(&service) == Some(stored) {
            match before {
                Some(before) => drop(self.services.insert(service, before)),
                None => drop(self.services.remove(&service)),
            }
        }
    }

    /// The same keys, of a store that could not read what is `unread`.
    #[must_use]
    pub const fn with_unread(mut self, unread: Unread) -> Self {
        self.unread = unread;
        self
    }

    /// Where keys are stored that are not in this table, because nobody could read them. Whoever writes the table
    /// leaves them there.
    pub const fn unread(&self) -> Unread {
        self.unread
    }

    /// Takes the keys of `older` this table has none for, and what `older` says is unread: it was read later.
    pub fn takes_beneath(&mut self, mut older: Self) {
        older.providers.append(&mut self.providers);
        older.services.append(&mut self.services);
        older.staged.append(&mut self.staged);
        *self = older;
    }

    /// Whether the active (committed) provider and service credentials equal `other`'s.
    pub fn active_eq(&self, other: &Self) -> bool {
        self.providers == other.providers && self.services == other.services
    }

    pub fn has_staged(&self) -> bool {
        !self.staged.is_empty()
    }

    pub fn staged_services(&self) -> impl Iterator<Item = (u64, &StagedServiceKey)> {
        self.staged.iter().map(|(op, entry)| (*op, entry))
    }

    /// Stages `api_key` for `(service, fingerprint)` under operation `op` without publishing it to active `services`.
    pub fn stage_service(
        &mut self,
        op: u64,
        service: ServiceAt,
        fingerprint: Sha256Digest,
        api_key: Redacted<String>,
    ) -> Result<(), CredentialError> {
        let api_key = provider_key(&api_key)?;
        self.staged.insert(op, StagedServiceKey { service, fingerprint, api_key });
        Ok(())
    }

    /// Stages the existing committed key of `from` under `(to, fingerprint)` for operation `op` when `from != &to`.
    pub fn stage_moved_service(&mut self, op: u64, from: &ServiceAt, to: ServiceAt, fingerprint: Sha256Digest) -> bool {
        if from == &to {
            return false;
        }
        let Some(api_key) = self.services.get(from).cloned() else { return false };
        self.staged.insert(op, StagedServiceKey { service: to, fingerprint, api_key });
        true
    }

    /// Promotes operation `op`'s staged key into active `services` and removes any superseded `replaced` address, and
    /// what an earlier operation left staged for the same service.
    pub fn commit_staged_service(&mut self, op: u64, replaced: Option<&ServiceAt>) -> bool {
        let Some(staged) = self.staged.remove(&op) else { return false };
        self.staged.retain(|other, earlier| *other > op || earlier.service != staged.service);
        if let Some(old) = replaced.filter(|old| *old != &staged.service) {
            self.services.remove(old);
        }
        self.services.insert(staged.service, staged.api_key);
        true
    }

    /// Discards operation `op`'s staged key without touching active `services`.
    pub fn abort_staged_service(&mut self, op: u64) -> bool {
        self.staged.remove(&op).is_some()
    }

    /// Reconciles staged and active service keys against the committed `(ServiceAt -> fingerprint)` map on disk.
    pub fn reconcile_services(&mut self, active: &BTreeMap<ServiceAt, Sha256Digest>) {
        for (_, staged) in std::mem::take(&mut self.staged) {
            if active.get(&staged.service) == Some(&staged.fingerprint) {
                self.services.insert(staged.service, staged.api_key);
            }
        }
        self.services.retain(|service, _| active.contains_key(service));
    }
}

/// Where the key of a provider is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeySource {
    /// The user saved it here.
    Saved,
    /// It stands in the environment, under the name the provider has for it.
    Environment,
}

/// What may be said of a key: enough for its owner to know which one it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyMark {
    pub source: KeySource,
    /// Its last four characters. One that has no more than those is told by two dots instead.
    pub end: String,
}

impl KeyMark {
    pub(crate) fn of(source: KeySource, key: &Redacted<String>) -> Self {
        let characters: Vec<char> = key.expose_secret().chars().collect();
        let end = characters.len().checked_sub(4).filter(|before| *before > 0);
        Self { source, end: end.map_or_else(|| String::from("••"), |before| characters[before..].iter().collect()) }
    }
}

/// The name a provider's key may stand under in the environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvironmentKey {
    pub provider: ProviderId,
    /// Looked up in the environment file of this data root.
    pub name: EnvSecretName,
    /// What the environment of the process had there as the application started. It goes before the file.
    pub exported: Option<Redacted<String>>,
}

/// How many of the stored keys could be read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoredKeys {
    /// All there are, or none is stored.
    #[default]
    Read,
    /// One that is missing may be among those that could not.
    PartlyRead,
    /// None: whether there are any is not known.
    Unread,
}

/// Which providers the user has a key of, and nothing of the keys themselves but their marks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ByokKeyStatus {
    pub stored: StoredKeys,
    /// The revision this is true of; a status of a lower one is out of date.
    pub revision: CredentialRevision,
    /// The providers the application knows, by display id (`deepseek`).
    pub configured: BTreeSet<ProviderId>,
    /// Of each of them which key it is.
    pub marks: BTreeMap<ProviderId, KeyMark>,
    /// Which key a service the user added has at an address.
    pub services: BTreeMap<ServiceAt, KeyMark>,
}

/// Names that load code into a starting process, switch TLS verification off or flip a
/// development switch (`env-injection-guard.ts`), plus `PATH`; compared case-insensitively.
const DENIED_ENV_NAMES: [&str; 8] = [
    "NODE_OPTIONS",
    "NODE_TLS_REJECT_UNAUTHORIZED",
    "PATH",
    "CODEPUPPY_SHOT",
    "CODEPUPPY_SHOT_DELAY",
    "CODEPUPPY_SHOT_CLICK",
    "CODEPUPPY_SHOT_SCHEME",
    "CODEPUPPY_OPEN_DIR",
];
const DENIED_ENV_PREFIXES: [&str; 3] = ["ELECTRON_", "DYLD_", "LD_"];

/// A name accepted for the secret environment file.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EnvSecretName(String);

impl EnvSecretName {
    /// Accepts any name a process environment can hold except runtime injection names.
    pub fn parse(name: &str) -> Result<Self, CredentialError> {
        if name.is_empty() || name.contains('=') || name.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
            return Err(CredentialError::EnvNameMalformed);
        }
        let upper = name.to_ascii_uppercase();
        if DENIED_ENV_NAMES.contains(&upper.as_str())
            || DENIED_ENV_PREFIXES.iter().any(|prefix| upper.starts_with(prefix))
        {
            return Err(CredentialError::EnvNameDenied);
        }
        Ok(Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for EnvSecretName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EnvSecretName({:?})", self.0)
    }
}

/// Secret values injected into engine processes by allowlisted name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllowedEnvSecrets(BTreeMap<EnvSecretName, Redacted<String>>);

impl AllowedEnvSecrets {
    pub fn set(&mut self, name: EnvSecretName, value: Redacted<String>) {
        self.0.insert(name, value);
    }

    pub fn remove(&mut self, name: &EnvSecretName) -> bool {
        self.0.remove(name).is_some()
    }

    pub fn value(&self, name: &EnvSecretName) -> Option<&Redacted<String>> {
        self.0.get(name)
    }

    pub fn names(&self) -> Vec<EnvSecretName> {
        self.0.keys().cloned().collect()
    }
}
