//! The account state machine (writer `account-epoch`; AC-13).
//!
//! All state sits behind one lock, so a check and its commit are a single step: an epoch bump,
//! the removal of the previous identity's tokens, discovery and open renewals happen together.
//! Network work is two-phase. The service hands out what the adapter needs (a PKCE exchange, a
//! renewal ticket) and commits the adapter's result only while the epoch it was issued under is
//! still current. A result from an earlier epoch is refused with [`DomainError::StaleEpoch`]
//! and never touches the new identity's credentials.
//!
//! Renewal is single-flight per `(AccountEpoch, TokenPurpose)`: the first caller to report an
//! expiry or 401 receives [`RenewalAction::Initiate`] and is the only one to call the issuer;
//! everyone else joins its ticket. A caller still holding a credential generation older than the
//! committed one is told the renewal already happened. [`AccountService::renew`] runs the whole
//! exchange for a caller that can wait: it asks the issuer or waits for the one who does.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::{AccountEpoch, AccountId, CloudAuthMode};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Redacted, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::settings::EndpointOverridesV1;
use codepuppy_contracts::storage::StorageFailure;

use crate::claims::{AccountIdentity, AccountStatusV1, AccountSummaryV1};
use crate::credentials::{
    AccessToken, AllowedEnvSecrets, ByokKeyStatus, ByokKeyTable, CredentialError, CredentialGeneration,
    CredentialRevision, CredentialTable, EnvSecretName, EnvironmentKey, IssuedCredentials, KeyMark, KeySource,
    PkceChallengeState, PlatformPurposeScope, ServiceAt, StoredKeys, TokenPurpose,
};
use crate::environments::{
    DiscoveredEndpoints, Edition, EndpointInputs, EndpointUrl, EnvironmentTier, EnvironmentsV1,
    ProcessEndpointOverrides, RouteSelection,
};
use crate::gateway::{
    AccountGateway, GatewayError, NONCE_BYTES, VERIFIER_BYTES, WalletSession, base64url, code_challenge,
};
use crate::renewal::RenewalPlan;
use crate::{AuthState, Command, CredentialRecord, CredentialSlot, DomainError, Persisted, Ports, Snapshot};

/// Longest wait for a renewal another caller runs. Its request has a shorter deadline.
const RENEWAL_WAIT: Duration = Duration::from_secs(120);

/// What a completed code exchange delivers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignInGrant {
    pub identity: AccountIdentity,
    pub edition: Option<Edition>,
    pub credentials: IssuedCredentials,
    /// Endpoints announced by the token response; `None` keeps the last accepted discovery.
    pub discovery: Option<DiscoveredEndpoints>,
}

/// The signed-in identity read back from the auth slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredAuth {
    /// The epoch the record was written under.
    pub epoch: AccountEpoch,
    pub identity: AccountIdentity,
    pub edition: Option<Edition>,
    pub table: CredentialTable,
}

/// Everything read back from storage at a cold start. Absent or unreadable records are `None`
/// or empty: a cold start never fails because a record is missing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoredAccount {
    pub auth: Option<StoredAuth>,
    /// Which epoch the next sign-in was to get at the least, as one was noted to be over
    /// ([`crate::Ports::note_sign_in_over`]).
    pub over_before: Option<AccountEpoch>,
    /// Whether the stored sign-in is the one that was noted to be over.
    pub auth_is_over: bool,
    pub pending_sign_in: Option<PkceChallengeState>,
    pub byok: ByokKeyTable,
    pub env_secrets: AllowedEnvSecrets,
    pub discovery: Option<DiscoveredEndpoints>,
    /// Which records are there and could not be read. They stay as they are.
    pub unreadable: Vec<LayoutKey>,
}

/// A stored sign-in that is over and could not be removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInLeft {
    /// It is noted: no later start takes it up.
    Noted,
    /// Nor could that be written, so the next start may.
    Unnoted,
}

/// The browser callback of a pending sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PkceCallback {
    pub state_nonce: String,
    pub code: Redacted<String>,
}

/// Single-use material for the code exchange; the pending sign-in is consumed when it is issued.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PkceExchange {
    pub expected_epoch: AccountEpoch,
    pub code: Redacted<String>,
    pub code_verifier: Redacted<String>,
}

/// How the current account epoch came to be, so wallet storage knows whether to resume or start clean.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountOrigin {
    Nobody,
    Restored(AccountId),
    SignedIn(AccountId),
}

/// Who is signed in, as every window says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInStanding {
    /// Nobody looked at what is stored of it yet: that is not nobody.
    Reading,
    Nobody,
    /// Nobody, as what is stored of it could not be read.
    Unread,
    /// Nobody yet: a sign-in is open in the browser under `nonce`. `is_unread` as [`Self::Unread`] has it.
    Pending {
        nonce: String,
        is_unread: bool,
    },
    /// Somebody is, also who has to sign in again.
    SignedIn,
}

/// Atomic point-in-time reading of the account state needed to project a frame or judge a press.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountReading {
    pub snapshot: Snapshot,
    pub standing: SignInStanding,
    pub chosen_edition: Edition,
}

/// A browser sign-in or sign-out step run off the UI frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInChange {
    Start {
        attempt: u64,
        edition: Edition,
        verifier_bytes: [u8; VERIFIER_BYTES],
        nonce_bytes: [u8; NONCE_BYTES],
        lifetime_ms: Option<u32>,
    },
    Cancel,
    /// Removes the persisted PKCE slot for a sign-in attempt already revoked in memory, leaving any newer attempt untouched.
    ClearCancelled(u64),
    /// Signs out the account of `shown`; an account that replaced it meanwhile is left alone.
    SignOut(AccountEpoch),
    Callback(PkceCallback),
}

/// What [`AccountService::change_sign_in`] settled on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInOutcome {
    Started { nonce: String },
    Cancelled,
    SignedOut { left: Option<SignInLeft> },
    SignedIn { epoch: AccountEpoch, persisted: Persisted },
}

/// A committed change and the outcome of its durable write. The in-memory state is committed
/// even when the write failed (tokens the issuer already rotated must not be dropped).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub snapshot: Snapshot,
    pub persisted: Persisted,
}

/// A credential handed to an adapter, with the identity and generation it belongs to. A 401 on
/// this token is reported with exactly this epoch and generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialLease {
    pub epoch: AccountEpoch,
    pub generation: CredentialGeneration,
    pub purpose: TokenPurpose,
    pub token: AccessToken,
}

/// The platform's model proxy and the credential it takes. One is of no use without the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformModels {
    pub base_url: EndpointUrl,
    /// `None` once it has ended: the next one is on its way.
    pub credential: Option<Redacted<String>>,
}

/// What an engine of one account calls models with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelAccess {
    /// `None` while the account holds no credential for models.
    pub platform: Option<PlatformModels>,
    /// The user's own key of each provider the application knows that has one.
    pub provider_keys: Vec<(ProviderId, Redacted<String>)>,
    /// The key of each service the user added, with the address it is for.
    pub service_keys: Vec<(ServiceAt, Redacted<String>)>,
}

/// Identifier of one open renewal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RenewalTicketId(u64);

impl RenewalTicketId {
    pub const fn get(&self) -> u64 {
        self.0
    }
}

/// What a caller that hit an expiry or 401 must do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenewalAction {
    /// Call the issuer once with this refresh credential, then settle the ticket.
    Initiate { ticket_id: RenewalTicketId, refresh_token: Redacted<String> },
    /// Another caller is already renewing; wait for its ticket to settle.
    JoinExisting { ticket_id: RenewalTicketId },
    /// The credential the caller used has already been replaced; read the current one.
    AlreadyRenewed { generation: CredentialGeneration },
}

