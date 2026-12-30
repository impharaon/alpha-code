//! The account state machine: PKCE sign-in, the account-epoch fence and single-flight renewal
//! (AC-13), plus credential storage semantics.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Barrier};

use codepuppy_contracts::entities::{AccountEpoch, CloudAuthMode};
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::{AmbiguousCause, MutationFailure, Sha256Digest};
use codepuppy_contracts::settings::EndpointOverridesV1;
use codepuppy_contracts::storage::{Confidentiality, StorageFailure};

use super::{Harness, StoreEvent, VERIFIER, at, harness, identity, issued, secret};
use crate::claims::{AccountStatusV1, MembershipState};
use crate::credentials::{AllowedEnvSecrets, ByokKeyTable, EnvironmentKey, KeySource, ServiceAt};
use crate::credentials::{CredentialError, CredentialGeneration, EnvSecretName, PlatformPurposeScope, TokenPurpose};
use crate::environments::{DiscoveredEndpoints, Edition, EndpointSource, ProcessEndpointOverrides, RouteMode};
use crate::service::{
    AccountOrigin, ModelAccess, PkceCallback, PlatformModels, RefreshFailure, RenewalAction, RenewalOutcome,
    RenewalSettlement, RenewalTicketId, RestoredAccount, SignInChange, SignInGrant, SignInLeft, SignInOutcome,
    SignInStanding, StoredAuth,
};
use crate::{AuthState, Command, CredentialSlot, CredentialTable, CredentialWriter, DomainError};

const CLOUD: TokenPurpose = TokenPurpose::PlatformAccess { scope: PlatformPurposeScope::CloudDispatch };

fn callback(nonce: &str) -> PkceCallback {
    PkceCallback { state_nonce: String::from(nonce), code: secret("auth-code-raw") }
}

fn grant(tag: &str, discovery: Option<DiscoveredEndpoints>) -> SignInGrant {
    SignInGrant { identity: identity(tag), edition: None, credentials: issued(tag, at(900_000), true), discovery }
}

fn renewed(tag: &str) -> RenewalOutcome {
    RenewalOutcome::Renewed { credentials: issued(tag, at(1_800_000), true), discovery: None }
}

fn initiated(action: RenewalAction) -> RenewalTicketId {
    match action {
        RenewalAction::Initiate { ticket_id, .. } => ticket_id,
        other => panic!("expected Initiate, got {other:?}"),
    }
}

fn token_of(h: &super::Harness, purpose: TokenPurpose) -> String {
    h.service.credential_for(purpose).unwrap().token.access_token.expose_secret().clone()
}

#[test]
fn pkce_sign_in_exchanges_the_code_once_bumps_the_epoch_and_commits_the_credentials() {
    let h = harness();
    let begun = h.service.begin_pkce_sign_in(String::from("nonce-1"), secret(VERIFIER), Some(600_000)).unwrap();
    assert!(begun.persisted.is_ok() && begun.snapshot.sign_in_pending);
    assert_eq!(h.store.events(), [StoreEvent::Stored { slot: CredentialSlot::Pkce, epoch: None, refresh: None }]);

    let exchange = h.service.accept_pkce_callback(callback("nonce-1")).unwrap();
    assert_eq!(exchange.expected_epoch, AccountEpoch::new(0));
    assert_eq!(exchange.code_verifier.expose_secret(), VERIFIER);
    assert_eq!(exchange.code.expose_secret(), "auth-code-raw");
    // The challenge is single use: a replayed callback finds nothing to exchange.
    assert_eq!(h.service.accept_pkce_callback(callback("nonce-1")), Err(DomainError::PkceMissing));
    assert!(h.store.events().contains(&StoreEvent::Cleared(CredentialSlot::Pkce)));
    assert!(!h.service.snapshot().sign_in_pending);

    let applied = h.service.complete_sign_in(exchange.expected_epoch, grant("a", None)).unwrap();
    assert!(applied.persisted.is_ok());
    let snapshot = applied.snapshot;
    assert_eq!(snapshot.epoch, AccountEpoch::new(1));
    assert_eq!(snapshot.auth_state, AuthState::SignedIn);
    assert_eq!(snapshot.auth_mode, CloudAuthMode::PlatformAccess);
    assert_eq!(snapshot.account, Some(identity("a").account_id));
    assert_eq!(snapshot.credential_generation, CredentialGeneration::new(1));
    assert!(snapshot.configured_purposes.contains(&TokenPurpose::ArchiveAccess));
    assert_eq!(snapshot.summary.unwrap().status, MembershipState::Unverified);
    assert_eq!(
        h.store.events().last(),
        Some(&StoreEvent::Stored {
            slot: CredentialSlot::Auth,
            epoch: Some(AccountEpoch::new(1)),
            refresh: Some(String::from("a-refresh"))
        })
    );
    assert_eq!(token_of(&h, CLOUD), "a-cloud.dispatch");
    // The exchange belonged to epoch 0; replaying it after the commit is stale.
    assert_eq!(h.service.complete_sign_in(exchange.expected_epoch, grant("a", None)), Err(DomainError::StaleEpoch));
}

#[test]
fn a_mismatched_callback_keeps_the_pending_sign_in_and_an_expired_one_is_discarded() {
    let h = harness();
    assert_eq!(h.service.accept_pkce_callback(callback("nonce")), Err(DomainError::PkceMissing));
    h.service.begin_pkce_sign_in(String::from("nonce"), secret(VERIFIER), Some(60_000)).unwrap();
    assert_eq!(h.service.accept_pkce_callback(callback("forged")), Err(DomainError::PkceStateMismatch));
    assert!(h.service.snapshot().sign_in_pending);
    h.clock.advance_millis(60_000);
    assert_eq!(h.service.accept_pkce_callback(callback("nonce")), Err(DomainError::PkceExpired));
    assert!(!h.service.snapshot().sign_in_pending);
    assert_eq!(h.service.accept_pkce_callback(callback("nonce")), Err(DomainError::PkceMissing));
    assert_eq!(h.service.snapshot().epoch, AccountEpoch::new(0));
}

#[test]
fn a_pending_sign_in_restored_after_a_cold_start_accepts_its_callback() {
    let h = harness();
    let pending = crate::PkceChallengeState::new(String::from("nonce-cold"), secret(VERIFIER), at(0), None).unwrap();
    assert!(h.service.restore_pending_sign_in(pending).sign_in_pending);
    let exchange = h.service.accept_pkce_callback(callback("nonce-cold")).unwrap();
    assert_eq!(exchange.code_verifier.expose_secret(), VERIFIER);
}

#[test]
fn an_account_has_one_renewal_at_a_time_whatever_was_refused() {
    let h = harness();
    let epoch = h.sign_in("a", None);
    let generation = h.service.snapshot().credential_generation;
    let actions: Vec<RenewalAction> =
        (0..5).map(|_| h.service.begin_or_join_renewal(epoch, generation).unwrap()).collect();
    let initiators: Vec<&RenewalAction> =
        actions.iter().filter(|action| matches!(action, RenewalAction::Initiate { .. })).collect();
    assert_eq!(initiators.len(), 1, "{actions:?}");
    let RenewalAction::Initiate { ticket_id, refresh_token } = initiators[0] else { panic!() };
    assert_eq!(refresh_token.expose_secret(), "a-refresh");
    let joined: Vec<RenewalTicketId> = actions
        .iter()
        .filter_map(|action| match action {
            RenewalAction::JoinExisting { ticket_id } => Some(*ticket_id),
            _ => None,
        })
        .collect();
    assert_eq!(joined, [*ticket_id; 4]);

    // Whatever else was refused waits for the same one: the issuer takes a refresh credential once, and ends the
    // sign-in of a device that shows it twice.
    for purpose in [TokenPurpose::ArchiveAccess, TokenPurpose::platform(PlatformPurposeScope::ModelInvoke)] {
        let joined = h.service.begin_or_join_renewal(epoch, generation).unwrap();
        assert_eq!(joined, RenewalAction::JoinExisting { ticket_id: *ticket_id }, "{purpose:?}");
    }
}

#[test]
fn concurrent_threads_still_produce_one_initiator() {
    let h = harness();
    let epoch = h.sign_in("a", None);
    let generation = h.service.snapshot().credential_generation;
    let service = Arc::new(h.service);
    let barrier = Arc::new(Barrier::new(5));
    let actions: Vec<RenewalAction> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..5)
            .map(|_| {
                let service = Arc::clone(&service);
                let barrier = Arc::clone(&barrier);
                scope.spawn(move || {
                    barrier.wait();
                    service.begin_or_join_renewal(epoch, generation).unwrap()
                })
            })
            .collect();
        handles.into_iter().map(|handle| handle.join().unwrap()).collect()
    });
    assert_eq!(actions.iter().filter(|action| matches!(action, RenewalAction::Initiate { .. })).count(), 1);
    assert_eq!(actions.iter().filter(|action| matches!(action, RenewalAction::JoinExisting { .. })).count(), 4);
}

#[test]
fn settling_commits_once_releases_the_slot_and_later_reports_of_the_old_token_do_not_renew_again() {
    let h = harness();
    let epoch = h.sign_in("a", None);
    let stale = h.service.snapshot().credential_generation;
    let ticket = initiated(h.service.begin_or_join_renewal(epoch, stale).unwrap());
    let settled = h.service.settle_renewal(ticket, epoch, renewed("b")).unwrap();
    assert_eq!(settled, RenewalSettlement::Committed { generation: CredentialGeneration::new(2), persisted: Ok(()) });
    assert_eq!(token_of(&h, CLOUD), "b-cloud.dispatch");
    assert_eq!(token_of(&h, TokenPurpose::ArchiveAccess), "b-archive");
    assert_eq!(h.service.snapshot().epoch, epoch);
    assert_eq!(h.service.settle_renewal(ticket, epoch, renewed("c")), Err(DomainError::UnknownRenewalTicket));
    // A caller still holding the replaced token learns the renewal already happened.
    assert_eq!(
        h.service.begin_or_join_renewal(epoch, stale),
        Ok(RenewalAction::AlreadyRenewed { generation: CredentialGeneration::new(2) })
    );
    // With the current generation the slot is free again.
    let lease = h.service.credential_for(CLOUD).unwrap();
    let next = initiated(h.service.begin_or_join_renewal(lease.epoch, lease.generation).unwrap());
    assert_ne!(next, ticket);
}

/// What was refused with a credential of before is no reason to renew the one that took its place, and what is
/// refused with the new one never gets the answer of the renewal before.
#[test]
fn each_generation_has_a_renewal_of_its_own() {
    let h = harness();
    let epoch = h.sign_in("a", None);
    let g1 = h.service.snapshot().credential_generation;
    let first = initiated(h.service.begin_or_join_renewal(epoch, g1).unwrap());
    h.service.settle_renewal(first, epoch, renewed("b")).unwrap();
    let g2 = h.service.credential_for(CLOUD).unwrap().generation;
    let renewed_already = Ok(RenewalAction::AlreadyRenewed { generation: g2 });
    assert_eq!(h.service.begin_or_join_renewal(epoch, g1), renewed_already);
    let second = initiated(h.service.begin_or_join_renewal(epoch, g2).unwrap());
    assert_ne!(second, first);
    assert_eq!(h.service.begin_or_join_renewal(epoch, g1), renewed_already, "while the next one is open too");
    assert_eq!(h.service.begin_or_join_renewal(epoch, g2), Ok(RenewalAction::JoinExisting { ticket_id: second }));
    assert_eq!(h.service.settle_renewal(first, epoch, renewed("late")), Err(DomainError::UnknownRenewalTicket));
    let settled = h.service.settle_renewal(second, epoch, renewed("c")).unwrap();
    assert_eq!(settled, RenewalSettlement::Committed { generation: CredentialGeneration::new(3), persisted: Ok(()) });
    assert_eq!(token_of(&h, CLOUD), "c-cloud.dispatch");
}

#[test]
fn a_renewal_from_before_an_account_switch_is_refused_and_never_touches_the_new_account() {
    let h = harness();
    let epoch_a = h.sign_in("a", None);
    let generation = h.service.snapshot().credential_generation;
    let ticket = initiated(h.service.begin_or_join_renewal(epoch_a, generation).unwrap());

    // Switch A -> B while A's renewal is in flight.
    let epoch_b = h.sign_in("b", None);
    assert_eq!(epoch_b, epoch_a.next());
    let stores_before = h.store.events();

    assert_eq!(h.service.settle_renewal(ticket, epoch_a, renewed("a-late")), Err(DomainError::StaleEpoch));
    // Even claiming the current epoch, the old ticket was dropped with its epoch.
    assert_eq!(h.service.settle_renewal(ticket, epoch_b, renewed("a-late")), Err(DomainError::UnknownRenewalTicket));
    assert_eq!(token_of(&h, CLOUD), "b-cloud.dispatch");
    assert_eq!(h.service.snapshot().account, Some(identity("b").account_id));
    assert_eq!(h.store.events(), stores_before, "a stale receipt must not write anything");
    // New renewals under the old epoch are refused too.
    assert_eq!(h.service.begin_or_join_renewal(epoch_a, generation), Err(DomainError::StaleEpoch));
}

