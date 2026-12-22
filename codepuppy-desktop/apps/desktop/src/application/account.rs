//! Account use cases: sign-in and sign-out, epoch propagation to every subscriber and routing.

use super::*;

impl HostCore {
    pub(super) fn account_props(&self, settings: &SettingsSnapshot) -> feature_account::ViewProps {
        let manual = account_binding::manual_endpoints(settings.endpoints.as_ref());
        match &self.account.host {
            Some(account) => {
                let route = self.resolve(settings).ok().map(|selection| selection.route_mode);
                account_binding::props(
                    &account.service.snapshot(),
                    account.edition,
                    route,
                    account.pending_nonce.as_deref(),
                    manual,
                )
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
            let fence = ProxyFence { account_epoch: snapshot.epoch, engine_generation: self.server.engine_generation };
            let revoked_tunnels = self.account.egress.as_ref().map_or(0, |egress| egress.advance_fence(fence).len());
            self.account.published_epoch = snapshot.epoch;
            let models_epoch = self.models.snapshot().account_epoch;
            let fence = self.fence();
            let withdrawn_approvals = self.approvals.view.pending.len();
            self.advance_approval_fence(fence);
            // An upload consent belongs to the account that gave it.
            self.cloud.consents.retain_epoch(snapshot.epoch);
            let frozen_before = self.cloud_frozen();
            if let Ok(service) = self.cloud.service.as_mut() {
                let epoch = CurrentEpoch(snapshot.epoch);
                let ctx = codepuppy_cloud::CloudContext {
                    transport: &NoCloud,
                    storage: self.cloud.storage.as_ref(),
                    ids: self.ids.as_ref(),
                    clock: self.clock.as_ref(),
                    account: &epoch,
                };
                // Fencing only freezes runs of other accounts; it sends nothing.
                service.apply(codepuppy_cloud::Command::AccountChanged(snapshot.epoch), &ctx).ok();
            }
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
            egress.advance_fence(proxy);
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
                other => other,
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
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        if !core.windows.contains_key(&window) {
            return Err(HostError::UnknownWindow);
        }
        core.mark(StartupMilestone::InputReady);
        let account = core.account.host.as_mut().ok_or(HostError::AccountUnavailable)?;
        let epoch = account.service.snapshot().epoch;
        let edition = match action {
            AccountAction::ChooseEdition(edition) => {
                account.edition = edition;
                core.generation += 1;
                return Ok(());
            }
            AccountAction::CancelSignIn => {
                // Removing the stored challenge is best effort; the in-memory one is gone.
                let _ = account.service.cancel_pkce_sign_in();
                account.pending_nonce = None;
                core.generation += 1;
                return Ok(());
            }
            AccountAction::SignOut { epoch: shown } => {
                if shown == epoch {
                    // The tokens are gone in memory even when the file could not be removed.
                    let _ = account.service.sign_out();
                    account.pending_nonce = None;
                    core.publish_account();
                }
                return Ok(());
            }
            AccountAction::SignIn(edition) => edition,
            AccountAction::SwitchAccount { epoch: shown } | AccountAction::Reauthenticate { epoch: shown } => {
                if shown != epoch {
                    return Ok(());
                }
                account.edition
            }
        };
        let mut verifier = [0u8; VERIFIER_BYTES];
        let mut nonce = [0u8; NONCE_BYTES];
        account.secrets.fill(&mut verifier).map_err(|_| HostError::RandomSource)?;
        account.secrets.fill(&mut nonce).map_err(|_| HostError::RandomSource)?;
        let verifier = account_binding::base64url(&verifier);
        let nonce = account_binding::base64url(&nonce);
        let challenge = account_binding::code_challenge(&verifier);
        account.service.begin_pkce_sign_in(nonce.clone(), Redacted::new(verifier), PKCE_LIFETIME_MS)?;
        if let Err(error) = account.gateway.open_authorize(account_binding::edition_of(edition), &nonce, &challenge) {
            // Nothing waits for a browser that never opened.
            let _ = account.service.cancel_pkce_sign_in();
            account.pending_nonce = None;
            core.generation += 1;
            return Err(error.into());
        }
        account.edition = edition;
        account.pending_nonce = Some(nonce);
        core.generation += 1;
        Ok(())
    }

    pub(super) fn complete_sign_in(&self, route: DeepLinkRoute) -> Result<LinkOutcome, HostError> {
        let DeepLinkRoute::AuthCallback { state, code } = route else {
            return Err(HostError::DeepLink(DeepLinkError::UnknownRoute));
        };
        let (service, gateway) = {
            let core = self.core.borrow();
            let account = core.account.host.as_ref().ok_or(HostError::AccountUnavailable)?;
            (Arc::clone(&account.service), Arc::clone(&account.gateway))
        };
        let exchange = service.accept_pkce_callback(PkceCallback { state_nonce: state, code })?;
        let mut core = self.core.borrow_mut();
        if let Some(account) = core.account.host.as_mut() {
            account.pending_nonce = None;
        }
        core.generation += 1;
        drop(core);
        let grant = gateway.exchange(&exchange)?;
        let applied = service.complete_sign_in(exchange.expected_epoch, grant)?;
        let mut core = self.core.borrow_mut();
        if let Some(account) = core.account.host.as_mut()
            && let Some(edition) = applied.snapshot.edition
        {
            account.edition = account_binding::choice_of(edition);
        }
        core.publish_account();
        Ok(LinkOutcome::SignedIn { stored: applied.persisted.is_ok() })
    }
}
