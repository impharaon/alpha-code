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

use codepuppy_account::wallet_flow::EpochWipePlan;
use codepuppy_account::{
    AccountOrigin, AccountStatusV1, AuthState, CredentialGeneration, Edition, RestoredAccount, ServiceAt, SignInChange,
    SignInLeft, SignInOutcome,
};
use codepuppy_cloud::DomainError as CloudError;
use codepuppy_contracts::entities::AccountId;
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_platform::WalletOwner;
use codepuppy_platform::web_surface::WebsiteSession;
use codepuppy_storage::CredentialLook;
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
}

/// The account scope (`LifecycleScope::Account`): the identity, the epoch every subscriber was last
/// told about and what must forget an earlier account.
pub(super) struct AccountScope {
    host: Option<AccountHost>,
    published_epoch: AccountEpoch,
    published_account: Option<AccountId>,
    epoch_log: Vec<EpochPropagation>,
    /// Epoch whose credentials are currently being renewed ahead of their end.
    renewing_epoch: Option<AccountEpoch>,
    /// What the account service said to the account of `published_epoch`.
    reads: AccountReads,
    web_surfaces: Option<Arc<dyn AccountEpochSink>>,
    wipe: EpochWipePlan,
    wallet_page: Option<Arc<dyn WalletPagePort>>,
    /// The window of the website's pages about the account, while it is open.
    wallet: wallet::AccountWalletDesk,
    egress: Option<Arc<EngineEgress>>,
    #[cfg(test)]
    after_read: std::cell::RefCell<Option<Box<dyn FnMut()>>>,
}

/// What the account domain starts from.
pub(super) struct AccountStart {
    pub(super) credentials: Box<dyn codepuppy_account::Ports>,
    pub(super) clock: Arc<dyn ClockPort>,
    pub(super) tier: codepuppy_account::EnvironmentTier,
    pub(super) epoch: AccountEpoch,
    pub(super) restored: RestoredAccount,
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

impl AccountScope {
    /// The persisted identity is restored first: every other domain starts at the account epoch it settles
    /// on, so nothing is built for an account that is already gone.
    pub(super) fn start(parts: AccountStart) -> Self {
        let AccountStart { restored, settings, process, tier, link, gateway, secrets, .. } = parts;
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
            AccountHost { service, gateway, secrets, process }
        });
        Self {
            host,
            published_epoch,
            published_account,
            epoch_log: Vec::new(),
            renewing_epoch: None,
            reads: AccountReads::for_epoch(published_epoch),
            web_surfaces: parts.web_surfaces,
            wipe: EpochWipePlan::default(),
            wallet_page: parts.wallet_page,
            wallet: wallet::AccountWalletDesk::default(),
            egress: parts.egress,
            #[cfg(test)]
            after_read: std::cell::RefCell::default(),
        }
    }

    /// The account epoch every subscriber was last told about.
    pub(super) const fn epoch(&self) -> AccountEpoch {
        self.published_epoch
    }

    /// Live epoch of the account domain; falls back to `published_epoch` in builds without one.
    pub(super) fn live_epoch(&self) -> AccountEpoch {
        self.service().map_or(self.published_epoch, |service| service.current_epoch())
    }

    #[cfg(test)]
    pub(super) fn after_each_read(&self, after: impl FnMut() + 'static) {
        *self.after_read.borrow_mut() = Some(Box::new(after));
    }

    /// What the account is at this moment, read once for a whole frame or press. `has_looked` says whether anybody did
    /// at what is stored of the sign-in.
    fn frame(&self, has_looked: bool) -> AccountFrame {
        let reading = self.service().map(|service| service.reading(has_looked));
        #[cfg(test)]
        if let Some(after) = self.after_read.borrow_mut().as_mut() {
            after();
        }
        let epoch = reading.as_ref().map_or(self.published_epoch, |r| r.snapshot.epoch);
        AccountFrame { epoch, reading }
    }

    /// What the page of the account shows under one `frame` reading.
    pub(super) fn props_from(&self, frame: &AccountFrame, locale: Locale) -> feature_account::ViewProps {
        account_binding::page_props(frame.reading.as_ref(), &self.reads, locale)
    }

    /// Whether what was asked under `epoch` is for whoever is signed in now. What was asked before the stored
    /// sign-in was read is.
    pub(super) fn is_still(&self, epoch: AccountEpoch) -> bool {
        self.service()
            .map_or(epoch == self.published_epoch, |service| service.continues_epoch(epoch, self.published_epoch))
    }

    /// The account domain; `None` in a build without one.
    pub(super) fn service(&self) -> Option<&Arc<AccountService>> {
        self.host.as_ref().map(|account| &account.service)
    }

    pub(super) fn is_signed_in(&self) -> bool {
        self.service().is_some_and(|service| service.is_signed_in())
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

    /// The same, and since when.
    pub(super) fn here(&self) -> codepuppy_session::SignedIn {
        let is = self.service().map(|service| service.snapshot());
        let epoch = is.as_ref().map_or(self.published_epoch, |is| is.epoch);
        codepuppy_session::SignedIn { epoch, account: is.and_then(|is| is.account.clone()) }
    }

    /// Whether nobody is signed in because what is stored of the sign-in could not be read.
    pub(super) fn is_sign_in_unreadable(&self) -> bool {
        self.service().is_some_and(|service| service.is_sign_in_unread())
    }

    /// The region the next sign-in uses.
    pub(super) fn edition(&self) -> Option<AccountEditionChoice> {
        self.service().map(|service| account_binding::choice_of(service.chosen_edition()))
    }

    pub(super) fn resolve(&self, settings: &SettingsSnapshot) -> Result<RouteSelection, HostError> {
        let account = self.host.as_ref().ok_or(HostError::AccountUnavailable)?;
        let manual = settings.endpoints.clone().unwrap_or_default();
        Ok(account.service.resolve_endpoints(&account.process, &manual)?)
    }

    fn wallet_owner(&self, snapshot: &AccountSnapshot) -> WalletOwner {
        let Some(service) = self.service() else { return WalletOwner::Nobody };
        match service.account_origin(snapshot) {
            AccountOrigin::Nobody => WalletOwner::Nobody,
            AccountOrigin::Restored(account) => WalletOwner::Restored(account),
            AccountOrigin::SignedIn(account) => WalletOwner::SignedIn(account),
        }
    }

    pub(super) fn keyed_services(&self) -> BTreeSet<ServiceAt> {
        self.service().map(|service| service.keyed_services()).unwrap_or_default()
    }

    fn sign_in_runner(
        &self,
        change: AccountChange,
    ) -> Result<impl FnOnce() -> Result<AccountDone, HostError> + Send + 'static, HostError> {
        let account = self.host.as_ref().ok_or(HostError::AccountUnavailable)?;
        let (service, gateway, secrets) =
            (Arc::clone(&account.service), Arc::clone(&account.gateway), Arc::clone(&account.secrets));
        Ok(move || {
            let step = match change {
                AccountChange::Start(edition, attempt) => {
                    let mut verifier_bytes = [0u8; VERIFIER_BYTES];
                    let mut nonce_bytes = [0u8; NONCE_BYTES];
                    secrets.fill(&mut verifier_bytes).map_err(|_| HostError::RandomSource)?;
                    secrets.fill(&mut nonce_bytes).map_err(|_| HostError::RandomSource)?;
                    SignInChange::Start { attempt, edition, verifier_bytes, nonce_bytes, lifetime_ms: PKCE_LIFETIME_MS }
                }
                AccountChange::Step(step) => step,
            };
            match service.change_sign_in(gateway.as_ref(), step) {
                Ok(SignInOutcome::Started { .. } | SignInOutcome::Cancelled) => Ok(AccountDone::Pending),
                Ok(SignInOutcome::SignedOut { left }) => Ok(AccountDone::SignedOut { left }),
                Ok(SignInOutcome::SignedIn { persisted, .. }) => {
                    Ok(AccountDone::SignedIn { not_kept: persisted.err() })
                }
                Err(AccountError::Gateway(error)) => Err(HostError::Gateway(error)),
                Err(error) => Err(HostError::Account(error)),
            }
        })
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
            self.wipe.note_failed(now);
        }
        if let Some(change) = self.epoch_log.iter_mut().rfind(|change| change.epoch == epoch) {
            change.wiped.wiped.extend(report.wiped);
            change.wiped.failures.extend(report.failures);
        }
    }
}

