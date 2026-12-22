//! Account use cases: sign-in and sign-out, epoch propagation to every subscriber and routing.
//!
//! A sign-in reads the key store, opens the browser and asks the token endpoint, so in a staged
//! start every change of the sign-in runs on the account lane, in the order it was asked for and
//! after the stored sign-in was restored. Without one it runs where it was asked.
//!
//! What a signed-in account has in the cloud (membership, balance, tasks) and its wallet session are
//! asked for on the cloud lane, so an answer that takes its time never holds up a sign-out.

use codepuppy_account::{AuthState, WalletSession};
use codepuppy_cloud::{WalletSessionGrant, WalletTicketExchange};
use codepuppy_contracts::entities::EnginePurpose;
use codepuppy_ui::Message;

use super::background::HostApply;
use super::*;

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
    Restored { unreadable: Vec<LayoutKey>, pending_nonce: Option<String> },
    Started { edition: AccountEditionChoice, nonce: String },
    Cancelled,
    SignedOut,
    SignedIn { stored: bool },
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
                if shown == self.service.snapshot().epoch {
                    // The tokens are gone in memory even when the file could not be removed.
                    let _ = self.service.sign_out();
                }
                Ok(AccountDone::SignedOut)
            }
            AccountChange::Callback(callback) => {
                let exchange = self.service.accept_pkce_callback(callback)?;
                let grant = self.gateway.exchange(&exchange)?;
                let applied = self.service.complete_sign_in(exchange.expected_epoch, grant)?;
                Ok(AccountDone::SignedIn { stored: applied.persisted.is_ok() })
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
            return Ok(());
        };
        self.note_restore("stored-sign-in");
        let source = files.clone();
        let queued = self.queue_job(None, HostJob::Account, move || {
            let report = source.read_restored();
            let pending_nonce = report.restored.pending_sign_in.as_ref().map(|pending| pending.state_nonce.clone());
            service.restore_signed_in(report.restored);
            HostOutcome::Account(Ok(AccountDone::Restored { unreadable: report.unreadable, pending_nonce }))
        });
        if queued.is_err() {
            self.start.account_due(files);
        }
        queued
    }

    /// Takes over how a change of the sign-in ended and tells every subscriber.
    pub(super) fn account_ended(
        &mut self,
        ended: Result<AccountDone, HostError>,
    ) -> Result<Option<LinkOutcome>, HostError> {
        self.generation += 1;
        let Some(account) = self.account.host.as_mut() else { return Err(HostError::AccountUnavailable) };
        let snapshot = account.service.snapshot();
        let outcome = match ended {
            Ok(AccountDone::Started { edition, nonce }) => {
                account.edition = edition;
                account.pending_nonce = Some(nonce);
                return Ok(None);
            }
            Ok(AccountDone::Restored { unreadable, pending_nonce }) => {
                account.unreadable = unreadable;
                account.pending_nonce = pending_nonce;
                None
            }
            Ok(AccountDone::SignedIn { stored }) => Some(LinkOutcome::SignedIn { stored }),
            Ok(AccountDone::Cancelled) => {
                account.pending_nonce = None;
                return Ok(None);
            }
            Ok(AccountDone::SignedOut) => None,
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
        if outcome == Some(LinkOutcome::SignedIn { stored: false }) {
            // The account works until the application ends; the user hears that it was not kept.
            // The link belongs to no window, so the newest one says it.
            let window = self.windows.ids().last().copied();
            if let Some(state) = window.and_then(|window| self.windows.get_mut(&window)) {
                state.job_error = Some(HostError::OperationRefused(Message::SettingsErrorWriteFailed));
            }
        }
        if snapshot.auth_state == AuthState::SignedIn {
            // The pending runs come first: they were waiting for the account.
            self.restore_cloud();
            // Without a cloud connection the balance stays unknown, and the page says so.
            self.read_account_status(None).ok();
        }
        Ok(outcome)
    }

    /// Reads the account's status and cloud tasks again, for a press of `window`.
    fn refresh_account(&mut self, window: WindowId) -> Result<(), HostError> {
        self.require_sign_in()?;
        let unavailable = |_| HostError::OperationRefused(Message::AccountBalanceUnknown);
        self.read_account_status(Some(window)).map_err(unavailable)?;
        self.follow_account_cloud(Some(window))
    }

    fn require_sign_in(&self) -> Result<(), HostError> {
        let account = self.account.host.as_ref().ok_or(HostError::AccountUnavailable)?;
        match account.service.snapshot().auth_state {
            AuthState::SignedIn => Ok(()),
            AuthState::ReauthRequired => Err(HostError::OperationRefused(Message::AccountReauthRequired)),
            AuthState::SignedOut => Err(HostError::Account(AccountError::NotSignedIn)),
        }
    }

    /// Exchanges the sign-in for a wallet session of the current account and asks for its surface,
    /// for a press of `window`. Whatever is missing for it shows there; nothing opens half.
    fn open_wallet(&mut self, window: WindowId) -> Result<(), HostError> {
        self.require_sign_in()?;
        let AccountSeams { service, gateway, .. } = self.account_seams()?;
        if self.account.web_surfaces.is_none() {
            return Err(HostError::OperationRefused(Message::AccountWalletUnavailable));
        }
        let epoch = self.account.published_epoch;
        self.submit_lane_work(Some(window), LaneName::Cloud, move || -> HostApply {
            let session = service.wallet_session(gateway.as_ref(), epoch);
            Box::new(move |core, _, _| core.wallet_session_arrived(epoch, session).err())
        })?;
        Ok(())
    }

    /// A session of an account that is gone is dropped without a word: nobody waits for it.
    fn wallet_session_arrived(
        &self,
        epoch: AccountEpoch,
        session: Result<WalletSession, AccountError>,
    ) -> Result<(), HostError> {
        let account = CurrentEpoch(self.account.published_epoch);
        let grant = match session {
            Ok(WalletSession { ticket, expires_at }) => {
                WalletTicketExchange::accept(epoch, ticket, expires_at, &account, self.clock.as_ref())
            }
            Err(AccountError::StaleEpoch) => Err(codepuppy_cloud::DomainError::StaleEpoch),
            Err(_) => return Err(HostError::OperationRefused(Message::AccountWalletUnavailable)),
        };
        match grant {
            Ok(grant) => self.show_wallet(&grant),
            Err(codepuppy_cloud::DomainError::StaleEpoch) => Ok(()),
            Err(_) => Err(HostError::OperationRefused(Message::AccountWalletUnavailable)),
        }
    }

    /// The wallet surface of `grant`'s account. What the host has of the web surfaces
    /// ([`AccountEpochSink`]) closes and wipes a wallet but opens none, so the user is told that the
    /// built-in wallet is not available instead of being shown nothing.
    fn show_wallet(&self, _grant: &WalletSessionGrant) -> Result<(), HostError> {
        Err(HostError::OperationRefused(Message::AccountWalletUnavailable))
    }

    pub(super) fn account_props(&self, settings: &SettingsSnapshot) -> feature_account::ViewProps {
        let manual = account_binding::manual_endpoints(settings.endpoints.as_ref());
        match &self.account.host {
            Some(account) => {
                let route = self.resolve(settings).ok().map(|selection| selection.route_mode);
                let props = account_binding::props(
                    &account.service.snapshot(),
                    account.edition,
                    route,
                    account.pending_nonce.as_deref(),
                    manual,
                );
                let cloud_runs = account_binding::cloud_runs(&self.cloud_activity());
                feature_account::ViewProps { cloud_runs, ..props }
            }
            None => account_binding::props(
                &AccountSnapshot::signed_out(self.account.published_epoch),
                AccountEditionChoice::default(),
                None,
                None,
                manual,
            ),
        }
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
        self.models.apply(ModelsCommand::AccountFactsArrived(facts)).ok();
        if snapshot.epoch != self.account.published_epoch {
            let wiped = self
                .account
                .web_surfaces
                .as_ref()
                .map(|sink| sink.account_epoch_changed(snapshot.epoch))
                .unwrap_or_default();
            let revoked_tunnels =
                self.account.egress.as_ref().map_or(0, |egress| egress.account_changed(snapshot.epoch));
            self.account.published_epoch = snapshot.epoch;
            let models_epoch = self.models.snapshot().account_epoch;
            let fence = self.fence();
            let withdrawn_approvals = self.approvals.view.pending.len();
            self.advance_approval_fence(fence);
            // Engines started for the earlier account stop, and prompts waiting for one are not sent.
            if let Some(engine) = &self.server.engine {
                engine.account_changed(snapshot.epoch);
            }
            // An upload consent belongs to the account that gave it.
            self.cloud.consents.retain_epoch(snapshot.epoch);
            let frozen_before = self.cloud_frozen();
            // Runs not read yet are fenced when they are.
            self.fence_cloud(snapshot.epoch);
            let frozen_cloud_runs = self.cloud_frozen().saturating_sub(frozen_before);
            let changed = codepuppy_preview::Command::FenceChanged {
                account_epoch: snapshot.epoch,
                engine_generation: self.server.engine_generation,
            };
            let preview_effects = self.preview(changed).map(|outcome| outcome.effects).unwrap_or_default();
            self.account.epoch_log.push(EpochPropagation {
                epoch: snapshot.epoch,
                models_epoch,
                wiped,
                revoked_tunnels,
                withdrawn_approvals,
                frozen_cloud_runs,
                preview_effects,
            });
        }
        self.sync_custom_credentials();
        if let Some(engine) = &self.server.engine {
            // A renewed credential reaches a turn that still runs.
            engine.refresh_models();
        }
        self.generation += 1;
    }

    /// A new engine generation started: requests, previews and tunnels of the earlier one can no
    /// longer be decided or served, exactly as when the account changes.
    pub(super) fn advance_engine_generation(&mut self, generation: EngineGeneration) {
        if generation == self.server.engine_generation {
            return;
        }
        self.server.engine_generation = generation;
        let account_epoch = self.account.published_epoch;
        let proxy = ProxyFence { account_epoch, engine_generation: generation };
        if let Some(egress) = self.account.egress.as_ref() {
            // A start that is further on already moved it.
            egress.advance(EnginePurpose::Interactive, proxy);
        }
        let fence = self.fence();
        self.advance_approval_fence(fence);
        let changed = codepuppy_preview::Command::FenceChanged { account_epoch, engine_generation: generation };
        self.preview(changed).ok();
    }

    /// Provider ids the BYOK key table holds a key for.
    pub(super) fn keyed_providers(&self) -> Vec<codepuppy_contracts::models::ProviderId> {
        self.account.host.as_ref().map(|account| account.service.snapshot().byok_providers).unwrap_or_default()
    }
}