#[test]
fn sign_out_advances_the_epoch_clears_tokens_and_keeps_discovery_and_manual_overrides() {
    let h = harness();
    h.service.begin_pkce_sign_in(String::from("n"), secret(VERIFIER), None).unwrap();
    let exchange = h.service.accept_pkce_callback(callback("n")).unwrap();
    let found = DiscoveredEndpoints::new(
        "https://found-web.test",
        "https://found-gateway.test",
        "https://found-account.test",
        "https://found-cloud.test",
        None,
    )
    .unwrap();
    let epoch = h.service.complete_sign_in(exchange.expected_epoch, grant("a", Some(found))).unwrap().snapshot.epoch;
    let generation = h.service.snapshot().credential_generation;
    let ticket = initiated(h.service.begin_or_join_renewal(epoch, generation).unwrap());

    let process = ProcessEndpointOverrides::default();
    let manual =
        EndpointOverridesV1 { web: Some(String::from("https://pinned-web.test")), ..EndpointOverridesV1::default() };
    let pristine = manual.clone();
    let signed_in = h.service.resolve_endpoints(&process, &manual).unwrap();
    assert_eq!(signed_in.source, EndpointSource::Discovery);
    assert_eq!(signed_in.preferred.platform.as_str(), "https://found-gateway.test");
    assert_eq!(signed_in.preferred.web.as_str(), "https://pinned-web.test", "manual outranks discovery");
    assert_eq!(manual, pristine, "discovery never backfills the manual overrides");

    let signed_out = h.service.sign_out();
    assert_eq!(signed_out.snapshot.epoch, epoch.next());
    assert_eq!(signed_out.snapshot.auth_state, AuthState::SignedOut);
    assert_eq!(signed_out.snapshot.auth_mode, CloudAuthMode::None);
    assert!(signed_out.snapshot.account.is_none() && signed_out.snapshot.configured_purposes.is_empty());
    assert_eq!(h.store.events().last(), Some(&StoreEvent::Cleared(CredentialSlot::Auth)));
    assert_eq!(h.service.credential_for(CLOUD), Err(DomainError::Credential(CredentialError::NotHeld(CLOUD))));
    assert_eq!(h.service.settle_renewal(ticket, epoch, renewed("a-late")), Err(DomainError::StaleEpoch));
    assert!(h.service.credential_for(CLOUD).is_err(), "a late renewal must not sign the old account back in");

    // Like the desktop baseline (`codepuppy-endpoints.ts`), the last login discovery outlives
    // the sign-out: only a later token response that announces endpoints replaces it.
    let after = h.service.resolve_endpoints(&process, &manual).unwrap();
    assert_eq!(after.source, EndpointSource::Discovery);
    assert_eq!(after.preferred.platform.as_str(), "https://found-gateway.test");
    assert_eq!(after.preferred.web.as_str(), "https://pinned-web.test");
    assert_eq!(manual, pristine);
}

fn found(platform: &str) -> DiscoveredEndpoints {
    DiscoveredEndpoints::new(
        "https://found-web.test",
        platform,
        "https://found-account.test",
        "https://found-cloud.test",
        None,
    )
    .unwrap()
}

#[test]
fn a_sign_in_without_discovery_keeps_the_last_one_and_an_announced_one_replaces_and_is_kept() {
    let h = harness();
    let process = ProcessEndpointOverrides::default();
    let manual = EndpointOverridesV1::default();
    h.service.begin_pkce_sign_in(String::from("n1"), secret(VERIFIER), None).unwrap();
    let exchange = h.service.accept_pkce_callback(callback("n1")).unwrap();
    h.service.complete_sign_in(exchange.expected_epoch, grant("a", Some(found("https://first.test")))).unwrap();
    assert!(h.store.events().contains(&StoreEvent::Discovery(String::from("https://first.test"))));
    h.service.sign_out();
    h.service.begin_pkce_sign_in(String::from("n2"), secret(VERIFIER), None).unwrap();
    let exchange = h.service.accept_pkce_callback(callback("n2")).unwrap();
    h.service.complete_sign_in(exchange.expected_epoch, grant("b", None)).unwrap();
    let kept = h.service.resolve_endpoints(&process, &manual).unwrap();
    assert_eq!(kept.preferred.platform.as_str(), "https://first.test", "no announcement keeps the last one");
    let discoveries = h.store.events().into_iter().filter(|event| matches!(event, StoreEvent::Discovery(_))).count();
    assert_eq!(discoveries, 1, "nothing new was announced, so nothing new is written");
    let epoch = h.service.snapshot().epoch;
    let generation = h.service.snapshot().credential_generation;
    let ticket = initiated(h.service.begin_or_join_renewal(epoch, generation).unwrap());
    let renewed = RenewalOutcome::Renewed {
        credentials: issued("b2", at(1_800_000), true),
        discovery: Some(found("https://second.test")),
    };
    h.service.settle_renewal(ticket, epoch, renewed).unwrap();
    let replaced = h.service.resolve_endpoints(&process, &manual).unwrap();
    assert_eq!(replaced.preferred.platform.as_str(), "https://second.test");
    assert_eq!(
        h.store.events().last(),
        Some(&StoreEvent::Stored {
            slot: CredentialSlot::Auth,
            epoch: Some(epoch),
            refresh: Some(String::from("b2-refresh")),
        })
    );
    assert!(h.store.events().contains(&StoreEvent::Discovery(String::from("https://second.test"))));
}

#[test]
fn a_failed_discovery_write_keeps_the_in_memory_discovery() {
    let h = harness();
    h.service.begin_pkce_sign_in(String::from("n"), secret(VERIFIER), None).unwrap();
    let exchange = h.service.accept_pkce_callback(callback("n")).unwrap();
    h.store.fail_with(Some(MutationFailure::definite(StorageFailure::StorageFull)));
    let applied = h.service.complete_sign_in(exchange.expected_epoch, grant("a", Some(found("https://f.test"))));
    assert!(applied.unwrap().persisted.is_err(), "the auth write failed too");
    let route =
        h.service.resolve_endpoints(&ProcessEndpointOverrides::default(), &EndpointOverridesV1::default()).unwrap();
    assert_eq!(route.preferred.platform.as_str(), "https://f.test");
}

#[test]
fn a_cold_start_restores_the_stored_identity_tokens_keys_and_discovery() {
    let first = harness();
    let epoch = first.sign_in("a", Some(Edition::Cn));
    let auth = StoredAuth {
        epoch,
        identity: identity("a"),
        edition: Some(Edition::Cn),
        table: CredentialTable::from_issued(issued("a", at(900_000), true), at(0)).unwrap(),
    };
    let mut byok = ByokKeyTable::default();
    byok.set(ProviderId::new("deepseek").unwrap(), secret("sk-restored")).unwrap();
    let restored = RestoredAccount {
        auth: Some(auth),
        over_before: None,
        auth_is_over: false,
        pending_sign_in: None,
        byok,
        env_secrets: AllowedEnvSecrets::default(),
        discovery: Some(found("https://restored.test")),
        unreadable: Vec::new(),
    };

    let h = harness();
    let snapshot = h.service.restore_signed_in(restored.clone());
    assert_eq!(snapshot.auth_state, AuthState::SignedIn);
    assert_eq!(snapshot.account, Some(identity("a").account_id));
    assert_eq!(snapshot.epoch, epoch, "the restored identity continues its stored epoch");
    assert_eq!(snapshot.edition, Some(Edition::Cn));
    assert_eq!(snapshot.byok_providers, [ProviderId::new("deepseek").unwrap()]);
    assert_eq!(token_of(&h, CLOUD), "a-cloud.dispatch");
    let route =
        h.service.resolve_endpoints(&ProcessEndpointOverrides::default(), &EndpointOverridesV1::default()).unwrap();
    assert_eq!(route.preferred.platform.as_str(), "https://restored.test");
    assert!(h.store.events().is_empty(), "restoring writes nothing back");

    // An expired restored token renews with the restored refresh credential.
    h.clock.advance_millis(1_000_000);
    assert_eq!(h.service.credential_for(CLOUD), Err(DomainError::Credential(CredentialError::Expired(CLOUD))));
    match h.service.begin_or_join_renewal(epoch, snapshot.credential_generation).unwrap() {
        RenewalAction::Initiate { refresh_token, .. } => assert_eq!(refresh_token.expose_secret(), "a-refresh"),
        other => panic!("expected Initiate, got {other:?}"),
    }

    // A sign-in of this run is never replaced by what an earlier run stored.
    let fresh = harness();
    let own = fresh.sign_in("b", None);
    let kept = fresh.service.restore_signed_in(restored);
    assert_eq!(kept.account, Some(identity("b").account_id));
    assert_eq!(kept.epoch, own);
}

#[test]
fn the_account_edition_selects_the_route_until_sign_out() {
    let h = harness();
    h.sign_in("cn-user", Some(Edition::Cn));
    let process = ProcessEndpointOverrides::default();
    let manual = EndpointOverridesV1::default();
    let selection = h.service.resolve_endpoints(&process, &manual).unwrap();
    assert_eq!(selection.route_mode, RouteMode::Relay);
    assert_eq!(selection.model_route().base_url.as_str(), "https://staging-gateway-relay.test/v1");
    assert_eq!(h.service.snapshot().summary.unwrap().edition, Edition::Cn);
    h.service.sign_out();
    assert_eq!(h.service.resolve_endpoints(&process, &manual).unwrap().route_mode, RouteMode::Direct);
}

#[test]
fn what_models_are_called_with_is_one_accounts_at_one_moment_or_refused() {
    let h = harness();
    let (process, manual) = (ProcessEndpointOverrides::default(), EndpointOverridesV1::default());
    let access = |epoch| h.service.model_access(epoch, &process, &manual);
    let key = |access: &ModelAccess| -> Vec<String> {
        access.provider_keys.iter().map(|(_, key)| key.expose_secret().clone()).collect()
    };
    let nobody = h.service.snapshot().epoch;
    assert_eq!(access(nobody), Ok(ModelAccess::default()), "nobody is signed in: no route without a credential");
    let set = Command::SetByokKey { provider: ProviderId::new("deepseek").unwrap(), api_key: secret("own-key") };
    h.service.apply(set).unwrap();

    let first = h.sign_in("a", None);
    assert_eq!(access(nobody), Err(DomainError::StaleEpoch));
    let given = access(first).unwrap();
    let platform = given.platform.as_ref().unwrap();
    let route = h.service.resolve_endpoints(&process, &manual).unwrap().model_route().base_url;
    let token = |platform: &PlatformModels| platform.credential.as_ref().map(|token| token.expose_secret().clone());
    assert_eq!((token(platform).as_deref(), &platform.base_url), (Some("a-model.invoke"), &route));
    assert_eq!(key(&given), ["own-key"]);

    let second = h.sign_in("b", None);
    assert_eq!(access(first), Err(DomainError::StaleEpoch), "not even the keys, which are nobody's");
    assert_eq!(token(&access(second).unwrap().platform.unwrap()).as_deref(), Some("b-model.invoke"));
    h.clock.advance_millis(900_000);
    let expired = access(second).unwrap();
    let platform = expired.platform.as_ref().unwrap();
    assert_eq!((token(platform), &platform.base_url), (None, &route), "it has ended, and another one is to come");
    assert_eq!(key(&expired), ["own-key"]);
}

#[test]
fn a_definite_refusal_requires_reauthentication_without_touching_byok_keys() {
    let h = harness();
    let epoch = h.sign_in("a", None);
    let provider = ProviderId::new("openai").unwrap();
    h.service.apply(Command::SetByokKey { provider: provider.clone(), api_key: secret("sk-byok-raw") }).unwrap();
    let generation = h.service.snapshot().credential_generation;
    let ticket = initiated(h.service.begin_or_join_renewal(epoch, generation).unwrap());
    let refused = RenewalOutcome::Failed(MutationFailure::definite(RefreshFailure::InvalidGrant));
    let settled = h.service.settle_renewal(ticket, epoch, refused).unwrap();
    assert_eq!(settled, RenewalSettlement::ReauthRequired { epoch: epoch.next(), persisted: Ok(()) });

    let snapshot = h.service.snapshot();
    assert_eq!(snapshot.auth_state, AuthState::ReauthRequired);
    assert_eq!(snapshot.auth_mode, CloudAuthMode::None);
    assert_eq!(snapshot.account, Some(identity("a").account_id), "the identity stays for re-sign-in");
    assert!(snapshot.configured_purposes.is_empty());
    assert_eq!(snapshot.byok_providers, std::slice::from_ref(&provider));
    assert_eq!(h.service.byok_key(&provider).unwrap().expose_secret(), "sk-byok-raw");
    assert_eq!(h.store.events().last(), Some(&StoreEvent::Cleared(CredentialSlot::Auth)));
    assert_eq!(h.service.begin_or_join_renewal(epoch.next(), generation), Err(DomainError::NotSignedIn));
}

/// Every window says the same of who is signed in. Whoever has to sign in again is still there.
#[test]
fn who_is_signed_in_is_one_answer_from_before_the_first_look_on() {
    let standing = |h: &Harness| h.service.reading(true).standing;
    let pending = |nonce: &str, is_unread| SignInStanding::Pending { nonce: nonce.to_owned(), is_unread };
    let begin = |h: &Harness, nonce: &str| {
        h.service.begin_pkce_sign_in(nonce.to_owned(), secret(VERIFIER), Some(600_000)).unwrap();
    };
    let h = harness();
    assert_eq!(h.service.reading(false).standing, SignInStanding::Reading, "that is not nobody");
    assert_eq!(standing(&h), SignInStanding::Nobody);
    begin(&h, "nonce-1");
    assert_eq!(standing(&h), pending("nonce-1", false));
    let epoch = h.sign_in("a", None);
    assert_eq!(standing(&h), SignInStanding::SignedIn);
    let generation = h.service.snapshot().credential_generation;
    let ticket = initiated(h.service.begin_or_join_renewal(epoch, generation).unwrap());
    let refused = RenewalOutcome::Failed(MutationFailure::definite(RefreshFailure::InvalidGrant));
    h.service.settle_renewal(ticket, epoch, refused).unwrap();
    assert_eq!(h.service.snapshot().auth_state, AuthState::ReauthRequired);
    assert_eq!(standing(&h), SignInStanding::SignedIn);
    begin(&h, "nonce-2");
    assert_eq!(standing(&h), SignInStanding::SignedIn, "whoever is there goes before a sign-in that is open");

    let h = harness();
    let locked = RestoredAccount { unreadable: vec![LayoutKey::Auth], ..RestoredAccount::default() };
    h.service.restore_signed_in(locked);
    assert_eq!(standing(&h), SignInStanding::Unread, "somebody may be there");
    begin(&h, "nonce-1");
    assert_eq!(standing(&h), pending("nonce-1", true));
}