pub(in crate::application) struct AccountFrame {
    pub(super) epoch: AccountEpoch,
    pub(super) reading: Option<codepuppy_account::AccountReading>,
}

enum AccountChange {
    Start(Edition, u64),
    Step(SignInChange),
}

/// What a change of the sign-in, or the restore of the stored one, came to.
pub(super) enum AccountDone {
    /// A look at what is stored, and whether it read what the one before could not.
    Looked(Box<CredentialLook>, bool),
    Pending,
    SignedOut {
        left: Option<SignInLeft>,
    },
    SignedIn {
        not_kept: Option<MutationFailure<StorageFailure>>,
    },
}

impl HostCore {
    pub(super) fn account_effect(&mut self, effect: AccountEffect) -> Result<(), HostError> {
        match effect {
            AccountEffect::CredentialsUsed(held) => self.credentials_used(held),
            AccountEffect::StatusFound { epoch, found } => {
                self.account.reads.end_status(epoch, found.is_ok());
                if let Ok(status) = found {
                    self.account_status_arrived(epoch, status);
                }
            }
            AccountEffect::Said { epoch, answer } => self.account_said(epoch, answer),
            AccountEffect::Ended { window, ended } => {
                self.start.account_restored();
                if let Err(error) = self.account_ended(ended) {
                    self.account.tell_asker(&mut self.windows, window, error);
                }
                self.restore_cloud();
                self.look_up_registration();
            }
            AccountEffect::Lost => {
                self.start.sign_in.not_begun();
                self.start.account_restored();
                self.publish_account();
            }
        }
        Ok(())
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

    /// Queues the look at the stored sign-in that is due, on the account lane.
    pub(super) fn restore_account(&mut self) -> Result<(), TaskSubmitError> {
        let now = self.kernel.clock.monotonic();
        let Some(mut look) = self.start.sign_in.begins(now) else { return Ok(()) };
        let Some(service) = self.account.host.as_ref().map(|account| Arc::clone(&account.service)) else {
            self.start.account_restored();
            self.look_up_registration();
            return Ok(());
        };
        if !self.start.account_known() {
            self.note_restore("stored-sign-in");
        }
        let queued = self.queue(AccountScope::change_job(None, move || {
            let read = look.run(now);
            let unreadable = look.unreadable().to_vec();
            let is_more =
                read.map(|restored| service.restore_signed_in(RestoredAccount { unreadable, ..restored })).is_some();
            Ok(AccountDone::Looked(Box::new(look), is_more))
        }));
        if queued.is_err() {
            self.start.sign_in.not_begun();
        }
        queued
    }

    /// Takes over how a change of the sign-in ended and tells every subscriber.
    fn account_ended(&mut self, ended: Result<AccountDone, HostError>) -> Result<Option<LinkOutcome>, HostError> {
        self.kernel.redraw();
        let Some(account) = &self.account.host else { return Err(HostError::AccountUnavailable) };
        let snapshot = account.service.snapshot();
        let restored = matches!(ended, Ok(AccountDone::Looked(..)));
        let (mut not_kept, mut left) = (None, None);
        let outcome = match ended {
            Ok(AccountDone::Pending) => return Ok(None),
            Ok(AccountDone::Looked(look, is_more)) => {
                self.start.sign_in = *look;
                if !is_more {
                    return Ok(None);
                }
                if !self.start.sign_in.unreadable().contains(&LayoutKey::Auth) {
                    // Now it is known whose the wallet sessions of earlier runs are, if anybody's.
                    self.account.wipe.mark_due();
                }
                None
            }
            Ok(AccountDone::SignedIn { not_kept: failure }) => {
                not_kept = failure;
                Some(LinkOutcome::SignedIn { stored: not_kept.is_none() })
            }
            Ok(AccountDone::SignedOut { left: still_there }) => {
                left = still_there;
                None
            }
            Err(error) => return Err(error),
        };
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
        self.account.reads.begin_status(self.account.epoch());
        Ok(())
    }

    /// Whether the platform is being asked what the account has. Without the lane that asks nothing is.
    pub(super) fn is_reading_account_status(&self) -> bool {
        self.account.reads.shown(Some(self.account.live_epoch())).is_reading_status()
            && self.kernel.lanes.cloud.pending() > 0
    }

    /// The account at this moment, read once for a whole frame or press.
    pub(in crate::application) fn account_frame(&self) -> AccountFrame {
        self.account.frame(self.start.account_known())
    }

    /// The account page a press in `window` was made on, or what it shows now where it was never drawn.
    fn pressed_account_page(&self, window: WindowId) -> Result<feature_account::ViewProps, HostError> {
        let state = self.windows.get(&window).ok_or(HostError::UnknownWindow)?;
        let drawn = state.pressed(|drawn| drawn.page.as_ref()?.account()).cloned();
        Ok(drawn.unwrap_or_else(|| self.account.props_from(&self.account_frame(), state.summary.locale)))
    }

    /// Tells every subscriber about the account domain's current state: the models domain its
    /// facts and, when the epoch advanced, the web surfaces and the egress fence.
    pub(super) fn publish_account(&mut self) {
        let Some(account) = &self.account.host else { return };
        let snapshot = account.service.snapshot();
        let facts = account_binding::facts(&snapshot);
        // Facts of the account domain's current epoch are never older than the models domain's.
        self.models.take_account_facts(facts).ok();
        if snapshot.epoch != self.account.published_epoch {
            let owner = self.account.wallet_owner(&snapshot);
            let wiped = self
                .account
                .web_surfaces
                .as_ref()
                .map(|sink| sink.account_epoch_changed(snapshot.epoch, owner))
                .unwrap_or_default();
            self.account.wipe.mark_due();
            if let Some(drawings) = self.workspace.drawings() {
                drawings.forget();
            }
            let revoked_tunnels =
                self.account.egress.as_ref().map_or(0, |egress| egress.account_changed(snapshot.epoch));
            self.account.published_epoch = snapshot.epoch;
            let previous_account = std::mem::replace(&mut self.account.published_account, snapshot.account.clone());
            self.account.reads = AccountReads::for_epoch(snapshot.epoch);
            let models_epoch = self.models.snapshot().account_epoch;
            let fence = self.fence();
            let withdrawn_approvals = self.approvals.view().pending.len();
            self.advance_approval_fence(fence);
            if previous_account.is_some() {
                self.chats_leave_with_account();
            }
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
            self.close_connector_views();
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
            self.wallet_follows(snapshot.epoch, snapshot.account.as_ref(), snapshot.auth_state);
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

    /// Hands the wipe that is due to the account lane of a staged start, else does it here. A lane that
    /// refuses it is asked again by the next poll and at the end of the host, and so is a disk, after a while.
    pub(super) fn wipe_ended_epochs(&mut self) {
        let clock = Arc::clone(&self.kernel.clock);
        if !self.account.wipe.take_if_due(|| clock.monotonic()) {
            return;
        }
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
        let wipe = Job::on(LaneName::Account, wipe).within(&[]).draws_what_it_says();
        let wipe = wipe.if_lost(move |own, _, _| own.wipe.note_failed(begun));
        if self.submit(wipe).is_err() {
            self.account.wipe.requeue();
        }
    }

    /// Tries what is still to be wiped once more and waits for it until `deadline`: no session of an
    /// ended epoch outlives the host. Returns whether something is left on the disk.
    pub(super) fn finish_epoch_wipe(&mut self, deadline: Instant) -> bool {
        self.account.wipe.promote_failed_for_shutdown();
        self.wipe_ended_epochs();
        let ended = self.kernel.lanes.account.finish_until(deadline);
        self.absorb_jobs(ended);
        !self.account.wipe.is_settled()
    }
}

impl DesktopHost {
    /// Account facts published by the account domain (sign-in, sign-out, credit change). Facts
    /// of an older epoch are refused by the models domain.
    pub fn account_facts_arrived(&self, facts: AccountFacts) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.kernel.redraw();
        core.models.take_account_facts(facts)?;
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
        self.core.borrow().account.service().map(|service| service.unreadable()).unwrap_or_default()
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
        core.account.resolve(&settings)
    }

    /// A press on the account page.
    pub fn account_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let page = self.core.borrow().pressed_account_page(window)?;
        match feature_account::intent_action(&page, intent) {
            Some(action) if self.accepts(window, action.depends_on()) => self.account_action(window, action),
            _ => Ok(()),
        }
    }

    /// Forwards an account page action to the account domain. A press carrying an earlier
    /// account epoch is dropped and the window is drawn anew.
    pub fn account_action(&self, window: WindowId, action: AccountAction) -> Result<(), HostError> {
        let change = {
            let mut guard = self.core.borrow_mut();
            let core = &mut *guard;
            if !core.windows.contains_key(&window) && !core.account.is_wallet(window) {
                return Err(HostError::UnknownWindow);
            }
            core.kernel.mark(StartupMilestone::InputReady);
            let account = core.account.host.as_ref().ok_or(HostError::AccountUnavailable)?;
            let epoch = account.service.current_epoch();
            match action {
                AccountAction::CancelSignIn => {
                    let revoked = account.service.revoke_pending_sign_in();
                    core.kernel.redraw();
                    AccountChange::Step(SignInChange::ClearCancelled(revoked))
                }
                AccountAction::SignIn(edition) => AccountChange::Start(
                    account_binding::edition_of(edition),
                    account.service.reserve_sign_in_attempt(),
                ),
                // A press of a window drawn for an earlier account is dropped, and the window is drawn anew.
                AccountAction::SignOut { epoch: shown }
                | AccountAction::Reauthenticate { epoch: shown }
                | AccountAction::Read { epoch: shown, .. }
                | AccountAction::ExportBills { epoch: shown }
                | AccountAction::OpenWeb { epoch: shown, .. }
                    if shown != epoch =>
                {
                    core.windows.redraw(window);
                    return Ok(());
                }
                AccountAction::Read { what, .. } => {
                    core.read_account(what);
                    return Ok(());
                }
                AccountAction::ExportBills { .. } => {
                    core.export_bills(window)?;
                    return Ok(());
                }
                AccountAction::OpenWeb { page, .. } => return core.open_web(window, page),
                AccountAction::SignOut { epoch: shown } => AccountChange::Step(SignInChange::SignOut(shown)),
                AccountAction::Reauthenticate { .. } => {
                    AccountChange::Start(account.service.chosen_edition(), account.service.reserve_sign_in_attempt())
                }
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
        let run = {
            let mut core = self.core.borrow_mut();
            let run = core.account.sign_in_runner(change)?;
            if core.start.is_staged() {
                core.submit(AccountScope::change_job(window, run))?;
                return Ok(None);
            }
            run
        };
        let ended = run();
        self.core.borrow_mut().account_ended(ended)
    }

    pub(super) fn complete_sign_in(&self, route: DeepLinkRoute) -> Result<LinkOutcome, HostError> {
        let DeepLinkRoute::AuthCallback { state, code } = route else {
            return Err(HostError::DeepLink(DeepLinkError::UnknownRoute));
        };
        let callback = AccountChange::Step(SignInChange::Callback(PkceCallback { state_nonce: state, code }));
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
        authorizes: Mutex<usize>,
        authorize_held: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
        next: Mutex<String>,
        exchanges: Mutex<usize>,
        exchange_held: Mutex<Option<mpsc::Receiver<()>>>,
        /// The refresh credentials a wallet session was asked for with.
        wallets: Mutex<Vec<String>>,
        refuses: Mutex<Option<GatewayError>>,
        refuse_next: Mutex<Option<GatewayError>>,
        /// The next session is answered only once this says so.
        held: Mutex<Option<mpsc::Receiver<()>>>,
    }

    impl AccountGateway for Website {
        fn open_authorize(&self, _: codepuppy_account::Edition, nonce: &str, _: &str) -> Result<(), GatewayError> {
            *self.authorizes.lock().unwrap() += 1;
            nonce.clone_into(&mut self.nonce.lock().unwrap());
            if let Some((started, held)) = self.authorize_held.lock().unwrap().take() {
                let _ = started.send(());
                let _ = held.recv();
            }
            Ok(())
        }

        fn exchange(&self, _: &PkceExchange) -> Result<SignInGrant, GatewayError> {
            *self.exchanges.lock().unwrap() += 1;
            if let Some(held) = self.exchange_held.lock().unwrap().take() {
                held.recv().unwrap();
            }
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
            let refusal = self.refuse_next.lock().unwrap().take().or(*self.refuses.lock().unwrap());
            match refusal {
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
            let account = AccountFacts {
                epoch: AccountEpoch::new(1),
                account: None,
                logged_in: false,
                account_usable: false,
                verified: true,
            };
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
        desktop.host.save_text(desktop.window, place.clone(), "ours".to_owned(), Message::AccountBillsNotExported);
        write(&place);
        drop(busy);
        desktop.settle();
        assert_eq!(there(), only("kept"), "and nothing it began is left");
        let taken = HostError::OperationRefused(Message::WorkspaceFileCopyTaken);
        assert_eq!(desktop.host.job_error(desktop.window), Some(taken));

        // The same place once more: the dialog has asked about what is there now.
        desktop.host.save_text(desktop.window, place, "ours".to_owned(), Message::AccountBillsNotExported);
        desktop.settle();
        assert_eq!((there(), desktop.host.job_error(desktop.window)), (only("ours"), None));
    }

    /// The sign-in of the account ends while its wallet waits for its turn. The window says that, and not that the account
    /// cannot be reached.
    #[test]
    fn a_wallet_that_waits_while_the_sign_in_ends_says_that_it_is_over() {
        use codepuppy_account::{RefreshFailure, RenewalAction, RenewalOutcome};

        let root = Root::new();
        let desktop = Desktop::on(&root);
        desktop.sign_in("a");
        let busy = desktop.host.core.borrow_mut().hold_lane(LaneName::Cloud);
        let open = AccountAction::OpenWeb { page: WebPage::TopUp, epoch: desktop.epoch() };
        desktop.host.account_action(desktop.window, open).unwrap();
        let account = desktop.host.account_service().unwrap();
        let (epoch, held) = (account.current_epoch(), account.snapshot().credential_generation);
        let RenewalAction::Initiate { ticket_id, .. } = account.begin_or_join_renewal(epoch, held).unwrap() else {
            panic!("somebody renews it already")
        };
        let over = RenewalOutcome::Failed(MutationFailure::definite(RefreshFailure::InvalidGrant));
        account.settle_renewal(ticket_id, epoch, over).unwrap();
        desktop.host.account_changed();
        drop(busy);
        desktop.settle();
        assert_eq!(desktop.website.wallets.lock().unwrap().len(), 0, "nobody asked for it any more");
        let said = desktop.wallet_says().unwrap();
        assert!(said.contains("account.reauth") && !said.contains("account.unreachable"), "{said}");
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
            desktop.host.core.borrow_mut().own::<AutomationScope>().type_automation(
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

    #[test]
    fn cancelling_in_desktop_host_while_callback_exchange_is_in_flight_prevents_sign_in() {
        let root = Root::new();
        let desktop = Desktop::on(&root);
        let win2 = desktop.host.open_window(Surface::Account).window();
        "ada".clone_into(&mut desktop.website.next.lock().unwrap());
        desktop.act(AccountAction::SignIn(AccountEditionChoice::default()));
        let nonce = desktop.website.nonce.lock().unwrap().clone();

        let (release, held) = mpsc::channel();
        *desktop.website.exchange_held.lock().unwrap() = Some(held);
        desktop.host.ingest_deep_link(&format!("codepuppy://auth/callback?state={nonce}&code=granted")).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while *desktop.website.exchanges.lock().unwrap() == 0 {
            assert!(Instant::now() < deadline);
            desktop.host.poll_background();
            std::thread::yield_now();
        }

        // Another window cancels while the token exchange is blocked on the Account lane.
        desktop.host.account_action(win2, AccountAction::CancelSignIn).unwrap();
        release.send(()).unwrap();
        desktop.settle();
        let snap = desktop.host.account_snapshot().unwrap();
        assert_eq!((snap.auth_state, snap.account), (AuthState::SignedOut, None));
    }

    #[test]
    fn a_closed_wallet_windows_late_failure_never_pollutes_a_newly_opened_wallet_window() {
        let root = Root::new();
        let desktop = Desktop::on(&root);
        desktop.sign_in("a");
        let epoch = desktop.epoch();

        // W1 opens TopUp; its session exchange is held and configured to fail once.
        let (release_w1, held_w1) = mpsc::channel();
        *desktop.website.held.lock().unwrap() = Some(held_w1);
        *desktop.website.refuse_next.lock().unwrap() = Some(GatewayError::Unreachable);
        desktop.host.account_action(desktop.window, AccountAction::OpenWeb { page: WebPage::TopUp, epoch }).unwrap();
        let w1 = desktop.host.wallet_window().unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while desktop.website.wallets.lock().unwrap().is_empty() {
            assert!(Instant::now() < deadline);
            desktop.host.poll_background();
            std::thread::yield_now();
        }

        // User closes W1 and immediately opens W2 (Plans) whose session succeeds once W1 releases the Cloud lane.
        desktop.host.close_wallet_window(w1);
        desktop.host.account_action(desktop.window, AccountAction::OpenWeb { page: WebPage::Plans, epoch }).unwrap();
        let w2 = desktop.host.wallet_window().unwrap();
        assert_ne!(w1, w2);

        // W1 finishes with Unreachable, then W2 finishes cleanly: W1's failure must never pollute W2.
        release_w1.send(()).unwrap();
        desktop.settle();
        let w2_page = desktop.wallet_says().unwrap();
        assert!(!w2_page.contains("account.unreachable"), "W1's failure receipt must never pollute W2: {w2_page}");
    }

    #[test]
    fn switching_accounts_before_receipt_absorbs_shows_loading_instead_of_previous_accounts_data() {
        use codepuppy_account::AccountOverview;
        use codepuppy_contracts::primitives::{CurrencyCode, MoneyMinor};
        use feature_account::{AccountViewState, Loaded};

        let root = Root::new();
        let desktop = Desktop::on(&root);
        desktop.sign_in("a");
        desktop.open_wallet();
        let wallet_win = desktop.host.wallet_window().unwrap();
        let epoch_a = desktop.epoch();
        {
            let mut core = desktop.host.core.borrow_mut();
            let clock = crate::bindings::wall_time::WallClock::read(core.kernel.clock.as_ref(), Vec::new());
            let money = MoneyMinor::new(8_800, CurrencyCode::parse("CNY").unwrap());
            let overview = AccountOverview { balance: money, plan: None, today_tokens: 42, daily_tokens: vec![20, 42] };
            let said = crate::application::account::overview::Said {
                what: overview,
                at: UtcTimestamp::from_epoch_millis(0),
                clock,
            };
            let now = core.kernel.clock.monotonic();
            core.account.reads.begin_overview(epoch_a, now);
            core.account.reads.settle_overview(epoch_a, Ok(said), false);
            if let Some(w) = core.account.wallet.in_window_mut(wallet_win) {
                w.flow.note_draw(false, Some(Message::AccountUnreachable));
            }
        }

        // Background Account worker commits B in AccountService before the main thread absorbs AccountEffect::Ended.
        let service = desktop.host.account_service().unwrap();
        service
            .begin_pkce_sign_in(
                String::from("nb"),
                Redacted::new(String::from("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")),
                None,
            )
            .unwrap();
        let ex = service
            .accept_pkce_callback(PkceCallback {
                state_nonce: String::from("nb"),
                code: Redacted::new(String::from("c")),
            })
            .unwrap();
        "b".clone_into(&mut desktop.website.next.lock().unwrap());
        let grant_b = desktop.website.exchange(&ex).unwrap();
        service.complete_pkce_exchange(&ex, grant_b).unwrap();
        assert_ne!(service.current_epoch(), epoch_a);

        // Before `poll_background` / `publish_account` runs, page, menu and wallet must ALREADY show loading for B, never A's ¥88.00 or trouble!
        {
            let core = desktop.host.core.borrow();
            let frame = core.account_frame();
            let AccountViewState::SignedIn(view) = core.account.props_from(&frame, Locale::ZhCn).state else {
                panic!()
            };
            assert_eq!(view.overview, Loaded::Loading, "B's page must not show A's ¥88.00 balance");
            let settings = core.settings.shared_snapshot();
            let menu = core.account.menu_from(&frame, core.windows.get(&desktop.window).unwrap(), &settings);
            assert_eq!(menu.summary, None, "B's menu must not show A's summary");
        }
        let wallet_node = format!("{:?}", desktop.host.wallet_page(wallet_win).unwrap());
        assert!(!wallet_node.contains("account.unreachable"), "wallet must not show A's trouble under B");
    }

    #[test]
    fn initial_wallet_load_read_does_not_consume_top_up_focus_refresh_on_return_to_main_window() {
        use codepuppy_platform::web_surface::{SurfaceBounds, ViewContainer};
        use codepuppy_ui::NativeSlots;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        struct LoadedOnceWalletPage(AtomicBool);
        impl WalletPagePort for LoadedOnceWalletPage {
            fn await_wallet_page(&self, _: WindowId) {}
            fn is_awaited_in(&self, _: WindowId) -> bool {
                true
            }
            fn open_wallet_page(&self, _: WindowId) -> Result<(), GatewayError> {
                Ok(())
            }
            fn draw_in(&self, _: WindowId, _: Option<(&dyn ViewContainer, SurfaceBounds)>) -> bool {
                self.0.swap(false, Ordering::SeqCst)
            }
            fn close_wallet_page(&self, _: WindowId) {}
        }

        struct SummaryCloud(AtomicUsize);
        impl CloudTransportPort for SummaryCloud {
            fn send(&self, request: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
                let body = match request.route() {
                    CloudRoute::AccountOverview => {
                        let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
                        serde_json::json!({
                            "schema_version": 1,
                            "balanceFen": n * 10_000,
                            "walletUsedFen": 0,
                            "plan": { "id": "none", "status": "none" },
                            "usage": { "todayTokens": 0, "weekTokens": 0, "tasksThisMonth": 0 },
                            "usageSeries": [],
                        })
                    }
                    CloudRoute::AccountStatus => serde_json::json!({
                        "schema_version": 1,
                        "account": {
                            "suspended": false,
                            "plan": { "status": "none", "tier": "free" },
                            "wallet": { "balance_fen": 10_000, "available_fen": 10_000 },
                            "admission": { "ok": true },
                        },
                    }),
                    CloudRoute::Schedules => serde_json::json!({ "schedules": [] }),
                    CloudRoute::FiredJobs => serde_json::json!({ "jobs": [] }),
                    _ => return Err(MutationFailure::definite(CloudFailure::NotFound)),
                };
                Ok(CloudAnswer::Body(body.to_string().into_bytes()))
            }
            fn credential(&self, epoch: AccountEpoch, route: CloudRoute) -> Option<Redacted<String>> {
                Some(Redacted::new(format!("{route:?} of {}", epoch.get())))
            }
            fn reconcile_by_request_id(&self, _: AccountEpoch, _: &RequestId) -> ReconcileFinding {
                ReconcileFinding::NotReceived
            }
        }

        let root = Root::new();
        let cloud = Arc::new(SummaryCloud(AtomicUsize::new(0)));
        let desktop = Desktop::with(&root, Some(cloud.clone()));
        desktop.host.core.borrow_mut().account.wallet_page =
            Some(Arc::new(LoadedOnceWalletPage(AtomicBool::new(true))));
        desktop.sign_in("a");
        let after_sign_in = cloud.0.load(Ordering::SeqCst);
        assert!(after_sign_in >= 1);

        // Open Top-Up and let `draw_wallet` report `is_loaded = true`, triggering the pre-payment initial-load read.
        desktop.open_wallet();
        let wallet_win = desktop.host.wallet_window().unwrap();
        desktop.host.draw_wallet(wallet_win, &NativeSlots::default());
        desktop.settle();
        let after_wallet_load = cloud.0.load(Ordering::SeqCst);
        assert_eq!(after_wallet_load, after_sign_in + 1, "initial wallet load triggered pre-payment read");

        // External payment completes without closing wallet; user returns focus to main window within 30s.
        desktop.host.window_focused(desktop.window);
        desktop.settle();
        assert_eq!(cloud.0.load(Ordering::SeqCst), after_wallet_load + 1, "focus return must re-read paid balance");

        // Immediate second focus without new wallet load stays quiet.
        desktop.host.window_focused(desktop.window);
        desktop.settle();
        assert_eq!(cloud.0.load(Ordering::SeqCst), after_wallet_load + 1);
    }

    #[test]
    fn signing_out_after_cold_start_removes_tokens_wallet_engine_cloud_and_egress_of_ended_account() {
        use crate::composition::engine::{
            Aspect, EngineActivatorPort, EngineDemand, EngineInstanceId, EngineLivePort, EngineRuntimePorts,
            EngineSite, EngineStart, LazyEngine,
        };
        use crate::runtime::resource_registry::DataRootKey;
        use crate::runtime::{StartFailure, StopReport};
        use codepuppy_account::{CredentialSealer, SealError, TokenPurpose};
        use codepuppy_contracts::entities::{
            ApprovalRequestId, EngineGeneration, MessageId, ServerOwner, SessionId, StagedPromptRef,
        };
        use codepuppy_contracts::primitives::{AmbiguousCause, EpochFence, LeaseOwner};
        use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot};
        use codepuppy_engine::{EngineApproval, EngineLiveNotification, EngineReadError};
        use codepuppy_models::EngineModelsSnapshot;
        use codepuppy_platform::ProxyFence;
        use codepuppy_platform::proxy::parse_authority;
        use codepuppy_session::{ControlFailure, EngineControl, EngineControlPort, HistorySnapshot, ReconcileOutcome};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct FlipSealer;
        impl CredentialSealer for FlipSealer {
            fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
                Ok(plaintext.iter().map(|b| !b).collect())
            }
            fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
                Ok(sealed.iter().map(|b| !b).collect())
            }
        }

        #[derive(Clone, Default)]
        struct IdleEngine(Arc<AtomicUsize>, Arc<AtomicUsize>);
        impl codepuppy_session::PromptTransportPort for IdleEngine {
            fn submit(&self, _: &PromptSubmissionSnapshot) -> PromptAdmission {
                PromptAdmission::Admitted
            }
        }
        impl codepuppy_session::PromptReconcilePort for IdleEngine {
            fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
                ReconcileOutcome::StillUnknown
            }
        }
        impl EngineControlPort for IdleEngine {
            fn control(&self, _: &EngineControl) -> Result<(), ControlFailure> {
                Ok(())
            }
        }
        impl codepuppy_permissions::ApprovalReplyPort for IdleEngine {
            fn reply_once(
                &self,
                _: &ApprovalRequestId,
                _: &EpochFence,
            ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
                Ok(())
            }
            fn reply_reject(
                &self,
                _: &ApprovalRequestId,
                _: &EpochFence,
            ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
                Ok(())
            }
        }
        impl RegistrationSource for IdleEngine {
            fn snapshot(&self) -> Result<EngineModelsSnapshot, codepuppy_models::CatalogError> {
                Err(codepuppy_models::CatalogError::Unavailable)
            }
        }
        impl codepuppy_automation::AutomationEnginePort for IdleEngine {
            fn stage(
                &self,
                _: &codepuppy_automation::StageRequest,
            ) -> Result<(), MutationFailure<codepuppy_automation::EngineRefusal>> {
                Ok(())
            }
            fn steer(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<codepuppy_automation::EngineRefusal>> {
                Ok(())
            }
            fn cancel(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<codepuppy_automation::EngineRefusal>> {
                Ok(())
            }
            fn probe(&self, _: &StagedPromptRef) -> codepuppy_automation::StagedProbe {
                codepuppy_automation::StagedProbe::Unreachable { cause: AmbiguousCause::Transport }
            }
        }
        impl EngineLivePort for IdleEngine {
            fn next_notification(&self) -> Option<EngineLiveNotification> {
                None
            }
            fn history(&self, _: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
                Err(EngineReadError::SessionNotFound)
            }
            fn pending_approvals(&self, _: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
                Ok(Vec::new())
            }
        }
        impl EngineActivatorPort for IdleEngine {
            fn engine_owner(&self) -> ServerOwner {
                ServerOwner::Managed
            }
            fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
                let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
                let p = Arc::new(self.clone());
                Ok(EngineRuntimePorts {
                    instance: EngineInstanceId(n as u64),
                    generation: start.generation,
                    prompts: p.clone(),
                    control: p.clone(),
                    approvals: p.clone(),
                    registration: p.clone(),
                    automation: p.clone(),
                    live: p,
                })
            }
            fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
                self.1.fetch_add(1, Ordering::SeqCst);
                StopReport::Released
            }
            fn disconnect_engine(&self, _: EngineInstanceId) {}
            fn is_behind(&self, _: EngineInstanceId, _: Aspect) -> bool {
                false
            }
        }

        struct ColdCloud;
        impl CloudTransportPort for ColdCloud {
            fn send(&self, request: &DirectCloudHttpRequest) -> Result<CloudAnswer, MutationFailure<CloudFailure>> {
                let body = match request.route() {
                    CloudRoute::AccountOverview => serde_json::json!({
                        "schema_version": 1,
                        "balanceFen": 50_000,
                        "walletUsedFen": 0,
                        "plan": { "id": "none", "status": "none" },
                        "usage": { "todayTokens": 0, "weekTokens": 0, "tasksThisMonth": 0 },
                        "usageSeries": [],
                    }),
                    CloudRoute::AccountStatus => serde_json::json!({
                        "schema_version": 1,
                        "account": {
                            "suspended": false,
                            "plan": { "status": "none", "tier": "free" },
                            "wallet": { "balance_fen": 50_000, "available_fen": 50_000 },
                            "admission": { "ok": true },
                        },
                    }),
                    CloudRoute::Schedules => serde_json::json!({ "schedules": [] }),
                    CloudRoute::FiredJobs => serde_json::json!({ "jobs": [] }),
                    _ => return Err(MutationFailure::definite(CloudFailure::NotFound)),
                };
                Ok(CloudAnswer::Body(body.to_string().into_bytes()))
            }
            fn credential(&self, epoch: AccountEpoch, route: CloudRoute) -> Option<Redacted<String>> {
                Some(Redacted::new(format!("{route:?} of {}", epoch.get())))
            }
            fn reconcile_by_request_id(&self, _: AccountEpoch, _: &RequestId) -> ReconcileFinding {
                ReconcileFinding::NotReceived
            }
        }

        let boot = |root: &Root, idle: Arc<IdleEngine>| -> (Desktop, Arc<LazyEngine>) {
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
            let sealer: Arc<dyn CredentialSealer> = Arc::new(FlipSealer);
            let composition = crate::compose_with_sealer(
                &root.layout(),
                &EngineStorageRoots::IsolatedUnderDataRoot,
                Arc::clone(&sealer),
            )
            .unwrap()
            .with_package_sealer(sealer);
            let diagnostics = Arc::new(RuntimeDiagnostics::default());
            let ports = production_ports(&composition, BuildChannel::Dev, None, seams, diagnostics);
            let carrier = Arc::clone(&ports.web_surfaces);
            let site = EngineSite {
                channel: BuildChannel::Dev,
                data_root: DataRootKey::of_path(composition.layout.root()),
                account_epoch: AccountEpoch::new(1),
                generation: EngineGeneration::new(1),
            };
            let lazy = Arc::new(LazyEngine::new(
                idle,
                site,
                Arc::clone(&ports.clock),
                Arc::clone(&ports.ids),
                Arc::clone(&ports.diagnostics),
            ));
            let mut environment = HostEnvironment::connected(ports).unwrap();
            environment.gateway = website.clone();
            environment.catalog_feed = None;
            environment.cloud_transport = Some(Arc::new(ColdCloud));
            environment.engine = Some(Arc::clone(&lazy));
            let account = AccountFacts {
                epoch: AccountEpoch::new(1),
                account: None,
                logged_in: false,
                account_usable: false,
                verified: true,
            };
            let config =
                HostConfig { workspace: None, account, catalog: CatalogFacts::default(), locale: Locale::ZhCn };
            let host = composition.desktop_host(config, environment);
            let window = host.open_window(Surface::Account).window();
            let _ = host.present(window, codepuppy_ui::host::Env::new(false, 1.0), 1280.0);
            let desktop = Desktop { host, window, browser, website, carrier };
            desktop.settle();
            (desktop, lazy)
        };

        let root = Root::new();
        // Run 1: sign in Account A and persist `credentials/auth.json` (with no pending PKCE).
        {
            let (run1, _) = boot(&root, Arc::new(IdleEngine::default()));
            run1.sign_in("a");
            assert_eq!(run1.epoch(), AccountEpoch::new(2));
        }

        // Run 2 (cold start): restore Account A, activate wallet, engine, cloud reads and egress tunnel, then sign out.
        let idle = Arc::new(IdleEngine::default());
        let (run2, lazy) = boot(&root, Arc::clone(&idle));
        let epoch_a = run2.epoch();
        assert_eq!(
            (run2.host.account_snapshot().unwrap().auth_state, epoch_a),
            (AuthState::SignedIn, AccountEpoch::new(2))
        );
        run2.open_wallet();
        assert_eq!(run2.wallets().len(), 1);
        let held = lazy.request_blocking_for(LeaseOwner::Application, EngineDemand::user("test"), epoch_a).unwrap();
        lazy.give_back(held);
        assert_eq!(idle.0.load(Ordering::SeqCst), 1);
        assert!(run2.host.core.borrow().account.reads.overview.said.is_some());
        let egress = Arc::clone(run2.host.core.borrow().account.egress().unwrap());
        let fence_a = ProxyFence { account_epoch: epoch_a, engine_generation: EngineGeneration::new(1) };
        let lease = egress.proxy().mint_engine_lease(fence_a).unwrap();
        let tunnel = egress.proxy().open_tunnel(lease.lease, &parse_authority("codepuppy.cn:443").unwrap()).unwrap();
        assert!(egress.proxy().tunnel_live(tunnel));

        run2.act(AccountAction::SignOut { epoch: epoch_a });
        let service = run2.host.account_service().unwrap();
        let invoke = TokenPurpose::platform(PlatformPurposeScope::ModelInvoke);
        let after_epoch = run2.epoch();
        let cloud_cleared = run2.host.core.borrow().account.reads.overview.said.is_none();
        assert_eq!(
            (
                after_epoch > epoch_a,
                service.credential_for(invoke).is_ok(),
                run2.wallets().is_empty() && root.wallets().is_empty(),
                lazy.current_account_epoch() == after_epoch && idle.1.load(Ordering::SeqCst) == 1,
                cloud_cleared,
                egress.proxy().tunnel_live(tunnel),
            ),
            (true, false, true, true, true, false),
        );
    }

    #[test]
    fn present_draws_account_page_and_epoch_from_one_reading_and_stale_press_only_redraws() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let root = Root::new();
        let desktop = Desktop::on(&root);
        desktop.sign_in("a");
        let epoch_a = desktop.epoch();
        let service = desktop.host.account_service().unwrap();

        let reads = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&reads);
        let svc = Arc::clone(&service);
        let grant_b = {
            let expires_at = UtcTimestamp::from_epoch_millis(i64::MAX / 2);
            let platform: BTreeMap<_, _> = PlatformPurposeScope::ROUTE_BUNDLE
                .into_iter()
                .map(|scope| {
                    let token = Redacted::new(format!("b-{SECRET}-{}", scope.wire()));
                    (scope, AccessToken::new(token, expires_at).unwrap())
                })
                .collect();
            SignInGrant {
                identity: AccountIdentity {
                    account_id: AccountId::new("acct_b").unwrap(),
                    display_name: String::from("User b"),
                    masked_phone_or_email: String::from("138****9999"),
                },
                edition: Some(codepuppy_account::Edition::Cn),
                credentials: IssuedCredentials {
                    issued_at: UtcTimestamp::from_epoch_millis(0),
                    platform,
                    archive: None,
                    refresh_token: Redacted::new(format!("b-{SECRET}-refresh")),
                },
                discovery: None,
            }
        };

        desktop.host.core.borrow().account.after_each_read(move || {
            if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                // Background worker commits Account B immediately after `places()` reads Account A.
                svc.complete_sign_in(epoch_a, grant_b.clone()).unwrap();
            }
        });
        let frame = desktop.host.present(desktop.window, codepuppy_ui::host::Env::new(false, 1.0), 1280.0);
        desktop.host.core.borrow().account.after_each_read(|| {});

        let crate::application::Frame::Open(open) = frame else { panic!("expected open frame") };
        let page_text = format!("{:?}", open.places.get(&crate::application::pages::Place::Page));
        assert!(page_text.contains("account/overview:failed"), "drawn page was Account A: {page_text}");
        let epoch_b = service.current_epoch();
        assert!(epoch_b > epoch_a);
        let presented_epoch = desktop.host.presented(desktop.window).unwrap().account_epoch;

        // Clear dirty flag as a completed frame does, then press TopUp and SignOut on the rendered Account A frame.
        assert!(!desktop.host.core.borrow().windows.get(&desktop.window).unwrap().is_changed);
        desktop.host.account_intent(desktop.window, UiIntent::Command(WebPage::TopUp.command())).unwrap();
        let redraw_after_intent = desktop.host.core.borrow().windows.get(&desktop.window).unwrap().is_changed;
        desktop.settle();
        let wallets_opened = desktop.wallets().len();

        desktop.host.run_command(desktop.window, codepuppy_ui::Command::AccountSignOut).unwrap();
        desktop.settle();
        let snap = desktop.host.account_snapshot().unwrap();
        assert_eq!(
            (
                reads.load(Ordering::SeqCst),
                open.account_epoch,
                presented_epoch,
                redraw_after_intent,
                wallets_opened,
                snap.auth_state,
                snap.account.map(|id| id.to_string()),
            ),
            (1, epoch_a, epoch_a, true, 0, AuthState::SignedIn, Some(String::from("acct_b"))),
        );
    }