/// Why the issuer did not renew.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RefreshFailure {
    /// The refresh credential is dead (revoked, or rotated elsewhere): re-authentication needed.
    InvalidGrant,
    /// The issuer answered but the bundle was unusable; the current tokens are kept.
    UnusableResponse,
}

/// The adapter's result for an initiated renewal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenewalOutcome {
    Renewed { credentials: IssuedCredentials, discovery: Option<DiscoveredEndpoints> },
    Failed(MutationFailure<RefreshFailure>),
}

/// How a settled ticket changed the state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenewalSettlement {
    Committed {
        generation: CredentialGeneration,
        persisted: Persisted,
    },
    /// Nothing changed; the current credentials stay (ambiguous or unusable outcome).
    Retained,
    /// A definite refusal: a new epoch began, the tokens were dropped, the identity is kept.
    ReauthRequired {
        epoch: AccountEpoch,
        persisted: Persisted,
    },
}

struct State {
    epoch: AccountEpoch,
    restored_epoch: Option<AccountEpoch>,
    identity: Option<AccountIdentity>,
    auth: AuthState,
    auth_known: bool,
    edition: Option<Edition>,
    chosen_edition: Edition,
    credentials: CredentialTable,
    /// What is still stored of a sign-in that is over.
    left: Option<SignInLeft>,
    generation: CredentialGeneration,
    revision: CredentialRevision,
    discovery: Option<DiscoveredEndpoints>,
    discovery_known: bool,
    pkce: Option<PkceChallengeState>,
    pkce_known: bool,
    /// Monotonic counter of sign-in attempts minted up to now.
    next_sign_in_attempt: u64,
    /// Highest sign-in attempt revoked by cancel or epoch end; any attempt `<=` this opens no browser and accepts nothing.
    revoked_sign_in_up_to: u64,
    /// Attempt identifier of the currently active `pkce` challenge or in-flight `accepted_exchange`.
    active_sign_in_attempt: u64,
    /// `(attempt, verifier)` of the callback currently being exchanged, cleared if cancelled or superseded.
    accepted_exchange: Option<(u64, String)>,
    byok: ByokKeyTable,
    /// Whether `byok` stands for what is stored: the stored keys were taken over, or this run stored or
    /// cleared them itself. Until then an empty table says nothing about the stored one.
    byok_known: bool,
    /// The store refused what `byok` says last: it still has what was there before.
    byok_behind: bool,
    /// Since when every credential is gone, if the user had them all removed.
    forgotten: Option<AccountEpoch>,
    env_secrets: AllowedEnvSecrets,
    env_known: bool,
    /// Under which names of the environment the key of a provider may stand.
    environment_keys: Vec<EnvironmentKey>,
    /// Which stored records nobody could read at the start.
    unreadable: Vec<LayoutKey>,
    status: Option<AccountStatusV1>,
    /// The renewal that is open. It brings every credential of the account anew, and the issuer takes the refresh
    /// credential once: there is no second one beside it.
    renewal: Option<RenewalTicketId>,
    next_ticket: u64,
    /// When the credentials are renewed although nobody was refused.
    plan: RenewalPlan,
    /// Since when the credentials are held, on both clocks.
    held_since: (UtcTimestamp, MonotonicInstant),
}

impl State {
    fn revoke_attempts(&mut self) -> u64 {
        self.next_sign_in_attempt = self.next_sign_in_attempt.saturating_add(1);
        self.revoked_sign_in_up_to = self.next_sign_in_attempt;
        self.active_sign_in_attempt = 0;
        self.pkce = None;
        self.pkce_known = true;
        self.accepted_exchange = None;
        self.revoked_sign_in_up_to
    }

    /// Begins a new epoch: every token, status and open renewal of the previous identity is
    /// dropped in the same step. BYOK keys, environment secrets and the last login discovery are
    /// kept (the desktop baseline keeps discovery until a later token response replaces it).
    fn next_epoch(&mut self) -> bool {
        let had_pkce = self.pkce.is_some();
        self.revoke_attempts();
        self.epoch = self.epoch.next();
        self.restored_epoch = None;
        self.revision = self.revision.next();
        self.credentials = CredentialTable::default();
        self.status = None;
        self.renewal = None;
        self.plan = RenewalPlan::default();
        had_pkce
    }

    /// Holds the credentials of `table`, received at `now`.
    fn hold(&mut self, table: CredentialTable, now: (UtcTimestamp, MonotonicInstant)) {
        self.held_since = now;
        self.plan.issued(now.0, table.platform_ends_at());
        self.credentials = table;
        self.generation = self.generation.next();
    }

    /// Takes over the provider keys read from storage. They may have been read before an edit or a clear of
    /// this run, which then stands, also when it left no key.
    fn take_stored_keys(&mut self, stored: ByokKeyTable) {
        // Finding none decides nothing: a staged start restores nothing first and reads the files later.
        if !self.byok_known && stored != ByokKeyTable::default() {
            self.byok = stored;
            self.byok_known = true;
            self.revision = self.revision.next();
        }
    }

    /// Takes in what is `stored` now: some of it could not be read before.
    fn take_more_keys(&mut self, stored: ByokKeyTable) {
        let before = self.byok.clone();
        self.byok.takes(stored);
        if !self.byok.active_eq(&before) {
            self.revision = self.revision.next();
        }
    }

    /// Makes `secrets` those of the environment file. One no provider is called with changes nothing for models.
    fn take_env_secrets(&mut self, secrets: AllowedEnvSecrets) {
        let before = std::mem::replace(&mut self.env_secrets, secrets);
        let mut names = self.environment_keys.iter().map(|named| &named.name);
        if names.any(|name| before.value(name) != self.env_secrets.value(name)) {
            self.revision = self.revision.next();
        }
    }

    /// The key of every provider that has one. A saved one goes before one of the environment.
    fn provider_keys(&self) -> BTreeMap<ProviderId, (KeySource, &Redacted<String>)> {
        let of_environment = self.environment_keys.iter().filter_map(|named| {
            let key = named.exported.as_ref().or_else(|| self.env_secrets.value(&named.name))?;
            let is_there = !key.expose_secret().trim().is_empty();
            is_there.then(|| (named.provider.clone(), (KeySource::Environment, key)))
        });
        let mut keys: BTreeMap<_, _> = of_environment.collect();
        let saved = self.byok.configured_providers().into_iter();
        keys.extend(saved.filter_map(|provider| {
            let key = self.byok.key(&provider)?;
            Some((provider, (KeySource::Saved, key)))
        }));
        keys
    }

    /// Whom the user has a key of: of the providers the application knows, and of the services they added.
    fn keyed(&self) -> Vec<ProviderId> {
        let services = self.byok.services().map(|(service, _)| service.provider.clone());
        self.provider_keys().into_keys().chain(services).collect::<BTreeSet<_>>().into_iter().collect()
    }

    /// See [`AccountService::is_sign_in_unread`].
    fn is_sign_in_unread(&self) -> bool {
        !self.auth_known && self.unreadable.contains(&LayoutKey::Auth)
    }

    /// Who is signed in by what was read. Whoever is there goes before a sign-in that is open, and that before nobody.
    fn standing(&self) -> SignInStanding {
        let is_unread = self.is_sign_in_unread();
        match (&self.identity, &self.pkce) {
            (Some(_), _) => SignInStanding::SignedIn,
            (None, Some(pending)) => SignInStanding::Pending { nonce: pending.state_nonce.clone(), is_unread },
            (None, None) if is_unread => SignInStanding::Unread,
            (None, None) => SignInStanding::Nobody,
        }
    }