#[test]
fn ambiguous_and_unusable_outcomes_release_the_slot_and_keep_the_session() {
    let h = harness();
    let epoch = h.sign_in("a", None);
    let generation = h.service.snapshot().credential_generation;
    for failure in [
        MutationFailure::Ambiguous { correlation_id: String::from("req_1"), cause: AmbiguousCause::Timeout },
        MutationFailure::definite(RefreshFailure::UnusableResponse),
    ] {
        let ticket = initiated(h.service.begin_or_join_renewal(epoch, generation).unwrap());
        assert_eq!(
            h.service.settle_renewal(ticket, epoch, RenewalOutcome::Failed(failure)),
            Ok(RenewalSettlement::Retained)
        );
        assert_eq!(h.service.snapshot().auth_state, AuthState::SignedIn);
        assert_eq!(h.service.snapshot().epoch, epoch);
        assert_eq!(token_of(&h, CLOUD), "a-cloud.dispatch");
    }
}

#[test]
fn an_invalid_renewed_bundle_keeps_the_last_validated_tokens() {
    let h = harness();
    let epoch = h.sign_in("a", None);
    let generation = h.service.snapshot().credential_generation;
    let ticket = initiated(h.service.begin_or_join_renewal(epoch, generation).unwrap());
    let mut incomplete = issued("b", at(1_800_000), true);
    incomplete.platform.remove(&PlatformPurposeScope::AccountRead);
    let outcome = RenewalOutcome::Renewed { credentials: incomplete, discovery: None };
    assert_eq!(
        h.service.settle_renewal(ticket, epoch, outcome),
        Err(DomainError::Credential(CredentialError::MissingPurpose(PlatformPurposeScope::AccountRead)))
    );
    assert_eq!(token_of(&h, CLOUD), "a-cloud.dispatch");
    assert_eq!(h.service.snapshot().credential_generation, generation);
    let again = h.service.begin_or_join_renewal(epoch, generation).unwrap();
    assert!(matches!(again, RenewalAction::Initiate { .. }), "the slot was released");
}

#[test]
fn renewal_requires_a_signed_in_account() {
    let h = harness();
    assert_eq!(
        h.service.begin_or_join_renewal(AccountEpoch::new(0), CredentialGeneration::default()),
        Err(DomainError::NotSignedIn)
    );
}

#[test]
fn an_unpersisted_sign_in_still_commits_in_memory_and_reports_the_failure() {
    let h = harness();
    h.service.begin_pkce_sign_in(String::from("n"), secret(VERIFIER), None).unwrap();
    let exchange = h.service.accept_pkce_callback(callback("n")).unwrap();
    h.store.fail_with(Some(MutationFailure::definite(StorageFailure::PermissionDenied)));
    let applied = h.service.complete_sign_in(exchange.expected_epoch, grant("a", None)).unwrap();
    assert_eq!(applied.persisted, Err(MutationFailure::definite(StorageFailure::PermissionDenied)));
    assert_eq!(applied.snapshot.auth_state, AuthState::SignedIn);
    assert_eq!(token_of(&h, CLOUD), "a-cloud.dispatch");
}

#[test]
fn key_and_secret_edits_commit_only_after_they_are_stored() {
    let h = harness();
    let provider = ProviderId::new("openai").unwrap();
    h.store.fail_with(Some(MutationFailure::definite(StorageFailure::StorageFull)));
    assert_eq!(
        h.service.apply(Command::SetByokKey { provider: provider.clone(), api_key: secret("sk-raw") }),
        Err(DomainError::CredentialStore(MutationFailure::definite(StorageFailure::StorageFull)))
    );
    assert!(h.service.byok_key(&provider).is_none());
    h.store.fail_with(None);
    assert_eq!(
        h.service.apply(Command::SetByokKey { provider: provider.clone(), api_key: secret("   ") }),
        Err(DomainError::Credential(CredentialError::EmptyProviderKey))
    );
    let applied =
        h.service.apply(Command::SetByokKey { provider: provider.clone(), api_key: secret("sk-raw") }).unwrap();
    assert_eq!(applied.snapshot.byok_providers, std::slice::from_ref(&provider));
    assert_eq!(
        h.store.events().last(),
        Some(&StoreEvent::Stored { slot: CredentialSlot::ByokKeys, epoch: None, refresh: None })
    );
    h.service.apply(Command::RemoveByokKey { provider: provider.clone() }).unwrap();
    assert!(h.service.byok_key(&provider).is_none());

    let name = EnvSecretName::parse("EXA_API_KEY").unwrap();
    let mut env_secrets = AllowedEnvSecrets::default();
    env_secrets.set(name.clone(), secret("exa-raw"));
    let restored = h.service.restore_signed_in(RestoredAccount { env_secrets, ..RestoredAccount::default() });
    assert_eq!(restored.env_variable_names, std::slice::from_ref(&name));
    assert_eq!(h.service.env_secret(&name).unwrap().expose_secret(), "exa-raw");
    h.service.forget_all_credentials();
    assert!(h.service.env_secret(&name).is_none());
}

/// The keys are the user's whoever is signed in, until every credential is removed: what was typed before that is not
/// stored after it, and what is typed afterwards is.
#[test]
fn a_key_typed_before_every_credential_went_does_not_come_back() {
    let h = harness();
    let provider = ProviderId::new("deepseek").unwrap();
    let typed = || Command::SetByokKey { provider: provider.clone(), api_key: secret("sk-late") };
    let has_key = || h.service.byok_key(&provider).is_some();
    let asked = h.service.current_epoch();
    h.service.sign_out();
    let after_a_sign_out = (h.service.apply_to_keys(asked, typed()).is_some(), has_key());
    let asked = h.service.current_epoch();
    h.service.forget_all_credentials();
    let after_a_clear = (h.service.apply_to_keys(asked, typed()).is_some(), has_key());
    let typed_again = h.service.apply_to_keys(h.service.current_epoch(), typed()).is_some();
    assert_eq!(
        (after_a_sign_out, after_a_clear, (typed_again, has_key())),
        ((true, true), (false, false), (true, true))
    );
}

/// A clear is asked for while a key is being saved. It either comes first, and the save writes nothing any more, or
/// waits for the write and takes away what it wrote. The clear comes while the save still reads the stored keys, and
/// while it stands in the store.
#[test]
fn a_clear_in_the_middle_of_saving_a_key_leaves_none() {
    let provider = ProviderId::new("deepseek").unwrap();
    let op = 1;
    let service = ServiceAt { provider: ProviderId::new("lab").unwrap(), address: String::from("https://lab.test") };
    let saves = || {
        let staged = Command::StageServiceKey {
            op,
            service: service.clone(),
            fingerprint: Sha256Digest::hash_bytes(b"lab"),
            api_key: Some(secret("sk-staged")),
            move_from: None,
        };
        [Command::SetByokKey { provider: provider.clone(), api_key: secret("sk-typed") }, staged]
    };
    let left = |h: &Harness| {
        let of_keys = |event: &StoreEvent| match event {
            StoreEvent::Stored { slot: CredentialSlot::ByokKeys, .. } => Some(true),
            StoreEvent::Cleared(CredentialSlot::ByokKeys) => Some(false),
            _ => None,
        };
        let is_stored = h.store.events().iter().rev().find_map(of_keys);
        (is_stored, h.service.byok_status().configured.len(), h.service.needs_service_reconcile(&BTreeMap::new()))
    };
    let mut seen = Vec::new();
    for save in saves() {
        let h = Rc::new(harness());
        h.service.read_stored_keys_with(|_| {
            let next = KEY_LOOKS.with(|all| all.borrow_mut().pop_front()).expect("it is looked at once");
            next()
        });
        let clears = Rc::clone(&h);
        let look: KeyLook = Box::new(move || {
            clears.service.forget_all_credentials().persisted.unwrap();
            Ok(ByokKeyTable::default())
        });
        KEY_LOOKS.with(|all| all.borrow_mut().push_back(look));
        let is_done = h.service.apply_to_keys(h.service.current_epoch(), save).is_some();
        seen.push(("reading", is_done, left(&h)));
    }
    for save in saves() {
        let h = harness();
        let in_store = Arc::new(Barrier::new(2));
        h.store.meet(&in_store);
        let is_done = std::thread::scope(|scope| {
            scope.spawn(|| {
                in_store.wait();
                h.service.forget_all_credentials().persisted.unwrap();
            });
            h.service.apply_to_keys(h.service.current_epoch(), save).is_some()
        });
        seen.push(("writing", is_done, left(&h)));
    }
    let none = (Some(false), 0, false);
    let ought = [("reading", false), ("reading", false), ("writing", true), ("writing", true)];
    assert_eq!(seen, ought.map(|(at, is_done)| (at, is_done, none)));
}

/// Its service was stored with the new address before: the key is in force, the store is said to have refused it, and
/// the next reconciliation stores it. What an operation before it left staged does not come back over it.
#[test]
fn a_committed_service_key_the_store_refused_is_stored_as_soon_as_it_takes_it() {
    let h = harness();
    let service = ServiceAt { provider: ProviderId::new("relay").unwrap(), address: String::from("https://a.test/v1") };
    let typed = codepuppy_contracts::primitives::Sha256Digest::hash_bytes(b"as it was typed");
    let active = std::collections::BTreeMap::from([(service.clone(), typed)]);
    for (op, key) in [(1, "sk-abandoned"), (2, "sk-new")] {
        let (service, api_key) = (service.clone(), Some(secret(key)));
        let staged = Command::StageServiceKey { op, service, fingerprint: typed, api_key, move_from: None };
        h.service.apply(staged).unwrap();
    }
    h.store.fail_with(Some(MutationFailure::definite(StorageFailure::StorageFull)));
    let done = h.service.apply(Command::CommitStagedServiceKey { op: 2, replaced: None }).unwrap();
    let given = || h.service.service_key(&service).map(|key| key.expose_secret().clone());
    let refused = (done.persisted.is_err(), h.service.needs_service_reconcile(&active), given());
    h.store.fail_with(None);
    let before = h.store.events().len();
    h.service.apply(Command::ReconcileServiceKeys(active.clone())).unwrap();
    let stored = (h.store.events().len() - before, h.service.needs_service_reconcile(&active), given());
    let key = || Some(String::from("sk-new"));
    assert_eq!((refused, stored), ((true, true, key()), (1, false, key())));
}

#[test]
fn ep06_a_saved_or_removed_provider_key_is_in_force_at_once_and_only_its_provider_is_named() {
    let h = harness();
    let (process, manual) = (ProcessEndpointOverrides::default(), EndpointOverridesV1::default());
    let provider = |id: &str| ProviderId::new(id).unwrap();
    let save = |id: &str, key: &str| Command::SetByokKey { provider: provider(id), api_key: secret(key) };
    let given = || -> Vec<(String, String)> {
        let access = h.service.model_access(h.service.current_epoch(), &process, &manual).unwrap();
        let named = access.provider_keys.iter();
        named.map(|(id, key)| (id.as_str().to_owned(), key.expose_secret().clone())).collect()
    };
    let pair = |id: &str, key: &str| (id.to_owned(), key.to_owned());
    let start = h.service.byok_status();
    assert!(start.configured.is_empty());

    h.service.apply(save("zhipuai", "sk-raw-1")).unwrap();
    h.service.apply(save("deepseek", "sk-raw-2")).unwrap();
    let saved = h.service.byok_status();
    assert!(saved.revision > start.revision);
    assert_eq!(saved.configured.iter().map(ProviderId::as_str).collect::<Vec<_>>(), ["deepseek", "zhipuai"]);
    assert!(!format!("{saved:?}").contains("sk-raw"), "a status names providers, never a key");

    // Another key for the same provider: the list is the same, what models are called with is not.
    h.service.apply(save("deepseek", "sk-raw-3")).unwrap();
    let replaced = h.service.byok_status();
    assert_eq!(replaced.configured, saved.configured);
    assert!(replaced.revision > saved.revision);
    assert_eq!(given(), [pair("deepseek", "sk-raw-3"), pair("zhipuai", "sk-raw-1")]);

    h.service.apply(Command::RemoveByokKey { provider: provider("deepseek") }).unwrap();
    let removed = h.service.byok_status();
    assert!(removed.revision > replaced.revision);
    assert_eq!((removed.configured.len(), given()), (1, vec![pair("zhipuai", "sk-raw-1")]));

    // A key that could not be stored is not in force, and nothing changed.
    h.store.fail_with(Some(MutationFailure::definite(StorageFailure::Other)));
    h.service.apply(save("minimax", "sk-raw-4")).unwrap_err();
    h.service.apply(Command::RemoveByokKey { provider: provider("zhipuai") }).unwrap_err();
    assert_eq!(h.service.byok_status(), removed);
}

