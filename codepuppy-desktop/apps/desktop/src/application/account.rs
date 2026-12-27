//! Account use cases: sign-in and sign-out, epoch propagation to every subscriber and routing.
//!
//! A sign-in reads the key store, opens the browser and asks the token endpoint, so in a staged
//! start every change of the sign-in runs on the account lane, in the order it was asked for and
//! after the stored sign-in was restored. Without one it runs where it was asked.
//!
//! What a signed-in account has in the cloud (membership, balance, bills, tasks: [`overview`]) and its wallet
//! session are asked for on the cloud lane, so an answer that takes its time never holds up a sign-out.
//!
//! The credentials are renewed there, too, before they end ([`renewal`]).
//!
//! The wallet opens in a window of its own ([`wallet`]) with the session the website answers with for this
//! account, in a partition of that account's own; the user's browser, which may be signed in as somebody
//! else, takes no part in it.
//!
//! A new epoch ends the wallet session of the one before where it is published, in memory. What that
//! session left on the disk is removed on the account lane, before the next change of the sign-in.

use std::time::Instant;

use codepuppy_account::{AccountStatusV1, AuthState, CredentialGeneration, ServiceAt, SignInLeft};
use codepuppy_cloud::DomainError as CloudError;
use codepuppy_contracts::entities::AccountId;
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_platform::WalletOwner;
use codepuppy_platform::web_surface::WebsiteSession;
use codepuppy_ui::Message;
use feature_account::WebPage;

use self::overview::{AccountAnswer, AccountReads};
use super::*;
use crate::bindings::status;

pub(crate) mod menu;
pub(crate) mod overview;
mod renewal;
pub(crate) mod wallet;

/// The account domain of a host and its sign-in seams.
struct AccountHost {
    service: Arc<AccountService>,
    gateway: Arc<dyn AccountGateway>,
    secrets: Arc<dyn SecretSource>,
    process: codepuppy_account::ProcessEndpointOverrides,
    /// The region the next sign-in uses.
    edition: AccountEditionChoice,
    /// The public nonce of the pending sign-in, for the short code the page shows.
    pending_nonce: Option<String>,
    unreadable: Vec<LayoutKey>,
}

/// The account scope (`LifecycleScope::Account`): the identity, the epoch every subscriber was last
/// told about and what must forget an earlier account.
pub(super) struct AccountScope {
    host: Option<AccountHost>,
    published_epoch: AccountEpoch,
    published_account: Option<AccountId>,
    epoch_log: Vec<EpochPropagation>,
    /// The epoch the stored sign-in was restored under. Any later one is of a sign-in of this run.
    restored_epoch: Option<AccountEpoch>,
    /// The epoch whose membership and balance are being read.
    status_due: Option<AccountEpoch>,
    /// The credentials are being renewed ahead of their end.
    is_renewing: bool,
    /// What the account service said to the account of `published_epoch`.
    reads: AccountReads,
    web_surfaces: Option<Arc<dyn AccountEpochSink>>,
    wipe: EpochWipe,
    /// How many times in a row something could not be removed since the account changed last.
    refused_wipes: usize,
    wallet_page: Option<Arc<dyn WalletPagePort>>,
    /// The window of the website's pages about the account, while it is open.
    wallet: Option<wallet::WalletWindow>,
    egress: Option<Arc<EngineEgress>>,
}

/// What the account domain starts from.
pub(super) struct AccountStart {
    pub(super) credentials: Box<dyn codepuppy_account::Ports>,
    pub(super) clock: Arc<dyn ClockPort>,
    pub(super) tier: codepuppy_account::EnvironmentTier,
    pub(super) epoch: AccountEpoch,
    pub(super) restored: codepuppy_account::RestoredAccount,
    pub(super) unreadable: Vec<LayoutKey>,
    pub(super) settings: Arc<DesktopSettings>,
    pub(super) process: codepuppy_account::ProcessEndpointOverrides,
    pub(super) link: Option<Arc<crate::composition::account_link::AccountLink>>,
    pub(super) gateway: Arc<dyn AccountGateway>,
    pub(super) secrets: Arc<dyn SecretSource>,
    pub(super) web_surfaces: Option<Arc<dyn AccountEpochSink>>,
    pub(super) wallet_page: Option<Arc<dyn WalletPagePort>>,
    pub(super) egress: Option<Arc<EngineEgress>>,
}

/// What the account does for others, and for its own receipts.
pub(super) enum AccountEffect {
    /// A call may have renewed the credentials it was made with, or learned that the sign-in is over.
    CredentialsUsed(Option<CredentialGeneration>),
    /// The platform said what the account of `epoch` may use, or did not.
    StatusFound { epoch: AccountEpoch, found: Result<AccountStatusV1, CloudError> },
    /// The account service said to the account of `epoch` what it has or paid for, or did not.
    Said { epoch: AccountEpoch, answer: AccountAnswer },
    /// A change of the sign-in that `window` asked for, or its restore, ended.
    Ended { window: Option<WindowId>, ended: Result<AccountDone, HostError> },
    /// Nobody heard how it ended.
    Lost,
}

/// How far the wipe of what ended account epochs left on the disk is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EpochWipe {
    /// Everything known of is wiped, or the account lane has it.
    Settled,
    /// The account lane is still to be asked.
    Due,
    /// Something could not be removed then. It is tried again after each pause of [`WIPE_AGAIN_AFTER`], at the
    /// next account change, at the end of the host and by the next start.
    Failed(MonotonicInstant),
}

/// How many seconds pass before what could not be removed is tried again: whatever holds it has ended soon, or
/// not for a long while.
const WIPE_AGAIN_AFTER: [u64; 6] = [10, 30, 120, 600, 3_600, 3_600];

impl AccountScope {
    /// The persisted identity is restored first: every other domain starts at the account epoch it settles
    /// on, so nothing is built for an account that is already gone.
    pub(super) fn start(parts: AccountStart) -> Self {
        let AccountStart { restored, unreadable, settings, process, tier, link, gateway, secrets, .. } = parts;
        let pending_nonce = restored.pending_sign_in.as_ref().map(|pending| pending.state_nonce.clone());
        let mut published_epoch = parts.epoch;
        let mut published_account = None;
        let (credentials, clock) = (parts.credentials, parts.clock);
        let host = HostEnvironment::registry().map(|registry| {
            let clock = Box::new(SharedClock(clock));
            let service = Arc::new(AccountService::new(credentials, clock, registry.clone(), tier, parts.epoch));
            let snapshot = service.restore_signed_in(restored);
            published_epoch = snapshot.epoch;
            published_account = snapshot.account.clone();
            if let Some(link) = link {
                let service = Arc::clone(&service);
                link.bind(AccountFactsSource { service, settings, registry, tier, process: process.clone() });
            }
            AccountHost {
                service,
                gateway,
                secrets,
                process,
                edition: snapshot.edition.map_or_else(AccountEditionChoice::default, account_binding::choice_of),
                pending_nonce: pending_nonce.filter(|_| snapshot.sign_in_pending),
                unreadable,
            }
        });
        Self {
            host,
            published_epoch,
            published_account,
            epoch_log: Vec::new(),
            restored_epoch: None,
            status_due: None,
            is_renewing: false,
            reads: AccountReads::default(),
            web_surfaces: parts.web_surfaces,
            wipe: EpochWipe::Settled,
            refused_wipes: 0,
            wallet_page: parts.wallet_page,
            wallet: None,
            egress: parts.egress,
        }
    }

