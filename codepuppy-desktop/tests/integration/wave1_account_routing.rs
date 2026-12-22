//! Integration (wave 1, T10/T13): the account flow as the desktop host composes it over a real
//! data root. A browser sign-in started on the account page completes from the
//! `codepuppy://auth/callback` link, with the code verifier bound to the challenge the browser saw;
//! routed endpoints follow `process environment > manual settings > login discovery > locked
//! registry`, and the discovery outlives sign-out and restarts; five concurrent 401s renew once;
//! an account switch while a renewal is in flight discards that renewal, closes and wipes the
//! wallet session of the earlier account, revokes its egress tunnels and moves the models domain
//! to the new epoch.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

#[path = "../support/wave1.rs"]
mod fixtures;

use std::fs;
use std::sync::{Arc, Barrier};

use codepuppy_account::{
    AuthState, DomainError, Edition, EndpointInputs, EndpointSource, EnvironmentTier, EnvironmentsV1,
    ProcessEndpointOverrides, RenewalAction, RenewalOutcome, RenewalSettlement, RouteMode,
};
use codepuppy_contracts::entities::{AccountEpoch, AccountId};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::settings::EndpointOverridesV1;
use codepuppy_desktop::Surface;
use codepuppy_platform::proxy::parse_authority;
use codepuppy_platform::web_surface::PartitionSpec;
use codepuppy_platform::{
    EgressProxyHost, ManagedWebSurfaceCarrier, ProxyFence, SurfaceSpec, WebOrigin, WebSurfaceError,
};
use feature_settings::{EndpointKind, FeatureAction as SettingsAction};
use fixtures::*;
use support::*;

