//! Integration (wave 1, T10/T13): the account flow as the desktop host composes it over a real
//! data root. A browser sign-in started on the account page completes from the
//! `codepuppy://auth/callback` link, with the code verifier bound to the challenge the browser saw;
//! routed endpoints follow `process environment > manual settings > login discovery > locked
//! registry`, and the discovery outlives sign-out and restarts; five concurrent 401s renew once;
//! an account switch while a renewal is in flight discards that renewal, closes and wipes the
//! wallet session of the earlier account, revokes its egress tunnels and moves the models domain
//! to the new epoch. With a cloud connection the page shows the account's own status and tasks: a
//! refused credential is renewed once for everyone, an ambiguous dispatch is looked up and never
//! sent again, a video job outlives the application, and nothing an earlier account asked for
//! reaches the next one.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

#[path = "../support/wave1.rs"]
mod fixtures;

#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::VecDeque;
use std::fs;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Barrier, Condvar, Mutex};

use codepuppy_account::{
    AuthState, DomainError, Edition, EndpointInputs, EndpointSource, EnvironmentTier, EnvironmentsV1, PkceExchange,
    ProcessEndpointOverrides, RenewalAction, RenewalOutcome, RenewalSettlement, RouteMode, SignInGrant, WalletSession,
};
use codepuppy_automation::{
    AutomationTask, CatchUpPolicy, CloudJobState, LinkedCloudJob, OverlapPolicy, RunPhase, ScheduleSpec, TurnOutcome,
};
use codepuppy_cloud::{
    CloudAnswer, CloudFailure, CloudRoute, CloudToolCall, CloudTransportPort, ContentBlockSource,
    DirectCloudHttpRequest, DispatchOutcome, FirstPartyCloudTool, ModerationVerdict, ReconcileFinding, SourceRange,
    UploadIntent, VideoAnswer, VideoSource,
};
use codepuppy_contracts::entities::{
    AccountEpoch, AccountId, AutomationId, CloudJobId, EngineGeneration, PreviewResourceRef, RequestId, WorkspaceId,
};
use codepuppy_contracts::layout::{BuildChannel, LayoutKey};
use codepuppy_contracts::primitives::{
    AmbiguousCause, CurrencyCode, MoneyMinor, MutationFailure, Redacted, Sha256Digest, UtcTimestamp,
};
use codepuppy_contracts::settings::EndpointOverridesV1;
use codepuppy_desktop::application::AskingEngine;
use codepuppy_desktop::{
    AccountGateway, CatalogFeedPort, Composition, DesktopHost, GatewayError, HostEnvironment, LinkOutcome, StartOrder,
    Surface, WalletPagePort, WindowShell,
};
use codepuppy_engine::multiplexer::InboundControl;
use codepuppy_engine::sidecar_wire::{
    CloudAccessState, CloudCallContext, CloudCallReply, CloudCallRequest, CloudCallTool, CloudFailureNext, JsonDocument,
};
use codepuppy_engine::{HostReply, SidecarInbound, decode_inbound};
use codepuppy_platform::proxy::parse_authority;
use codepuppy_platform::web_surface::PartitionSpec;
use codepuppy_platform::{
    CatalogFetchError, EgressProxyHost, ManagedWebSurfaceCarrier, ProxyFence, SurfaceSpec, WebOrigin, WebSurfaceError,
};
use codepuppy_ui::host::Runtime;
use codepuppy_ui::{ChoiceLabel, Message, Node, format_money};
use feature_automation::FeatureAction as AutomationAction;
use feature_settings::{EndpointKind, FeatureAction as SettingsAction};
use fixtures::*;
use serde_json::{Value, json};
use support::*;
use wave2::ModelInbox;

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

// ── what the account has in the cloud ───────────────────────────────────────────────────────

const ACCOUNT_STATUS: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/account-status.json"
);
const JOB_STATUS: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/cloud-job-status.json"
);
const VIDEO_RESULT: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/video-understanding/job-inline.json"
);
const KEYWORDS: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-web/contracts/web-chat-archive/fixtures/consumers/alpha-code/keywords-response.json"
);

const MODEL_CATALOG: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
);

type Sent = Result<CloudAnswer, MutationFailure<CloudFailure>>;

/// The `value` of a producer sample, changed by `edit`.
fn sample(fixture: &str, edit: impl FnOnce(&mut Value)) -> Sent {
    let mut value = serde_json::from_str::<Value>(fixture).unwrap()["value"].take();
    edit(&mut value);
    Ok(CloudAnswer::Body(serde_json::to_vec(&value).unwrap()))
}

fn status_with(available_fen: i64) -> Sent {
    sample(ACCOUNT_STATUS, |status| status["account"]["wallet"]["available_fen"] = available_fen.into())
}

fn job(id: &str) -> CloudJobId {
    CloudJobId::new(id).unwrap()
}

fn accepted(id: &str) -> Sent {
    Ok(CloudAnswer::Accepted { job: job(id) })
}