    /// The account epoch every subscriber was last told about.
    pub(super) const fn epoch(&self) -> AccountEpoch {
        self.published_epoch
    }

    /// Whether what was asked under `epoch` is for whoever is signed in now. What was asked before the stored
    /// sign-in was read is.
    pub(super) fn is_still(&self, epoch: AccountEpoch) -> bool {
        epoch == self.published_epoch || self.restored_epoch == Some(self.published_epoch)
    }

    /// The account domain; `None` in a build without one.
    pub(super) fn service(&self) -> Option<&Arc<AccountService>> {
        self.host.as_ref().map(|account| &account.service)
    }

    /// Whether the turns on models of the platform wait for new credentials that do not come.
    pub(super) fn waits_for_credentials(&self) -> bool {
        self.service().is_some_and(|service| service.waits_for_credentials())
    }

    /// The account domain with what renews its credentials.
    pub(super) fn connection(&self) -> Option<(Arc<AccountService>, Arc<dyn AccountGateway>)> {
        self.host.as_ref().map(|account| (Arc::clone(&account.service), Arc::clone(&account.gateway)))
    }

    /// Who is signed in.
    pub(super) fn signed_in(&self) -> Option<AccountId> {
        self.service().and_then(|service| service.snapshot().account.clone())
    }

    /// Whether nobody is signed in because what is stored of the sign-in could not be read.
    pub(super) fn is_sign_in_unreadable(&self) -> bool {
        let is_unread = |account: &AccountHost| account.unreadable.contains(&LayoutKey::Auth);
        self.host.as_ref().is_some_and(is_unread) && self.signed_in().is_none()
    }

    /// The region the next sign-in uses.
    pub(super) fn edition(&self) -> Option<AccountEditionChoice> {
        self.host.as_ref().map(|account| account.edition)
    }

    pub(super) const fn egress(&self) -> Option<&Arc<EngineEgress>> {
        self.egress.as_ref()
    }

    /// What must forget an earlier account beside this host.
    pub(super) const fn web_surfaces(&self) -> Option<&Arc<dyn AccountEpochSink>> {
        self.web_surfaces.as_ref()
    }

    /// `change`, a change of the sign-in or its restore, for the account lane.
    fn change_job(
        window: Option<WindowId>,
        change: impl FnOnce() -> Result<AccountDone, HostError> + Send + 'static,
    ) -> Job<Self> {
        let change = move || -> Settle<Self> {
            let ended = change();
            Box::new(move |_, _, effects| {
                effects.look_again(AccountEffect::Ended { window, ended });
                None
            })
        };
        // What the account domain holds is what happened, and no other restore would say more.
        let change = Job::on(LaneName::Account, change).asked_in(window).within(&[]);
        change.if_lost(|_, _, effects| effects.look_again(AccountEffect::Lost))
    }

    /// Notes with the change to `epoch` what the wipe that followed it removed.
    fn epochs_wiped(&mut self, epoch: AccountEpoch, (report, left): (EpochWipeReport, bool), now: MonotonicInstant) {
        if left || !report.failures.is_empty() {
            self.wipe_failed(now);
        }
        if let Some(change) = self.epoch_log.iter_mut().rfind(|change| change.epoch == epoch) {
            change.wiped.wiped.extend(report.wiped);
            change.wiped.failures.extend(report.failures);
        }
    }

    /// Something of an ended epoch may still be there. One that is due again since is not put off.
    fn wipe_failed(&mut self, now: MonotonicInstant) {
        if self.wipe == EpochWipe::Settled {
            self.wipe = EpochWipe::Failed(now);
            self.refused_wipes += 1;
        }
    }

    /// Whether the account lane is to be asked for the wipe now.
    fn wipes_now(&self, now: impl FnOnce() -> MonotonicInstant) -> bool {
        match self.wipe {
            EpochWipe::Settled => false,
            EpochWipe::Due => true,
            EpochWipe::Failed(at) => WIPE_AGAIN_AFTER
                .get(self.refused_wipes.saturating_sub(1))
                .is_some_and(|pause| now().saturating_elapsed_since(at) >= pause * 1_000_000_000),
        }
    }
}

/// A change of the sign-in.
enum AccountChange {
    Start(AccountEditionChoice),
    Cancel,
    /// Signs out the account of this epoch; another one is left alone.
    SignOut(AccountEpoch),
    Callback(PkceCallback),
}

/// What a change of the sign-in, or the restore of the stored one, came to.
pub(super) enum AccountDone {
    Restored {
        unreadable: Vec<LayoutKey>,
        pending_nonce: Option<String>,
        epoch: AccountEpoch,
    },
    Started {
        edition: AccountEditionChoice,
        nonce: String,
    },
    Cancelled,
    /// What of the sign-in could not be removed is still stored.
    SignedOut {
        left: Option<SignInLeft>,
    },
    SignedIn {
        not_kept: Option<MutationFailure<StorageFailure>>,
    },
}

/// What a change of the sign-in works with, on whichever thread it runs.
struct AccountSeams {
    service: Arc<AccountService>,
    gateway: Arc<dyn AccountGateway>,
    secrets: Arc<dyn SecretSource>,
}

impl AccountSeams {
    fn run(self, change: AccountChange) -> Result<AccountDone, HostError> {
        match change {
            AccountChange::Start(edition) => self.start(edition),
            AccountChange::Cancel => {
                // Removing the stored challenge is best effort; the in-memory one is gone.
                let _ = self.service.cancel_pkce_sign_in();
                Ok(AccountDone::Cancelled)
            }
            AccountChange::SignOut(shown) => {
                let is_shown = shown == self.service.snapshot().epoch;
                if is_shown {
                    self.service.sign_out();
                }
                Ok(AccountDone::SignedOut { left: self.service.sign_in_left().filter(|_| is_shown) })
            }
            AccountChange::Callback(callback) => {
                let exchange = self.service.accept_pkce_callback(callback)?;
                let grant = self.gateway.exchange(&exchange)?;
                let applied = self.service.complete_sign_in(exchange.expected_epoch, grant)?;
                Ok(AccountDone::SignedIn { not_kept: applied.persisted.err() })
            }
        }
    }

    fn start(self, edition: AccountEditionChoice) -> Result<AccountDone, HostError> {
        let mut verifier = [0u8; VERIFIER_BYTES];
        let mut nonce = [0u8; NONCE_BYTES];
        self.secrets.fill(&mut verifier).map_err(|_| HostError::RandomSource)?;
        self.secrets.fill(&mut nonce).map_err(|_| HostError::RandomSource)?;
        let verifier = account_binding::base64url(&verifier);
        let nonce = account_binding::base64url(&nonce);
        let challenge = account_binding::code_challenge(&verifier);
        self.service.begin_pkce_sign_in(nonce.clone(), Redacted::new(verifier), PKCE_LIFETIME_MS)?;
        if let Err(error) = self.gateway.open_authorize(account_binding::edition_of(edition), &nonce, &challenge) {
            // Nothing waits for a browser that never opened.
            let _ = self.service.cancel_pkce_sign_in();
            return Err(error.into());
        }
        Ok(AccountDone::Started { edition, nonce })
    }
}