#[test]
fn a_browser_sign_in_completes_from_the_callback_link_and_routes_follow_the_four_tiers() {
    let root = TempRoot::new("w1-routing", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::none());
    let mut rt = runtime(host.open_window(Surface::Account), false);
    let window = rt.state.window();
    let host = host_of(&rt);

    // Signed out, nothing pinned: the locked registry decides.
    let registry = EnvironmentsV1::locked().unwrap();
    let locked = registry
        .resolve(&EndpointInputs {
            tier: EnvironmentTier::Prod,
            edition: None,
            process: &ProcessEndpointOverrides::default(),
            manual: &EndpointOverridesV1::default(),
            discovery: None,
        })
        .unwrap();
    let route = host.resolve_endpoints().unwrap();
    assert!(matches!(route.source, EndpointSource::Locked { .. }), "{route:?}");
    assert_eq!(route, locked);
    assert!(element(&rt, "account/sign-in").is_some());

    // A link that does not answer the pending sign-in changes nothing.
    gateway.will_grant(grant("a", Edition::Cn, Some(found())));
    press(&mut rt, "account/sign-in");
    let forged = host_of(&rt).ingest_deep_link("codepuppy://auth/callback?state=forged&code=stolen");
    assert!(forged.is_err(), "{forged:?}");
    assert!(gateway.exchanged.lock().unwrap().is_empty(), "a forged callback never reaches the token endpoint");
    assert_eq!(host_of(&rt).account_snapshot().unwrap().auth_state, AuthState::SignedOut);
    press(&mut rt, "account/pkce-cancel");

    // The real callback signs in; the token response announced endpoints.
    browser_sign_in(&mut rt, &gateway, "account/sign-in", "code-a");
    let host = host_of(&rt);
    let snapshot = host.account_snapshot().unwrap();
    assert_eq!(snapshot.auth_state, AuthState::SignedIn);
    assert_eq!(snapshot.account, Some(AccountId::new(String::from("acct_a")).unwrap()));
    assert_eq!(text_of(&rt, "account/display-name").as_deref(), Some("User a"));
    let signed_in_epoch = snapshot.epoch;
    assert_eq!(host.models_snapshot().account_epoch, signed_in_epoch);
    assert_eq!(host.epoch_log().last().map(|change| change.epoch), Some(signed_in_epoch));
    let route = host.resolve_endpoints().unwrap();
    assert_eq!(route.source, EndpointSource::Discovery);
    assert_eq!(route.route_mode, RouteMode::Direct);
    assert_eq!(
        (route.preferred.platform.as_str(), route.preferred.account.as_str(), route.preferred.mcp.as_str()),
        ("https://found-gw.test", "https://found-account.test", "https://found-cloud.test/mcp")
    );
    // The login is sealed on disk; the discovery is plain data.
    let auth = fs::read(composition.layout.path(LayoutKey::Auth)).unwrap();
    assert!(!String::from_utf8_lossy(&auth).contains("a-refresh"), "the refresh token is never written in clear");
    assert!(composition.layout.path(LayoutKey::DiscoveredEndpoints).exists());

    // A manual pin in the settings document beats the discovery, key by key.
    host.settings_action(
        window,
        SettingsAction::SetEndpoint(EndpointKind::Platform, Some("https://manual-gw.test".into())),
    )
    .unwrap();
    host.flush_settings();
    let route = host.resolve_endpoints().unwrap();
    assert_eq!(route.source, EndpointSource::Manual);
    assert_eq!(route.preferred.platform.as_str(), "https://manual-gw.test");
    assert_eq!(route.preferred.account.as_str(), "https://found-account.test", "unpinned keys keep the discovery");
    host.settings_action(window, SettingsAction::ResetEndpoints).unwrap();
    host.flush_settings();
    assert_eq!(host.resolve_endpoints().unwrap().source, EndpointSource::Discovery);

    // Sign-out ends the account but keeps the discovery, like the desktop baseline.
    press(&mut rt, "account/sign-out");
    let host = host_of(&rt);
    assert_eq!(host.account_snapshot().unwrap().auth_state, AuthState::SignedOut);
    assert!(host.account_snapshot().unwrap().epoch > signed_in_epoch);
    assert_eq!(host.resolve_endpoints().unwrap().source, EndpointSource::Discovery);
    assert!(!composition.layout.path(LayoutKey::Auth).exists(), "the login is removed");

    // A second account whose token response announces nothing keeps the last discovery.
    gateway.will_grant(grant("b", Edition::Cn, None));
    browser_sign_in(&mut rt, &gateway, "account/sign-in", "code-b");
    let host = host_of(&rt);
    let epochs: Vec<_> = host.epoch_log().iter().map(|change| (change.epoch, change.models_epoch)).collect();
    assert_eq!(epochs.len(), 3, "sign-in, sign-out, sign-in: {epochs:?}");
    assert!(epochs.iter().all(|(epoch, models)| epoch == models), "the models domain heard every epoch: {epochs:?}");
    assert_eq!(host.resolve_endpoints().unwrap().source, EndpointSource::Discovery);
    assert_eq!(token(host), "b-model.invoke");
    let account_b = host.account_snapshot().unwrap().account;
    drop(rt);

    // Restart with a process pin: the stored login and discovery come back, and the pin wins.
    let process =
        ProcessEndpointOverrides { platform: Some(String::from("https://env-gw.test")), ..Default::default() };
    let restarted = start(&composition, &gateway, Extras { process, ..Extras::none() });
    let snapshot = restarted.account_snapshot().unwrap();
    assert_eq!((snapshot.auth_state, snapshot.account), (AuthState::SignedIn, account_b));
    assert!(restarted.unreadable_credentials().is_empty());
    assert_eq!(token(&restarted), "b-model.invoke");
    let route = restarted.resolve_endpoints().unwrap();
    assert_eq!(route.source, EndpointSource::ProcessEnvironment);
    assert_eq!(route.preferred.platform.as_str(), "https://env-gw.test");
    assert_eq!(route.preferred.account.as_str(), "https://found-account.test", "the discovery survived the restart");
    assert_eq!(restarted.models_snapshot().account_epoch, snapshot.epoch);
}