    #[test]
    fn cancelling_ends_a_queued_sign_in_start_before_it_opens_any_browser_or_accepts_callback() {
        let root = Root::new();
        let desktop = Desktop::on(&root);
        "b".clone_into(&mut desktop.website.next.lock().unwrap());

        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        *desktop.website.authorize_held.lock().unwrap() = Some((started_tx, release_rx));

        // Sign-in #1 holds `LaneName::Account` inside `open_authorize`.
        desktop.host.account_action(desktop.window, AccountAction::SignIn(AccountEditionChoice::Cn)).unwrap();
        started_rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();

        // Sign-in #2 is queued behind #1 on `LaneName::Account`, then user immediately presses `CancelSignIn`.
        desktop.host.account_action(desktop.window, AccountAction::SignIn(AccountEditionChoice::Intl)).unwrap();
        desktop.host.account_action(desktop.window, AccountAction::CancelSignIn).unwrap();

        drop(release_tx);
        desktop.settle();

        let authorizes = *desktop.website.authorizes.lock().unwrap();
        let last_nonce = desktop.website.nonce.lock().unwrap().clone();
        let _ = desktop.host.ingest_deep_link(&format!("codepuppy://auth/callback?state={last_nonce}&code=granted"));
        desktop.settle();
        let snap = desktop.host.account_snapshot().unwrap();
        assert_eq!(
            (authorizes, snap.sign_in_pending, snap.auth_state, snap.account),
            (1, false, AuthState::SignedOut, None),
        );

        // A fresh sign-in started after the cancel still succeeds normally.
        desktop.sign_in("c");
        assert_eq!(desktop.host.account_snapshot().unwrap().account.unwrap().as_str(), "acct_c");
    }