impl HostCore {
    pub(super) fn account_effect(&mut self, effect: AccountEffect) -> Result<(), HostError> {
        match effect {
            AccountEffect::CredentialsUsed(held) => self.credentials_used(held),
            AccountEffect::StatusFound { epoch, found } => {
                self.account.status_due.take_if(|due| *due == epoch);
                if let Ok(status) = found {
                    self.account_status_arrived(epoch, status);
                }
            }
            AccountEffect::Said { epoch, answer } => self.account_said(epoch, answer),
            AccountEffect::Ended { window, ended } => {
                self.start.account_restored();
                if let Err(error) = self.account_ended(ended) {
                    self.tell_asker(window, error);
                }
                self.restore_cloud();
                self.look_up_registration();
            }
            AccountEffect::Lost => {
                self.start.account_restored();
                self.publish_account();
                self.look_up_registration();
            }
        }
        Ok(())
    }

    /// The data root was emptied: no sign-in waits for its browser any more.
    pub(super) fn sign_in_cleared(&mut self) {
        if let Some(account) = self.account.host.as_mut() {
            account.pending_nonce = None;
        }
    }

    /// A call may have renewed the credentials, or learned that the sign-in is over: subscribers
    /// hear of it here, on the host's thread.
    pub(super) fn credentials_used(&mut self, held: Option<CredentialGeneration>) {
        let Some(account) = &self.account.host else { return };
        let now = account.service.snapshot();
        if now.epoch != self.account.published_epoch || Some(now.credential_generation) != held {
            self.publish_account();
        } else if account.service.waits_for_credentials() {
            // The turns that wait for them say so.
            self.kernel.redraw();
        }
    }

    /// Takes over what the platform said the account of `epoch` may use. The domain refuses it for an
    /// earlier account.
    fn account_status_arrived(&mut self, epoch: AccountEpoch, status: AccountStatusV1) {
        let Some(account) = &self.account.host else { return };
        let status = codepuppy_account::Command::RecordAccountStatus { expected_epoch: epoch, status };
        if account.service.apply(status).is_ok() {
            self.publish_account();
        }
    }

    fn account_seams(&self) -> Result<AccountSeams, HostError> {
        let account = self.account.host.as_ref().ok_or(HostError::AccountUnavailable)?;
        Ok(AccountSeams {
            service: Arc::clone(&account.service),
            gateway: Arc::clone(&account.gateway),
            secrets: Arc::clone(&account.secrets),
        })
    }

    /// Queues the restore of the stored sign-in on the account lane, once.
    pub(super) fn restore_account(&mut self) -> Result<(), TaskSubmitError> {
        let Some(files) = self.start.take_account() else { return Ok(()) };
        let Some(service) = self.account.host.as_ref().map(|account| Arc::clone(&account.service)) else {
            self.start.account_restored();
            self.look_up_registration();
            return Ok(());
        };
        self.note_restore("stored-sign-in");
        let source = files.clone();
        let queued = self.queue(AccountScope::change_job(None, move || {
            let report = source.read_restored();
            let pending_nonce = report.restored.pending_sign_in.as_ref().map(|pending| pending.state_nonce.clone());
            let epoch = service.restore_signed_in(report.restored).epoch;
            Ok(AccountDone::Restored { unreadable: report.unreadable, pending_nonce, epoch })
        }));
        if queued.is_err() {
            self.start.account_due(files);
        }
        queued
    }

    /// Takes over how a change of the sign-in ended and tells every subscriber.
    fn account_ended(&mut self, ended: Result<AccountDone, HostError>) -> Result<Option<LinkOutcome>, HostError> {
        self.kernel.redraw();
        let Some(account) = self.account.host.as_mut() else { return Err(HostError::AccountUnavailable) };
        let snapshot = account.service.snapshot();
        let restored = matches!(ended, Ok(AccountDone::Restored { .. }));
        let (mut not_kept, mut left) = (None, None);
        let outcome = match ended {
            Ok(AccountDone::Started { edition, nonce }) => {
                account.edition = edition;
                account.pending_nonce = Some(nonce);
                return Ok(None);
            }
            Ok(AccountDone::Restored { unreadable, pending_nonce, epoch }) => {
                account.unreadable = unreadable;
                account.pending_nonce = pending_nonce;
                self.account.restored_epoch = Some(epoch);
                // Now it is known whose the wallet sessions of earlier runs are, if anybody's.
                self.account.wipe = EpochWipe::Due;
                None
            }
            Ok(AccountDone::SignedIn { not_kept: failure }) => {
                not_kept = failure;
                Some(LinkOutcome::SignedIn { stored: not_kept.is_none() })
            }
            Ok(AccountDone::Cancelled) => {
                account.pending_nonce = None;
                return Ok(None);
            }
            Ok(AccountDone::SignedOut { left: still_there }) => {
                left = still_there;
                None
            }
            Err(error) => {
                if !snapshot.sign_in_pending {
                    account.pending_nonce = None;
                }
                return Err(error);
            }
        };
        if !snapshot.sign_in_pending {
            account.pending_nonce = None;
        }
        if let Some(edition) = snapshot.edition {
            account.edition = account_binding::choice_of(edition);
        }
        self.publish_account();
        if restored {
            self.restore_stored_models();
        }
        if let Some(failure) = not_kept {
            // The account works until the application ends; the user hears that it was not kept.
            // The link belongs to no window, so the newest one says it.
            if let Some(window) = self.windows.newest() {
                self.windows.tell(window, HostError::OperationRefused(status::sign_in_not_kept(&failure)));
            }
        }
        if snapshot.auth_state == AuthState::SignedIn {
            // The pending runs come first: they were waiting for the account.
            self.restore_cloud();
            // Without a cloud connection the balance stays unknown, and the page says so.
            if self.shows_account() { self.account_page_opened() } else { self.look_at_account() }
        }
        if let Some(left) = left {
            // Whoever signed out hears that it is over here, and what is not.
            return Err(HostError::OperationRefused(status::sign_in_left(left)));
        }
        Ok(outcome)
    }

    fn ask_account_status(&mut self) -> Result<(), HostError> {
        self.read_account_status()?;
        self.account.status_due = Some(self.account.published_epoch);
        Ok(())
    }

    /// Whether the platform is being asked what the account has. Without the lane that asks nothing is.
    pub(super) fn is_reading_account_status(&self) -> bool {
        self.account.status_due == Some(self.account.published_epoch) && self.kernel.lanes.cloud.pending() > 0
    }

    fn require_sign_in(&self) -> Result<(), HostError> {
        let account = self.account.host.as_ref().ok_or(HostError::AccountUnavailable)?;
        match account.service.snapshot().auth_state {
            AuthState::SignedIn => Ok(()),
            AuthState::ReauthRequired => Err(HostError::OperationRefused(Message::AccountReauthRequired)),
            AuthState::SignedOut => Err(HostError::Account(AccountError::NotSignedIn)),
        }
    }

    /// The account page of `window`.
    pub(super) fn account_page(&self, window: WindowId) -> feature_account::ViewProps {
        self.account_props(self.windows.get(&window).map_or(self.kernel.locale, |state| state.summary.locale))
    }

    fn account_props(&self, locale: Locale) -> feature_account::ViewProps {
        let host = self.account.host.as_ref();
        let sign_in = host.filter(|_| self.start.account_known()).map(|account| account.service.snapshot());
        let state = if host.is_some() && sign_in.is_none() {
            feature_account::AccountViewState::Reading
        } else {
            let nonce = host.and_then(|account| account.pending_nonce.as_deref());
            account_binding::state(sign_in.as_ref(), nonce, &self.account.reads, locale)
        };
        feature_account::ViewProps { state, edition: self.account.edition().unwrap_or_default() }
    }