    fn snapshot(&self, other_edition: Edition) -> Snapshot {
        let auth_mode = if self.auth == AuthState::SignedIn && self.credentials.holds_platform_access() {
            CloudAuthMode::PlatformAccess
        } else {
            CloudAuthMode::None
        };
        let edition = self.edition.unwrap_or(other_edition);
        Snapshot {
            account: self.identity.as_ref().map(|identity| identity.account_id.clone()),
            epoch: self.epoch,
            auth_mode,
            auth_state: self.auth,
            edition: self.edition,
            credential_generation: self.generation,
            configured_purposes: self.credentials.purposes(),
            byok_providers: self.keyed(),
            env_variable_names: self.env_secrets.names(),
            summary: self
                .identity
                .as_ref()
                .map(|identity| AccountSummaryV1::project(identity, edition, self.status.as_ref())),
            sign_in_pending: self.pkce.is_some(),
        }
    }
}

/// Reads the stored provider keys back from the ports they are written through; an error when some may be stored that
/// cannot be read now.
pub type StoredKeysReader = fn(&dyn Ports) -> Result<ByokKeyTable, StorageFailure>;

/// Owns the account state of one application instance.
pub struct AccountService {
    ports: Box<dyn Ports>,
    stored_keys: OnceLock<StoredKeysReader>,
    clock: Box<dyn ClockPort>,
    registry: EnvironmentsV1,
    tier: EnvironmentTier,
    state: Mutex<State>,
    /// Signalled when an open renewal ended, by its result or by an account change.
    settled: Condvar,
}

/// A renewal this caller initiated. Dropped unsettled, it is settled as unknown, so nobody waits
/// for a caller that is gone.
struct OpenRenewal<'a> {
    service: &'a AccountService,
    ticket: RenewalTicketId,
    epoch: AccountEpoch,
    open: bool,
}

impl OpenRenewal<'_> {
    fn settle(mut self, outcome: RenewalOutcome) -> Result<RenewalSettlement, DomainError> {
        self.open = false;
        self.service.settle_renewal(self.ticket, self.epoch, outcome)
    }
}

impl Drop for OpenRenewal<'_> {
    fn drop(&mut self) {
        if self.open {
            self.service.settle_renewal(self.ticket, self.epoch, unanswered()).ok();
        }
    }
}

/// The issuer was not asked, or did not answer: the current credentials stay.
fn unanswered() -> RenewalOutcome {
    RenewalOutcome::Failed(MutationFailure::Ambiguous {
        correlation_id: String::new(),
        cause: AmbiguousCause::Transport,
    })
}