/// A service the user added keeps a key for each address it was given one for. Nobody gets one for an address it
/// was not given for, and a move that is taken back leaves the keys as they were.
#[test]
fn the_key_of_a_service_is_for_its_address_until_it_has_moved() {
    let h = harness();
    let (process, manual) = (ProcessEndpointOverrides::default(), EndpointOverridesV1::default());
    let at = |address: &str| ServiceAt { provider: ProviderId::new("relay").unwrap(), address: address.to_owned() };
    let set = |address: &str, key: &str| {
        h.service.apply(Command::SetServiceKey { service: at(address), api_key: secret(key) }).map(|_| ())
    };
    let undo = |address: &str, stored: &str, before: Option<&str>| {
        let (service, stored, before) = (at(address), secret(stored), before.map(secret));
        h.service.apply(Command::UndoServiceKey { service, stored, before }).unwrap();
    };
    let given = || -> Vec<(String, String)> {
        let access = h.service.model_access(h.service.current_epoch(), &process, &manual).unwrap();
        assert!(access.provider_keys.is_empty(), "no provider the application knows");
        let keys = access.service_keys.into_iter();
        keys.map(|(service, key)| (service.address, key.expose_secret().clone())).collect()
    };
    let pair = |address: &str, key: &str| (address.to_owned(), key.to_owned());
    set("https://a.test/v1", " sk-raw-a ").unwrap();
    set("https://b.test/v1", "sk-raw-b").unwrap();
    let both = [pair("https://a.test/v1", "sk-raw-a"), pair("https://b.test/v1", "sk-raw-b")];
    assert_eq!(given(), both);
    assert_eq!(h.service.service_key(&at("https://b.test/v1")).unwrap().expose_secret(), "sk-raw-b");
    assert_eq!(h.service.service_key(&at("https://c.test/v1")), None);
    let status = h.service.byok_status();
    assert_eq!((status.configured.len(), status.services.len()), (0, 2));
    assert_eq!(status.services[&at("https://a.test/v1")].end, "aw-a");
    assert!(!format!("{status:?}").contains("sk-raw"));
    assert_eq!(h.service.snapshot().byok_providers, [ProviderId::new("relay").unwrap()], "it is one service");

    // It did not move, or got another key and was not stored with it.
    undo("https://b.test/v1", "sk-raw-b", None);
    set("https://a.test/v1", "sk-raw-c").unwrap();
    undo("https://a.test/v1", "sk-raw-c", Some("sk-raw-a"));
    assert_eq!(given(), both[..1]);
    // A key that was stored since is no part of what is taken back.
    set("https://a.test/v1", "sk-raw-d").unwrap();
    undo("https://a.test/v1", "sk-raw-c", Some("sk-raw-a"));
    assert_eq!(given(), [pair("https://a.test/v1", "sk-raw-d")]);

    // It has moved.
    set("https://b.test/v1", "sk-raw-b").unwrap();
    h.service.apply(Command::KeepServiceKeys([at("https://b.test/v1")].into())).unwrap();
    assert_eq!(given(), both[1..]);
    set("https://b.test/v1", " ").unwrap_err();
    h.store.fail_with(Some(MutationFailure::definite(StorageFailure::Other)));
    set("https://c.test/v1", "sk-raw-e").unwrap_err();
    h.service.apply(Command::KeepServiceKeys(BTreeSet::new())).unwrap_err();
    assert_eq!(given(), both[1..], "what could not be stored is not in force");
}

#[test]
fn the_credential_revision_moves_with_everything_models_are_called_with_and_nothing_else() {
    let h = harness();
    let revision = || h.service.byok_status().revision;
    let mut last = revision();
    let mut moved = |what: &str, expected: bool| {
        let now = revision();
        assert_eq!(now > last, expected, "{what}");
        last = now;
    };
    let epoch = h.sign_in("a", None);
    moved("a sign-in", true);
    let observed = h.service.snapshot().credential_generation;
    let ticket = initiated(h.service.begin_or_join_renewal(epoch, observed).unwrap());
    moved("a renewal that is asked for", false);
    h.service.settle_renewal(ticket, epoch, renewed("a2")).unwrap();
    moved("a renewal", true);
    let mut env_secrets = AllowedEnvSecrets::default();
    env_secrets.set(EnvSecretName::parse("EXA_API_KEY").unwrap(), secret("exa-raw"));
    h.service.restore_signed_in(RestoredAccount { env_secrets, ..RestoredAccount::default() });
    moved("a secret no model is called with", false);
    h.service.sign_out();
    moved("a sign-out", true);

    // What a cold start reads back is a change too; reading nothing is none.
    h.service.restore_signed_in(RestoredAccount::default());
    moved("a start that finds nothing", false);
    let mut byok = ByokKeyTable::default();
    byok.set(ProviderId::new("deepseek").unwrap(), secret("sk-raw")).unwrap();
    h.service.restore_signed_in(RestoredAccount { byok, ..RestoredAccount::default() });
    moved("keys that are read back", true);
    h.service.forget_all_credentials();
    moved("a credentials clear", true);
    assert!(h.service.byok_status().configured.is_empty());
}

#[test]
fn a_key_of_the_environment_is_used_until_one_is_saved_and_only_its_end_is_told() {
    let h = harness();
    let provider = |id: &str| ProviderId::new(id).unwrap();
    let named = |id: &str, name: &str, exported: Option<&str>| EnvironmentKey {
        provider: provider(id),
        name: EnvSecretName::parse(name).unwrap(),
        exported: exported.map(secret),
    };
    h.service.look_for_keys_in(vec![
        named("deepseek", "DEEPSEEK_API_KEY", None),
        named("moonshot", "MOONSHOT_API_KEY", Some("sk-exported-7777")),
        named("minimax", "MINIMAX_API_KEY", Some("  ")),
    ]);
    let marks = || -> Vec<(String, KeySource, String)> {
        let marks = h.service.byok_status().marks.into_iter();
        marks.map(|(id, mark)| (id.as_str().to_owned(), mark.source, mark.end)).collect()
    };
    let mark = |id: &str, source, end: &str| (id.to_owned(), source, end.to_owned());
    let exported = mark("moonshot", KeySource::Environment, "7777");
    assert_eq!(marks(), std::slice::from_ref(&exported));

    // The file names it too: what the process was started with goes before it.
    let mut env_secrets = AllowedEnvSecrets::default();
    env_secrets.set(EnvSecretName::parse("DEEPSEEK_API_KEY").unwrap(), secret("sk-file-8888"));
    env_secrets.set(EnvSecretName::parse("MOONSHOT_API_KEY").unwrap(), secret("sk-file-9999"));
    let before = h.service.byok_status().revision;
    h.service.restore_signed_in(RestoredAccount { env_secrets, ..RestoredAccount::default() });
    assert!(h.service.byok_status().revision > before);
    assert_eq!(marks(), [mark("deepseek", KeySource::Environment, "8888"), exported.clone()]);
    assert_eq!(h.service.byok_key(&provider("deepseek")).unwrap().expose_secret(), "sk-file-8888");

    // A saved key takes its place, and taking that away brings it back.
    let api_key = secret("sk-saved-1234");
    h.service.apply(Command::SetByokKey { provider: provider("deepseek"), api_key }).unwrap();
    assert_eq!(marks(), [mark("deepseek", KeySource::Saved, "1234"), exported]);
    let (process, manual) = (ProcessEndpointOverrides::default(), EndpointOverridesV1::default());
    let access = h.service.model_access(h.service.current_epoch(), &process, &manual).unwrap();
    let given: Vec<&str> = access.provider_keys.iter().map(|(_, key)| key.expose_secret().as_str()).collect();
    assert_eq!(given, ["sk-saved-1234", "sk-exported-7777"]);
    h.service.apply(Command::RemoveByokKey { provider: provider("deepseek") }).unwrap();
    assert_eq!(h.service.byok_key(&provider("deepseek")).unwrap().expose_secret(), "sk-file-8888");

    // One that is no longer than what is told of it is not told.
    h.service.apply(Command::SetByokKey { provider: provider("own"), api_key: secret("abcd") }).unwrap();
    assert_eq!(h.service.byok_status().marks[&provider("own")].end, "••");
}

/// The start reads the stored keys on another thread, so what it read can be older than an edit.
#[test]
fn ep06_a_restore_that_comes_after_an_edit_brings_back_no_key_the_edit_or_a_clear_took() {
    let provider = ProviderId::new("deepseek").unwrap();
    let read_earlier = || {
        let mut byok = ByokKeyTable::default();
        byok.set(provider.clone(), secret("sk-raw-old")).unwrap();
        RestoredAccount { byok, ..RestoredAccount::default() }
    };
    let remove = || Command::RemoveByokKey { provider: provider.clone() };

    let h = harness();
    h.service.apply(remove()).unwrap();
    let removed = h.service.byok_status();
    h.service.restore_signed_in(read_earlier());
    assert_eq!(h.service.byok_status(), removed, "the last key was removed");

    let h = harness();
    h.service.forget_all_credentials();
    let cleared = h.service.byok_status();
    h.service.restore_signed_in(read_earlier());
    assert_eq!(h.service.byok_status(), cleared, "every credential was cleared");

    // An edit that could not be stored took nothing: the stored keys are still to come.
    let h = harness();
    h.store.fail_with(Some(MutationFailure::definite(StorageFailure::Other)));
    h.service.apply(remove()).unwrap_err();
    h.service.restore_signed_in(read_earlier());
    assert_eq!(h.service.byok_key(&provider).unwrap().expose_secret(), "sk-raw-old");
}

type KeyLook = Box<dyn FnOnce() -> Result<ByokKeyTable, StorageFailure>>;

std::thread_local! {
    /// What the store answers this thread, look by look.
    static KEY_LOOKS: RefCell<VecDeque<KeyLook>> = const { RefCell::new(VecDeque::new()) };
}

/// Some keys were there and could not be opened. Every change of a key looks at them again, and is done without them
/// too. What is known by then is newer, and what was changed since a look began stands.
#[test]
fn keys_that_could_not_be_opened_come_beneath_what_is_known_as_soon_as_they_can() {
    let [first, second, third] = ["deepseek", "minimax", "zhipuai"].map(|id| ProviderId::new(id).unwrap());
    // What the store has in its table `number`, and in one that is `closed`.
    let table = |number: u32, keys: &[(&ProviderId, &str)], closed: Option<u32>| {
        let mut byok = ByokKeyTable::default();
        keys.iter().for_each(|(provider, key)| byok.set((*provider).clone(), secret(key)).unwrap());
        ByokKeyTable::of_store([(number, Ok(byok))].into_iter().chain(closed.map(|one| (one, Err(None)))).collect())
    };
    let look = |looks: KeyLook| KEY_LOOKS.with(|all| all.borrow_mut().push_back(looks));
    let set =
        |provider: &ProviderId, key: &str| Command::SetByokKey { provider: provider.clone(), api_key: secret(key) };
    let h = Rc::new(harness());
    h.service.read_stored_keys_with(|_| {
        let next = KEY_LOOKS.with(|all| all.borrow_mut().pop_front()).expect("nothing is left to look at");
        next()
    });
    let known = || [&first, &second, &third].map(|of| h.service.byok_key(of).map(|key| key.expose_secret().clone()));
    let some = |key: &str| Some(String::from(key));
    h.service.restore_signed_in(RestoredAccount {
        byok: table(1, &[(&second, "sk-raw-second")], Some(0)),
        ..RestoredAccount::default()
    });

    look(Box::new(|| Err(StorageFailure::PermissionDenied)));
    h.service.apply(set(&third, "sk-raw-third")).unwrap();
    assert_eq!(known(), [None, some("sk-raw-second"), some("sk-raw-third")]);

    // While one looks, the second key is removed.
    let (meanwhile, removes) = (Rc::clone(&h), Command::RemoveByokKey { provider: second.clone() });
    let read = table(0, &[(&first, "sk-raw-first"), (&second, "sk-raw-second")], None);
    look(Box::new(move || {
        meanwhile.service.apply(removes).unwrap();
        Ok(read)
    }));
    look(Box::new(|| Err(StorageFailure::PermissionDenied)));
    h.service.apply(set(&third, "sk-raw-third")).unwrap();
    assert_eq!(known(), [None, None, some("sk-raw-third")], "it was removed");

    let older = [(&first, "sk-raw-first"), (&second, "sk-raw-second"), (&third, "sk-raw-older")];
    let read = table(0, &older, None);
    look(Box::new(move || Ok(read)));
    let before = h.service.byok_status().revision;
    h.service.apply(set(&third, "sk-raw-third")).unwrap();
    assert_eq!(known(), [some("sk-raw-first"), None, some("sk-raw-third")], "what was removed stays so");
    assert!(h.service.byok_status().revision > before);
    // There is nothing left that nobody looked at.
    h.service.apply(set(&second, "sk-raw-second")).unwrap();
}