fn no_answer() -> Sent {
    Err(MutationFailure::Ambiguous { correlation_id: String::from("w1-cloud"), cause: AmbiguousCause::Timeout })
}

#[derive(Default)]
struct CloudState {
    answers: Vec<(CloudRoute, Sent)>,
    findings: VecDeque<ReconcileFinding>,
    sent: Vec<DirectCloudHttpRequest>,
    lookups: Vec<(AccountEpoch, RequestId)>,
    held: Option<(CloudRoute, Arc<StepGate>)>,
    /// Every request is refused for its credential until the credential is renewed.
    expired: bool,
    refused: usize,
}

/// The cloud: a route gives its scripted answers in order, and none once they are used up.
#[derive(Default)]
struct Cloud {
    state: Mutex<CloudState>,
    changed: Condvar,
}

impl Cloud {
    fn answer(&self, route: CloudRoute, answer: Sent) {
        self.state.lock().unwrap().answers.push((route, answer));
    }

    fn find(&self, finding: ReconcileFinding) {
        self.state.lock().unwrap().findings.push_back(finding);
    }

    /// Holds the requests of `route` until the gate lets them go.
    fn hold(&self, route: CloudRoute) -> Arc<StepGate> {
        let gate = Arc::new(StepGate::default());
        self.state.lock().unwrap().held = Some((route, Arc::clone(&gate)));
        gate
    }

    fn sent(&self, route: CloudRoute) -> Vec<DirectCloudHttpRequest> {
        self.state.lock().unwrap().sent.iter().filter(|request| request.route() == route).cloned().collect()
    }

    fn lookups(&self) -> usize {
        self.state.lock().unwrap().lookups.len()
    }

    fn expire(&self) {
        self.state.lock().unwrap().expired = true;
    }

    /// Waits until `count` requests were refused, then accepts the renewed credential.
    fn renewed_after(&self, count: usize) {
        let state = self.state.lock().unwrap();
        let (mut state, _) =
            self.changed.wait_timeout_while(state, StepGate::PATIENCE, |state| state.refused < count).unwrap();
        state.expired = false;
    }
}

impl CloudTransportPort for Cloud {
    fn send(&self, request: &DirectCloudHttpRequest) -> Sent {
        let held = {
            let mut state = self.state.lock().unwrap();
            state.sent.push(request.clone());
            if state.expired {
                state.refused += 1;
                self.changed.notify_all();
                return Err(MutationFailure::definite(CloudFailure::Unauthorized));
            }
            state.held.as_ref().filter(|(route, _)| *route == request.route()).map(|(_, gate)| Arc::clone(gate))
        };
        if let Some(gate) = held {
            gate.pass();
        }
        let mut state = self.state.lock().unwrap();
        let next = state.answers.iter().position(|(route, _)| *route == request.route());
        next.map_or_else(no_answer, |index| state.answers.remove(index).1)
    }

    fn reconcile_by_request_id(&self, epoch: AccountEpoch, request: &RequestId) -> ReconcileFinding {
        let mut state = self.state.lock().unwrap();
        state.lookups.push((epoch, request.clone()));
        state.findings.pop_front().unwrap_or(ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport })
    }
}

/// The browser sign-in, the issuer that renews it and the website that opens a wallet session.
#[derive(Default)]
struct Website {
    browser: Arc<ScriptedGateway>,
    cloud: Arc<Cloud>,
    /// The refresh tokens spent on a renewal, and on a wallet session.
    renewed: Mutex<Vec<String>>,
    wallets: Mutex<Vec<String>>,
    /// The website does not answer for a wallet session.
    offline: bool,
    /// How often the wallet page was opened; `None` when the browser cannot be opened.
    pages: Mutex<Option<usize>>,
    /// What the platform answers for its catalog, in order; it gives no answer once they are used up.
    catalogs: Mutex<VecDeque<Result<Vec<u8>, CatalogFetchError>>>,
    /// Whose catalog was asked for.
    catalogs_for: Mutex<Vec<AccountEpoch>>,
    /// Holds the catalog's answer until the gate lets it go.
    held_catalog: Mutex<Option<Arc<StepGate>>>,
}

impl WalletPagePort for Website {
    fn open_wallet_page(&self) -> Result<(), GatewayError> {
        let mut pages = self.pages.lock().unwrap();
        *pages = Some(pages.ok_or(GatewayError::Unreachable)? + 1);
        Ok(())
    }
}

impl CatalogFeedPort for Website {
    fn fetch(&self, epoch: AccountEpoch) -> Result<Vec<u8>, CatalogFetchError> {
        self.catalogs_for.lock().unwrap().push(epoch);
        let answer = self.catalogs.lock().unwrap().pop_front().unwrap_or(Err(CatalogFetchError::Unavailable));
        let held = self.held_catalog.lock().unwrap().clone();
        if let Some(gate) = held {
            gate.pass();
        }
        answer
    }
}

impl AccountGateway for Website {
    fn open_authorize(&self, edition: Edition, state_nonce: &str, code_challenge: &str) -> Result<(), GatewayError> {
        self.browser.open_authorize(edition, state_nonce, code_challenge)
    }