    pub(super) fn resolve(&self, settings: &SettingsSnapshot) -> Result<RouteSelection, HostError> {
        let account = self.account.host.as_ref().ok_or(HostError::AccountUnavailable)?;
        let manual = settings.endpoints.clone().unwrap_or_default();
        Ok(account.service.resolve_endpoints(&account.process, &manual)?)
    }

    /// Tells every subscriber about the account domain's current state: the models domain its
    /// facts and, when the epoch advanced, the web surfaces and the egress fence.
    pub(super) fn publish_account(&mut self) {
        let Some(account) = &self.account.host else { return };
        let snapshot = account.service.snapshot();
        let facts = account_binding::facts(&snapshot);
        // Facts of the account domain's current epoch are never older than the models domain's.
        self.take_account_facts(facts).ok();
        if snapshot.epoch != self.account.published_epoch {
            let wiped = self
                .account
                .web_surfaces
                .as_ref()
                .map(|sink| sink.account_epoch_changed(snapshot.epoch, self.wallet_owner(&snapshot)))
                .unwrap_or_default();
            self.account.wipe = EpochWipe::Due;
            let revoked_tunnels =
                self.account.egress.as_ref().map_or(0, |egress| egress.account_changed(snapshot.epoch));
            self.account.published_epoch = snapshot.epoch;
            let previous_account = std::mem::replace(&mut self.account.published_account, snapshot.account.clone());
            self.account.reads = AccountReads::default();
            let models_epoch = self.models.snapshot().account_epoch;
            let fence = self.fence();
            let withdrawn_approvals = self.approvals.view().pending.len();
            self.advance_approval_fence(fence);
            // Engines started for the earlier account stop, and prompts waiting for one are not sent.
            if let Some(engine) = self.server.engine() {
                engine.account_changed(snapshot.epoch);
            }
            if !self.conversation.snapshot().projects.is_known() {
                // Nobody is left to say which chats there are.
                self.warm_up_again();
            }
            self.read_for_the_next_account();
            // The start an open picker waits for was among them.
            if self.windows.values().any(|state| state.summary.picker_open || state.summary.composer_picker_open) {
                self.models.ask_again();
            }
            self.cloud.account_is(snapshot.epoch);
            let _ = self.extensions_effect(ExtensionsEffect::AccountChanged {
                epoch: snapshot.epoch,
                previous: previous_account,
                current: snapshot.account.clone(),
            });
            let changed = codepuppy_preview::Command::FenceChanged {
                account_epoch: snapshot.epoch,
                engine_generation: self.server.generation(),
            };
            let preview_effects = self.preview(changed).map(|outcome| outcome.effects).unwrap_or_default();
            self.account.epoch_log.push(EpochPropagation {
                epoch: snapshot.epoch,
                models_epoch,
                wiped,
                revoked_tunnels,
                withdrawn_approvals,
                waiting_cloud_runs: self.cloud_waiting(),
                preview_effects,
            });
            self.wallet_follows(snapshot.epoch, snapshot.auth_state);
        }
        self.wipe_ended_epochs();
        self.sync_provider_keys();
        self.sync_custom_credentials();
        if let Some(engine) = self.server.engine() {
            // A renewed credential reaches a turn that still runs.
            engine.refresh_models();
        }
        self.look_up_registration();
        if self.models.is_known() {
            self.follow_waiting_sends();
        }
        self.kernel.redraw();
    }

    /// Whose wallet the epoch of `snapshot` opens.
    fn wallet_owner(&self, snapshot: &AccountSnapshot) -> WalletOwner {
        match snapshot.account.clone() {
            None => WalletOwner::Nobody,
            Some(account) if self.account.restored_epoch == Some(snapshot.epoch) => WalletOwner::Restored(account),
            Some(account) => WalletOwner::SignedIn(account),
        }
    }

    /// Hands the wipe that is due to the account lane of a staged start, else does it here. A lane that
    /// refuses it is asked again by the next poll and at the end of the host, and so is a disk, after a while.
    pub(super) fn wipe_ended_epochs(&mut self) {
        let clock = Arc::clone(&self.kernel.clock);
        if !self.account.wipes_now(|| clock.monotonic()) {
            return;
        }
        if self.account.wipe == EpochWipe::Due {
            self.account.refused_wipes = 0;
        }
        self.account.wipe = EpochWipe::Settled;
        let left = self.account.service().filter(|service| service.sign_in_left().is_some()).cloned();
        let sink = self.account.web_surfaces.clone();
        if left.is_none() && sink.is_none() {
            return;
        }
        let wipe = move || {
            let is_left = left.is_some_and(|service| service.remove_what_is_left().is_some());
            (sink.map(|sink| sink.wipe_ended_epochs()).unwrap_or_default(), is_left)
        };
        let epoch = self.account.published_epoch;
        if !self.start.is_staged() {
            return self.account.epochs_wiped(epoch, wipe(), clock.monotonic());
        }
        let begun = clock.monotonic();
        let wipe = move || -> Settle<AccountScope> {
            let wiped = wipe();
            let ended = clock.monotonic();
            Box::new(move |own, _, _| {
                own.epochs_wiped(epoch, wiped, ended);
                None
            })
        };
        let wipe = Job::on(LaneName::Account, wipe).if_lost(move |own, _, _| own.wipe_failed(begun));
        if self.submit(wipe).is_err() {
            self.account.wipe = EpochWipe::Due;
        }
    }

    /// Tries what is still to be wiped once more and waits for it until `deadline`: no session of an
    /// ended epoch outlives the host. Returns whether something is left on the disk.
    pub(super) fn finish_epoch_wipe(&mut self, deadline: Instant) -> bool {
        if matches!(self.account.wipe, EpochWipe::Failed(_)) {
            self.account.wipe = EpochWipe::Due;
        }
        self.wipe_ended_epochs();
        let ended = self.kernel.lanes.account.finish_until(deadline);
        self.absorb_jobs(ended);
        self.account.wipe != EpochWipe::Settled
    }

    /// The services the user added that have a key, each at the address it is for.
    pub(super) fn keyed_services(&self) -> BTreeSet<ServiceAt> {
        self.account.service().map(|service| service.byok_status().services.into_keys().collect()).unwrap_or_default()
    }
}