/// The store has several tables, as one of them could not be opened when a key was changed. Whichever is opened first,
/// what was changed later is right: a key, the removal of one, and one that waits for its service to be stored. While
/// nobody can open what was changed later, there is no key of those it changed, and every other one is.
#[test]
fn of_two_keys_of_one_service_the_one_that_was_changed_later_is_right() {
    let [first, second] = ["deepseek", "minimax"].map(|id| ProviderId::new(id).unwrap());
    let at = |address: &str| ServiceAt { provider: ProviderId::new("lab").unwrap(), address: String::from(address) };
    let (kept, gone, waits) = (at("https://kept.test/v1"), at("https://gone.test/v1"), at("https://waits.test/v1"));
    let (stays, new) = (at("https://stays.test/v1"), at("https://new.test/v1"));
    let print = Sha256Digest::hash_bytes(b"as it was stored");
    let mut older = ByokKeyTable::default();
    let mut later = ByokKeyTable::of_store(vec![(0, Err(None))]);
    for (table, key) in [(&mut older, "sk-raw-older"), (&mut later, "sk-raw-later")] {
        table.set(first.clone(), secret(key)).unwrap();
        table.set(second.clone(), secret(key)).unwrap();
        table.set_service(kept.clone(), secret(key)).unwrap();
        table.set_service(gone.clone(), secret(key)).unwrap();
    }
    older.set_service(stays.clone(), secret("sk-raw-older")).unwrap();
    older.stage_service(1, waits.clone(), print, secret("sk-raw-older")).unwrap();
    assert!(later.remove(&second));
    later.keep_services(&[kept.clone()].into());
    later.set_service(waits.clone(), secret("sk-raw-later")).unwrap();
    // As the store hands them out: a table of a later run has what the one before knew, and one that is closed says whose
    // keys it changed.
    let open = |number: u32, table: &ByokKeyTable| (number, Ok(table.as_stored()));
    let closed = |number: u32, table: &ByokKeyTable| (number, Err(Some(table.as_stored().changed())));
    let texts = |table: &ByokKeyTable| {
        let services = [&kept, &gone, &waits, &stays].map(|service| table.service_key(service));
        let keys = [table.key(&first), table.key(&second)].into_iter().chain(services);
        keys.map(|key| key.map_or("", |key| key.expose_secret()).to_owned()).collect::<Vec<_>>()
    };
    let right = ["sk-raw-later", "", "sk-raw-later", "", "sk-raw-later", "sk-raw-older"];
    let both = ByokKeyTable::of_store(vec![open(1, &later), open(0, &older)]);
    assert_eq!(texts(&both), right);

    // The later one cannot be opened at first, or not before the next run, which knows more by then.
    let mut known = ByokKeyTable::of_store(vec![closed(1, &later), open(0, &older)]);
    assert_eq!(
        (texts(&known), known.has_staged()),
        (["", "", "", "", "", "sk-raw-older"].map(String::from).into(), false)
    );
    known.set_service(new.clone(), secret("sk-raw-new")).unwrap();
    // Nobody can open the older one again: there is no word of its keys, and the later ones are there.
    let turned = ByokKeyTable::of_store(vec![open(1, &later), closed(0, &older)]);
    assert_eq!(texts(&turned), ["sk-raw-later", "", "sk-raw-later", "", "sk-raw-later", ""]);
    // A key that waited for its service to be stored may be right by now, so the one before it is not.
    let mut waiting = ByokKeyTable::of_store(vec![(0, Err(None))]);
    waiting.stage_service(1, stays.clone(), print, secret("sk-raw-later")).unwrap();
    let waiting = ByokKeyTable::of_store(vec![closed(1, &waiting), open(0, &older)]);
    assert_eq!(texts(&waiting), ["sk-raw-older", "sk-raw-older", "sk-raw-older", "sk-raw-older", "", ""]);
    // It is damaged and does not even say whose keys it changed, so it may be about any.
    let silent = ByokKeyTable::of_store(vec![(1, Err(None)), open(0, &older)]);
    assert_eq!((silent.services().count(), silent.unread().numbers().collect::<Vec<_>>()), (0, vec![0, 1]));
    assert_eq!((silent.key(&first), silent.has_staged()), (None, false));

    let next = ByokKeyTable::of_store(vec![open(2, &known), closed(1, &later)]);
    assert_eq!(next.service_key(&new), known.service_key(&new));
    for mut known in [known, next] {
        known.takes(both.clone());
        let active = [&kept, &waits, &gone, &stays].map(|service| (service.clone(), print));
        known.reconcile_services(&active.into());
        assert_eq!(texts(&known), right);
        assert!(known.unread().is_none() && !known.has_staged());
        assert_eq!(known.as_stored(), {
            let mut plain = ByokKeyTable::default();
            plain.set(first.clone(), secret("sk-raw-later")).unwrap();
            plain.set_service(kept.clone(), secret("sk-raw-later")).unwrap();
            plain.set_service(waits.clone(), secret("sk-raw-later")).unwrap();
            plain.set_service(stays.clone(), secret("sk-raw-older")).unwrap();
            plain
        });
    }
}

/// The registered authority gap `l1r-telemetry-credential`: "telemetry never carries the credential".
/// No issuer grants a purpose for telemetry (`TokenClaimsV1`), so there is no credential a telemetry
/// request could take, and one that is announced is refused instead of being filed under another purpose.
#[test]
fn l1r_telemetry_credential_no_purpose_exists_that_telemetry_could_be_sent_with() {
    let h = harness();
    h.sign_in("a", None);
    for wire in ["telemetry", "telemetry.write", "telemetry.read", "diagnostics.write", "otel.export"] {
        assert_eq!(PlatformPurposeScope::parse_wire(wire), None, "{wire}");
        assert!(serde_json::from_value::<PlatformPurposeScope>(serde_json::json!(wire)).is_err(), "{wire}");
    }
    // Everything the account holds is held for exactly one named use.
    let held = h.service.snapshot().configured_purposes;
    let named = PlatformPurposeScope::ROUTE_BUNDLE.map(TokenPurpose::platform);
    let expected: Vec<_> = named.into_iter().chain([TokenPurpose::ArchiveAccess]).collect();
    assert_eq!(held, expected);
    let tokens: std::collections::BTreeSet<_> = held.into_iter().map(|purpose| token_of(&h, purpose)).collect();
    assert_eq!(tokens.len(), expected.len(), "no token serves two uses");
}

/// A clear may be cut short anywhere: the note that the sign-in is over is there before the first slot goes.
#[test]
fn a_credentials_clear_notes_the_sign_in_to_be_over_before_it_removes_anything() {
    let h = harness();
    let epoch = h.sign_in("a", None);
    let over = StoreEvent::NotedOver(epoch.next());
    let refused = || Err(MutationFailure::definite(StorageFailure::PermissionDenied));
    for refuses in [true, false] {
        let seen = std::cell::RefCell::new(Vec::new());
        h.service.forget_all_credentials_by(|slot| {
            seen.borrow_mut().push((slot, h.store.events().last() == Some(&over)));
            if refuses { refused() } else { Ok(()) }
        });
        if refuses {
            assert_eq!(*seen.borrow(), CredentialSlot::ALL.map(|slot| (slot, true)));
        }
        assert_eq!(h.service.sign_in_left(), refuses.then_some(SignInLeft::Noted));
    }
}

/// However an account ends, none of its credentials is handed out from that moment on.
#[test]
fn l1r_telemetry_credential_no_use_outlives_the_account_it_was_granted_to() {
    type End = fn(&super::Harness);
    let ends: [(&str, End); 4] = [
        ("a sign-out", |h| {
            h.service.sign_out();
        }),
        ("a switch", |h| {
            h.sign_in("b", None);
        }),
        ("a credentials clear", |h| {
            h.service.forget_all_credentials();
        }),
        ("a revoked refresh credential", |h| {
            let (epoch, observed) = (h.service.current_epoch(), h.service.snapshot().credential_generation);
            let ticket = initiated(h.service.begin_or_join_renewal(epoch, observed).unwrap());
            let revoked = RenewalOutcome::Failed(MutationFailure::definite(RefreshFailure::InvalidGrant));
            h.service.settle_renewal(ticket, epoch, revoked).unwrap();
        }),
    ];
    for (how, end) in ends {
        let h = harness();
        let epoch_a = h.sign_in("a", None);
        let purposes = h.service.snapshot().configured_purposes;
        end(&h);
        assert!(h.service.current_epoch() > epoch_a, "{how}: a receipt of the earlier account is recognised");
        for purpose in purposes {
            let lease = h.service.credential_for(purpose);
            let earlier = lease.is_ok_and(|lease| {
                lease.epoch == epoch_a || lease.token.access_token.expose_secret().starts_with("a-")
            });
            assert!(!earlier, "{how}: {purpose:?}");
        }
    }
}

#[test]
fn account_status_is_fenced_by_the_epoch_it_was_fetched_under() {
    let h = harness();
    let status = AccountStatusV1::decode(
        br#"{"schema_version":1,"account":{"suspended":true,"plan":{"status":"active","tier":"member"},"wallet":{"balance_fen":1,"available_fen":1},"admission":{"ok":false}}}"#,
    )
    .unwrap();
    assert_eq!(
        h.service.apply(Command::RecordAccountStatus { expected_epoch: AccountEpoch::new(0), status: status.clone() }),
        Err(DomainError::NotSignedIn)
    );
    let epoch = h.sign_in("a", None);
    assert_eq!(
        h.service.apply(Command::RecordAccountStatus { expected_epoch: AccountEpoch::new(0), status: status.clone() }),
        Err(DomainError::StaleEpoch)
    );
    let applied = h.service.apply(Command::RecordAccountStatus { expected_epoch: epoch, status }).unwrap();
    assert_eq!(applied.snapshot.summary.unwrap().status, MembershipState::Suspended);
    h.sign_in("b", None);
    assert_eq!(
        h.service.snapshot().summary.unwrap().status,
        MembershipState::Unverified,
        "status does not cross accounts"
    );
}

#[test]
fn credential_slots_name_layout_keys_and_owners_instead_of_files() {
    let mapped: Vec<(LayoutKey, CredentialWriter)> =
        CredentialSlot::ALL.into_iter().map(|slot| (slot.layout_key(), slot.writer())).collect();
    assert_eq!(
        mapped,
        [
            (LayoutKey::Auth, CredentialWriter::AccountEpoch),
            (LayoutKey::Pkce, CredentialWriter::AccountEpoch),
            (LayoutKey::ByokKeys, CredentialWriter::CredentialUse),
            (LayoutKey::EnvFile, CredentialWriter::CredentialUse),
        ]
    );
    assert!(CredentialSlot::ALL.into_iter().all(|slot| slot.confidentiality() == Confidentiality::OwnerOnly));
}

#[test]
fn debug_output_of_commands_actions_exchanges_and_errors_is_redacted() {
    let h = harness();
    h.service.begin_pkce_sign_in(String::from("n"), secret(VERIFIER), None).unwrap();
    let exchange = h.service.accept_pkce_callback(callback("n")).unwrap();
    let applied = h.service.complete_sign_in(exchange.expected_epoch, grant("leak", None)).unwrap();
    let epoch = applied.snapshot.epoch;
    let action = h.service.begin_or_join_renewal(epoch, applied.snapshot.credential_generation).unwrap();
    let lease = h.service.credential_for(CLOUD).unwrap();
    let command = Command::SetByokKey { provider: ProviderId::new("openai").unwrap(), api_key: secret("leak-byok") };
    let outcome = renewed("leak");
    let grant = grant("leak", None);
    let error = DomainError::CredentialStore(MutationFailure::definite(StorageFailure::Other));
    let shown = format!(
        "{exchange:?} {applied:?} {action:?} {lease:?} {command:?} {outcome:?} {grant:?} {error:?} {:?}",
        h.service.snapshot()
    );
    for raw in [VERIFIER, "auth-code-raw", "leak-refresh", "leak-cloud.dispatch", "leak-archive", "leak-byok"] {
        assert!(!shown.contains(raw), "{raw} leaked: {shown}");
    }
    assert!(shown.contains("[REDACTED]"));
}

/// An issuer that counts how often it was asked and answers when the test lets it.
struct Issuer {
    asked: std::sync::atomic::AtomicUsize,
    entered: std::sync::mpsc::SyncSender<String>,
    answers: std::sync::Mutex<std::sync::mpsc::Receiver<Result<RenewalOutcome, crate::GatewayError>>>,
}

type Answers = std::sync::mpsc::Sender<Result<RenewalOutcome, crate::GatewayError>>;

fn issuer() -> (Issuer, std::sync::mpsc::Receiver<String>, Answers) {
    let (entered, waits) = std::sync::mpsc::sync_channel(8);
    let (answer, answers) = std::sync::mpsc::channel();
    let issuer = Issuer { asked: Default::default(), entered, answers: std::sync::Mutex::new(answers) };
    (issuer, waits, answer)
}

impl Issuer {
    fn asked(&self) -> usize {
        self.asked.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl crate::AccountGateway for Issuer {
    fn open_authorize(&self, _: Edition, _: &str, _: &str) -> Result<(), crate::GatewayError> {
        Err(crate::GatewayError::Unavailable)
    }

    fn exchange(&self, _: &crate::PkceExchange) -> Result<crate::SignInGrant, crate::GatewayError> {
        Err(crate::GatewayError::Unavailable)
    }

    fn refresh(
        &self,
        refresh_token: &codepuppy_contracts::primitives::Redacted<String>,
    ) -> Result<RenewalOutcome, crate::GatewayError> {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.entered.send(refresh_token.expose_secret().clone()).unwrap();
        self.answers.lock().unwrap().recv().unwrap()
    }
}

#[test]
fn concurrent_401s_make_one_exchange_and_everyone_goes_on_with_its_result() {
    let h = harness();
    let epoch = h.sign_in("a", None);
    let observed = h.service.snapshot().credential_generation;
    let (issuer, entered, answer) = issuer();
    let renewed_to: Vec<_> = std::thread::scope(|scope| {
        let report = || h.service.renew(&issuer, epoch, observed);
        let first = scope.spawn(report);
        assert_eq!(entered.recv().unwrap(), "a-refresh");
        // The issuer has been asked and has not answered: these find the renewal open.
        let joined: Vec<_> = (0..4).map(|_| scope.spawn(report)).collect();
        answer.send(Ok(renewed("b"))).unwrap();
        std::iter::once(first).chain(joined).map(|caller| caller.join().unwrap()).collect()
    });
    assert_eq!(renewed_to, vec![Ok(CredentialGeneration::new(2)); 5]);
    assert_eq!(issuer.asked(), 1);
    assert_eq!(token_of(&h, CLOUD), "b-cloud.dispatch");
}

#[test]
fn a_switch_during_a_renewal_discards_it_for_everyone_who_waits() {
    let h = harness();
    let epoch_a = h.sign_in("a", None);
    let observed = h.service.snapshot().credential_generation;
    let (issuer, entered, answer) = issuer();
    let ended: Vec<_> = std::thread::scope(|scope| {
        let report = || h.service.renew(&issuer, epoch_a, observed);
        let first = scope.spawn(report);
        entered.recv().unwrap();
        let joined = scope.spawn(report);
        h.sign_in("b", None);
        // Whoever joined is let go by the switch, before the issuer answers.
        let joined = joined.join().unwrap();
        answer.send(Ok(renewed("a-late"))).unwrap();
        vec![first.join().unwrap(), joined]
    });
    assert_eq!(ended, vec![Err(DomainError::StaleEpoch); 2]);
    assert_eq!(issuer.asked(), 1, "nothing is asked again under the new account");
    assert_eq!(token_of(&h, CLOUD), "b-cloud.dispatch");
}

#[test]
fn a_renewal_that_gets_no_answer_keeps_the_credential_and_a_refused_one_asks_to_sign_in_again() {
    let h = harness();
    let epoch = h.sign_in("a", None);
    let observed = h.service.snapshot().credential_generation;
    let (issuer, _entered, answer) = issuer();
    let renew = |gateway: &dyn crate::AccountGateway| h.service.renew(gateway, epoch, observed);
    assert_eq!(renew(&crate::UnavailableAccountGateway), Err(DomainError::RenewalFailed));
    answer.send(Err(crate::GatewayError::Unreachable)).unwrap();
    assert_eq!(renew(&issuer), Err(DomainError::RenewalFailed), "the ticket was released: the issuer is asked again");
    assert_eq!((h.service.current_epoch(), token_of(&h, CLOUD).as_str()), (epoch, "a-cloud.dispatch"));

    let refused = RenewalOutcome::Failed(MutationFailure::definite(RefreshFailure::InvalidGrant));
    answer.send(Ok(refused)).unwrap();
    assert_eq!(renew(&issuer), Err(DomainError::ReauthRequired));
    assert_eq!(h.service.snapshot().auth_state, AuthState::ReauthRequired);
    assert_eq!(h.service.current_epoch(), epoch.next());
}

/// A website that opens a session, after whatever the test does in between.
struct Website<'a> {
    meanwhile: &'a (dyn Fn() + Sync),
}

impl crate::AccountGateway for Website<'_> {
    fn open_authorize(&self, _: Edition, _: &str, _: &str) -> Result<(), crate::GatewayError> {
        Err(crate::GatewayError::Unavailable)
    }