    fn exchange(&self, exchange: &PkceExchange) -> Result<SignInGrant, GatewayError> {
        self.browser.exchange(exchange)
    }

    fn refresh(&self, refresh_token: &Redacted<String>) -> Result<RenewalOutcome, GatewayError> {
        self.renewed.lock().unwrap().push(refresh_token.expose_secret().clone());
        // Both callers have seen their 401 on the credential that is renewed now.
        self.cloud.renewed_after(2);
        Ok(RenewalOutcome::Renewed { credentials: issued("a2"), discovery: None })
    }

    fn wallet_session(&self, refresh_token: &Redacted<String>) -> Result<WalletSession, GatewayError> {
        self.wallets.lock().unwrap().push(refresh_token.expose_secret().clone());
        if self.offline {
            return Err(GatewayError::Unreachable);
        }
        let expires_at = UtcTimestamp::from_epoch_millis(NOW_MS + HOUR_MS);
        Ok(WalletSession { ticket: Redacted::new(String::from("alpha-session")), expires_at })
    }
}

/// The host of `composition`'s data root with `website` and its cloud as the network.
fn connected(composition: &Composition, website: &Arc<Website>, start: StartOrder, wallet: bool) -> DesktopHost {
    composition.desktop_host(signed_out_config(), outside(website, start, wallet))
}

fn outside(website: &Arc<Website>, start: StartOrder, wallet: bool) -> HostEnvironment {
    let mut environment = environment(None);
    environment.gateway = Arc::clone(website) as Arc<dyn AccountGateway>;
    environment.secrets = Arc::new(CountingSecrets::default());
    environment.cloud_transport = Some(Arc::clone(&website.cloud) as Arc<dyn CloudTransportPort>);
    environment.wallet_page = wallet.then(|| Arc::clone(website) as Arc<dyn WalletPagePort>);
    environment.catalog_feed = Some(Arc::clone(website) as Arc<dyn CatalogFeedPort>);
    environment.start = start;
    environment
}

/// An account window signed in as account `a`, whose status and keywords arrived.
fn signed_in(composition: &Composition, website: &Arc<Website>, wallet: bool) -> Runtime<WindowShell> {
    signed_in_at(&connected(composition, website, StartOrder::BeforeFirstFrame, wallet), website)
}

fn signed_in_at(host: &DesktopHost, website: &Arc<Website>) -> Runtime<WindowShell> {
    let mut rt = runtime(host.open_window(Surface::Account), false);
    website.browser.will_grant(grant("a", Edition::Cn, None));
    website.cloud.answer(CloudRoute::AccountStatus, status_with(100_000));
    website.cloud.answer(CloudRoute::ArchiveKeywords, sample(KEYWORDS, |_| ()));
    browser_sign_in(&mut rt, &website.browser, "account/sign-in", "code-a");
    rt
}

fn node(rt: &Runtime<WindowShell>, key: &str) -> Option<Node> {
    host_of(rt).page(rt.state.window()).unwrap().find(key).cloned()
}

fn badge(rt: &Runtime<WindowShell>, key: &str) -> Option<&'static str> {
    match node(rt, key)? {
        Node::Badge { label: ChoiceLabel::Message(message), .. } => Some(message),
        _ => None,
    }
}

/// The balance the page shows; empty while it is unknown.
fn balance(rt: &Runtime<WindowShell>) -> String {
    match node(rt, "account/balance") {
        Some(Node::TextInput { value, .. }) => value,
        other => panic!("{other:?}"),
    }
}

fn yuan(fen: i64) -> String {
    format_money(&MoneyMinor::new(fen, CurrencyCode::parse("CNY").unwrap()))
}

/// What the window says about its last press, on screen.
fn notice(rt: &Runtime<WindowShell>) -> Option<HostNotice> {
    let error = host_of(rt).job_error(rt.state.window())?;
    assert!(element(rt, "app/window-error").is_some(), "{error:?} is not on screen");
    Some(match error {
        codepuppy_desktop::HostError::OperationRefused(message) => HostNotice::Says(message),
        other => HostNotice::Other(other),
    })
}

#[derive(Debug, PartialEq)]
enum HostNotice {
    Says(Message),
    Other(codepuppy_desktop::HostError),
}

fn dispatch_call() -> CloudToolCall {
    CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec())
}

/// Submits the call the way a caller of the running host does; the answer arrives later.
fn submit(host: &DesktopHost, call: CloudToolCall) -> Receiver<Result<DispatchOutcome, codepuppy_desktop::HostError>> {
    let (answer, answered) = channel();
    host.cloud_submit(None, call, move |outcome| answer.send(outcome).unwrap());
    answered
}