impl DesktopHost {
    /// Account facts published by the account domain (sign-in, sign-out, credit change). Facts
    /// of an older epoch are refused by the models domain.
    pub fn account_facts_arrived(&self, facts: AccountFacts) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.kernel.redraw();
        core.take_account_facts(facts)?;
        if core.models.is_known() {
            core.follow_waiting_sends();
        }
        Ok(core.models.snapshot().clone())
    }

    /// The account domain's published snapshot; `None` when this build has no account domain.
    pub fn account_snapshot(&self) -> Option<AccountSnapshot> {
        self.core.borrow().account.host.as_ref().map(|account| account.service.snapshot())
    }

    /// The account domain itself, for adapters that lease credentials and report expiries from
    /// other threads (renewal coalescing is the domain's).
    pub fn account_service(&self) -> Option<Arc<AccountService>> {
        self.core.borrow().account.host.as_ref().map(|account| Arc::clone(&account.service))
    }

    /// Credential files that existed at start but could not be read; left as they are.
    pub fn unreadable_credentials(&self) -> Vec<LayoutKey> {
        self.core.borrow().account.host.as_ref().map(|account| account.unreadable.clone()).unwrap_or_default()
    }

    /// Re-publishes the account domain's state after an adapter changed it (a renewal settled,
    /// a status arrived). Subscribers hear an epoch change exactly once.
    pub fn account_changed(&self) {
        self.core.borrow_mut().publish_account();
    }

    /// Every account epoch change the host propagated, oldest first.
    pub fn epoch_log(&self) -> Vec<EpochPropagation> {
        self.core.borrow().account.epoch_log.clone()
    }

    /// Resolves the routed endpoints now: process pins, then the settings document's manual pins,
    /// then the last login discovery, then the locked registry.
    pub fn resolve_endpoints(&self) -> Result<RouteSelection, HostError> {
        let core = self.core.borrow();
        let settings = core.settings.shared_snapshot();
        core.resolve(&settings)
    }

    /// A press on the account page. The press carries the account epoch the window showed, not
    /// the current one: a window still drawn for an earlier account cannot sign out the account that
    /// replaced it.
    pub fn account_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            if !core.windows.contains_key(&window) {
                return Err(HostError::UnknownWindow);
            }
            let shown = core.shown_epoch(window);
            feature_account::intent_action(&core.account_page(window), intent).map(|action| match action {
                AccountAction::SignOut { .. } => AccountAction::SignOut { epoch: shown },
                AccountAction::Reauthenticate { .. } => AccountAction::Reauthenticate { epoch: shown },
                AccountAction::Read { what, .. } => AccountAction::Read { what, epoch: shown },
                AccountAction::ExportBills { .. } => AccountAction::ExportBills { epoch: shown },
                AccountAction::OpenWeb { page, .. } => AccountAction::OpenWeb { page, epoch: shown },
                other @ (AccountAction::SignIn(_) | AccountAction::CancelSignIn) => other,
            })
        };
        match action {
            Some(action) => self.account_action(window, action),
            None => Ok(()),
        }
    }

    /// Forwards an account page action to the account domain. A press carrying an earlier
    /// account epoch is dropped: it belongs to an account that is gone.
    pub fn account_action(&self, window: WindowId, action: AccountAction) -> Result<(), HostError> {
        let change = {
            let mut guard = self.core.borrow_mut();
            let core = &mut *guard;
            if !core.windows.contains_key(&window) && !core.account.is_wallet(window) {
                return Err(HostError::UnknownWindow);
            }
            core.mark(StartupMilestone::InputReady);
            let account = core.account.host.as_mut().ok_or(HostError::AccountUnavailable)?;
            let epoch = account.service.snapshot().epoch;
            match action {
                AccountAction::CancelSignIn => AccountChange::Cancel,
                AccountAction::SignIn(edition) => AccountChange::Start(edition),
                // A press of a window drawn for an earlier account is dropped.
                AccountAction::SignOut { epoch: shown }
                | AccountAction::Reauthenticate { epoch: shown }
                | AccountAction::Read { epoch: shown, .. }
                | AccountAction::ExportBills { epoch: shown }
                | AccountAction::OpenWeb { epoch: shown, .. }
                    if shown != epoch =>
                {
                    return Ok(());
                }
                AccountAction::Read { what, .. } => {
                    core.read_account(what);
                    return Ok(());
                }
                AccountAction::ExportBills { .. } => {
                    core.export_bills(window);
                    return Ok(());
                }
                AccountAction::OpenWeb { page, .. } => return core.open_web(window, page),
                AccountAction::SignOut { epoch: shown } => AccountChange::SignOut(shown),
                AccountAction::Reauthenticate { .. } => AccountChange::Start(account.edition),
            }
        };
        self.change_account(Some(window), change).map(|_| ())
    }

    /// Runs `change` on the account lane of a staged start, else here. The host is not borrowed
    /// while the browser or the token endpoint is asked.
    fn change_account(
        &self,
        window: Option<WindowId>,
        change: AccountChange,
    ) -> Result<Option<LinkOutcome>, HostError> {
        let seams = {
            let mut core = self.core.borrow_mut();
            let seams = core.account_seams()?;
            if core.start.is_staged() {
                core.submit(AccountScope::change_job(window, move || seams.run(change)))?;
                return Ok(None);
            }
            seams
        };
        let ended = seams.run(change);
        self.core.borrow_mut().account_ended(ended)
    }

    pub(super) fn complete_sign_in(&self, route: DeepLinkRoute) -> Result<LinkOutcome, HostError> {
        let DeepLinkRoute::AuthCallback { state, code } = route else {
            return Err(HostError::DeepLink(DeepLinkError::UnknownRoute));
        };
        let callback = AccountChange::Callback(PkceCallback { state_nonce: state, code });
        Ok(self.change_account(None, callback)?.unwrap_or(LinkOutcome::SigningIn))
    }
}

/// What tests make of the account without a sign-in.
#[cfg(test)]
impl AccountScope {
    pub(super) const fn set_epoch(&mut self, epoch: AccountEpoch) {
        self.published_epoch = epoch;
    }

    /// No account domain is there, and `epoch` is the last one that was told about.
    pub(super) fn set_unconnected(&mut self, epoch: AccountEpoch) {
        self.host = None;
        self.published_epoch = epoch;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, mpsc};

    use codepuppy_account::{
        AccessToken, AccountIdentity, IssuedCredentials, PkceExchange, PlatformPurposeScope, SignInGrant, WalletSession,
    };
    use codepuppy_cloud::{
        CloudAnswer, CloudFailure, CloudRoute, CloudTransportPort, DirectCloudHttpRequest, ReconcileFinding,
    };
    use codepuppy_contracts::entities::{AccountId, RequestId, WebSurfaceProfile};
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
    use codepuppy_contracts::storage::Confidentiality;
    use codepuppy_platform::web_surface::NativeWebViewBackend;
    use codepuppy_platform::{
        BrowserError, BrowserOpener, HttpUrl, ManagedWebSurfaceCarrier, OsMasterKeyStore, PlatformWebSurfaceBackend,
        SystemHttpClient, WebSurfaceHandle,
    };
    use codepuppy_workspace::{ClearLevel, ClearSubsystem};
    use feature_account::wallet::WALLET_VIEW_KEY;

    use super::*;
    use crate::application::UserFiles;
    use crate::composition::production::{HostSeams, production_ports};
    use crate::composition::{HostConfig, HostEnvironment, PlatformWriteHardening, compose};
    use crate::runtime::RuntimeDiagnostics;

    /// What every credential and session of these tests contains, to look for where none may be.
    const SECRET: &str = "never-shown";

    /// A data root of its own for each test, gone with it.
    struct Root(PathBuf);

    impl Root {
        fn new() -> Root {
            // Unique across runs: seeded with the time and a random nonce.
            let name = HostEnvironment::system(|_| None).ids.mint_request_id().unwrap();
            Root(std::env::temp_dir().join(format!("cp-account-{}", name.as_str())))
        }

        fn layout(&self) -> DataRootLayout {
            DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(self.0.clone()).unwrap() }
        }

        fn partitions(&self) -> PathBuf {
            self.0.join("Partitions")
        }