    fn exchange(&self, _: &crate::PkceExchange) -> Result<crate::SignInGrant, crate::GatewayError> {
        Err(crate::GatewayError::Unavailable)
    }

    fn wallet_session(
        &self,
        refresh_token: &codepuppy_contracts::primitives::Redacted<String>,
    ) -> Result<crate::WalletSession, crate::GatewayError> {
        (self.meanwhile)();
        let ticket =
            codepuppy_contracts::primitives::Redacted::new(format!("{}-session", refresh_token.expose_secret()));
        Ok(crate::WalletSession {
            ticket,
            expires_at: codepuppy_contracts::primitives::UtcTimestamp::from_epoch_millis(1),
        })
    }
}

#[test]
fn a_wallet_session_belongs_to_the_account_that_asked_or_is_dropped() {
    let h = harness();
    let signed_out = h.service.current_epoch();
    let website = Website { meanwhile: &|| {} };
    assert_eq!(h.service.wallet_session(&website, signed_out), Err(DomainError::NotSignedIn));

    let epoch_a = h.sign_in("a", None);
    let session = h.service.wallet_session(&website, epoch_a).unwrap();
    assert_eq!(session.ticket.expose_secret(), "a-refresh-session");
    assert!(!format!("{session:?}").contains("a-refresh"), "a session is never printed");
    assert_eq!(
        h.service.wallet_session(&crate::UnavailableAccountGateway, epoch_a),
        Err(DomainError::Gateway(crate::GatewayError::Unavailable))
    );

    // The user switches while the website answers.
    let switch = || {
        h.sign_in("b", None);
    };
    let switching = Website { meanwhile: &switch };
    assert_eq!(h.service.wallet_session(&switching, epoch_a), Err(DomainError::StaleEpoch));
    assert_eq!(h.service.wallet_session(&website, epoch_a), Err(DomainError::StaleEpoch), "nor asked for afterwards");
}

/// A website that takes the credentials `takes` and no others, and an issuer that answers as `issuer` does.
struct Particular<'a> {
    takes: &'a str,
    issuer: Issuer,
    shown: std::sync::Mutex<Vec<String>>,
}

impl crate::AccountGateway for Particular<'_> {
    fn open_authorize(&self, _: Edition, _: &str, _: &str) -> Result<(), crate::GatewayError> {
        Err(crate::GatewayError::Unavailable)
    }

    fn exchange(&self, _: &crate::PkceExchange) -> Result<crate::SignInGrant, crate::GatewayError> {
        Err(crate::GatewayError::Unavailable)
    }

    fn refresh(
        &self,
        refresh_token: &codepuppy_contracts::primitives::Redacted<String>,
    ) -> Result<RenewalOutcome, crate::GatewayError> {
        self.issuer.refresh(refresh_token)
    }

    fn wallet_session(
        &self,
        refresh_token: &codepuppy_contracts::primitives::Redacted<String>,
    ) -> Result<crate::WalletSession, crate::GatewayError> {
        self.shown.lock().unwrap().push(refresh_token.expose_secret().clone());
        if refresh_token.expose_secret() != self.takes {
            return Err(crate::GatewayError::Refused);
        }
        Website { meanwhile: &|| {} }.wallet_session(refresh_token)
    }
}

/// The released client exchanges its tokens once when the website refuses them, and asks once more.
#[test]
fn a_website_that_refuses_the_credentials_is_asked_once_more_with_renewed_ones() {
    let invalid = || RenewalOutcome::Failed(MutationFailure::definite(RefreshFailure::InvalidGrant));
    let refused = DomainError::Gateway(crate::GatewayError::Refused);
    /// What the website takes, what the issuer answers, what comes of it and what the website was shown.
    type Case = (&'static str, RenewalOutcome, Result<&'static str, DomainError>, &'static [&'static str]);
    let cases: [Case; 3] = [
        ("b-refresh", renewed("b"), Ok("b-refresh-session"), &["a-refresh", "b-refresh"]),
        ("nobody", renewed("b"), Err(refused), &["a-refresh", "b-refresh"]),
        ("b-refresh", invalid(), Err(DomainError::ReauthRequired), &["a-refresh"]),
    ];
    for (takes, outcome, expected, shown) in cases {
        let h = harness();
        let epoch = h.sign_in("a", None);
        let (issuer, _entered, answer) = issuer();
        answer.send(Ok(outcome)).unwrap();
        let website = Particular { takes, issuer, shown: std::sync::Mutex::default() };
        let session = h.service.wallet_session(&website, epoch);
        assert_eq!(session.map(|session| session.ticket.expose_secret().clone()), expected.map(str::to_owned));
        assert_eq!(*website.shown.lock().unwrap(), shown);
        assert_eq!(website.issuer.asked(), 1);
    }
}

// ── a stored sign-in that cannot be removed ─────────────────────────────────────────────────

/// What a run that ended under `epoch` left of the sign-in of `tag`.
fn left_of(tag: &str, epoch: AccountEpoch, over_before: Option<AccountEpoch>) -> RestoredAccount {
    let table = CredentialTable::from_issued(issued(tag, at(900_000), true), at(0)).unwrap();
    let auth = StoredAuth { epoch, identity: identity(tag), edition: None, table };
    // Unless the sign-in was stored later, a note that counts more is about it.
    let auth_is_over = over_before.is_some_and(|over| epoch < over);
    RestoredAccount { auth: Some(auth), over_before, auth_is_over, ..RestoredAccount::default() }
}

#[test]
fn a_sign_in_that_is_over_and_cannot_be_removed_is_noted_and_stays_due() {
    let denied = MutationFailure::definite(StorageFailure::PermissionDenied);
    let h = harness();
    let epoch = h.sign_in("a", None);
    assert_eq!(h.service.sign_in_left(), None);
    h.store.keep(true);
    let ended = h.service.sign_out();
    assert_eq!((ended.persisted, ended.snapshot.auth_state), (Err(denied.clone()), AuthState::SignedOut));
    assert_eq!(h.service.sign_in_left(), Some(SignInLeft::Noted));
    assert_eq!(h.store.events().last(), Some(&StoreEvent::NotedOver(epoch.next())));
    assert_eq!(h.service.remove_what_is_left(), Some(SignInLeft::Noted), "it is held still");
    h.store.fail_with(Some(denied));
    assert_eq!(h.service.remove_what_is_left(), Some(SignInLeft::Unnoted), "nor can anything be written");
    h.store.fail_with(None);
    h.store.keep(false);
    assert_eq!(h.service.remove_what_is_left(), None);
    assert_eq!(h.store.events().last(), Some(&StoreEvent::Cleared(CredentialSlot::Auth)));
    let events = h.store.events();
    assert_eq!((h.service.remove_what_is_left(), h.store.events()), (None, events), "and nothing is left to do");

    // The issuer ends one, and another one is stored in its place.
    let epoch = h.sign_in("b", None);
    h.store.keep(true);
    let ticket = initiated(h.service.begin_or_join_renewal(epoch, h.service.snapshot().credential_generation).unwrap());
    let refused = RenewalOutcome::Failed(MutationFailure::definite(RefreshFailure::InvalidGrant));
    h.service.settle_renewal(ticket, epoch, refused).unwrap();
    assert_eq!(h.service.sign_in_left(), Some(SignInLeft::Noted));
    h.sign_in("c", None);
    assert_eq!(h.service.sign_in_left(), None);
}

#[test]
fn a_noted_sign_in_is_not_taken_up_again_and_every_later_one_is() {
    let (stored, over) = (AccountEpoch::new(4), AccountEpoch::new(5));
    let h = harness();
    let restored = h.service.restore_signed_in(left_of("a", stored, Some(over)));
    assert_eq!((restored.auth_state, restored.account, restored.epoch), (AuthState::SignedOut, None, over));
    assert_eq!(h.service.sign_in_left(), Some(SignInLeft::Noted));
    assert!(h.service.credential_for(CLOUD).is_err());
    let epoch = h.sign_in("b", None);
    assert!(epoch > over, "or the note would be about this one too");
    // It went at last and the note did not: the next one is still none it is about.
    let h = harness();
    h.service.restore_signed_in(RestoredAccount { over_before: Some(over), ..RestoredAccount::default() });
    assert_eq!((h.service.sign_in_left(), h.sign_in("b", None) > over), (None, true));
    // The last one was stored after the note by somebody who could not read that, so it counts less.
    let later = RestoredAccount { auth_is_over: false, ..left_of("a", stored, Some(over)) };
    for (left, epoch) in [(left_of("a", over, Some(over)), over), (left_of("a", stored, None), stored), (later, over)] {
        let h = harness();
        let restored = h.service.restore_signed_in(left);
        assert_eq!((restored.auth_state, restored.epoch), (AuthState::SignedIn, epoch));
        assert_eq!(h.service.sign_in_left(), None);
    }
}

/// The first look could not read the stored sign-in, and at most what says that one is over. Who is found by a later one
/// is signed in under an epoch nobody heard of before, as what was begun meanwhile is still theirs. Unless it is over.
#[test]
fn a_sign_in_that_only_a_later_look_can_read_is_taken_up_and_everybody_hears_of_it() {
    let (begun, stored) = (AccountEpoch::new(0), AccountEpoch::new(4));
    for told in [None, Some(stored), Some(stored.next())] {
        let h = harness();
        let unread = RestoredAccount { over_before: told, ..RestoredAccount::default() };
        let before = h.service.restore_signed_in(unread.clone());
        assert_eq!((before.auth_state, before.epoch), (AuthState::SignedOut, told.unwrap_or(begun)));
        assert_eq!(h.service.restore_signed_in(unread.clone()), before, "a look that finds no more changes nothing");

        let signed_in = h.service.restore_signed_in(left_of("a", stored, None));
        assert_eq!((signed_in.auth_state, &signed_in.account), (AuthState::SignedIn, &Some(identity("a").account_id)));
        assert!(signed_in.epoch > before.epoch && signed_in.epoch >= stored, "{told:?}: {:?}", signed_in.epoch);
        for asked in [begun, before.epoch] {
            assert!(h.service.continues_epoch(asked, signed_in.epoch), "{told:?}");
        }
        assert_eq!(h.service.account_origin(&signed_in), AccountOrigin::Restored(identity("a").account_id));
        assert_eq!(h.service.restore_signed_in(left_of("b", stored, None)), signed_in, "and it stays that one");

        // The later look finds that it is over, or the user signed in as somebody else before it.
        let h = harness();
        h.service.restore_signed_in(unread.clone());
        let over = h.service.restore_signed_in(left_of("a", stored, Some(stored.next())));
        assert_eq!((over.auth_state, h.service.sign_in_left()), (AuthState::SignedOut, Some(SignInLeft::Noted)));
        let h = harness();
        h.service.restore_signed_in(unread);
        h.sign_in("b", None);
        let kept = h.service.restore_signed_in(left_of("a", stored, None));
        assert_eq!(kept.account, Some(identity("b").account_id));
    }
}