#[test]
fn five_concurrent_401s_renew_once_and_an_account_switch_mid_renewal_discards_it_and_wipes_the_earlier_account() {
    let root = TempRoot::new("w1-renewal", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let gateway = Arc::new(ScriptedGateway::default());
    let wallet_origin = WebOrigin::parse("https://wallet.example.com").unwrap();
    let carrier = Arc::new(ManagedWebSurfaceCarrier::new(NullWebViews, Some(wallet_origin), AccountEpoch::new(1)));
    let fence = |epoch| ProxyFence { account_epoch: epoch, engine_generation: GENERATION };
    let egress = Arc::new(EgressProxyHost::new(Box::new(CountingSecrets::default()), fence(AccountEpoch::new(1))));
    let extras =
        Extras { web_surfaces: Some(Arc::clone(&carrier)), egress: Some(Arc::clone(&egress)), ..Extras::none() };
    let host = start(&composition, &gateway, extras);
    let mut rt = runtime(host.open_window(Surface::Account), false);
    gateway.will_grant(grant("a", Edition::Cn, Some(found())));
    browser_sign_in(&mut rt, &gateway, "account/sign-in", "code-a");
    let host = host_of(&rt);
    let service = host.account_service().unwrap();
    let epoch_a = service.snapshot().epoch;
    assert_eq!(egress.current_fence(), fence(epoch_a), "the egress fence follows the sign-in");

    // The account's wallet page is open and the engine tunnels out under this account.
    let wallet = carrier.open_surface(&SurfaceSpec::WalletSession, epoch_a).unwrap();
    let lease = egress.mint_engine_lease(fence(epoch_a)).unwrap();
    let tunnel = egress.open_tunnel(lease.lease, &parse_authority("found-gw.test:443").unwrap()).unwrap();

    let concurrent_401s = |generation| {
        let barrier = Barrier::new(5);
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..5)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        service.begin_or_join_renewal(epoch_a, MODEL_INVOKE, generation).unwrap()
                    })
                })
                .collect();
            handles.into_iter().map(|handle| handle.join().unwrap()).collect::<Vec<_>>()
        })
    };
    let single_flight = |actions: &[RenewalAction]| {
        let initiated: Vec<_> = actions
            .iter()
            .filter_map(|action| match action {
                RenewalAction::Initiate { ticket_id, refresh_token } => Some((*ticket_id, refresh_token.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(initiated.len(), 1, "exactly one caller renews: {actions:?}");
        let (ticket, refresh) = initiated.into_iter().next().unwrap();
        let joined =
            actions.iter().filter(|action| **action == RenewalAction::JoinExisting { ticket_id: ticket }).count();
        assert_eq!(joined, 4, "the other four wait for that renewal: {actions:?}");
        (ticket, refresh)
    };

    // Five 401s on the same credential: one renewal, which commits.
    let generation = service.credential_for(MODEL_INVOKE).unwrap().generation;
    let (ticket, refresh) = single_flight(&concurrent_401s(generation));
    assert_eq!(refresh.expose_secret(), "a-refresh");
    let renewed = service
        .settle_renewal(ticket, epoch_a, RenewalOutcome::Renewed { credentials: issued("a2"), discovery: None })
        .unwrap();
    let RenewalSettlement::Committed { generation: next, persisted } = renewed else { panic!("{renewed:?}") };
    assert!(persisted.is_ok());
    host.account_changed();
    assert_eq!(token(host), "a2-model.invoke");
    assert_eq!(
        service.begin_or_join_renewal(epoch_a, MODEL_INVOKE, generation).unwrap(),
        RenewalAction::AlreadyRenewed { generation: next },
        "a late 401 on the replaced token reads the new one"
    );
    assert_eq!(host.epoch_log().len(), 1, "a renewal is not an account change");

    // Five 401s again; while that renewal is in flight the user switches account.
    let (stale_ticket, _) = single_flight(&concurrent_401s(next));
    gateway.will_grant(grant("b", Edition::Intl, None));
    browser_sign_in(&mut rt, &gateway, "account/switch", "code-b");
    let host = host_of(&rt);
    let epoch_b = service.snapshot().epoch;
    assert!(epoch_b > epoch_a);
    let late = service.settle_renewal(
        stale_ticket,
        epoch_a,
        RenewalOutcome::Renewed { credentials: issued("a3"), discovery: None },
    );
    assert_eq!(late, Err(DomainError::StaleEpoch), "a renewal of the earlier account never lands");
    assert_eq!(token(host), "b-model.invoke");
    assert_eq!(service.begin_or_join_renewal(epoch_a, MODEL_INVOKE, next), Err(DomainError::StaleEpoch));

    // Every subscriber moved to the new account exactly once.
    let change = host.epoch_log().last().cloned().unwrap();
    assert_eq!((change.epoch, change.models_epoch), (epoch_b, epoch_b));
    assert_eq!(host.models_snapshot().account_epoch, epoch_b);
    assert_eq!(change.wiped.closed, vec![wallet]);
    assert_eq!(
        change.wiped.wiped,
        vec![PartitionSpec { name: format!("wallet-epoch-{}", epoch_a.get()), persistent: true }]
    );
    assert_eq!(carrier.navigate(wallet, "https://wallet.example.com/"), Err(WebSurfaceError::AlreadyClosed));
    assert_eq!(change.revoked_tunnels, 1);
    assert!(!egress.tunnel_live(tunnel));
    assert_eq!(egress.current_fence(), fence(epoch_b));
    assert!(egress.open_tunnel(lease.lease, &parse_authority("found-gw.test:443").unwrap()).is_err());

    // What outlives the run is the new account, never the discarded renewal.
    let stored = composition.credentials.read_restored().restored.auth.unwrap();
    assert_eq!(stored.identity.account_id, AccountId::new(String::from("acct_b")).unwrap());
    assert_eq!(stored.table.refresh_token().map(|token| token.expose_secret().as_str()), Some("b-refresh"));
}

/// A window still drawn for an earlier account cannot sign out or switch the account that
/// replaced it: its press carries the epoch it showed, and the account domain drops it.
#[test]
fn a_press_in_a_window_still_showing_an_earlier_account_changes_nothing() {
    let root = TempRoot::new("w1-stale-window", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let gateway = Arc::new(ScriptedGateway::default());
    let host = start(&composition, &gateway, Extras::none());
    let mut current = runtime(host.open_window(Surface::Account), false);
    let mut stale = runtime(host.open_window(Surface::Account), false);
    let stale_id = stale.state.window();

    gateway.will_grant(grant("a", Edition::Cn, None));
    browser_sign_in(&mut current, &gateway, "account/sign-in", "code-a");
    refresh(&mut stale);
    let shown = host_of(&stale).presented(stale_id).unwrap().account_epoch;
    assert_eq!(shown, host_of(&current).account_snapshot().unwrap().epoch, "both windows show account a");

    // The other window switches to account b; this one is not redrawn and still shows account a.
    gateway.will_grant(grant("b", Edition::Cn, None));
    browser_sign_in(&mut current, &gateway, "account/switch", "code-b");
    let host = host_of(&current);
    let switched = host.account_snapshot().unwrap();
    assert!(switched.epoch > shown);
    assert_eq!(host.presented(stale_id).unwrap().account_epoch, shown);

    // Its presses belong to account a: a sign-out from its page or its keybind, or a switch, all
    // carry the epoch it showed and change nothing.
    let opened = gateway.authorized.lock().unwrap().len();
    let sign_out = codepuppy_ui::UiIntent::Command(codepuppy_ui::Command::AccountSignOut.id_str());
    host.account_intent(stale_id, sign_out).unwrap();
    host.run_command(stale_id, codepuppy_ui::Command::AccountSignOut).unwrap();
    host.account_intent(stale_id, codepuppy_ui::UiIntent::Command(feature_account::SWITCH_ACCOUNT_COMMAND)).unwrap();
    // A click on its drawn sign-out button is drawn under account a's epoch: Rune re-runs the view
    // before delivering it, and the press no longer reaches any control.
    press_only(&mut stale, "account/sign-out");
    let host = host_of(&current);
    let after = host.account_snapshot().unwrap();
    assert_eq!(
        (after.auth_state, after.account.clone(), after.epoch),
        (AuthState::SignedIn, switched.account, switched.epoch)
    );
    assert_eq!(token(host), "b-model.invoke");
    assert!(composition.layout.path(LayoutKey::Auth).exists());
    assert_eq!(gateway.authorized.lock().unwrap().len(), opened, "no authorize page for a stale switch");

    // Once redrawn, the window shows account b and its sign-out works.
    refresh(&mut stale);
    press(&mut stale, "account/sign-out");
    assert_eq!(host_of(&stale).account_snapshot().unwrap().auth_state, AuthState::SignedOut);
}