        /// The wallet sessions on the disk.
        fn wallets(&self) -> Vec<String> {
            let stored = PlatformWebSurfaceBackend::new(self.partitions()).stored_partitions().unwrap();
            stored.into_iter().map(|partition| partition.name).collect()
        }

        /// What the partition of the one wallet session there is holds, by file.
        fn kept(&self) -> BTreeMap<String, Vec<u8>> {
            let wallets = self.wallets();
            assert_eq!(wallets.len(), 1, "{wallets:?}");
            let partition = self.partitions().join(&wallets[0]);
            codepuppy_platform::filesystem::read_folder(&partition, 16, 64 * 1024).unwrap().files
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let composition = compose(&self.layout(), &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            let now = HostEnvironment::system(|_| None).clock.monotonic();
            let mut clear = DataClearCoordinator::default();
            let generation = clear.begin(ClearLevel::Data, now, 5_000).unwrap();
            for subsystem in ClearSubsystem::ALL {
                clear.report_drained(generation, subsystem, now).unwrap();
            }
            composition.wiper.wipe(&clear.authorize_wipe(generation).unwrap()).unwrap();
        }
    }

    fn write(path: &Path) {
        codepuppy_storage::write_durable(path, b"kept", Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
    }

    /// The user's browser: every address it was given.
    #[derive(Default)]
    struct Browser(Mutex<Vec<String>>);

    impl BrowserOpener for Browser {
        fn open(&self, url: &HttpUrl) -> Result<(), BrowserError> {
            self.0.lock().unwrap().push(url.as_str().to_owned());
            Ok(())
        }
    }

    /// The website: it signs in whoever is next and vouches for a wallet unless told not to.
    #[derive(Default)]
    struct Website {
        nonce: Mutex<String>,
        next: Mutex<String>,
        /// The refresh credentials a wallet session was asked for with.
        wallets: Mutex<Vec<String>>,
        refuses: Mutex<Option<GatewayError>>,
        /// The next session is answered only once this says so.
        held: Mutex<Option<mpsc::Receiver<()>>>,
    }

    impl AccountGateway for Website {
        fn open_authorize(&self, _: codepuppy_account::Edition, nonce: &str, _: &str) -> Result<(), GatewayError> {
            nonce.clone_into(&mut self.nonce.lock().unwrap());
            Ok(())
        }

        fn exchange(&self, _: &PkceExchange) -> Result<SignInGrant, GatewayError> {
            let name = self.next.lock().unwrap().clone();
            let issued_at = UtcTimestamp::from_epoch_millis(0);
            let expires_at = UtcTimestamp::from_epoch_millis(i64::MAX / 2);
            let platform: BTreeMap<_, _> = PlatformPurposeScope::ROUTE_BUNDLE
                .into_iter()
                .map(|scope| {
                    let token = Redacted::new(format!("{name}-{SECRET}-{}", scope.wire()));
                    (scope, AccessToken::new(token, expires_at).unwrap())
                })
                .collect();
            let refresh_token = Redacted::new(format!("{name}-{SECRET}-refresh"));
            Ok(SignInGrant {
                identity: AccountIdentity {
                    account_id: AccountId::new(format!("acct_{name}")).unwrap(),
                    display_name: name,
                    masked_phone_or_email: String::from("138****1234"),
                },
                edition: Some(codepuppy_account::Edition::Cn),
                credentials: IssuedCredentials { issued_at, platform, archive: None, refresh_token },
                discovery: None,
            })
        }

        fn wallet_session(&self, refresh_token: &Redacted<String>) -> Result<WalletSession, GatewayError> {
            self.wallets.lock().unwrap().push(refresh_token.expose_secret().clone());
            if let Some(held) = self.held.lock().unwrap().take() {
                held.recv().unwrap();
            }
            match *self.refuses.lock().unwrap() {
                Some(refusal) => Err(refusal),
                None => Ok(WalletSession {
                    ticket: Redacted::new(format!("ticket-of-{}", refresh_token.expose_secret())),
                    expires_at: UtcTimestamp::from_epoch_millis(i64::MAX / 2),
                }),
            }
        }
    }

    /// The composed application on `root` with its account page open. Its web surfaces, partitions and
    /// wallet page are the ones the binary has; the browser and the website stand outside.
    struct Desktop {
        host: DesktopHost,
        window: WindowId,
        browser: Arc<Browser>,
        website: Arc<Website>,
        carrier: Arc<ManagedWebSurfaceCarrier<PlatformWebSurfaceBackend>>,
    }

    /// The cloud: it keeps schedules, and hears whose credential each request came with.
    #[derive(Default)]
    struct Cloud {
        asked: Mutex<Vec<(CloudRoute, String)>>,
        kept: Mutex<Vec<serde_json::Value>>,
    }

    impl Cloud {
        fn answer(
            &self,
            request: &DirectCloudHttpRequest,
            by: String,
        ) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
            let route = request.route();
            self.asked.lock().unwrap().push((route, by));
            let body = match route {
                CloudRoute::ScheduleMake => {
                    let sent: serde_json::Value = serde_json::from_slice(request.body()).unwrap_or_default();
                    let created = serde_json::json!({
                        "id": "sch_1",
                        "enabled": true,
                        "next_fire_at": null,
                        "disabled_reason": null,
                        "envelope": sent.get("envelope").cloned().unwrap_or(serde_json::Value::Null),
                    });
                    self.kept.lock().unwrap().push(created.clone());
                    created
                }
                CloudRoute::Schedules => serde_json::json!({ "schedules": self.kept.lock().unwrap().clone() }),
                CloudRoute::FiredJobs => serde_json::json!({ "jobs": [] }),
                CloudRoute::ScheduleEnd => {
                    self.kept.lock().unwrap().clear();
                    serde_json::json!({ "ok": true })
                }
                _ => return Err(MutationFailure::definite(CloudFailure::NotFound)),
            };
            Ok(CloudAnswer::Body(body.to_string().into_bytes()))
        }

        /// Who asked for `route`.
        fn asked(&self, route: CloudRoute) -> Vec<String> {
            let asked = self.asked.lock().unwrap();
            asked.iter().filter(|(known, _)| *known == route).map(|(_, by)| by.clone()).collect()
        }
    }

    impl CloudTransportPort for Cloud {
        fn send(&self, request: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
            self.answer(request, String::from("whoever is signed in"))
        }

        fn credential(&self, epoch: AccountEpoch, route: CloudRoute) -> Option<Redacted<String>> {
            Some(Redacted::new(format!("{route:?} of {}", epoch.get())))
        }

        fn reconcile_by_request_id(&self, _: AccountEpoch, _: &RequestId) -> ReconcileFinding {
            ReconcileFinding::NotReceived
        }
    }

    impl Desktop {
        fn on(root: &Root) -> Desktop {
            Self::with(root, None)
        }