#[test]
fn a_cleared_or_signed_out_account_never_comes_back_from_a_late_restore_and_tracks_origin() {
    let pre_read = || {
        let table = CredentialTable::from_issued(issued("a", at(900_000), true), at(0)).unwrap();
        let auth =
            StoredAuth { epoch: AccountEpoch::new(4), identity: identity("a"), edition: Some(Edition::Intl), table };
        let pending = crate::PkceChallengeState::new(String::from("nonce-old"), secret(VERIFIER), at(0), None).unwrap();
        let mut byok = ByokKeyTable::default();
        byok.set(ProviderId::new("deepseek").unwrap(), secret("sk-old")).unwrap();
        let mut env_secrets = AllowedEnvSecrets::default();
        env_secrets.set(EnvSecretName::parse("EXA_API_KEY").unwrap(), secret("exa-old"));
        RestoredAccount {
            auth: Some(auth),
            over_before: None,
            auth_is_over: false,
            pending_sign_in: Some(pending),
            byok,
            env_secrets,
            discovery: Some(found("https://cleared-discovery.test")),
            unreadable: Vec::new(),
        }
    };

    // 1. Data clear before late disk read arrives: nothing (auth, pkce, keys, env, discovery) may come back.
    let cleared = harness();
    cleared.service.forget_all_credentials();
    cleared.service.forget_discovery();
    let after_clear = cleared.service.restore_signed_in(pre_read());
    let late_pending =
        crate::PkceChallengeState::new(String::from("nonce-late"), secret(VERIFIER), at(0), None).unwrap();
    let after_pending = cleared.service.restore_pending_sign_in(late_pending);
    assert_eq!((after_clear.auth_state, after_clear.account), (AuthState::SignedOut, None));
    assert!(!after_pending.sign_in_pending && cleared.service.pending_state_nonce().is_none());
    assert!(after_clear.byok_providers.is_empty() && after_clear.env_variable_names.is_empty());
    assert_eq!(cleared.service.restored_epoch(), None);
    let route = cleared
        .service
        .resolve_endpoints(&ProcessEndpointOverrides::default(), &EndpointOverridesV1::default())
        .unwrap();
    assert_ne!(route.preferred.platform.as_str(), "https://cleared-discovery.test");

    // 2. Staged start empty restore decides nothing, then actual restore records Restored origin & continues startup epoch.
    let h = harness();
    let initial = h.service.restore_signed_in(RestoredAccount::default());
    assert_eq!((h.service.restored_epoch(), h.service.account_origin(&initial)), (None, AccountOrigin::Nobody));
    let restored = h.service.restore_signed_in(pre_read());
    assert_eq!(restored.epoch, AccountEpoch::new(4));
    assert_eq!(h.service.restored_epoch(), Some(AccountEpoch::new(4)));
    assert_eq!(h.service.account_origin(&restored), AccountOrigin::Restored(identity("a").account_id));
    assert!(h.service.continues_epoch(AccountEpoch::new(0), restored.epoch));
    assert_eq!(h.service.chosen_edition(), Edition::Intl);

    // 3. Explicit sign-out revokes any in-flight browser sign-in in memory and on disk (without manual cancel),
    // and neither signed-out auth nor revoked PKCE resurrects from a late disk read.
    let signed_out = harness();
    let first = signed_out.sign_in("b", Some(Edition::Intl));
    assert_eq!(
        signed_out.service.account_origin(&signed_out.service.snapshot()),
        AccountOrigin::SignedIn(identity("b").account_id)
    );
    assert!(!signed_out.service.continues_epoch(AccountEpoch::new(0), first));
    signed_out.service.begin_pkce_sign_in(String::from("nonce-reauth"), secret(VERIFIER), None).unwrap();
    assert!(signed_out.service.snapshot().sign_in_pending);
    signed_out.service.sign_out();
    assert_eq!(
        (signed_out.service.snapshot().sign_in_pending, signed_out.service.pending_state_nonce()),
        (false, None),
        "sign_out alone must revoke pending PKCE without manual cancel"
    );
    assert_eq!(signed_out.service.accept_pkce_callback(callback("nonce-reauth")), Err(DomainError::PkceMissing));
    assert!(signed_out.store.events().contains(&StoreEvent::Cleared(CredentialSlot::Pkce)));
    let after_sign_out = signed_out.service.restore_signed_in(pre_read());
    assert_eq!((after_sign_out.auth_state, after_sign_out.account), (AuthState::SignedOut, None));
    assert!(!after_sign_out.sign_in_pending);
    assert_eq!(signed_out.service.chosen_edition(), Edition::Intl, "last chosen region stays for next sign-in");

    // 4. Switching accounts ends the old stored identity on disk FIRST even when the new account cannot be sealed,
    // and an unreadable credential covered by auth_is_over stays ended on restart.
    let sw = harness();
    sw.sign_in("a", None);
    sw.service.begin_pkce_sign_in(String::from("switch-b"), secret(VERIFIER), None).unwrap();
    let exchange = sw.service.accept_pkce_callback(callback("switch-b")).unwrap();
    sw.store.fail_with(Some(MutationFailure::definite(StorageFailure::KeyStoreUnavailable)));
    let switched = sw.service.complete_pkce_exchange(&exchange, grant("b", None)).unwrap();
    assert_eq!(switched.persisted, Err(MutationFailure::definite(StorageFailure::KeyStoreUnavailable)));
    assert_eq!(
        (switched.snapshot.auth_state, switched.snapshot.account),
        (AuthState::SignedIn, Some(identity("b").account_id))
    );
    assert_eq!(sw.store.events().last(), Some(&StoreEvent::Cleared(CredentialSlot::Auth)));

    let locked_cleared = harness();
    let mut covered = left_of("a", AccountEpoch::new(2), Some(AccountEpoch::new(2)));
    covered.auth_is_over = true;
    let restarted = locked_cleared.service.restore_signed_in(covered);
    assert_eq!((restarted.auth_state, restarted.account), (AuthState::SignedOut, None));
    assert_eq!(locked_cleared.service.sign_in_left(), Some(SignInLeft::Noted));
}

#[test]
fn two_windows_signing_in_at_once_or_cancelling_refuses_the_superseded_exchange() {
    struct RacingGateway<F: Fn(&str, &crate::PkceExchange) -> Result<SignInGrant, crate::GatewayError> + Send + Sync> {
        open_fails_for: Option<Edition>,
        on_exchange: F,
    }
    impl<F: Fn(&str, &crate::PkceExchange) -> Result<SignInGrant, crate::GatewayError> + Send + Sync>
        crate::AccountGateway for RacingGateway<F>
    {
        fn open_authorize(&self, edition: Edition, _nonce: &str, _challenge: &str) -> Result<(), crate::GatewayError> {
            if self.open_fails_for == Some(edition) {
                return Err(crate::GatewayError::BrowserFailed);
            }
            Ok(())
        }
        fn exchange(&self, exchange: &crate::PkceExchange) -> Result<SignInGrant, crate::GatewayError> {
            (self.on_exchange)(exchange.code.expose_secret(), exchange)
        }
    }

    // 1. Window 1 starts sign-in, its browser open fails AFTER Window 2 already started sign-in #2: Window 2's pending nonce survives.
    let h = harness();
    struct InterleavedOpen<'a>(&'a crate::AccountService);
    impl crate::AccountGateway for InterleavedOpen<'_> {
        fn open_authorize(&self, edition: Edition, _: &str, _: &str) -> Result<(), crate::GatewayError> {
            if edition == Edition::Cn {
                // Window 2 starts Intl sign-in before Window 1's failed browser launch returns.
                let ok_gateway =
                    RacingGateway { open_fails_for: None, on_exchange: |_, _| Err(crate::GatewayError::Refused) };
                let attempt = self.0.reserve_sign_in_attempt();
                self.0
                    .change_sign_in(
                        &ok_gateway,
                        SignInChange::Start {
                            attempt,
                            edition: Edition::Intl,
                            verifier_bytes: [2u8; crate::VERIFIER_BYTES],
                            nonce_bytes: [2u8; crate::NONCE_BYTES],
                            lifetime_ms: None,
                        },
                    )
                    .unwrap();
                return Err(crate::GatewayError::BrowserFailed);
            }
            Ok(())
        }
        fn exchange(&self, _: &crate::PkceExchange) -> Result<SignInGrant, crate::GatewayError> {
            Ok(grant("win2", None))
        }
    }
    let attempt_1 = h.service.reserve_sign_in_attempt();
    let res = h.service.change_sign_in(
        &InterleavedOpen(&h.service),
        SignInChange::Start {
            attempt: attempt_1,
            edition: Edition::Cn,
            verifier_bytes: [1u8; crate::VERIFIER_BYTES],
            nonce_bytes: [1u8; crate::NONCE_BYTES],
            lifetime_ms: None,
        },
    );
    assert_eq!(res, Err(DomainError::Gateway(crate::GatewayError::BrowserFailed)));
    let expected_nonce_2 = crate::base64url(&[2u8; crate::NONCE_BYTES]);
    assert_eq!(h.service.pending_state_nonce().as_deref(), Some(expected_nonce_2.as_str()));
    assert_eq!(h.service.chosen_edition(), Edition::Intl);

    // 2. Callback #1 is exchanging at the token endpoint while Window 2 starts a new sign-in: callback #1 must NOT commit!
    let h2 = harness();
    let ok_open = RacingGateway { open_fails_for: None, on_exchange: |_, _| Ok(grant("unused", None)) };
    let attempt_3 = h2.service.reserve_sign_in_attempt();
    let SignInOutcome::Started { nonce: nonce_1 } = h2
        .service
        .change_sign_in(
            &ok_open,
            SignInChange::Start {
                attempt: attempt_3,
                edition: Edition::Cn,
                verifier_bytes: [3u8; crate::VERIFIER_BYTES],
                nonce_bytes: [3u8; crate::NONCE_BYTES],
                lifetime_ms: None,
            },
        )
        .unwrap()
    else {
        panic!()
    };
    let superseded = RacingGateway {
        open_fails_for: None,
        on_exchange: |_, _| {
            // While exchange #1 is in flight, Window 2 presses Sign In.
            let attempt_4 = h2.service.reserve_sign_in_attempt();
            h2.service
                .change_sign_in(
                    &ok_open,
                    SignInChange::Start {
                        attempt: attempt_4,
                        edition: Edition::Intl,
                        verifier_bytes: [4u8; crate::VERIFIER_BYTES],
                        nonce_bytes: [4u8; crate::NONCE_BYTES],
                        lifetime_ms: None,
                    },
                )
                .unwrap();
            Ok(grant("win1", None))
        },
    };
    let out = h2.service.change_sign_in(&superseded, SignInChange::Callback(callback(&nonce_1)));
    assert_eq!(out, Err(DomainError::PkceMissing), "superseded callback exchange must not sign in win1");
    assert_eq!(h2.service.snapshot().account, None);
    let nonce_2 = h2.service.pending_state_nonce().unwrap();
    let win2_ok = RacingGateway { open_fails_for: None, on_exchange: |_, _| Ok(grant("win2", None)) };
    let committed = h2.service.change_sign_in(&win2_ok, SignInChange::Callback(callback(&nonce_2))).unwrap();
    assert!(matches!(committed, SignInOutcome::SignedIn { .. }));
    assert_eq!(h2.service.snapshot().account, Some(identity("win2").account_id));

    // 3. User cancels sign-in on another thread while callback token exchange is blocked in flight,
    // and deferred ClearCancelled(revoked) never deletes a newer challenge started after the cancel.
    let h3 = harness();
    let attempt_5 = h3.service.reserve_sign_in_attempt();
    let SignInOutcome::Started { nonce: nonce_3 } = h3
        .service
        .change_sign_in(
            &ok_open,
            SignInChange::Start {
                attempt: attempt_5,
                edition: Edition::Cn,
                verifier_bytes: [5u8; crate::VERIFIER_BYTES],
                nonce_bytes: [5u8; crate::NONCE_BYTES],
                lifetime_ms: None,
            },
        )
        .unwrap()
    else {
        panic!()
    };
    let entered = Barrier::new(2);
    let release = Barrier::new(2);
    struct BlockingExchange<'a>(&'a Barrier, &'a Barrier);
    impl crate::AccountGateway for BlockingExchange<'_> {
        fn open_authorize(&self, _: Edition, _: &str, _: &str) -> Result<(), crate::GatewayError> {
            Ok(())
        }
        fn exchange(&self, _: &crate::PkceExchange) -> Result<SignInGrant, crate::GatewayError> {
            self.0.wait();
            self.1.wait();
            Ok(grant("ghost", None))
        }
    }
    let blocking = BlockingExchange(&entered, &release);
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| h3.service.change_sign_in(&blocking, SignInChange::Callback(callback(&nonce_3))));
        entered.wait();
        let revoked = h3.service.revoke_pending_sign_in();
        assert_eq!(h3.service.pending_state_nonce(), None);
        // A newer attempt starts before the deferred disk clear for `revoked` runs: its stored PKCE slot stays intact.
        let attempt_6 = h3.service.reserve_sign_in_attempt();
        let SignInOutcome::Started { nonce: nonce_4 } = h3
            .service
            .change_sign_in(
                &ok_open,
                SignInChange::Start {
                    attempt: attempt_6,
                    edition: Edition::Intl,
                    verifier_bytes: [6u8; crate::VERIFIER_BYTES],
                    nonce_bytes: [6u8; crate::NONCE_BYTES],
                    lifetime_ms: None,
                },
            )
            .unwrap()
        else {
            panic!()
        };
        release.wait();
        assert_eq!(worker.join().unwrap(), Err(DomainError::PkceMissing));
        let events_before = h3.store.events();
        h3.service.change_sign_in(&ok_open, SignInChange::ClearCancelled(revoked)).unwrap();
        assert_eq!(h3.store.events(), events_before, "deferred cancel disk cleanup must not clear newer PKCE");
        assert_eq!(h3.service.pending_state_nonce().as_deref(), Some(nonce_4.as_str()));
    });
    assert_eq!(h3.service.snapshot().account, None);
}