#[test]
fn the_account_page_shows_live_status_and_tasks_and_reads_them_again_on_a_press() {
    let root = TempRoot::new("w1-status", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let website = Arc::new(Website::default());
    let mut rt = signed_in(&composition, &website, false);
    let cloud = Arc::clone(&website.cloud);

    // Nobody pressed anything: the sign-in itself read the status, and models can be used.
    assert_eq!(balance(&rt), yuan(100_000));
    assert_eq!(badge(&rt, "account/membership"), Some(Message::AccountMembershipActive.key()));
    assert_eq!(host_of(&rt).models_snapshot().send_block, None);
    assert!(element(&rt, "account/cloud-empty").is_some());
    let blocked = ModerationVerdict::BlockedByModeration {
        source: ContentBlockSource::LocalKeywords,
        category_code: Some(String::from("prohibited_gambling")),
    };
    assert_eq!(host_of(&rt).moderate_text("一个合成词", None), blocked, "the keywords were read too");

    // A task shows as soon as the cloud took it, and a press follows it to its end.
    cloud.answer(CloudRoute::JobDispatch, accepted("job_fixture1"));
    let answered = submit(host_of(&rt), dispatch_call());
    refresh(&mut rt);
    assert!(matches!(answered.recv().unwrap(), Ok(DispatchOutcome::Accepted { .. })));
    assert_eq!(text_of(&rt, "account/cloud-run-0-reference").as_deref(), Some("job_fixture1"));
    assert_eq!(badge(&rt, "account/cloud-run-0-status"), Some(Message::AutomationRunPending.key()));
    cloud.answer(CloudRoute::AccountStatus, status_with(0));
    cloud.answer(CloudRoute::JobStatus, sample(JOB_STATUS, |_| ()));
    press(&mut rt, "account/refresh");
    assert_eq!(balance(&rt), yuan(0));
    assert_eq!(badge(&rt, "account/cloud-run-0-status"), Some(Message::AutomationRunSucceeded.key()));
    assert_eq!(notice(&rt), None);
    assert!(element(&rt, "account/wallet").is_some(), "an empty wallet can still be opened");

    // Without an answer the page says so and keeps what it knew.
    press(&mut rt, "account/refresh");
    assert_eq!(notice(&rt), Some(HostNotice::Says(Message::AccountBalanceUnknown)));
    assert_eq!(balance(&rt), yuan(0));
}

#[test]
fn what_account_a_asked_for_never_reaches_account_b() {
    let root = TempRoot::new("w1-late", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let website = Arc::new(Website::default());
    let mut rt = signed_in(&composition, &website, false);
    let cloud = Arc::clone(&website.cloud);
    let epoch_a = host_of(&rt).account_snapshot().unwrap().epoch;

    // A dispatch of account a is with the cloud, and another one and a refresh wait behind it, while
    // the user switches to account b.
    let gate = cloud.hold(CloudRoute::JobDispatch);
    let late = submit(host_of(&rt), dispatch_call());
    gate.wait_entered(1);
    let queued = submit(host_of(&rt), dispatch_call());
    press_only(&mut rt, "account/refresh");
    website.browser.will_grant(grant("b", Edition::Cn, None));
    press_only(&mut rt, "account/switch");
    let (_, nonce, _) = website.browser.last_authorized();
    let link = format!("codepuppy://auth/callback?state={nonce}&code=code-b");
    assert_eq!(host_of(&rt).ingest_deep_link(&link).unwrap(), LinkOutcome::SignedIn { stored: true });
    cloud.answer(CloudRoute::JobDispatch, accepted("job_of_a"));
    cloud.answer(CloudRoute::AccountStatus, status_with(700));
    gate.open();
    refresh(&mut rt);

    assert!(matches!(late.recv().unwrap(), Ok(DispatchOutcome::DiscardedStaleEpoch { .. })));
    let stale = codepuppy_desktop::HostError::Cloud(codepuppy_cloud::DomainError::StaleEpoch);
    assert_eq!(queued.recv().unwrap(), Err(stale), "work that had not started is not account b's");
    assert_eq!(cloud.sent(CloudRoute::JobDispatch).len(), 1, "nor sent");
    assert_eq!(gate.overstayed(), 0);
    let epoch_b = host_of(&rt).account_snapshot().unwrap().epoch;
    assert!(epoch_b > epoch_a);
    let asked: Vec<_> = cloud.sent(CloudRoute::AccountStatus).iter().map(DirectCloudHttpRequest::epoch).collect();
    assert_eq!(asked, vec![epoch_a, epoch_b], "the refresh of account a was never sent");
    assert_eq!(balance(&rt), yuan(700), "account b shows its own balance");
    assert!(element(&rt, "account/cloud-empty").is_some(), "the task of account a is not account b's");
    let runs = host_of(&rt).cloud_snapshot().unwrap().pending;
    assert!(runs.iter().all(codepuppy_cloud::PendingRun::is_frozen) && runs.len() == 1, "{runs:?}");
    assert_eq!(notice(&rt), None, "nobody waits for account a's answers any more");
}

#[test]
fn a_refused_credential_is_renewed_once_and_each_call_is_repeated_unchanged() {
    let root = TempRoot::new("w1-401", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let website = Arc::new(Website::default());
    let rt = signed_in(&composition, &website, false);
    let (host, cloud) = (host_of(&rt), Arc::clone(&website.cloud));

    cloud.expire();
    cloud.answer(CloudRoute::JobDispatch, accepted("job_1"));
    cloud.answer(CloudRoute::WebSearch, Ok(CloudAnswer::Body(b"{}".to_vec())));
    // Two callers at once: one on the cloud lane, one that waits for its answer here.
    let dispatched = submit(host, dispatch_call());
    let searched = host.cloud_dispatch(&CloudToolCall::new(FirstPartyCloudTool::WebSearch, b"{}".to_vec()));
    host.flush_background();
    assert!(matches!(searched, Ok(DispatchOutcome::Answered { .. })), "{searched:?}");
    assert!(matches!(dispatched.recv().unwrap(), Ok(DispatchOutcome::Accepted { .. })));
    assert_eq!(*website.renewed.lock().unwrap(), vec![String::from("a-refresh")], "one refresh exchange for both");
    for route in [CloudRoute::JobDispatch, CloudRoute::WebSearch] {
        let sent = cloud.sent(route);
        assert_eq!(sent.len(), 2, "{route:?}");
        assert_eq!(sent[0], sent[1], "the repeat is the same request, with the same idempotency key");
    }
    assert_eq!(token(host), "a2-model.invoke");
    assert_eq!(host.epoch_log().len(), 1, "a renewal is not an account change");
}

#[test]
fn a_video_job_that_ran_when_the_application_ended_is_followed_after_the_next_start() {
    let root = TempRoot::new("w1-video", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let website = Arc::new(Website::default());
    let rt = signed_in(&composition, &website, false);
    let cloud = Arc::clone(&website.cloud);
    let clip = b"clip.mp4".to_vec();
    let digest = Sha256Digest::hash_bytes(&clip);
    let mut call = CloudToolCall::new(FirstPartyCloudTool::VideoUnderstand, br#"{"question":"q"}"#.to_vec());
    call.uploads.push(UploadIntent { digest, byte_size: clip.len() as u64 });
    call.video = Some(VideoSource { digest, range: SourceRange::new(0, 3000).unwrap() });
    let ask = |host: &DesktopHost| {
        let (answer, answered) = channel();
        host.cloud_ask_video(None, call.clone(), clip.clone(), move |found| answer.send(found).unwrap());
        host.flush_background();
        answered.recv().unwrap()
    };
    host_of(&rt).grant_upload_consent(digest);
    cloud.answer(CloudRoute::VideoUnderstand, accepted("job_video"));
    assert_eq!(ask(host_of(&rt)).unwrap(), VideoAnswer::Running { job: job("job_video") });
    drop(rt);

    // The next start restores the account in the background and asks about the job by itself.
    cloud.answer(CloudRoute::AccountStatus, status_with(5_000));
    cloud.answer(
        CloudRoute::JobStatus,
        sample(JOB_STATUS, |status| {
            status["job_id"] = "job_video".into();
            status["result"] = serde_json::from_str::<Value>(VIDEO_RESULT).unwrap()["value"].take();
        }),
    );
    let host = connected(&composition, &website, StartOrder::AfterFirstFrame, false);
    let mut rt = runtime(host.open_window(Surface::Account), false);
    refresh(&mut rt);
    assert_eq!(balance(&rt), yuan(5_000), "a restored sign-in reads its status too");
    assert_eq!(badge(&rt, "account/cloud-run-0-status"), Some(Message::AutomationRunSucceeded.key()));
    let VideoAnswer::Transcript(transcript) = ask(host_of(&rt)).unwrap() else { panic!("the answer is known") };
    assert_eq!(transcript.text, "仅用于平台 wire 序列化校验");
    assert_eq!(cloud.sent(CloudRoute::VideoUnderstand).len(), 1, "the footage was paid for once");
}

/// An engine that was started for the account `host` has now.
fn engine_of(host: &DesktopHost) -> AskingEngine {
    let account_epoch = host.account_snapshot().unwrap().epoch;
    AskingEngine { generation: EngineGeneration::new(1), account_epoch, fence: None }
}

#[test]
fn an_engine_call_is_answered_for_the_account_and_an_unknown_outcome_is_never_sent_again() {
    let root = TempRoot::new("w1-sidecar", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let website = Arc::new(Website::default());
    let cloud = Arc::clone(&website.cloud);
    let call = |host: &DesktopHost, tool, input: &str| {
        let id = || String::from("id");
        let call = CloudCallContext { directory: id(), session_id: id(), agent: id(), call_id: id(), message_id: id() };
        let request = CloudCallRequest { call, tool, input: JsonDocument::from_json_text(input).unwrap() };
        match host.sidecar_answers().answer(&engine_of(host), &SidecarInbound::CloudCall(request)) {
            Some(HostReply::CloudCall(reply)) => reply,
            other => panic!("{other:?}"),
        }
    };
    let access =
        |host: &DesktopHost| match host.sidecar_answers().answer(&engine_of(host), &SidecarInbound::CloudAccess) {
            Some(HostReply::CloudAccess(reply)) => reply.state,
            other => panic!("{other:?}"),
        };
    let failure = |reply| match reply {
        CloudCallReply::Failed { failure, .. } => failure,
        other => panic!("{other:?}"),
    };

    let signed_out = connected(&composition, &website, StartOrder::BeforeFirstFrame, false);
    assert_eq!(access(&signed_out), CloudAccessState::LoggedOut);
    let refused = failure(call(&signed_out, CloudCallTool::CloudWebSearch, r#"{"query":"q"}"#));
    assert_eq!((refused.code.as_str(), refused.next), ("not-authenticated", CloudFailureNext::CodepuppyAccess));
    assert!(cloud.sent(CloudRoute::WebSearch).is_empty());
    drop(signed_out);

    let mut rt = signed_in(&composition, &website, false);
    let host = host_of(&rt);
    assert_eq!(access(host), CloudAccessState::Ready);
    cloud.answer(CloudRoute::WebSearch, Ok(CloudAnswer::Body(br#"{"results":[]}"#.to_vec())));
    let answered = call(host, CloudCallTool::CloudWebSearch, r#"{"query":"q"}"#);
    let expected = JsonDocument::from_json_text(r#"{"results":[]}"#).unwrap();
    assert_eq!(answered, CloudCallReply::succeeded(expected));

    // The dispatch may have run: the model is told not to repeat it, and it is looked up instead.
    let unknown = failure(call(host, CloudCallTool::CloudDispatch, r#"{"kind":"code-review"}"#));
    assert_eq!((unknown.code.as_str(), unknown.retryable), ("outcome-unknown", Some(false)));
    let sent = cloud.sent(CloudRoute::JobDispatch);
    assert_eq!(unknown.request_id.as_deref(), Some(sent[0].request_id().as_str()));
    let looked_up = cloud.lookups();
    cloud.find(ReconcileFinding::Received { job: Some(job("job_found")) });
    press(&mut rt, "account/refresh");
    assert_eq!(cloud.lookups(), looked_up + 1);
    assert_eq!(text_of(&rt, "account/cloud-run-0-reference").as_deref(), Some("job_found"));
    assert_eq!(cloud.sent(CloudRoute::JobDispatch).len(), 1, "one charge, no second send");
}

/// A question a model asks about a clip of its project, as the engine puts it on the pipe: the clip
/// goes to the cloud once, and the answer comes back over the same pipe.
#[test]
fn an_engine_asks_about_a_clip_over_the_pipe_and_is_told_what_is_said_in_it() {
    // A real clip of 40 ms (`platform-sample.provenance.json`).
    const CLIP: &[u8] = include_bytes!("../../../packages/ui-mac/src/main/fixtures/video/platform-sample.mp4");
    let root = TempRoot::new("w1-clip", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let website = Arc::new(Website::default());
    let rt = signed_in(&composition, &website, false);
    let (host, cloud) = (host_of(&rt), Arc::clone(&website.cloud));
    let project = root.path.join("clip-project");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("a.mp4"), CLIP).unwrap();
    let ask = |request_id: u64, tool: &str, input: Value| {
        let message = json!({
            "v": 1, "generation": 1, "requestId": request_id, "kind": "codepuppy.cloud.call",
            "type": "codepuppy.cloud.call", "id": request_id, "tool": tool, "input": input,
            "call": { "directory": project, "sessionID": "ses_1", "agent": "build", "callID": "call_1", "messageID": "msg_1" },
        });
        let generation = EngineGeneration::new(1);
        let control = InboundControl {
            generation,
            request_id,
            kind: String::from("codepuppy.cloud.call"),
            payload: message.to_string().into_bytes(),
        };
        let asked = decode_inbound(&control).expect("the host serves this tool");
        match host.sidecar_answers().answer(&engine_of(host), &asked.message) {
            Some(HostReply::CloudCall(CloudCallReply::Succeeded { output, .. })) => {
                serde_json::from_str::<Value>(&output.to_json_text()).unwrap()
            }
            other => panic!("{other:?}"),
        }
    };
    let about = || json!({ "source": { "kind": "path", "path": "a.mp4" }, "question": "what is said?" });
    cloud.answer(CloudRoute::VideoUnderstand, accepted("job_clip"));
    assert_eq!(ask(1, "cloud_video_understand", about())["job_id"], "job_clip");
    cloud.answer(
        CloudRoute::JobStatus,
        sample(JOB_STATUS, |status| {
            status["job_id"] = "job_clip".into();
            let mut result = serde_json::from_str::<Value>(VIDEO_RESULT).unwrap()["value"].take();
            result["source_range"] = json!({ "start_ms": 0, "end_ms": 40 });
            status["result"] = result;
        }),
    );
    ask(2, "cloud_status", json!({ "job_id": "job_clip" }));
    assert_eq!(ask(3, "cloud_video_understand", about())["text"], "仅用于平台 wire 序列化校验");
    let sent = cloud.sent(CloudRoute::VideoUnderstand);
    assert_eq!(sent.len(), 1, "the clip was paid for once");
}

/// What an automation's turn hands to the cloud is part of the run: the engine learns that the job
/// started only once the run waits for it.
#[test]
fn a_job_an_engine_starts_belongs_to_the_run_whose_session_asked_for_it() {
    let root = TempRoot::new("w1-run-job", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let (website, inbox) = (Arc::new(Website::default()), Arc::new(ModelInbox::default()));
    let mut environment = outside(&website, StartOrder::BeforeFirstFrame, false);
    let anchor = environment.clock.now_utc();
    environment.automation_engine = Some(inbox.clone());
    let rt = signed_in_at(&composition.desktop_host(signed_out_config(), environment), &website);
    let host = host_of(&rt);
    let id = AutomationId::new("nightly").unwrap();
    let task = AutomationTask {
        id: id.clone(),
        name: String::from("review"),
        prompt: String::from("review the changes"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        overlap: OverlapPolicy::Skip,
        catch_up: CatchUpPolicy::SkipMissed,
        anchor,
        next_due: None,
        queued: None,
    };
    host.upsert_automation(task).unwrap();
    host.automation_action(rt.state.window(), AutomationAction::RunNow(id)).unwrap();
    host.flush_background();
    let run = || host.automation_snapshot().unwrap().runs.remove(0);
    let staged = run().staged;

    let answers = host.sidecar_answers();
    let ask = |tool, session: &str, input: &str| {
        let id = || String::from("id");
        let session_id = session.to_owned();
        let call = CloudCallContext { directory: id(), session_id, agent: id(), call_id: id(), message_id: id() };
        let request = CloudCallRequest { call, tool, input: JsonDocument::from_json_text(input).unwrap() };
        let answered = answers.answer(&engine_of(host), &SidecarInbound::CloudCall(request));
        assert!(
            matches!(answered, Some(HostReply::CloudCall(CloudCallReply::Succeeded { ok: true, .. }))),
            "{answered:?}"
        );
    };
    for (session, name) in [("ses_chat", "job_chat"), (staged.session_id.as_str(), "job_run")] {
        website.cloud.answer(CloudRoute::JobDispatch, accepted(name));
        ask(CloudCallTool::CloudDispatch, session, r#"{"kind":"code-review"}"#);
    }
    // The turn ends right after, before the host had a look at anything.
    let workspace_id = WorkspaceId::new("wrk_reports").unwrap();
    let report = PreviewResourceRef::WorkspaceFile { workspace_id, relative_path: String::from("review.md") };
    inbox.finish(&staged, TurnOutcome::Completed { report: report.clone() });
    let look = || {
        host.on_system_wake();
        host.flush_background();
    };
    look();
    let linked = |state| LinkedCloudJob { job: job("job_run"), state, steps: None };
    assert_eq!(run().cloud_jobs, [linked(CloudJobState::Queued)], "a chat's job is no run's");
    assert!(matches!(run().phase, RunPhase::Running { .. }), "the turn is over, its job is not: {:?}", run().phase);

    // Whichever session asks how far the job is, the run hears of it too.
    let ended = r#"{"schema_version":1,"job_id":"job_run","status":"completed","autonomy":"pipeline","kind":"code-review","progress":{"phase":"completed"},"artifact_ids":[],"result":null,"error":null}"#;
    website.cloud.answer(CloudRoute::JobStatus, Ok(CloudAnswer::Body(ended.as_bytes().to_vec())));
    ask(CloudCallTool::CloudStatus, "ses_chat", r#"{"job_id":"job_run"}"#);
    look();
    assert_eq!(run().cloud_jobs, [linked(CloudJobState::Completed)]);
    assert_eq!(run().phase, RunPhase::Succeeded { report });
    assert_eq!(inbox.execution_count(), 1);
}

#[test]
fn the_wallet_opens_for_the_account_and_says_when_it_cannot_be_shown() {
    let unavailable = Some(Message::AccountWalletUnavailable);
    let cases = [
        // Nothing to show a page with: nothing is exchanged for a page that cannot open.
        ("no page", false, false, Some(0), 0, Some(0), unavailable),
        ("the website is offline", true, true, Some(0), 1, Some(0), unavailable),
        ("the browser does not open", true, false, None, 1, None, unavailable),
        ("opened", true, false, Some(0), 1, Some(1), None),
    ];
    for (case, wallet, offline, browser, exchanged, opened, said) in cases {
        let root = TempRoot::new("w1-wallet", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let website = Arc::new(Website { offline, pages: Mutex::new(browser), ..Website::default() });
        let mut rt = signed_in(&composition, &website, wallet);
        press(&mut rt, "account/wallet");
        assert_eq!(notice(&rt), said.map(HostNotice::Says), "{case}");
        assert_eq!(*website.wallets.lock().unwrap(), vec![String::from("a-refresh"); exchanged], "{case}");
        assert_eq!(*website.pages.lock().unwrap(), opened, "{case}");
    }
}

/// The platform's catalog sample cut to `models`, as `GET /v1/models` answers it.
fn platform_catalog(models: &[&str]) -> Vec<u8> {
    let mut catalog = serde_json::from_str::<Value>(MODEL_CATALOG).unwrap()["value"].take();
    catalog["data"].as_array_mut().unwrap().retain(|model| models.contains(&model["id"].as_str().unwrap()));
    assert_eq!(catalog["data"].as_array().unwrap().len(), models.len());
    catalog.to_string().into_bytes()
}

/// The platform models the picker offers for use.
fn offered(host: &DesktopHost) -> Vec<String> {
    let choices = host.models_snapshot().choices;
    let usable = choices.iter().filter(|choice| choice.key.provider_id.as_str() == PLATFORM);
    usable.filter(|choice| choice.unavailable.is_none()).map(|choice| choice.key.model_id.as_str().to_owned()).collect()
}

#[test]
fn a_sign_in_brings_the_platform_catalog_of_that_account_and_a_refused_read_is_renewed_once() {
    let (flash, pro) = ("deepseek-v4-flash", "deepseek-v4-pro");
    let root = TempRoot::new("w1-catalog", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    write_engine_models(&composition, &[(PLATFORM, flash), (PLATFORM, pro)]);
    let website = Arc::new(Website::default());
    website.catalogs.lock().unwrap().push_back(Ok(platform_catalog(&[flash])));
    let mut rt = signed_in(&composition, &website, false);
    assert_eq!(offered(host_of(&rt)), [flash]);
    assert_eq!(*website.renewed.lock().unwrap(), Vec::<String>::new());

    // The next read is refused for its credential: it is renewed once and the read repeated.
    website
        .catalogs
        .lock()
        .unwrap()
        .extend([Err(CatalogFetchError::Unauthorized), Ok(platform_catalog(&[flash, pro]))]);
    website.cloud.state.lock().unwrap().refused = 2;
    website.cloud.answer(CloudRoute::AccountStatus, status_with(1));
    press(&mut rt, "account/refresh");
    assert_eq!(offered(host_of(&rt)), [flash, pro]);
    assert_eq!(*website.renewed.lock().unwrap(), vec![String::from("a-refresh")]);

    // No answer, and one this build does not read, keep the catalog in use.
    for answer in [Err(CatalogFetchError::Unavailable), Ok(b"{}".to_vec())] {
        website.catalogs.lock().unwrap().push_back(answer);
        website.cloud.answer(CloudRoute::AccountStatus, status_with(1));
        press(&mut rt, "account/refresh");
        assert_eq!(offered(host_of(&rt)), [flash, pro]);
        assert_eq!(notice(&rt), None);
    }

    // The answer for account a that arrives after a switch to account b is dropped.
    let gate = Arc::new(StepGate::default());
    *website.held_catalog.lock().unwrap() = Some(Arc::clone(&gate));
    website.catalogs.lock().unwrap().push_back(Ok(platform_catalog(&[flash])));
    website.cloud.answer(CloudRoute::AccountStatus, status_with(1));
    press_only(&mut rt, "account/refresh");
    let deadline = std::time::Instant::now() + StepGate::PATIENCE;
    while gate.entered() == 0 {
        assert!(std::time::Instant::now() < deadline, "the catalog was not asked for");
        host_of(&rt).poll_background();
        std::thread::yield_now();
    }
    let epoch_a = host_of(&rt).account_snapshot().unwrap().epoch;
    website.browser.will_grant(grant("b", Edition::Cn, None));
    press_only(&mut rt, "account/switch");
    let (_, nonce, _) = website.browser.last_authorized();
    let link = format!("codepuppy://auth/callback?state={nonce}&code=code-b");
    assert_eq!(host_of(&rt).ingest_deep_link(&link).unwrap(), LinkOutcome::SignedIn { stored: true });
    *website.held_catalog.lock().unwrap() = None;
    gate.open();
    refresh(&mut rt);
    assert_eq!(offered(host_of(&rt)), [flash, pro]);
    assert_eq!(website.catalogs_for.lock().unwrap().last(), Some(&epoch_a), "a dead network is not asked again");
}

#[test]
fn a_sign_in_that_could_not_be_stored_says_so() {
    let root = TempRoot::new("w1-unsealed", BuildChannel::Dev);
    // Composed without a key store.
    let composition = root.compose();
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let website = Arc::new(Website::default());
    let host = connected(&composition, &website, StartOrder::BeforeFirstFrame, false);
    let mut rt = runtime(host.open_window(Surface::Account), false);
    website.browser.will_grant(grant("a", Edition::Cn, None));
    press(&mut rt, "account/sign-in");
    let (_, nonce, _) = website.browser.last_authorized();
    let link = format!("codepuppy://auth/callback?state={nonce}&code=code-a");
    assert_eq!(host_of(&rt).ingest_deep_link(&link).unwrap(), LinkOutcome::SignedIn { stored: false });
    refresh(&mut rt);
    assert_eq!(notice(&rt), Some(HostNotice::Says(Message::SettingsErrorWriteFailed)));
    assert!(!composition.layout.path(LayoutKey::Auth).exists());
}