        fn with(root: &Root, cloud: Option<Arc<dyn CloudTransportPort>>) -> Desktop {
            let (browser, website) = (Arc::new(Browser::default()), Arc::new(Website::default()));
            let system = HostEnvironment::system(|_| None);
            let seams = HostSeams {
                clock: system.clock,
                ids: system.ids,
                secrets: system.secrets,
                key_store: Arc::new(OsMasterKeyStore::for_host(None, None)),
                http: Arc::new(SystemHttpClient::default()),
                browser: browser.clone(),
                engine: None,
                egress_listener: None,
                process_endpoints: system.process_endpoints,
                environment_keys: Vec::new(),
                user_files: UserFiles::default(),
                system: crate::application::system::SystemPorts::default(),
            };
            // Composed without the key store: nothing of a test reaches the keychain.
            let composition = compose(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            let diagnostics = Arc::new(RuntimeDiagnostics::default());
            let ports = production_ports(&composition, BuildChannel::Dev, None, seams, diagnostics);
            let carrier = Arc::clone(&ports.web_surfaces);
            let mut environment = HostEnvironment::connected(ports).unwrap();
            environment.gateway = website.clone();
            // The network of the catalog and of the account page is not this test's.
            environment.catalog_feed = None;
            environment.cloud_transport = cloud;
            let account =
                AccountFacts { epoch: AccountEpoch::new(1), logged_in: false, account_usable: false, verified: true };
            let config =
                HostConfig { workspace: None, account, catalog: CatalogFacts::default(), locale: Locale::ZhCn };
            let host = composition.desktop_host(config, environment);
            let window = host.open_window(Surface::Account).window();
            let desktop = Desktop { host, window, browser, website, carrier };
            desktop.settle();
            desktop
        }

        /// Everything queued lands.
        fn settle(&self) {
            for _ in 0..4 {
                self.host.schedule_l2_restore();
                self.host.flush_background();
                self.host.poll_background();
            }
        }

        fn act(&self, action: AccountAction) {
            self.host.account_action(self.window, action).unwrap();
            self.settle();
        }

        fn epoch(&self) -> AccountEpoch {
            self.host.account_snapshot().unwrap().epoch
        }

        /// The browser comes back with a sign-in of `name`, whoever was signed in before.
        fn sign_in(&self, name: &str) {
            name.clone_into(&mut self.website.next.lock().unwrap());
            self.act(AccountAction::SignIn(AccountEditionChoice::default()));
            let nonce = self.website.nonce.lock().unwrap().clone();
            self.host.ingest_deep_link(&format!("codepuppy://auth/callback?state={nonce}&code=granted")).unwrap();
            self.settle();
            let account = self.host.account_snapshot().unwrap().account.unwrap();
            assert_eq!(account.as_str(), format!("acct_{name}"));
        }

        fn open_wallet(&self) {
            self.act(AccountAction::OpenWeb { page: WebPage::TopUp, epoch: self.epoch() });
        }

        fn pages(&self) -> Vec<String> {
            self.browser.0.lock().unwrap().clone()
        }

        /// The page every open wallet is on, and the cookie it is signed in with.
        fn wallets(&self) -> Vec<(String, String)> {
            let handles = (1..32).map(WebSurfaceHandle);
            let shown = handles.filter_map(|handle| {
                let state = self.carrier.backend().surface(handle)?;
                assert_eq!(state.policy.profile, WebSurfaceProfile::WalletSession);
                let cookie = self.carrier.backend().session_cookie(handle)?;
                Some((state.document?.url, cookie.header().expose_secret().clone()))
            });
            shown.collect()
        }

        /// What the window of the website's pages shows; nothing without one.
        fn wallet_says(&self) -> Option<String> {
            let page = self.host.wallet_page(self.host.wallet_window()?).unwrap();
            let says = |error| matches!(error, Some(HostError::OperationRefused(Message::AccountWalletUnavailable)));
            assert!(!says(self.host.job_error(self.window)), "it is said there and nowhere else");
            Some(format!("{page:?}"))
        }

        /// How many wallet surfaces the last account change closed, and how many sessions it wiped.
        fn ended(&self) -> (usize, usize) {
            let wiped = self.host.epoch_log().pop().unwrap().wiped;
            assert_eq!(wiped.failures, []);
            (wiped.closed.len(), wiped.wiped.len())
        }
    }

    /// The user's browser may be signed in to the website as somebody else: it takes no part.
    #[test]
    fn the_wallet_is_signed_in_for_its_account_in_a_partition_of_its_own_and_in_no_browser() {
        let root = Root::new();
        let desktop = Desktop::on(&root);
        desktop.sign_in("b");
        assert_eq!(root.wallets(), [] as [&str; 0], "nothing is there before the wallet is asked for");

        desktop.open_wallet();
        assert_eq!(desktop.pages(), [] as [&str; 0]);
        let session = format!("alpha_session=ticket-of-b-{SECRET}-refresh; Path=/; HttpOnly; SameSite=Lax; Secure");
        let wallet = "https://codepuppy.cn/wallet?tab=recharge";
        assert_eq!(desktop.wallets(), [(wallet.to_owned(), session)]);
        assert!(desktop.wallet_says().is_some_and(|page| page.contains(WALLET_VIEW_KEY) && !page.contains(SECRET)));
        let opened = root.wallets();
        let kept = root.kept();
        assert_eq!(kept.len(), 1, "the session the website answered with is in its partition");
        for bytes in kept.values() {
            let text = String::from_utf8_lossy(bytes);
            assert!(!text.contains(SECRET) && !text.contains("ticket"), "whoever reads the folder learns nothing");
        }
        desktop.open_wallet();
        assert_eq!(root.wallets(), opened, "a second press goes on in the same partition");
        assert_eq!((root.kept().len(), desktop.wallets().len(), desktop.pages().len()), (1, 1, 0));
        assert_eq!(*desktop.website.wallets.lock().unwrap(), vec![format!("b-{SECRET}-refresh"); 2]);
        assert!(!format!("{opened:?}").contains(SECRET));
    }

    #[test]
    fn signing_out_or_changing_the_account_closes_the_wallet_and_wipes_its_session() {
        let root = Root::new();
        let desktop = Desktop::on(&root);
        desktop.sign_in("a");
        desktop.open_wallet();
        desktop.open_wallet();
        let of_a = root.wallets();
        assert_eq!(root.kept().len(), 1);
        assert!(desktop.wallet_says().is_some());
        desktop.act(AccountAction::SignOut { epoch: desktop.epoch() });
        assert_eq!(desktop.wallet_says(), None, "its window goes with it");
        assert_eq!((root.wallets(), desktop.wallets()), (Vec::new(), Vec::new()));
        assert_eq!(desktop.ended(), (1, 1));

        desktop.sign_in("b");
        desktop.open_wallet();
        let of_b = root.wallets();
        assert_eq!(root.kept().len(), 1);
        desktop.sign_in("c");
        assert_eq!(root.wallets(), [] as [&str; 0], "b is gone without a sign-out in between");
        assert_eq!(desktop.wallet_says(), None, "and so is the window of its wallet");
        assert_eq!(desktop.ended(), (1, 1));
        desktop.open_wallet();
        let of_c = root.wallets();
        assert_eq!(of_c.len(), 1);
        assert!(of_c != of_b && of_c != of_a, "each account gets a session no other one had");
    }