impl AccountService {
    pub fn new(
        ports: Box<dyn Ports>,
        clock: Box<dyn ClockPort>,
        registry: EnvironmentsV1,
        tier: EnvironmentTier,
        epoch: AccountEpoch,
    ) -> Self {
        Self {
            ports,
            stored_keys: OnceLock::new(),
            clock,
            registry,
            tier,
            state: Mutex::new(State {
                epoch,
                restored_epoch: None,
                identity: None,
                auth: AuthState::SignedOut,
                auth_known: false,
                edition: None,
                chosen_edition: Edition::Cn,
                credentials: CredentialTable::default(),
                left: None,
                generation: CredentialGeneration::default(),
                revision: CredentialRevision::default(),
                discovery: None,
                discovery_known: false,
                pkce: None,
                pkce_known: false,
                next_sign_in_attempt: 0,
                revoked_sign_in_up_to: 0,
                active_sign_in_attempt: 0,
                accepted_exchange: None,
                byok: ByokKeyTable::default(),
                byok_known: false,
                byok_behind: false,
                forgotten: None,
                env_secrets: AllowedEnvSecrets::default(),
                env_known: false,
                environment_keys: Vec::new(),
                unreadable: Vec::new(),
                status: None,
                renewal: None,
                next_ticket: 0,
                plan: RenewalPlan::default(),
                held_since: (UtcTimestamp::from_epoch_millis(0), MonotonicInstant::from_nanos(0)),
            }),
            settled: Condvar::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn both_clocks(&self) -> (UtcTimestamp, MonotonicInstant) {
        (self.clock.now_utc(), self.clock.monotonic())
    }

    /// The time the ends of the credentials that are held are compared with. The clock of the machine can be set
    /// back while they are held, and the other one stands still while it sleeps: whichever says that more time has
    /// passed since their receipt counts.
    fn time_for(&self, state: &State) -> UtcTimestamp {
        let ((now, instant), (since, held)) = (self.both_clocks(), state.held_since);
        let passed_ms = i64::try_from(instant.saturating_elapsed_since(held) / 1_000_000).unwrap_or(i64::MAX);
        now.max(UtcTimestamp::from_epoch_millis(since.epoch_millis().saturating_add(passed_ms)))
    }

    fn applied(&self, state: &State, persisted: Persisted) -> Applied {
        Applied { snapshot: state.snapshot(self.registry.other_edition()), persisted }
    }

    /// The current account epoch, for callers on other threads that only compare it.
    pub fn current_epoch(&self) -> AccountEpoch {
        self.state().epoch
    }

    pub fn snapshot(&self) -> Snapshot {
        self.state().snapshot(self.registry.other_edition())
    }

    /// The account at this moment, for whoever `has_looked` at what is stored of the sign-in, or did not yet.
    pub fn reading(&self, has_looked: bool) -> AccountReading {
        let state = self.state();
        AccountReading {
            snapshot: state.snapshot(self.registry.other_edition()),
            standing: if has_looked { state.standing() } else { SignInStanding::Reading },
            chosen_edition: state.chosen_edition,
        }
    }

    pub fn is_signed_in(&self) -> bool {
        self.state().auth == AuthState::SignedIn
    }

    pub fn pending_state_nonce(&self) -> Option<String> {
        self.state().pkce.as_ref().map(|pending| pending.state_nonce.clone())
    }

    pub fn chosen_edition(&self) -> Edition {
        self.state().chosen_edition
    }

    pub fn restored_epoch(&self) -> Option<AccountEpoch> {
        self.state().restored_epoch
    }

    /// Whether work begun under `asked` still belongs to the account of `current`.
    /// Work begun before the stored sign-in was restored continues under that restored epoch,
    /// and under no later sign-in or clear.
    pub fn continues_epoch(&self, asked: AccountEpoch, current: AccountEpoch) -> bool {
        asked == current || (asked <= current && self.state().restored_epoch == Some(current))
    }

    pub fn account_origin(&self, snapshot: &Snapshot) -> AccountOrigin {
        let restored = self.state().restored_epoch;
        match snapshot.account.clone() {
            None => AccountOrigin::Nobody,
            Some(account) if restored == Some(snapshot.epoch) => AccountOrigin::Restored(account),
            Some(account) => AccountOrigin::SignedIn(account),
        }
    }

    pub fn keyed_services(&self) -> BTreeSet<ServiceAt> {
        self.state().byok.services().map(|(service, _)| service.clone()).collect()
    }

    /// Runs a two-phase browser sign-in or epoch-fenced sign-out step against `gateway`.
    pub fn change_sign_in(
        &self,
        gateway: &dyn AccountGateway,
        change: SignInChange,
    ) -> Result<SignInOutcome, DomainError> {
        match change {
            SignInChange::Start { attempt, edition, verifier_bytes, nonce_bytes, lifetime_ms } => {
                let verifier = base64url(&verifier_bytes);
                let nonce = base64url(&nonce_bytes);
                let challenge = code_challenge(&verifier);
                if self.begin_pkce_sign_in_for(attempt, nonce.clone(), Redacted::new(verifier), lifetime_ms)?.is_none()
                {
                    return Ok(SignInOutcome::Cancelled);
                }
                if let Err(error) = gateway.open_authorize(edition, &nonce, &challenge) {
                    // Roll back only this attempt's challenge so a concurrent window's newer sign-in stays intact.
                    self.cancel_pkce_if_nonce(&nonce);
                    return Err(DomainError::Gateway(error));
                }
                let mut state = self.state();
                if attempt <= state.revoked_sign_in_up_to {
                    return Ok(SignInOutcome::Cancelled);
                }
                state.chosen_edition = edition;
                Ok(SignInOutcome::Started { nonce })
            }
            SignInChange::Cancel => {
                let _ = self.cancel_pkce_sign_in();
                Ok(SignInOutcome::Cancelled)
            }
            SignInChange::ClearCancelled(revoked_attempt) => {
                let should_clear = {
                    let state = self.state();
                    state.active_sign_in_attempt <= revoked_attempt && state.pkce.is_none()
                };
                if should_clear {
                    let _ = self.ports.clear(CredentialSlot::Pkce);
                }
                Ok(SignInOutcome::Cancelled)
            }
            SignInChange::SignOut(shown) => Ok(SignInOutcome::SignedOut { left: self.sign_out_if_epoch(shown) }),
            SignInChange::Callback(callback) => {
                let exchange = self.accept_pkce_callback(callback)?;
                let grant = gateway.exchange(&exchange)?;
                let applied = self.complete_pkce_exchange(&exchange, grant)?;
                Ok(SignInOutcome::SignedIn { epoch: applied.snapshot.epoch, persisted: applied.persisted })
            }
        }
    }

    /// Restores a pending sign-in read back from storage after a cold start. A sign-in begun or
    /// cleared in this process takes precedence.
    pub fn restore_pending_sign_in(&self, pending: PkceChallengeState) -> Snapshot {
        let mut state = self.state();
        if !state.pkce_known && state.pkce.is_none() {
            state.next_sign_in_attempt = state.next_sign_in_attempt.saturating_add(1);
            state.active_sign_in_attempt = state.next_sign_in_attempt;
            state.pkce = Some(pending);
            state.pkce_known = true;
        }
        state.snapshot(self.registry.other_edition())
    }

    /// Says how the stored provider keys are read, for a key that is edited before the start has restored
    /// them: the whole table is written at once, so an edit needs the rest of it. The first reader stays.
    pub fn read_stored_keys_with(&self, reader: StoredKeysReader) {
        self.stored_keys.set(reader).ok();
    }

    /// Says under which names of the environment the keys of providers may stand.
    pub fn look_for_keys_in(&self, environment: Vec<EnvironmentKey>) {
        self.state().environment_keys = environment;
    }

    /// Restores what a previous run stored, once it is read at a cold start: what could not be read then
    /// is taken from a later look. Only state this process has not produced itself is taken: a sign-in,
    /// key or discovery of this run is never overwritten. A restored identity continues under the newer
    /// of its stored epoch and the current one, and after a look that others heard of under a later one.
    pub fn restore_signed_in(&self, restored: RestoredAccount) -> Snapshot {
        let RestoredAccount { auth, over_before, auth_is_over, pending_sign_in, byok, env_secrets, .. } = restored;
        let discovery = restored.discovery;
        let mut state = self.state();
        state.unreadable = restored.unreadable;
        if !state.auth_known && state.identity.is_none() && state.auth == AuthState::SignedOut {
            // Whoever could not be read may still be there.
            let is_read = auth.is_some() || auth_is_over;
            let (before, told) = (state.epoch, state.restored_epoch);
            if let Some(over) = over_before {
                // Whoever signs in from here on gets a later one than whoever that note is about had.
                state.epoch = state.epoch.max(over);
            }
            match auth {
                // The user signed out of or cleared it, and it could not be removed then.
                Some(stored) if auth_is_over => {
                    state.epoch = state.epoch.max(stored.epoch.next());
                    state.left = Some(SignInLeft::Noted);
                }
                None if auth_is_over => {
                    state.left = Some(SignInLeft::Noted);
                }
                Some(stored) => {
                    state.epoch = state.epoch.max(stored.epoch).max(told.map_or(stored.epoch, |told| told.next()));
                    state.identity = Some(stored.identity);
                    state.edition = stored.edition;
                    if let Some(edition) = stored.edition {
                        state.chosen_edition = edition;
                    }
                    state.credentials = stored.table;
                    state.held_since = self.both_clocks();
                    let (now, received_at) = (state.held_since.0, state.credentials.received_at());
                    state.plan.resumed(now, received_at);
                    state.generation = state.generation.next();
                    state.revision = state.revision.next();
                    state.auth = AuthState::SignedIn;
                }
                None => {}
            }
            state.auth_known = is_read;
            if is_read || state.epoch != before {
                state.restored_epoch = Some(state.epoch);
            }
        }
        if !state.pkce_known
            && state.pkce.is_none()
            && let Some(pending) = pending_sign_in
        {
            state.next_sign_in_attempt = state.next_sign_in_attempt.saturating_add(1);
            state.active_sign_in_attempt = state.next_sign_in_attempt;
            state.pkce = Some(pending);
            state.pkce_known = true;
        }
        state.take_stored_keys(byok);
        if !state.env_known && state.env_secrets.names().is_empty() && !env_secrets.names().is_empty() {
            state.take_env_secrets(env_secrets);
            state.env_known = true;
        }
        if !state.discovery_known
            && state.discovery.is_none()
            && let Some(discovery) = discovery
        {
            state.discovery = Some(discovery);
            state.discovery_known = true;
        }
        state.snapshot(self.registry.other_edition())
    }

    /// Accepts a newly announced discovery and keeps it for the next start (best effort).
    fn accept_discovery(&self, state: &mut State, discovery: Option<DiscoveredEndpoints>) {
        if let Some(discovery) = discovery {
            // Persistence is best effort; the in-memory discovery is authoritative.
            let _ = self.ports.store_discovery(&discovery);
            state.discovery = Some(discovery);
            state.discovery_known = true;
        }
    }

    /// Mints a monotonic sign-in attempt identifier at press time so any subsequent cancel
    /// or epoch end revokes even a start that is still queued.
    pub fn reserve_sign_in_attempt(&self) -> u64 {
        let mut state = self.state();
        state.next_sign_in_attempt = state.next_sign_in_attempt.saturating_add(1);
        state.next_sign_in_attempt
    }

    fn begin_pkce_sign_in_for(
        &self,
        attempt: u64,
        state_nonce: String,
        code_verifier: Redacted<String>,
        lifetime_ms: Option<u32>,
    ) -> Result<Option<Applied>, DomainError> {
        let pending = PkceChallengeState::new(state_nonce, code_verifier, self.clock.now_utc(), lifetime_ms)?;
        let mut state = self.state();
        if attempt == 0 || attempt <= state.revoked_sign_in_up_to {
            return Ok(None);
        }
        state.next_sign_in_attempt = state.next_sign_in_attempt.max(attempt);
        let persisted = self.ports.store(CredentialRecord::Pkce(&pending));
        state.active_sign_in_attempt = attempt;
        state.pkce = Some(pending);
        state.pkce_known = true;
        state.accepted_exchange = None;
        Ok(Some(self.applied(&state, persisted)))
    }

    /// Starts a browser sign-in. The nonce and verifier come from the adapter's random source;
    /// the challenge replaces any earlier one and is persisted so a cold-start callback finds it.
    pub fn begin_pkce_sign_in(
        &self,
        state_nonce: String,
        code_verifier: Redacted<String>,
        lifetime_ms: Option<u32>,
    ) -> Result<Applied, DomainError> {
        let pending = PkceChallengeState::new(state_nonce, code_verifier, self.clock.now_utc(), lifetime_ms)?;
        let mut state = self.state();
        let persisted = self.ports.store(CredentialRecord::Pkce(&pending));
        state.next_sign_in_attempt = state.next_sign_in_attempt.saturating_add(1);
        state.active_sign_in_attempt = state.next_sign_in_attempt;
        state.pkce = Some(pending);
        state.pkce_known = true;
        state.accepted_exchange = None;
        Ok(self.applied(&state, persisted))
    }

    /// Abandons the pending browser sign-in: a callback that arrives later or is currently exchanging finds nothing to match.
    pub fn cancel_pkce_sign_in(&self) -> Applied {
        let mut state = self.state();
        state.revoke_attempts();
        let persisted = self.ports.clear(CredentialSlot::Pkce);
        self.applied(&state, persisted)
    }

    fn cancel_pkce_if_nonce(&self, nonce: &str) {
        let cleared = {
            let mut state = self.state();
            state.pkce.take_if(|pending| pending.state_nonce == nonce).is_some()
        };
        if cleared {
            let _ = self.ports.clear(CredentialSlot::Pkce);
        }
    }

    /// A credentials clear: a new epoch begins without an identity, and every credential this
    /// domain holds (tokens, pending sign-in, BYOK keys, environment secrets) is dropped in memory
    /// and its slot removed. The login discovery is not a credential and stays. The outcome
    /// reports the first slot that could not be removed.
    pub fn forget_all_credentials(&self) -> Applied {
        self.forget_all_credentials_by(|slot| self.ports.clear(slot))
    }

    /// The same where `remove` takes each slot away as [`Ports::clear`] does: a clear of the data root knows
    /// which file is in it. The stored sign-in is noted to be over before it goes, so it is over in the next run
    /// wherever the application ends.
    pub fn forget_all_credentials_by(&self, remove: impl Fn(CredentialSlot) -> Persisted) -> Applied {
        let mut state = self.state();
        state.next_epoch();
        state.forgotten = Some(state.epoch);
        self.settled.notify_all();
        state.identity = None;
        state.auth = AuthState::SignedOut;
        state.auth_known = true;
        state.edition = None;
        state.pkce = None;
        state.pkce_known = true;
        state.byok = ByokKeyTable::default();
        state.byok_known = true;
        state.env_secrets = AllowedEnvSecrets::default();
        state.env_known = true;
        let left = self.ports.note_sign_in_over(state.epoch).map_or(SignInLeft::Unnoted, |()| SignInLeft::Noted);
        let mut persisted = Ok(());
        for slot in CredentialSlot::ALL {
            let cleared = remove(slot);
            if slot == CredentialSlot::Auth {
                state.left = cleared.is_err().then_some(left);
            }
            if persisted.is_ok() {
                persisted = cleared;
            }
        }
        self.applied(&state, persisted)
    }

    /// The data root was emptied, and the announced endpoints that were kept there with it: services are found as
    /// at a first start until an account signs in.
    pub fn forget_discovery(&self) {
        let mut state = self.state();
        state.discovery = None;
        state.discovery_known = true;
    }

    /// Checks a callback against the pending sign-in and, when it matches and has not expired,
    /// consumes it: the code can be exchanged once. A mismatched callback leaves the pending
    /// sign-in in place; an expired one is discarded.
    pub fn accept_pkce_callback(&self, callback: PkceCallback) -> Result<PkceExchange, DomainError> {
        let now = self.clock.now_utc();
        let mut state = self.state();
        let pending = state.pkce.as_ref().ok_or(DomainError::PkceMissing)?;
        if pending.state_nonce != callback.state_nonce {
            return Err(DomainError::PkceStateMismatch);
        }
        let expired = pending.is_expired_at(now);
        let consumed = state.pkce.take().ok_or(DomainError::PkceMissing)?;
        state.pkce_known = true;
        // Removing the persisted copy is best effort: the in-memory challenge is already gone,
        // and a stale file can never match a fresh nonce.
        let _ = self.ports.clear(CredentialSlot::Pkce);
        if expired {
            return Err(DomainError::PkceExpired);
        }
        state.accepted_exchange = Some((state.active_sign_in_attempt, consumed.code_verifier.expose_secret().clone()));
        Ok(PkceExchange { expected_epoch: state.epoch, code: callback.code, code_verifier: consumed.code_verifier })
    }

    /// Commits a sign-in (or an account switch) whose exchange was issued under `expected_epoch`.
    /// A new epoch begins and the previous identity's tokens, discovery and renewals go with it.
    pub fn complete_sign_in(&self, expected_epoch: AccountEpoch, grant: SignInGrant) -> Result<Applied, DomainError> {
        let received = self.both_clocks();
        let table = CredentialTable::from_issued(grant.credentials.clone(), received.0)?;
        let state = self.state();
        if state.epoch != expected_epoch {
            return Err(DomainError::StaleEpoch);
        }
        Ok(self.commit_sign_in(state, grant, table, received))
    }

    /// Commits a consumed PKCE callback exchange, refusing it if cancelled or superseded while in flight.
    pub fn complete_pkce_exchange(&self, exchange: &PkceExchange, grant: SignInGrant) -> Result<Applied, DomainError> {
        let received = self.both_clocks();
        let table = CredentialTable::from_issued(grant.credentials.clone(), received.0)?;
        let state = self.state();
        if state.epoch != exchange.expected_epoch {
            return Err(DomainError::StaleEpoch);
        }
        if state.accepted_exchange.as_ref().is_none_or(|(attempt, verifier)| {
            *attempt == 0
                || *attempt <= state.revoked_sign_in_up_to
                || *attempt != state.active_sign_in_attempt
                || verifier != exchange.code_verifier.expose_secret()
        }) {
            return Err(DomainError::PkceMissing);
        }
        Ok(self.commit_sign_in(state, grant, table, received))
    }

    /// Unconditionally advances the epoch, drops all live credentials, renewals and pending challenges
    /// in memory, wakes renewal waiters, and clears the persisted PKCE slot when a challenge was held or unread.
    fn advance_epoch(&self, state: &mut State) {
        let pkce_was_unknown = !state.pkce_known;
        let had_pkce = state.next_epoch();
        self.settled.notify_all();
        if pkce_was_unknown || had_pkce {
            let _ = self.ports.clear(CredentialSlot::Pkce);
        }
    }

    fn commit_sign_in(
        &self,
        mut state: MutexGuard<'_, State>,
        grant: SignInGrant,
        table: CredentialTable,
        received: (UtcTimestamp, MonotonicInstant),
    ) -> Applied {
        self.advance_epoch(&mut state);
        state.auth_known = true;
        // End any earlier stored identity on disk FIRST, regardless of whether the key store can seal the new one.
        let _ = self.end_stored(&mut state);
        state.identity = Some(grant.identity);
        state.auth = AuthState::SignedIn;
        state.edition = grant.edition;
        if let Some(edition) = grant.edition {
            state.chosen_edition = edition;
        }
        state.hold(table, received);
        self.accept_discovery(&mut state, grant.discovery);
        let persisted = self.store_auth(&mut state);
        self.applied(&state, persisted)
    }

    /// Signs out: the epoch advances in the same step that drops the tokens and the identity.
    /// BYOK keys, environment secrets, manual overrides and the last login discovery are kept.
    pub fn sign_out(&self) -> Applied {
        let mut state = self.state();
        let persisted = self.sign_out_locked(&mut state);
        self.applied(&state, persisted)
    }

    fn sign_out_if_epoch(&self, shown: AccountEpoch) -> Option<SignInLeft> {
        let mut state = self.state();
        if state.epoch != shown {
            return None;
        }
        let _ = self.sign_out_locked(&mut state);
        state.left
    }

    fn sign_out_locked(&self, state: &mut State) -> Persisted {
        self.advance_epoch(state);
        state.auth_known = true;
        state.identity = None;
        state.auth = AuthState::SignedOut;
        state.edition = None;
        self.end_stored(state)
    }

    /// Removes the stored sign-in, whose epoch has ended: who signed out stays signed out in every later run. One
    /// that cannot be removed is noted to be over and stays due for [`Self::remove_what_is_left`].
    fn end_stored(&self, state: &mut State) -> Persisted {
        let removed = self.ports.clear(CredentialSlot::Auth);
        state.left = removed.is_err().then(|| match self.ports.note_sign_in_over(state.epoch) {
            Ok(()) => SignInLeft::Noted,
            Err(_) => SignInLeft::Unnoted,
        });
        removed
    }

    /// What is still stored of a sign-in that is over.
    pub fn sign_in_left(&self) -> Option<SignInLeft> {
        self.state().left
    }

    /// Tries once more to remove what is still stored of a sign-in that is over. Returns what is left then.
    pub fn remove_what_is_left(&self) -> Option<SignInLeft> {
        let mut state = self.state();
        if state.left.is_some() {
            self.end_stored(&mut state).ok();
        }
        state.left
    }

    fn store_auth(&self, state: &mut State) -> Persisted {
        let stored = self.ports.store(CredentialRecord::Auth {
            epoch: state.epoch,
            identity: state.identity.as_ref(),
            edition: state.edition,
            table: &state.credentials,
        });
        if stored.is_ok() {
            // It took the place of whatever was stored.
            state.left = None;
        }
        stored
    }

    /// The credential for exactly `purpose`, refused when absent, signed out or expired.
    pub fn credential_for(&self, purpose: TokenPurpose) -> Result<CredentialLease, DomainError> {
        let state = self.state();
        if state.auth != AuthState::SignedIn {
            return Err(DomainError::Credential(CredentialError::NotHeld(purpose)));
        }
        let token = state.credentials.token_for(purpose, self.time_for(&state))?.clone();
        Ok(CredentialLease { epoch: state.epoch, generation: state.generation, purpose, token })
    }

    /// Reports an expiry or 401 seen on a credential of `observed` generation under `epoch`, whichever purpose it is
    /// for. The first report begins the renewal of the account, and every other one waits for it.
    pub fn begin_or_join_renewal(
        &self,
        epoch: AccountEpoch,
        observed: CredentialGeneration,
    ) -> Result<RenewalAction, DomainError> {
        let mut state = self.state();
        if state.epoch != epoch {
            return Err(DomainError::StaleEpoch);
        }
        if state.auth != AuthState::SignedIn {
            return Err(DomainError::NotSignedIn);
        }
        let refresh_token = state.credentials.refresh_token().cloned().ok_or(DomainError::NotSignedIn)?;
        // A generation other than the current one was replaced already (or was never issued):
        // the caller reads the current credential.
        if observed != state.generation {
            return Ok(RenewalAction::AlreadyRenewed { generation: state.generation });
        }
        if let Some(ticket_id) = state.renewal {
            return Ok(RenewalAction::JoinExisting { ticket_id });
        }
        state.next_ticket = state.next_ticket.saturating_add(1);
        let ticket_id = RenewalTicketId(state.next_ticket);
        state.renewal = Some(ticket_id);
        let now = self.time_for(&state);
        state.plan.asked(now);
        Ok(RenewalAction::Initiate { ticket_id, refresh_token })
    }

    /// Settles an initiated renewal. The outcome commits only when `expected_epoch` is current; the renewal is over
    /// either way.
    pub fn settle_renewal(
        &self,
        ticket_id: RenewalTicketId,
        expected_epoch: AccountEpoch,
        outcome: RenewalOutcome,
    ) -> Result<RenewalSettlement, DomainError> {
        let mut state = self.state();
        // Whoever waits looks again once this call lets go of the state.
        self.settled.notify_all();
        if state.epoch != expected_epoch {
            return Err(DomainError::StaleEpoch);
        }
        state.renewal.take_if(|open| *open == ticket_id).ok_or(DomainError::UnknownRenewalTicket)?;
        match outcome {
            RenewalOutcome::Renewed { credentials, discovery } => {
                let received = self.both_clocks();
                let table =
                    CredentialTable::from_issued(credentials, received.0).inspect_err(|_| state.plan.was_useless())?;
                state.hold(table, received);
                state.revision = state.revision.next();
                self.accept_discovery(&mut state, discovery);
                let persisted = self.store_auth(&mut state);
                Ok(RenewalSettlement::Committed { generation: state.generation, persisted })
            }
            RenewalOutcome::Failed(MutationFailure::Definite { error: RefreshFailure::InvalidGrant }) => {
                self.advance_epoch(&mut state);
                state.auth = AuthState::ReauthRequired;
                let persisted = self.end_stored(&mut state);
                Ok(RenewalSettlement::ReauthRequired { epoch: state.epoch, persisted })
            }
            RenewalOutcome::Failed(MutationFailure::Definite { error: RefreshFailure::UnusableResponse }) => {
                state.plan.was_useless();
                Ok(RenewalSettlement::Retained)
            }
            RenewalOutcome::Failed(MutationFailure::Ambiguous { .. }) => {
                state.plan.failed();
                Ok(RenewalSettlement::Retained)
            }
        }
    }

    /// Renews after an expiry or 401 seen on a credential of `observed` generation under `epoch`,
    /// and returns the generation to go on with. Of all callers that report one, for whatever purpose, one
    /// asks the issuer; the others wait for it here and make no request of their own. Never called
    /// from a frame. A failure means that nothing may be sent again: the renewal did not succeed,
    /// or the account changed and what failed belongs to the earlier one.
    pub fn renew(
        &self,
        gateway: &dyn AccountGateway,
        epoch: AccountEpoch,
        observed: CredentialGeneration,
    ) -> Result<CredentialGeneration, DomainError> {
        let (ticket, refresh_token) = match self.begin_or_join_renewal(epoch, observed)? {
            RenewalAction::AlreadyRenewed { generation } => return Ok(generation),
            RenewalAction::JoinExisting { ticket_id } => return self.await_renewal(ticket_id, epoch, observed),
            RenewalAction::Initiate { ticket_id, refresh_token } => (ticket_id, refresh_token),
        };
        let renewal = OpenRenewal { service: self, ticket, epoch, open: true };
        let outcome = gateway.refresh(&refresh_token).unwrap_or_else(|_| unanswered());
        match renewal.settle(outcome)? {
            RenewalSettlement::Committed { generation, .. } => Ok(generation),
            RenewalSettlement::Retained => Err(DomainError::RenewalFailed),
            RenewalSettlement::ReauthRequired { .. } => Err(DomainError::ReauthRequired),
        }
    }

    /// Immediately revokes every sign-in attempt up to this press (queued, pending or exchanging) in memory
    /// without I/O. Returns the revoked watermark so a deferred disk cleanup never removes a newer challenge.
    pub fn revoke_pending_sign_in(&self) -> u64 {
        self.state().revoke_attempts()
    }

    /// Atomically re-checks proactive renewal eligibility, generation and failure backoff at execution time
    /// before contacting `gateway`, so a queued background job never bypasses a backoff set meanwhile.
    pub fn renew_if_due(
        &self,
        gateway: &dyn AccountGateway,
        epoch: AccountEpoch,
        observed: CredentialGeneration,
    ) -> Result<Option<CredentialGeneration>, DomainError> {
        let (ticket, refresh_token) = {
            let mut state = self.state();
            if state.epoch != epoch {
                return Err(DomainError::StaleEpoch);
            }
            if state.auth != AuthState::SignedIn {
                return Err(DomainError::NotSignedIn);
            }
            if state.generation != observed {
                return Ok(Some(state.generation));
            }
            let Some(ends_at) = state.credentials.platform_ends_at() else {
                return Ok(None);
            };
            let now = self.time_for(&state);
            if state.renewal.is_some() || !state.plan.is_due(now, ends_at) {
                return Ok(None);
            }
            let refresh_token = state.credentials.refresh_token().cloned().ok_or(DomainError::NotSignedIn)?;
            state.next_ticket = state.next_ticket.saturating_add(1);
            let ticket_id = RenewalTicketId(state.next_ticket);
            state.renewal = Some(ticket_id);
            state.plan.asked(now);
            (ticket_id, refresh_token)
        };
        let renewal = OpenRenewal { service: self, ticket, epoch, open: true };
        let outcome = gateway.refresh(&refresh_token).unwrap_or_else(|_| unanswered());
        match renewal.settle(outcome)? {
            RenewalSettlement::Committed { generation, .. } => Ok(Some(generation)),
            RenewalSettlement::Retained => Err(DomainError::RenewalFailed),
            RenewalSettlement::ReauthRequired { .. } => Err(DomainError::ReauthRequired),
        }
    }

    /// What [`Self::renew`] is asked with as soon as the credentials that are held are to be renewed ahead of
    /// their end; `None` until then, and while somebody renews them already.
    pub fn renewal_due(&self) -> Option<(AccountEpoch, CredentialGeneration)> {
        let state = self.state();
        let ends_at = state.credentials.platform_ends_at()?;
        let can_renew = state.auth == AuthState::SignedIn && state.credentials.refresh_token().is_some();
        let is_due = can_renew && state.renewal.is_none() && state.plan.is_due(self.time_for(&state), ends_at);
        is_due.then_some((state.epoch, state.generation))
    }

    /// Whether the calls of the platform's models wait for new credentials: those that are held have ended, and the
    /// issuer could not be asked for others so far.
    pub fn waits_for_credentials(&self) -> bool {
        let state = self.state();
        let purpose = TokenPurpose::platform(PlatformPurposeScope::ModelInvoke);
        let held = state.credentials.token_for(purpose, self.time_for(&state));
        state.plan.was_in_vain() && matches!(held, Err(CredentialError::Expired(_)))
    }

    /// Waits until the renewal `ticket` of `epoch` ended.
    fn await_renewal(
        &self,
        ticket: RenewalTicketId,
        epoch: AccountEpoch,
        observed: CredentialGeneration,
    ) -> Result<CredentialGeneration, DomainError> {
        let open = |state: &mut State| state.epoch == epoch && state.renewal == Some(ticket);
        let (state, _) =
            self.settled.wait_timeout_while(self.state(), RENEWAL_WAIT, open).unwrap_or_else(PoisonError::into_inner);
        if state.epoch != epoch {
            Err(DomainError::StaleEpoch)
        } else if state.generation == observed {
            Err(DomainError::RenewalFailed)
        } else {
            Ok(state.generation)
        }
    }

    /// A website session of the account of `epoch`, for its wallet. Never called from a frame. When the
    /// website refuses the credentials they are renewed, and it is asked once more. A session that arrives
    /// after the account changed is dropped: it is the earlier account's.
    pub fn wallet_session(
        &self,
        gateway: &dyn AccountGateway,
        epoch: AccountEpoch,
    ) -> Result<WalletSession, DomainError> {
        let ask = || {
            let (refresh_token, held) = {
                let state = self.state();
                if state.epoch != epoch {
                    return Err(DomainError::StaleEpoch);
                }
                if state.auth != AuthState::SignedIn {
                    return Err(DomainError::NotSignedIn);
                }
                (state.credentials.refresh_token().cloned().ok_or(DomainError::NotSignedIn)?, state.generation)
            };
            let session = gateway.wallet_session(&refresh_token);
            if self.current_epoch() != epoch { Err(DomainError::StaleEpoch) } else { Ok((session, held)) }
        };
        let (session, held) = ask()?;
        if !matches!(session, Err(GatewayError::Refused)) {
            return Ok(session?);
        }
        self.renew(gateway, epoch, held)?;
        Ok(ask()?.0?)
    }

    /// Applies `command` to the keys of the user, asked for under `asked`. They are the user's whoever is signed in, but
    /// nothing comes back that was asked for before every credential was removed: then it is `None`, and not applied.
    pub fn apply_to_keys(&self, asked: AccountEpoch, command: Command) -> Option<Result<Applied, DomainError>> {
        match self.apply_asked(Some(asked), command) {
            Err(DomainError::StaleEpoch) => None,
            done => Some(done),
        }
    }

    /// Applies a synchronous request. Key and secret edits are persisted first and committed
    /// only when the write succeeded.
    pub fn apply(&self, command: Command) -> Result<Applied, DomainError> {
        self.apply_asked(None, command)
    }

    fn apply_asked(&self, asked: Option<AccountEpoch>, command: Command) -> Result<Applied, DomainError> {
        match command {
            Command::SignOut => Ok(self.sign_out()),
            Command::SetByokKey { provider, api_key } => self.edit_byok(asked, |keys| keys.set(provider, api_key)),
            Command::RemoveByokKey { provider } => self.edit_byok(asked, |keys| {
                keys.remove(&provider);
                Ok(())
            }),
            Command::SetServiceKey { service, api_key } => {
                self.edit_byok(asked, |keys| keys.set_service(service, api_key))
            }
            Command::UndoServiceKey { service, stored, before } => self.edit_byok(asked, |keys| {
                keys.undo_service(service, &stored, before);
                Ok(())
            }),
            Command::KeepServiceKeys(kept) => self.edit_byok(asked, |keys| {
                keys.keep_services(&kept);
                Ok(())
            }),
            Command::StageServiceKey { op, service, fingerprint, api_key, move_from } => {
                self.change_byok(asked, false, |keys| {
                    match api_key {
                        Some(api_key) => keys.stage_service(op, service, fingerprint, api_key)?,
                        None => {
                            if let Some(from) = move_from.as_ref() {
                                keys.stage_moved_service(op, from, service, fingerprint);
                            }
                        }
                    }
                    Ok(())
                })
            }
            Command::CommitStagedServiceKey { op, replaced } => self.commit_staged_byok(asked, op, replaced.as_ref()),
            Command::AbortStagedServiceKey { op } => self.change_byok(asked, false, |keys| {
                keys.abort_staged_service(op);
                Ok(())
            }),
            Command::ReconcileServiceKeys(active) => self.change_byok(asked, false, |keys| {
                keys.reconcile_services(&active);
                Ok(())
            }),
            Command::RecordAccountStatus { expected_epoch, status } => {
                let mut state = self.state();
                if state.epoch != expected_epoch {
                    return Err(DomainError::StaleEpoch);
                }
                if state.identity.is_none() {
                    return Err(DomainError::NotSignedIn);
                }
                state.status = Some(status);
                Ok(self.applied(&state, Ok(())))
            }
        }
    }

    /// Which stored records nobody could read at the start.
    pub fn unreadable(&self) -> Vec<LayoutKey> {
        self.state().unreadable.clone()
    }

    /// Whether nobody is signed in only as what is stored of it could not be read: nobody signed in, signed out or
    /// cleared it since.
    pub fn is_sign_in_unread(&self) -> bool {
        self.state().is_sign_in_unread()
    }

    /// Whether stored provider and service keys are known in memory.
    pub fn are_keys_known(&self) -> bool {
        self.state().byok_known
    }

    /// Ensures stored provider and service keys have been read into memory, and looks again at those nobody could
    /// open before. Fails with [`DomainError::CredentialStore`] while the key store is locked or unreadable,
    /// so callers never treat an unread key store as having no key.
    pub fn ensure_keys_known(&self) -> Result<(), DomainError> {
        let (is_known, before) = {
            let state = self.state();
            (state.byok_known, state.byok.clone())
        };
        if is_known && before.unread().is_none() {
            return Ok(());
        }
        let stored = self.stored_keys.get().map(|read| read(self.ports.as_ref())).transpose();
        let mut state = self.state();
        match stored {
            // The keys that are known do not wait for the others, which stay where they are.
            Err(_) if state.byok_known => {}
            Err(failure) => return Err(DomainError::CredentialStore(MutationFailure::definite(failure))),
            Ok(Some(table)) if !state.byok_known => {
                state.take_stored_keys(table);
                state.byok_known = true;
            }
            // One that was changed or cleared since was read too early.
            Ok(Some(table)) if is_known && state.byok == before => state.take_more_keys(table),
            Ok(_) => {}
        }
        Ok(())
    }

    /// Whether stored service keys have pending staged entries or orphan addresses outside `active`, or are not the
    /// known ones yet.
    pub fn needs_service_reconcile(&self, active: &BTreeMap<ServiceAt, Sha256Digest>) -> bool {
        let state = self.state();
        let is_loose = || state.byok.has_staged() || state.byok.services().any(|(at, _)| !active.contains_key(at));
        state.byok_known && (state.byok_behind || is_loose())
    }

    /// The state for a change of the keys, held from here until the change is stored. A clear that comes meanwhile
    /// waits for that and takes it away; after one that came first, what was `asked` for before is too late.
    fn keys_to_change(&self, asked: Option<AccountEpoch>) -> Result<MutexGuard<'_, State>, DomainError> {
        self.ensure_keys_known()?;
        let state = self.state();
        match asked.zip(state.forgotten) {
            Some((asked, since)) if asked < since => Err(DomainError::StaleEpoch),
            _ => Ok(state),
        }
    }

    fn edit_byok(
        &self,
        asked: Option<AccountEpoch>,
        edit: impl FnOnce(&mut ByokKeyTable) -> Result<(), crate::CredentialError>,
    ) -> Result<Applied, DomainError> {
        self.change_byok(asked, true, edit)
    }

    fn change_byok(
        &self,
        asked: Option<AccountEpoch>,
        always_store: bool,
        edit: impl FnOnce(&mut ByokKeyTable) -> Result<(), crate::CredentialError>,
    ) -> Result<Applied, DomainError> {
        let mut state = self.keys_to_change(asked)?;
        let mut next = state.byok.clone();
        edit(&mut next)?;
        if !always_store && next == state.byok && !state.byok_behind {
            return Ok(self.applied(&state, Ok(())));
        }
        self.ports.store(CredentialRecord::ByokKeys(&next)).map_err(DomainError::CredentialStore)?;
        let active_changed = !state.byok.active_eq(&next);
        state.byok = next;
        (state.byok_known, state.byok_behind) = (true, false);
        if active_changed || always_store {
            state.revision = state.revision.next();
        }
        Ok(self.applied(&state, Ok(())))
    }

    /// Its service is stored with the address the key was given for, so the key is in force from now on. Until it is
    /// stored too ([`Applied::persisted`]) every later change and reconciliation stores it.
    fn commit_staged_byok(
        &self,
        asked: Option<AccountEpoch>,
        op: u64,
        replaced: Option<&ServiceAt>,
    ) -> Result<Applied, DomainError> {
        let mut state = self.keys_to_change(asked)?;
        let mut next = state.byok.clone();
        if !next.commit_staged_service(op, replaced) {
            return Ok(self.applied(&state, Ok(())));
        }
        let persisted = self.ports.store(CredentialRecord::ByokKeys(&next));
        let active_changed = !state.byok.active_eq(&next);
        state.byok = next;
        (state.byok_known, state.byok_behind) = (true, persisted.is_err());
        if active_changed {
            state.revision = state.revision.next();
        }
        Ok(self.applied(&state, persisted))
    }

    /// Which providers have a key now, for whoever shows or judges that without the keys.
    pub fn byok_status(&self) -> ByokKeyStatus {
        let state = self.state();
        let keys = state.provider_keys().into_iter();
        let marks: BTreeMap<_, _> =
            keys.map(|(provider, (source, key))| (provider, KeyMark::of(source, key))).collect();
        let services =
            state.byok.services().map(|(service, key)| (service.clone(), KeyMark::of(KeySource::Saved, key)));
        let is_unread = state.unreadable.contains(&LayoutKey::ByokKeys);
        ByokKeyStatus {
            stored: match (is_unread, state.byok_known) {
                (true, false) => StoredKeys::Unread,
                (true, true) if !state.byok.unread().is_none() => StoredKeys::PartlyRead,
                _ => StoredKeys::Read,
            },
            revision: state.revision,
            configured: marks.keys().cloned().collect(),
            marks,
            services: services.collect(),
        }
    }

    /// The configured key of a BYOK provider, for the adapter that sends it.
    pub fn byok_key(&self, provider: &ProviderId) -> Option<Redacted<String>> {
        self.state().provider_keys().get(provider).map(|(_, key)| (*key).clone())
    }

    /// The key that was given for `service` at its address, for the adapter that sends it there.
    pub fn service_key(&self, service: &ServiceAt) -> Option<Redacted<String>> {
        self.state().byok.service_key(service).cloned()
    }

    /// The value of an allowlisted environment secret, for the adapter that injects it.
    pub fn env_secret(&self, name: &EnvSecretName) -> Option<Redacted<String>> {
        self.state().env_secrets.value(name).cloned()
    }

    /// Resolves endpoints for this build's tier with the current account edition and the
    /// session's login discovery. `manual` is only read: discovery never backfills it.
    pub fn resolve_endpoints(
        &self,
        process: &ProcessEndpointOverrides,
        manual: &EndpointOverridesV1,
    ) -> Result<RouteSelection, DomainError> {
        self.route(&self.state(), process, manual)
    }

    fn route(
        &self,
        state: &State,
        process: &ProcessEndpointOverrides,
        manual: &EndpointOverridesV1,
    ) -> Result<RouteSelection, DomainError> {
        let inputs = EndpointInputs {
            tier: self.tier,
            edition: state.edition,
            process,
            manual,
            discovery: state.discovery.as_ref(),
        };
        Ok(self.registry.resolve(&inputs)?)
    }

    /// What the account of `epoch` calls models with: its token, its route and the user's own keys
    /// as they are at one moment. Refused once another account took its place, so what is handed
    /// out never belongs to two accounts.
    pub fn model_access(
        &self,
        epoch: AccountEpoch,
        process: &ProcessEndpointOverrides,
        manual: &EndpointOverridesV1,
    ) -> Result<ModelAccess, DomainError> {
        let purpose = TokenPurpose::platform(PlatformPurposeScope::ModelInvoke);
        let state = self.state();
        if state.epoch != epoch {
            return Err(DomainError::StaleEpoch);
        }
        let credential = if state.auth == AuthState::SignedIn {
            match state.credentials.token_for(purpose, self.time_for(&state)) {
                Ok(token) => Some(Some(token.access_token.clone())),
                Err(CredentialError::Expired(_)) => Some(None),
                Err(_) => None,
            }
        } else {
            None
        };
        let route = self.route(&state, process, manual).ok().map(|route| route.model_route().base_url);
        let platform = credential.zip(route).map(|(credential, base_url)| PlatformModels { base_url, credential });
        let keyed = state.provider_keys().into_iter();
        Ok(ModelAccess {
            platform,
            provider_keys: keyed.map(|(provider, (_, key))| (provider, key.clone())).collect(),
            service_keys: state.byok.services().map(|(service, key)| (service.clone(), key.clone())).collect(),
        })
    }
}