#[test]
fn every_order_up_to_five_acts_never_revives_an_ended_identity_or_throws_away_a_finished_sign_in() {
    use codepuppy_contracts::entities::AccountId;
    use codepuppy_contracts::ports::ManualClock;
    use std::sync::Mutex;

    #[derive(Clone, Default)]
    struct DiskState {
        next_blob_id: u64,
        auth_file: Option<(u64, StoredAuth)>,
        over_note: Option<(AccountEpoch, Option<u64>)>,
        pkce_file: Option<crate::PkceChallengeState>,
        keystore_unlocked: bool,
        unlink_blocked: bool,
        note_remove_blocked: bool,
    }

    struct SimDisk(Arc<Mutex<DiskState>>);

    impl crate::Ports for SimDisk {
        fn store(&self, record: crate::CredentialRecord<'_>) -> crate::Persisted {
            let mut d = self.0.lock().unwrap();
            match record {
                crate::CredentialRecord::Auth { epoch, identity, edition, table } => {
                    if !d.keystore_unlocked {
                        return Err(MutationFailure::definite(StorageFailure::KeyStoreUnavailable));
                    }
                    d.next_blob_id += 1;
                    let id = d.next_blob_id;
                    d.auth_file = Some((
                        id,
                        StoredAuth { epoch, identity: identity.cloned().unwrap(), edition, table: table.clone() },
                    ));
                    if !d.note_remove_blocked {
                        d.over_note = None;
                    }
                    Ok(())
                }
                crate::CredentialRecord::Pkce(pending) => {
                    d.pkce_file = Some(pending.clone());
                    Ok(())
                }
                crate::CredentialRecord::ByokKeys(_) => Ok(()),
            }
        }

        fn clear(&self, slot: CredentialSlot) -> crate::Persisted {
            let mut d = self.0.lock().unwrap();
            match slot {
                CredentialSlot::Auth => {
                    if d.unlink_blocked {
                        return Err(MutationFailure::definite(StorageFailure::PermissionDenied));
                    }
                    d.auth_file = None;
                    if !d.note_remove_blocked {
                        d.over_note = None;
                    }
                    Ok(())
                }
                CredentialSlot::Pkce => {
                    d.pkce_file = None;
                    Ok(())
                }
                _ => Ok(()),
            }
        }

        fn note_sign_in_over(&self, epoch: AccountEpoch) -> crate::Persisted {
            let mut d = self.0.lock().unwrap();
            d.over_note = Some((epoch, d.auth_file.as_ref().map(|(blob_id, _)| *blob_id)));
            Ok(())
        }

        fn store_discovery(&self, _: &DiscoveredEndpoints) -> crate::Persisted {
            Ok(())
        }
    }

    impl DiskState {
        fn read_restored(&self) -> (RestoredAccount, bool) {
            let over_before = self.over_note.map(|(e, _)| e);
            let auth_is_over = match (&self.auth_file, &self.over_note) {
                (Some((blob_id, _)), Some((_, noted_blob))) => Some(*blob_id) == *noted_blob,
                _ => false,
            };
            let auth = self.keystore_unlocked.then(|| self.auth_file.as_ref().map(|(_, s)| s.clone())).flatten();
            let unreadable_auth = self.auth_file.is_some() && auth.is_none() && !auth_is_over;
            (
                RestoredAccount {
                    auth,
                    over_before,
                    auth_is_over,
                    pending_sign_in: self.pkce_file.clone(),
                    ..RestoredAccount::default()
                },
                unreadable_auth,
            )
        }
    }

    struct TagGateway(&'static str);
    impl crate::AccountGateway for TagGateway {
        fn open_authorize(&self, _: Edition, _: &str, _: &str) -> Result<(), crate::GatewayError> {
            Ok(())
        }
        fn exchange(&self, _: &crate::PkceExchange) -> Result<SignInGrant, crate::GatewayError> {
            Ok(grant(self.0, None))
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Act {
        BeginWin1A,
        BeginWin2B,
        FinishCurrent,
        LateCallback,
        Cancel,
        SignOut,
        Clear,
        FlipKeystoreOrHold,
        Restart,
    }

    const ACTS: [Act; 9] = [
        Act::BeginWin1A,
        Act::BeginWin2B,
        Act::FinishCurrent,
        Act::LateCallback,
        Act::Cancel,
        Act::SignOut,
        Act::Clear,
        Act::FlipKeystoreOrHold,
        Act::Restart,
    ];

    fn make_service(disk: &Arc<Mutex<DiskState>>) -> crate::AccountService {
        let clock = Arc::new(ManualClock::starting_at(at(0)));
        crate::AccountService::new(
            Box::new(SimDisk(Arc::clone(disk))),
            Box::new(super::SharedClock(clock)),
            super::test_registry(),
            crate::EnvironmentTier::Staging,
            AccountEpoch::new(1),
        )
    }

    let invoke = TokenPurpose::platform(PlatformPurposeScope::ModelInvoke);

    fn run_sequence(seq: &[Act], invoke: TokenPurpose) {
        let disk = Arc::new(Mutex::new(DiskState { keystore_unlocked: true, ..DiskState::default() }));
        let mut service = make_service(&disk);
        let (init_restored, _) = disk.lock().unwrap().read_restored();
        service.restore_signed_in(init_restored);

        let mut expected_active: Option<AccountId> = None;
        let mut expected_persisted: Option<AccountId> = None;
        let mut active_pending: Option<(String, &'static str)> = None;
        let mut stale_callbacks: Vec<(String, &'static str)> = Vec::new();

        for (idx, act) in seq.iter().copied().enumerate() {
            let byte = u8::try_from(idx + 1).unwrap();
            let before_epoch = service.current_epoch();
            match act {
                Act::BeginWin1A | Act::BeginWin2B => {
                    let who = if act == Act::BeginWin1A { "a" } else { "b" };
                    let seed = if act == Act::BeginWin1A { byte } else { byte + 64 };
                    if let Some(prev) = active_pending.take() {
                        stale_callbacks.push(prev);
                    }
                    let attempt = service.reserve_sign_in_attempt();
                    let out = service
                        .change_sign_in(
                            &TagGateway(who),
                            SignInChange::Start {
                                attempt,
                                edition: Edition::Cn,
                                verifier_bytes: [seed; crate::VERIFIER_BYTES],
                                nonce_bytes: [seed; crate::NONCE_BYTES],
                                lifetime_ms: None,
                            },
                        )
                        .unwrap();
                    let SignInOutcome::Started { nonce } = out else { panic!() };
                    active_pending = Some((nonce, who));
                }
                Act::FinishCurrent => {
                    if let Some((nonce, who)) = active_pending.take() {
                        let out = service
                            .change_sign_in(&TagGateway(who), SignInChange::Callback(callback(&nonce)))
                            .expect("valid active sign-in must never be thrown away");
                        let SignInOutcome::SignedIn { epoch: new_epoch, persisted } = out else { panic!() };
                        assert!(new_epoch > before_epoch, "sign-in/switch must advance epoch in {seq:?}");
                        let id = identity(who).account_id;
                        expected_active = Some(id.clone());
                        let d = disk.lock().unwrap();
                        if d.keystore_unlocked {
                            assert!(persisted.is_ok(), "{seq:?}");
                            expected_persisted = Some(id);
                        } else {
                            assert!(persisted.is_err(), "{seq:?}");
                            expected_persisted = None;
                        }
                        stale_callbacks.push((nonce, who));
                    }
                }
                Act::LateCallback => {
                    if let Some((nonce, who)) = stale_callbacks.last().cloned() {
                        assert!(
                            service.change_sign_in(&TagGateway(who), SignInChange::Callback(callback(&nonce))).is_err(),
                            "stale/ended callback must be rejected in {seq:?}"
                        );
                    }
                }
                Act::Cancel => {
                    if let Some(prev) = active_pending.take() {
                        stale_callbacks.push(prev);
                    }
                    let revoked = service.revoke_pending_sign_in();
                    service.change_sign_in(&TagGateway("a"), SignInChange::ClearCancelled(revoked)).unwrap();
                }
                Act::SignOut => {
                    if let Some(prev) = active_pending.take() {
                        stale_callbacks.push(prev);
                    }
                    let out = service.sign_out();
                    assert!(out.snapshot.epoch > before_epoch, "sign-out must advance epoch in {seq:?}");
                    expected_active = None;
                    expected_persisted = None;
                }
                Act::Clear => {
                    if let Some(prev) = active_pending.take() {
                        stale_callbacks.push(prev);
                    }
                    let out = service.forget_all_credentials();
                    assert!(out.snapshot.epoch > before_epoch, "clear must advance epoch in {seq:?}");
                    expected_active = None;
                    expected_persisted = None;
                }
                Act::FlipKeystoreOrHold => {
                    let mut d = disk.lock().unwrap();
                    d.keystore_unlocked = !d.keystore_unlocked;
                    if !d.keystore_unlocked {
                        d.unlink_blocked = !d.unlink_blocked;
                    } else {
                        d.note_remove_blocked = !d.note_remove_blocked;
                    }
                }
                Act::Restart => {
                    let (restored, unreadable_auth, unlocked, has_file, can_unlink) = {
                        let d = disk.lock().unwrap();
                        let (r, u) = d.read_restored();
                        (r, u, d.keystore_unlocked, d.auth_file.is_some(), !d.unlink_blocked)
                    };
                    service = make_service(&disk);
                    service.restore_signed_in(restored);
                    if unlocked {
                        expected_active = expected_persisted.clone();
                    } else {
                        expected_active = None;
                        if expected_persisted.is_none() && has_file {
                            assert!(!unreadable_auth, "ended sign-in with locked keystore is signed out in {seq:?}");
                            assert_eq!(service.sign_in_left(), Some(crate::SignInLeft::Noted), "{seq:?}");
                        }
                    }
                    if service.sign_in_left().is_some() {
                        let left = service.remove_what_is_left();
                        if can_unlink {
                            assert_eq!(left, None, "ended sign-in cleaned up on restart in {seq:?}");
                        }
                    }
                    active_pending = service.pending_state_nonce().and_then(|nonce| {
                        let who = if active_pending.as_ref().is_some_and(|(n, _)| *n == nonce) {
                            active_pending.unwrap().1
                        } else {
                            return None;
                        };
                        Some((nonce, who))
                    });
                }
            }
            let snap = service.snapshot();
            assert_eq!(snap.account, expected_active, "after step {idx} ({act:?}) in {seq:?}");
            assert_eq!(
                service.credential_for(invoke).is_ok(),
                expected_active.is_some(),
                "live token state after step {idx} ({act:?}) in {seq:?}"
            );
        }

        // Final unlock + restart check: never signed in as an ended identity, never lost a persisted sign-in.
        let (final_restored, final_unreadable) = {
            let mut d = disk.lock().unwrap();
            d.keystore_unlocked = true;
            d.unlink_blocked = false;
            d.note_remove_blocked = false;
            d.read_restored()
        };
        assert!(!final_unreadable, "final unlocked read has no unreadable auth in {seq:?}");
        let restarted = make_service(&disk);
        let snap = restarted.restore_signed_in(final_restored);
        assert_eq!(snap.account, expected_persisted, "after final restart of {seq:?}");
    }

    fn walk(prefix: &mut Vec<Act>, max_len: usize, invoke: TokenPurpose) {
        if !prefix.is_empty() {
            run_sequence(prefix, invoke);
        }
        if prefix.len() == max_len {
            return;
        }
        let last = prefix.last().copied();
        for next in ACTS {
            // Skip consecutive identical idempotent state resets to keep all 5-act transitions fast and dense.
            if matches!(
                (last, next),
                (Some(Act::Cancel), Act::Cancel)
                    | (Some(Act::SignOut), Act::SignOut)
                    | (Some(Act::Clear), Act::Clear)
                    | (Some(Act::Restart), Act::Restart)
                    | (Some(Act::LateCallback), Act::LateCallback)
            ) {
                continue;
            }
            prefix.push(next);
            walk(prefix, max_len, invoke);
            prefix.pop();
        }
    }

    let mut seq = Vec::with_capacity(5);
    walk(&mut seq, 5, invoke);
}

#[test]
fn signing_out_or_switching_after_cold_start_always_advances_epoch_and_revokes_tokens() {
    let epoch_a = AccountEpoch::new(2);

    // Cold-start Run 2: restore Account A at epoch 2 with no pending PKCE (`pkce_known` starts false), then sign out.
    let second = harness();
    let stored_table = CredentialTable::from_issued(issued("a", at(600_000), true), at(0)).unwrap();
    let restored_a = RestoredAccount {
        auth: Some(crate::StoredAuth {
            epoch: epoch_a,
            identity: identity("a"),
            edition: Some(Edition::Cn),
            table: stored_table.clone(),
        }),
        ..RestoredAccount::default()
    };
    let snap = second.service.restore_signed_in(restored_a);
    assert_eq!((snap.auth_state, snap.epoch), (AuthState::SignedIn, epoch_a));

    let out = second.service.sign_out();
    let invoke = TokenPurpose::platform(PlatformPurposeScope::ModelInvoke);
    let access_after = second
        .service
        .model_access(
            out.snapshot.epoch,
            &crate::ProcessEndpointOverrides::default(),
            &codepuppy_contracts::settings::EndpointOverridesV1::default(),
        )
        .unwrap();
    assert_eq!(
        (
            out.snapshot.auth_state,
            out.snapshot.epoch,
            second.service.credential_for(invoke).err(),
            access_after.platform,
        ),
        (
            AuthState::SignedOut,
            AccountEpoch::new(3),
            Some(DomainError::Credential(CredentialError::NotHeld(invoke))),
            None,
        ),
    );

    // Cold-start Run 3: restore Account A at epoch 2 with no pending PKCE, then switch directly to Account B.
    let third = harness();
    third.service.restore_signed_in(RestoredAccount {
        auth: Some(crate::StoredAuth {
            epoch: epoch_a,
            identity: identity("a"),
            edition: Some(Edition::Cn),
            table: stored_table,
        }),
        ..RestoredAccount::default()
    });
    let switched = third.service.complete_sign_in(epoch_a, grant("b", None)).unwrap();
    assert_eq!(
        (switched.snapshot.account.map(|id| id.to_string()), switched.snapshot.epoch),
        (Some(String::from("acct_b")), AccountEpoch::new(3)),
    );
}