    #[test]
    fn restarting_with_locked_key_store_after_blocked_sign_out_reports_signed_out_and_cleans_up_auth_file() {
        use codepuppy_account::{CredentialSealer, Ports, SealError};
        use std::sync::atomic::{AtomicBool, Ordering};

        struct LockableSealer(Arc<AtomicBool>);
        impl CredentialSealer for LockableSealer {
            fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
                if !self.0.load(Ordering::SeqCst) {
                    return Err(SealError::Unavailable);
                }
                Ok(plaintext.iter().map(|b| !b).collect())
            }
            fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
                if !self.0.load(Ordering::SeqCst) {
                    return Err(SealError::Unavailable);
                }
                Ok(sealed.iter().map(|b| !b).collect())
            }
        }

        let boot = |root: &Root, unlocked: &Arc<AtomicBool>| -> (Desktop, crate::Composition) {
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
            let sealer: Arc<dyn CredentialSealer> = Arc::new(LockableSealer(Arc::clone(unlocked)));
            let composition = crate::compose_with_sealer(
                &root.layout(),
                &EngineStorageRoots::IsolatedUnderDataRoot,
                Arc::clone(&sealer),
            )
            .unwrap()
            .with_package_sealer(sealer);
            let diagnostics = Arc::new(RuntimeDiagnostics::default());
            let ports = production_ports(&composition, BuildChannel::Dev, None, seams, diagnostics);
            let carrier = Arc::clone(&ports.web_surfaces);
            let mut environment = HostEnvironment::connected(ports).unwrap();
            environment.gateway = website.clone();
            environment.catalog_feed = None;
            environment.cloud_transport = None;
            let account = AccountFacts {
                epoch: AccountEpoch::new(1),
                account: None,
                logged_in: false,
                account_usable: false,
                verified: true,
            };
            let config =
                HostConfig { workspace: None, account, catalog: CatalogFacts::default(), locale: Locale::ZhCn };
            let host = composition.desktop_host(config, environment);
            let window = host.open_window(Surface::Account).window();
            let _ = host.present(window, codepuppy_ui::host::Env::new(false, 1.0), 1280.0);
            let desktop = Desktop { host, window, browser, website, carrier };
            desktop.settle();
            (desktop, composition)
        };

        let root = Root::new();
        let unlocked = Arc::new(AtomicBool::new(true));
        let creds_dir = root.0.join("credentials");
        let has_auth_file = || {
            codepuppy_platform::filesystem::read_folder(&creds_dir, 8, 64 * 1024)
                .map(|f| f.files.contains_key("auth.json"))
                .unwrap_or(false)
        };
        {
            let (run1, composition) = boot(&root, &unlocked);
            run1.sign_in("a");
            assert!(has_auth_file());
            let next = run1.epoch().next();
            composition.credentials.note_sign_in_over(next).unwrap();
            assert!(has_auth_file(), "blocked unlink left auth.json on disk");
        }

        // Run 2 restarts with key store LOCKED and disk writable: must report signed out (not unreadable) and delete `auth.json`.
        unlocked.store(false, Ordering::SeqCst);
        let (run2, _) = boot(&root, &unlocked);
        assert_eq!(
            (
                run2.host.account_snapshot().unwrap().auth_state,
                run2.host.unreadable_credentials(),
                run2.host.core.borrow().account.is_sign_in_unreadable(),
                has_auth_file(),
            ),
            (AuthState::SignedOut, Vec::<LayoutKey>::new(), false, false),
        );
    }
}