    #[test]
    fn a_wallet_session_that_comes_after_its_account_is_gone_is_kept_nowhere() {
        let root = Root::new();
        let desktop = Desktop::on(&root);
        desktop.sign_in("a");
        let (answer, held) = mpsc::channel();
        *desktop.website.held.lock().unwrap() = Some(held);
        let epoch = desktop.epoch();
        let open = AccountAction::OpenWeb { page: WebPage::TopUp, epoch };
        desktop.host.account_action(desktop.window, open).unwrap();
        let until = |done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + std::time::Duration::from_secs(20);
            while !done() {
                assert!(Instant::now() < deadline);
                desktop.host.poll_background();
                std::thread::yield_now();
            }
        };
        until(&|| desktop.website.wallets.lock().unwrap().len() == 1);
        desktop.host.account_action(desktop.window, AccountAction::SignOut { epoch }).unwrap();
        until(&|| desktop.host.account_snapshot().unwrap().account.is_none() && desktop.epoch() != epoch);
        answer.send(()).unwrap();
        desktop.settle();
        assert_eq!((root.wallets(), desktop.pages()), (Vec::new(), Vec::new()));
        assert_eq!(desktop.wallet_says(), None, "nobody waits for it any more");
        desktop.sign_in("b");
        assert_eq!((root.wallets(), desktop.wallets()), (Vec::new(), Vec::new()));
    }

    /// The dialog of the system asked about what was there. What another program puts there after that is not
    /// what the user agreed to lose.
    #[test]
    fn the_bills_replace_what_the_user_agreed_to_and_nothing_that_came_there_since() {
        let root = Root::new();
        let desktop = Desktop::on(&root);
        let place = root.partitions().join("bills.csv");
        let there = || codepuppy_platform::filesystem::read_folder(&root.partitions(), 4, 64).unwrap().files;
        let only = |text: &str| BTreeMap::from([("bills.csv".to_owned(), text.as_bytes().to_vec())]);
        let busy = desktop.host.core.borrow_mut().hold_lane(LaneName::Folder);
        desktop.host.save_text(desktop.window, place.clone(), "ours".to_owned());
        write(&place);
        drop(busy);
        desktop.settle();
        assert_eq!(there(), only("kept"), "and nothing it began is left");
        let taken = HostError::OperationRefused(Message::WorkspaceFileCopyTaken);
        assert_eq!(desktop.host.job_error(desktop.window), Some(taken));

        // The same place once more: the dialog has asked about what is there now.
        desktop.host.save_text(desktop.window, place, "ours".to_owned());
        desktop.settle();
        assert_eq!((there(), desktop.host.job_error(desktop.window)), (only("ours"), None));
    }

    #[test]
    fn a_wallet_the_website_does_not_vouch_for_opens_nothing() {
        // A renewal does not work here either, so nothing says that the sign-in is over.
        for refusal in [GatewayError::Refused, GatewayError::Unreachable] {
            let root = Root::new();
            let desktop = Desktop::on(&root);
            desktop.sign_in("a");
            *desktop.website.refuses.lock().unwrap() = Some(refusal);
            desktop.open_wallet();
            assert_eq!(desktop.website.wallets.lock().unwrap().len(), 1, "it was asked");
            assert_eq!((root.wallets(), desktop.pages()), (Vec::new(), Vec::new()), "{refusal:?}");
            let said = desktop.wallet_says().unwrap();
            assert!(said.contains("account.unreachable") && !said.contains(WALLET_VIEW_KEY), "{said}");
        }
    }

    #[test]
    fn a_disk_that_takes_no_partition_opens_no_wallet_anywhere_and_says_so() {
        let root = Root::new();
        // A file where the partitions go.
        write(&root.partitions());
        let desktop = Desktop::on(&root);
        desktop.sign_in("b");
        desktop.open_wallet();
        assert_eq!(desktop.pages(), [] as [&str; 0], "the browser may be signed in as somebody else");
        assert!(desktop.wallet_says().is_some_and(|page| page.contains("account.wallet.unavailable")));
        assert_eq!(desktop.wallets(), []);
    }

    // ── what the cloud keeps for an account ─────────────────────────────────────────────────

    /// Under I-46, an account leaving before the schedule is on record freezes the old operation:
    /// no stale-credential DELETE is sent and the schedule is not recorded under the new state.
    #[test]
    fn a_schedule_made_for_an_account_that_left_before_it_was_on_record_freezes_without_stale_delete() {
        use feature_automation::{FeatureAction, Setting, TextInput};
        for signs_out_first in [false, true] {
            let root = Root::new();
            let cloud = Arc::new(Cloud::default());
            let desktop = Desktop::with(&root, Some(cloud.clone()));
            desktop.sign_in("ada");
            let asked = desktop.epoch();
            let ends = |lane| {
                let mut core = desktop.host.core.borrow_mut();
                let ended = core.kernel.lane(lane).finish();
                assert!(core.absorb_jobs(ended), "{lane:?}");
            };
            let press = |action| desktop.host.automation_action(desktop.window, action).unwrap();
            desktop.host.core.borrow_mut().type_automation(
                desktop.window,
                TextInput::Sentence,
                String::from("每天 9 点总结昨天的新闻"),
            );
            press(FeatureAction::Set { id: None, setting: Setting::InCloud(true) });
            let release_pre = desktop.host.core.borrow_mut().hold_lane(LaneName::Automation);
            press(FeatureAction::Create);
            {
                let core = desktop.host.core.borrow();
                let new = core.windows.get(&desktop.window).unwrap().parts.automation().new_automation().unwrap();
                assert!(new.failure.is_none(), "{:?} {:?}", new.failure, desktop.host.job_error(desktop.window));
            }
            let cloud_ended = desktop.host.core.borrow_mut().kernel.lane(LaneName::Cloud).finish();
            desktop.host.core.borrow_mut().absorb_jobs(cloud_ended);
            assert_eq!(
                cloud.asked(CloudRoute::ScheduleMake).len(),
                0,
                "POST must not leave before the pre-send ledger write completes on Automation lane"
            );
            release_pre.send(()).unwrap();
            ends(LaneName::Automation);
            let release_post = desktop.host.core.borrow_mut().hold_lane(LaneName::Automation);
            desktop.host.poll_background();
            let deadline = Instant::now() + std::time::Duration::from_secs(5);
            while cloud.asked(CloudRoute::ScheduleMake).is_empty() {
                assert!(Instant::now() < deadline, "ScheduleMake did not leave within 5s after pre-write receipt");
                desktop.host.poll_background();
                std::thread::yield_now();
            }
            if !signs_out_first {
                ends(LaneName::Cloud);
            }
            desktop.host.account_action(desktop.window, AccountAction::SignOut { epoch: asked }).unwrap();
            ends(LaneName::Account);
            assert_ne!(desktop.epoch(), asked);
            release_post.send(()).unwrap();
            desktop.settle();
            assert_eq!(cloud.asked(CloudRoute::ScheduleMake).len(), 1);
            assert_eq!(
                cloud.asked(CloudRoute::ScheduleEnd),
                Vec::<String>::new(),
                "signed out first: {signs_out_first}"
            );
            assert_eq!(desktop.host.automation_snapshot().unwrap().tasks, []);

            // Proof over a process restart on the same data root folder: when ada signs back in on a
            // newly opened Desktop, the pre-recorded pending entry is read from disk and cleans up the orphan.
            drop(desktop);
            let restarted = Desktop::with(&root, Some(cloud.clone()));
            restarted.sign_in("ada");
            restarted.host.poll_automation_schedule();
            restarted.settle();
            assert_eq!(
                (
                    cloud.asked(CloudRoute::ScheduleMake).len(),
                    cloud.asked(CloudRoute::ScheduleEnd).len(),
                    restarted.host.automation_snapshot().unwrap().tasks.len(),
                ),
                (1, 1, 0),
                "restarted process must recover pre-recorded orphan and delete it once (signed_out_first={signs_out_first})"
            );
        }
    }
}