impl DesktopHost {
    /// Account facts published by the account domain (sign-in, sign-out, credit change). Facts
    /// of an older epoch are refused by the models domain.
    pub fn account_facts_arrived(&self, facts: AccountFacts) -> Result<ModelsSnapshot, ModelsError> {
        let mut core = self.core.borrow_mut();
        core.generation += 1;
        core.models.apply(ModelsCommand::AccountFactsArrived(facts)).cloned()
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
    /// the current one: a window still drawn for an earlier account cannot sign out or switch the
    /// account that replaced it.
    pub fn account_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let action = {
            let core = self.core.borrow();
            if !core.windows.contains_key(&window) {
                return Err(HostError::UnknownWindow);
            }
            let settings = core.settings.shared_snapshot();
            let shown = core.shown_epoch(window);
            feature_account::intent_action(&core.account_props(&settings), intent).map(|action| match action {
                AccountAction::SignOut { .. } => AccountAction::SignOut { epoch: shown },
                AccountAction::SwitchAccount { .. } => AccountAction::SwitchAccount { epoch: shown },
                AccountAction::Reauthenticate { .. } => AccountAction::Reauthenticate { epoch: shown },
                AccountAction::RefreshAccount { .. } => AccountAction::RefreshAccount { epoch: shown },
                AccountAction::OpenWallet { .. } => AccountAction::OpenWallet { epoch: shown },
                other @ (AccountAction::ChooseEdition(_) | AccountAction::SignIn(_) | AccountAction::CancelSignIn) => {
                    other
                }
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
            if !core.windows.contains_key(&window) {
                return Err(HostError::UnknownWindow);
            }
            core.mark(StartupMilestone::InputReady);
            let account = core.account.host.as_mut().ok_or(HostError::AccountUnavailable)?;
            let epoch = account.service.snapshot().epoch;
            match action {
                AccountAction::ChooseEdition(edition) => {
                    account.edition = edition;
                    core.generation += 1;
                    return Ok(());
                }
                AccountAction::CancelSignIn => AccountChange::Cancel,
                AccountAction::SignIn(edition) => AccountChange::Start(edition),
                // A press of a window drawn for an earlier account is dropped.
                AccountAction::SignOut { epoch: shown }
                | AccountAction::SwitchAccount { epoch: shown }
                | AccountAction::Reauthenticate { epoch: shown }
                | AccountAction::RefreshAccount { epoch: shown }
                | AccountAction::OpenWallet { epoch: shown }
                    if shown != epoch =>
                {
                    return Ok(());
                }
                AccountAction::RefreshAccount { .. } => return core.refresh_account(window),
                AccountAction::OpenWallet { .. } => return core.open_wallet(window),
                AccountAction::SignOut { epoch: shown } => AccountChange::SignOut(shown),
                AccountAction::SwitchAccount { .. } | AccountAction::Reauthenticate { .. } => {
                    AccountChange::Start(account.edition)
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
        let seams = {
            let mut core = self.core.borrow_mut();
            let seams = core.account_seams()?;
            if core.start.is_staged() {
                core.submit_job(window, HostJob::Account, move || HostOutcome::Account(seams.run(change)))?;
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
