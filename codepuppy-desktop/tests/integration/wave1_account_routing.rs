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
//! reaches the next one. A provider key is sealed and in force at once (EP-06), every managed request
//! says its own purpose and account and stops with them (`l1r-telemetry-credential`), a cold start
//! has the stored models without an engine (RT-01, AC-07), and the platform, a built-in provider and
//! an endpoint of the user each stream a whole answer over a socket of this computer (P0-03).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/desktop.rs"]
mod support;

#[path = "../support/wave1.rs"]
mod fixtures;

#[path = "../support/wave2.rs"]
mod wave2;

#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;

use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Barrier, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use codepuppy_account::{
    AccessToken, AuthState, ByokKeyStatus, CredentialSealer, DomainError, Edition, EndpointInputs, EndpointSource,
    EnvironmentTier, EnvironmentsV1, IssuedCredentials, PkceExchange, PlatformPurposeScope, ProcessEndpointOverrides,
    RefreshFailure, RenewalAction, RenewalOutcome, RenewalSettlement, RouteMode, SealError, ServiceAt, SignInGrant,
    StoredKeys, WalletSession,
};
use codepuppy_automation::{
    AutomationTask, CatchUpPolicy, CloudJobState, LinkedCloudJob, RunPhase, ScheduleSpec, TurnOutcome,
};
use codepuppy_cloud::{
    CloudAnswer, CloudFailure, CloudRoute, CloudToolCall, CloudTransportPort, ContentBlockSource,
    DirectCloudHttpRequest, DispatchOutcome, FirstPartyCloudTool, ModerationVerdict, ReconcileFinding, SourceRange,
    UploadIntent, VideoAnswer, VideoSource,
};
use codepuppy_contracts::entities::{
    AccountEpoch, AccountId, AutomationId, CloudJobId, EngineGeneration, PreviewResourceRef, RequestId, WindowId,
    WorkspaceId,
};
use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::models::{ModelSource, PreflightBlockReason, ProviderId, SendBlockReason};
use codepuppy_contracts::primitives::{
    AmbiguousCause, CurrencyCode, MoneyMinor, MutationFailure, Redacted, Sha256Digest, UtcTimestamp,
};
use codepuppy_contracts::settings::EndpointOverridesV1;
use codepuppy_desktop::application::AskingEngine;
use codepuppy_desktop::composition::account_link::AccountLink;
use codepuppy_desktop::composition::egress::EngineEgress;
use codepuppy_desktop::composition::engine::{
    Aspect, EngineActivatorPort, EngineInstanceId, EngineLossWatcher, EngineRuntimePorts, EngineStart,
};
use codepuppy_desktop::runtime::{StartFailure, StopReport};
use codepuppy_desktop::{
    AccountGateway, CatalogFeedPort, Composition, DesktopHost, GatewayError, HostEnvironment, LinkOutcome, StartOrder,
    Surface, WalletPagePort, WindowShell, compose_with_sealer,
};
use codepuppy_engine::multiplexer::InboundControl;
use codepuppy_engine::sidecar_wire::{
    CloudAccessState, CloudCallContext, CloudCallReply, CloudCallRequest, CloudCallTool, CloudFailureNext,
    JsonDocument, VideoUnderstandReply,
};
use codepuppy_engine::{HostReply, SidecarInbound, decode_inbound};
use codepuppy_models::{Command as ModelsCommand, KeptOffer, ModelsService, byok_adapter};
use codepuppy_permissions::partitions::policy_account;
use codepuppy_platform::proxy::parse_authority;
use codepuppy_platform::web_surface::PartitionSpec;
use codepuppy_platform::{
    CatalogFetchError, EgressProxyHost, ManagedWebSurfaceCarrier, ProbeFailure, ProbeTarget, ProxyFence, SurfaceSpec,
    UploadSourcePort, WebOrigin, WebSurfaceError,
};
use codepuppy_ui::frame::ACCOUNT_KEY;
use codepuppy_ui::host::{Env, Runtime};
use codepuppy_ui::{I18nCatalog, Message, format_money};
use codepuppy_workspace::{ClearLevel, ClearPhase};
use entrypoints::{Platform, Reply, World, access_token};
use feature_automation::FeatureAction as AutomationAction;
use feature_settings::FeatureAction as SettingsAction;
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
    assert_eq!(text_of(&rt, "account/picture"), None, "nothing says yet what the account has");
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
    let pinned = |endpoints: serde_json::Value| {
        let document = serde_json::json!({ "v": 1, "ui": {}, "endpoints": endpoints });
        write(composition.layout.path(LayoutKey::Settings), document.to_string().as_bytes());
        host.settings_action(window, SettingsAction::Reload).unwrap();
        host.flush_settings();
    };
    pinned(serde_json::json!({ "platform": "https://manual-gw.test" }));
    let route = host.resolve_endpoints().unwrap();
    assert_eq!(route.source, EndpointSource::Manual);
    assert_eq!(route.preferred.platform.as_str(), "https://manual-gw.test");
    assert_eq!(route.preferred.account.as_str(), "https://found-account.test", "unpinned keys keep the discovery");
    pinned(serde_json::json!({}));
    assert_eq!(host.resolve_endpoints().unwrap().source, EndpointSource::Discovery);

    // Sign-out ends the account but keeps the discovery, like the desktop baseline.
    sign_out_by_menu(&mut rt);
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
                        service.begin_or_join_renewal(epoch_a, generation).unwrap()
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
        service.begin_or_join_renewal(epoch_a, generation).unwrap(),
        RenewalAction::AlreadyRenewed { generation: next },
        "a late 401 on the replaced token reads the new one"
    );
    assert_eq!(host.epoch_log().len(), 1, "a renewal is not an account change");

    // Five 401s again; while that renewal is in flight the user switches account.
    let (stale_ticket, _) = single_flight(&concurrent_401s(next));
    gateway.will_grant(grant("b", Edition::Intl, None));
    browser_sign_in(&mut rt, &gateway, OTHER_ACCOUNT, "code-b");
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
    assert_eq!(service.begin_or_join_renewal(epoch_a, next), Err(DomainError::StaleEpoch));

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
    press(&mut stale, ACCOUNT_KEY);

    // The other window switches to account b; this one is not redrawn and still shows account a.
    gateway.will_grant(grant("b", Edition::Cn, None));
    browser_sign_in(&mut current, &gateway, OTHER_ACCOUNT, "code-b");
    let host = host_of(&current);
    let switched = host.account_snapshot().unwrap();
    assert!(switched.epoch > shown);
    assert_eq!(host.presented(stale_id).unwrap().account_epoch, shown);

    // Its presses belong to account a: a sign-out from its menu or its keybind carries the epoch it
    // showed and changes nothing.
    let opened = gateway.authorized.lock().unwrap().len();
    host.run_command(stale_id, codepuppy_ui::Command::AccountSignOut).unwrap();
    // A click on the sign-out in its open menu is drawn under account a's epoch: Rune re-runs the view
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
    assert_eq!(gateway.authorized.lock().unwrap().len(), opened, "no authorize page either");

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

/// What the account service says of an account with this balance.
fn overview_with(balance_fen: i64) -> Sent {
    sample(entrypoints::ACCOUNT_SUMMARY, |summary| summary["balanceFen"] = balance_fen.into())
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
    /// What a route answers whenever nothing else is scripted for it.
    standing: Vec<(CloudRoute, Sent)>,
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

    /// From now on `route` gives this answer whenever nothing is scripted for it.
    fn always(&self, route: CloudRoute, answer: Sent) {
        self.state.lock().unwrap().standing.push((route, answer));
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
        if let Some(index) = next {
            return state.answers.remove(index).1;
        }
        let standing = state.standing.iter().rfind(|(route, _)| *route == request.route());
        standing.map_or_else(no_answer, |(_, answer)| answer.clone())
    }

    fn reconcile_by_request_id(&self, epoch: AccountEpoch, request: &RequestId) -> ReconcileFinding {
        let mut state = self.state.lock().unwrap();
        state.lookups.push((epoch, request.clone()));
        state.findings.pop_front().unwrap_or(ReconcileFinding::Unreachable { cause: AmbiguousCause::Transport })
    }
}

/// What the page of the wallet is called.
const WALLET_TITLE: &str = "Wallet · Code Puppy";

/// The browser sign-in, the issuer that renews it and the website that opens a wallet session.
#[derive(Default)]
struct Website {
    browser: Arc<ScriptedGateway>,
    cloud: Arc<Cloud>,
    /// The refresh tokens spent on a renewal, and on a wallet session. A renewal takes each once: a device that shows
    /// one twice is signed out.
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
    /// Holds the answer of a renewal until the gate lets it go.
    held_renewal: Mutex<Option<Arc<StepGate>>>,
    /// The account is granted the archive as well.
    archives: bool,
}

impl Website {
    /// What the issuer gives a device as `tag`.
    fn issues(&self, tag: &str) -> IssuedCredentials {
        let mut credentials = issued(tag);
        if self.archives {
            let archive = Redacted::new(format!("{tag}-archive"));
            let expires_at = UtcTimestamp::from_epoch_millis(NOW_MS + HOUR_MS);
            credentials.archive = Some(AccessToken::new(archive, expires_at).unwrap());
        }
        credentials
    }
}

impl WalletPagePort for Website {
    fn open_wallet_page(&self, _: WindowId) -> Result<(), GatewayError> {
        let mut pages = self.pages.lock().unwrap();
        *pages = Some(pages.ok_or(GatewayError::Unreachable)? + 1);
        Ok(())
    }

    fn take_title_in(&self, _: WindowId) -> Option<String> {
        self.pages.lock().unwrap().filter(|opened| *opened > 0).map(|_| WALLET_TITLE.to_owned())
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

    fn fetch_providers(&self) -> Result<Vec<u8>, CatalogFetchError> {
        Err(CatalogFetchError::Unavailable)
    }

    fn ask_service(&self, _: ProbeTarget) -> Result<Duration, ProbeFailure> {
        Err(ProbeFailure::Unreachable)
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
        let (is_revoked, count) = {
            let mut renewed = self.renewed.lock().unwrap();
            renewed.push(refresh_token.expose_secret().clone());
            (renewed.iter().collect::<BTreeSet<_>>().len() < renewed.len(), renewed.len())
        };
        let held = self.held_renewal.lock().unwrap().clone();
        if let Some(gate) = held {
            gate.pass();
        } else {
            // Both callers have seen their 401 on the credential that is renewed now.
            self.cloud.renewed_after(2);
        }
        if self.archives {
            // Whoever else was refused has the time to ask as well.
            std::thread::sleep(Duration::from_millis(100));
        }
        if is_revoked {
            return Ok(RenewalOutcome::Failed(MutationFailure::definite(RefreshFailure::InvalidGrant)));
        }
        Ok(RenewalOutcome::Renewed { credentials: self.issues(&format!("a{}", count + 1)), discovery: None })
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
    website.browser.will_grant(SignInGrant { credentials: website.issues("a"), ..grant("a", Edition::Cn, None) });
    website.cloud.answer(CloudRoute::AccountStatus, status_with(100_000));
    website.cloud.always(CloudRoute::AccountOverview, overview_with(100_000));
    website.cloud.always(CloudRoute::LedgerPage, sample(entrypoints::LEDGER_PAGE, |_| ()));
    website.cloud.answer(CloudRoute::ArchiveKeywords, sample(KEYWORDS, |_| ()));
    browser_sign_in(&mut rt, &website.browser, "account/sign-in", "code-a");
    rt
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
fn a_sign_in_reads_the_account_and_opening_its_page_reads_it_again() {
    let root = TempRoot::new("w1-status", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let website = Arc::new(Website::default());
    let mut rt = signed_in(&composition, &website, false);
    let cloud = Arc::clone(&website.cloud);

    // Nobody pressed anything: the sign-in itself read the account, and models can be used.
    assert_eq!(balance(&rt), yuan(100_000));
    assert_eq!(label_of(&rt, "account/picture").as_deref(), Some("138****1234"));
    assert_eq!(host_of(&rt).window_models(entrypoints::id_of(&rt)).send_block, None);
    let runs = |rt: &Runtime<WindowShell>| host_of(rt).cloud_snapshot().unwrap().pending;
    assert_eq!(runs(&rt), []);
    let blocked = ModerationVerdict::BlockedByModeration {
        source: ContentBlockSource::LocalKeywords,
        category_code: Some(String::from("prohibited_gambling")),
    };
    assert_eq!(host_of(&rt).moderate_text("一个合成词", None), blocked, "the keywords were read too");

    // A task is kept as soon as the cloud took it, and whoever looks at the account has it followed to its end.
    cloud.answer(CloudRoute::JobDispatch, accepted("job_fixture1"));
    let answered = submit(host_of(&rt), dispatch_call());
    refresh(&mut rt);
    assert!(matches!(answered.recv().unwrap(), Ok(DispatchOutcome::Accepted { .. })));
    let kept: Vec<_> = runs(&rt).iter().map(|run| run.state.job().cloned()).collect();
    assert_eq!(kept, [Some(job("job_fixture1"))]);
    cloud.answer(CloudRoute::AccountStatus, status_with(0));
    cloud.answer(CloudRoute::AccountOverview, overview_with(0));
    cloud.answer(CloudRoute::JobStatus, sample(JOB_STATUS, |_| ()));
    look_at_account_again(&mut rt);
    assert_eq!(balance(&rt), yuan(0));
    assert_eq!(runs(&rt), [], "it has ended");
    assert_eq!(notice(&rt), None);
    assert!(element(&rt, "account/top-up").is_some(), "an empty wallet can still be opened");

    // Without an answer the page keeps what it knew.
    cloud.answer(CloudRoute::AccountOverview, no_answer());
    look_at_account_again(&mut rt);
    assert_eq!((notice(&rt), balance(&rt)), (None, yuan(0)));
}

#[test]
fn what_account_a_asked_for_never_reaches_account_b() {
    let root = TempRoot::new("w1-late", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let website = Arc::new(Website::default());
    let mut rt = signed_in(&composition, &website, false);
    let cloud = Arc::clone(&website.cloud);
    let epoch_a = host_of(&rt).account_snapshot().unwrap().epoch;

    // A dispatch of account a is with the cloud, and another one and a look at the page wait behind it, while
    // the user switches to account b.
    let gate = cloud.hold(CloudRoute::JobDispatch);
    let late = submit(host_of(&rt), dispatch_call());
    gate.wait_entered(1);
    let queued = submit(host_of(&rt), dispatch_call());
    reopen_account(&mut rt);
    website.browser.will_grant(grant("b", Edition::Cn, None));
    start_sign_in(&mut rt, OTHER_ACCOUNT);
    let (_, nonce, _) = website.browser.last_authorized();
    let link = format!("codepuppy://auth/callback?state={nonce}&code=code-b");
    assert_eq!(host_of(&rt).ingest_deep_link(&link).unwrap(), LinkOutcome::SignedIn { stored: true });
    cloud.answer(CloudRoute::JobDispatch, accepted("job_of_a"));
    cloud.answer(CloudRoute::AccountStatus, status_with(700));
    cloud.answer(CloudRoute::AccountOverview, overview_with(700));
    gate.open();
    refresh(&mut rt);

    assert!(matches!(late.recv().unwrap(), Ok(DispatchOutcome::DiscardedStaleEpoch { .. })));
    let stale = codepuppy_desktop::HostError::Cloud(codepuppy_cloud::DomainError::StaleEpoch);
    assert_eq!(queued.recv().unwrap(), Err(stale), "work that had not started is not account b's");
    assert_eq!(cloud.sent(CloudRoute::JobDispatch).len(), 1, "nor sent");
    assert_eq!(gate.overstayed(), 0);
    let now = host_of(&rt).account_snapshot().unwrap();
    let (epoch_b, account_b) = (now.epoch, now.account);
    assert!(epoch_b > epoch_a);
    let asked: Vec<_> = cloud.sent(CloudRoute::AccountStatus).iter().map(DirectCloudHttpRequest::epoch).collect();
    assert_eq!(asked, vec![epoch_a, epoch_b], "the look of account a was never sent");
    assert_eq!(balance(&rt), yuan(700), "account b shows its own balance");
    let runs = host_of(&rt).cloud_snapshot().unwrap().pending;
    let is_of_a = |run: &codepuppy_cloud::PendingRun| Some(&run.account) != account_b.as_ref() && run.job().is_some();
    assert!(runs.iter().all(is_of_a) && runs.len() == 1, "it waits for account a: {runs:?}");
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

/// The archive and a search are refused at once, for the credentials of the account ended together. The issuer takes
/// the refresh credential both would ask with once.
#[test]
fn two_uses_that_are_refused_at_once_share_one_renewal_and_each_gets_its_answer() {
    let root = TempRoot::new("w1-two-uses", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let website = Arc::new(Website { archives: true, ..Website::default() });
    let rt = signed_in(&composition, &website, false);
    let (host, cloud) = (host_of(&rt), Arc::clone(&website.cloud));
    cloud.always(CloudRoute::ArchiveKeywords, sample(KEYWORDS, |_| ()));
    cloud.always(CloudRoute::WebSearch, Ok(CloudAnswer::Body(b"{}".to_vec())));

    for renewal in 1..=2 {
        cloud.state.lock().unwrap().refused = 0;
        cloud.expire();
        let (answer, answered) = channel();
        host.sync_moderation_keywords(move |read| answer.send(read.is_ok()).unwrap());
        let searched = host.cloud_dispatch(&CloudToolCall::new(FirstPartyCloudTool::WebSearch, b"{}".to_vec()));
        host.flush_background();
        let shown = website.renewed.lock().unwrap().clone();
        assert_eq!(shown, ["a-refresh", "a2-refresh"][..renewal], "each of them once");
        assert!(matches!(searched, Ok(DispatchOutcome::Answered { .. })), "{searched:?}");
        assert!(answered.recv().unwrap(), "the archive was read");
        assert_eq!(host.account_snapshot().unwrap().auth_state, AuthState::SignedIn);
    }
}

/// The cloud can be asked for something that takes long, a file on a slow line say, and more of it waits behind that.
/// The turns that run meanwhile need credentials, so their renewal waits for none of it.
#[test]
fn a_renewal_that_is_due_waits_for_nothing_the_cloud_is_asked() {
    let root = TempRoot::new("w1-slow-cloud", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let website = Arc::new(Website::default());
    let (mut outside, clock) = (outside(&website, StartOrder::BeforeFirstFrame, false), support::clock());
    outside.clock = clock.clone();
    let host = composition.desktop_host(signed_out_config(), outside);
    let rt = signed_in_at(&host, &website);
    let issuer = Arc::new(StepGate::default());
    issuer.open();
    *website.held_renewal.lock().unwrap() = Some(issuer);

    let slow = website.cloud.hold(CloudRoute::JobDispatch);
    let asked = [submit(&host, dispatch_call()), submit(&host, dispatch_call())];
    slow.wait_entered(1);
    clock.advance_millis(56 * 60_000);
    host.poll_background();
    let until = std::time::Instant::now() + StepGate::PATIENCE;
    while token(&host) != "a2-model.invoke" {
        assert!(std::time::Instant::now() < until, "the turns go on with {}", token(&host));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(asked.iter().all(|answer| answer.try_recv().is_err()), "the cloud has said nothing yet");
    slow.open();
    host.flush_background();
    assert_eq!(slow.overstayed(), 0);
    drop(rt);
}

/// The user signs out, or in to another account, while the issuer still thinks about a renewal. Whatever it answers
/// then, new credentials or none, is about somebody who left: nothing of it is held, stored or used.
#[test]
fn a_renewal_that_is_answered_after_the_user_left_changes_nothing() {
    for (switches, is_refused) in [(false, false), (false, true), (true, false), (true, true)] {
        let what = format!("another account: {switches}, refused: {is_refused}");
        let root = TempRoot::new("w1-late-renewal", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let stored = || fs::read(composition.layout.path(LayoutKey::Auth)).ok();
        let website = Arc::new(Website::default());
        let mut rt = signed_in(&composition, &website, false);
        let cloud = Arc::clone(&website.cloud);
        let gate = Arc::new(StepGate::default());
        *website.held_renewal.lock().unwrap() = Some(Arc::clone(&gate));
        if is_refused {
            website.renewed.lock().unwrap().push(String::from("a-refresh"));
        }
        cloud.expire();
        let asked = submit(host_of(&rt), dispatch_call());
        gate.wait_entered(1);
        cloud.state.lock().unwrap().expired = false;

        let who = if switches {
            reopen_account(&mut rt);
            website.browser.will_grant(grant("b", Edition::Cn, None));
            start_sign_in(&mut rt, OTHER_ACCOUNT);
            let (_, nonce, _) = website.browser.last_authorized();
            let link = format!("codepuppy://auth/callback?state={nonce}&code=code-b");
            assert_eq!(host_of(&rt).ingest_deep_link(&link).unwrap(), LinkOutcome::SignedIn { stored: true });
            (AuthState::SignedIn, Some(String::from("acct_b")))
        } else {
            let (window, epoch) = (rt.state.window(), host_of(&rt).account_snapshot().unwrap().epoch);
            host_of(&rt).account_action(window, feature_account::FeatureAction::SignOut { epoch }).unwrap();
            (AuthState::SignedOut, None)
        };
        let is_in = |host: &DesktopHost| {
            let account = host.account_snapshot().unwrap();
            (account.auth_state, account.account.map(|account| account.as_str().to_owned()))
        };
        assert_eq!(is_in(host_of(&rt)), who, "{what}");
        let before = stored();
        assert_eq!(before.is_some(), switches, "{what}");

        gate.open();
        refresh(&mut rt);
        assert_eq!(gate.overstayed(), 0);
        assert_eq!(is_in(host_of(&rt)), who, "{what}");
        assert_eq!(stored(), before, "{what}");
        assert_eq!(website.renewed.lock().unwrap().last().unwrap(), "a-refresh");
        assert_eq!(cloud.sent(CloudRoute::JobDispatch).len(), 1, "{what}: it is not sent again for anybody");
        assert!(!matches!(asked.recv().unwrap(), Ok(DispatchOutcome::Accepted { .. })), "{what}");
        if switches {
            assert_eq!(token(host_of(&rt)), "b-model.invoke", "{what}");
        }
        drop(rt);
        let next = connected(&composition, &website, StartOrder::BeforeFirstFrame, false);
        assert_eq!(is_in(&next), who, "{what}, in the next run");
    }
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
    cloud.always(CloudRoute::AccountOverview, overview_with(5_000));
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
    assert_eq!(balance(&rt), yuan(5_000), "a restored sign-in is read too");
    assert_eq!(host_of(&rt).cloud_snapshot().unwrap().pending, [], "the job has ended");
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
    cloud.answer(CloudRoute::AccountStatus, status_with(1));
    look_at_account_again(&mut rt);
    assert_eq!(cloud.lookups(), looked_up + 1);
    let runs = host_of(&rt).cloud_snapshot().unwrap().pending;
    assert_eq!(runs.iter().map(|run| run.state.job().cloned()).collect::<Vec<_>>(), [Some(job("job_found"))]);
    assert_eq!(cloud.sent(CloudRoute::JobDispatch).len(), 1, "one charge, no second send");
}

/// A question a model asks about a clip of its project, as the engine puts it on the pipe: the clip
/// goes to the cloud once, and the answer comes back over the same pipe.
#[test]
fn an_engine_asks_about_a_clip_over_the_pipe_and_is_told_what_is_said_in_it() {
    // A real clip of 40 ms (`platform-sample.provenance.json`).
    const CLIP: &[u8] = include_bytes!("../samples/platform-sample.mp4");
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

/// The connection to the cloud as it takes a file along: half of it has left, and there it stands until the cloud
/// goes on.
struct Uplink {
    cloud: Arc<Cloud>,
    files: Arc<dyn UploadSourcePort>,
}

impl CloudTransportPort for Uplink {
    fn send(&self, request: &DirectCloudHttpRequest) -> Sent {
        for upload in request.uploads() {
            let file = self.files.file(&upload.digest).unwrap();
            self.files.left(&upload.digest, file.len() / 2);
        }
        self.cloud.send(request)
    }

    fn reconcile_by_request_id(&self, epoch: AccountEpoch, request: &RequestId) -> ReconcileFinding {
        self.cloud.reconcile_by_request_id(epoch, request)
    }
}

/// A question about a part of a video, as the engine puts it on the pipe. The part takes a while to get to the cloud: the
/// engine is told at once that it goes, how much of it has left whenever it asks, and what came of it by the same id. A
/// cloud that refuses it then says so in its own words, as it does before anything was told.
#[test]
fn an_engine_hears_how_much_of_a_clip_has_left_and_then_what_came_of_it() {
    const CLIP: &[u8] = include_bytes!("../samples/platform-sample.mp4");
    let refused = CloudFailure::PaymentRequired { code: None };
    let running = json!({ "progress": { "phase": "understanding", "completed": 0, "total": 1, "unit": "items" } });
    for (answer, came_to) in [
        (accepted("job_part"), running),
        (Err(MutationFailure::definite(refused)), json!({ "error": "payment-required" })),
    ] {
        let root = TempRoot::new("w1-part", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let website = Arc::new(Website::default());
        let mut environment = outside(&website, StartOrder::BeforeFirstFrame, false);
        let (cloud, files) = (Arc::clone(&website.cloud), Arc::clone(&environment.uploads));
        environment.cloud_transport = Some(Arc::new(Uplink { cloud: Arc::clone(&cloud), files }));
        let host = composition.desktop_host(signed_out_config(), environment);
        host.answer_launches(root.claim()).unwrap();
        let rt = signed_in_at(&host, &website);
        let host = host_of(&rt);
        let cuts = composition.layout.path(LayoutKey::ConnectorRuntime).join("first-party-cache/video");
        fs::create_dir_all(&cuts).unwrap();
        fs::write(cuts.join("part.mp4"), CLIP).unwrap();
        // `VideoCloudRequest` as `cloud_video_understand` of `packages/ext/src/video-understanding.ts` sends it.
        let ask = |request_id: u64, action: Value| {
            let mut message = json!({
                "type": "codepuppy.video.understand", "id": request_id,
                "call": { "directory": "/work", "sessionID": "ses_1", "agent": "build", "callID": "call_1", "messageID": "msg_1" },
            });
            message.as_object_mut().unwrap().extend(action.as_object().unwrap().clone());
            let control = InboundControl {
                generation: EngineGeneration::new(1),
                request_id,
                kind: String::from("codepuppy.video.understand"),
                payload: json!({
                    "v": 1, "generation": 1, "requestId": request_id, "kind": "codepuppy.video.understand",
                    "message": message,
                })
                .to_string()
                .into_bytes(),
            };
            let asked = decode_inbound(&control).expect("the host serves this tool");
            match host.sidecar_answers().answer(&engine_of(host), &asked.message) {
                Some(HostReply::VideoUnderstand(VideoUnderstandReply::Known { request_id, state, .. })) => {
                    (request_id, serde_json::from_str::<Value>(&state.to_json_text()).unwrap())
                }
                Some(HostReply::VideoUnderstand(VideoUnderstandReply::Failed { error, .. })) => {
                    (String::new(), json!({ "error": error }))
                }
                other => panic!("{other:?}"),
            }
        };
        let goes_out = cloud.hold(CloudRoute::VideoUnderstand);
        cloud.answer(CloudRoute::VideoUnderstand, answer);
        let start = json!({ "action": "start", "request": {
            "sourceId": "a".repeat(64),
            "input": {
                "schema_version": 1, "question": "what is said?", "model": "qwen3-vl",
                "source_range": { "start_ms": 0, "end_ms": 40 },
            },
            "clip": {
                "relativePath": "part.mp4", "sha256": Sha256Digest::hash_bytes(CLIP).to_string(), "bytes": CLIP.len(),
                "mime": "video/mp4",
            },
            "sensitivity": { "originalName": "speech.mp4" },
        } });
        let (id, told) = ask(1, start);
        assert_eq!((&told["progress"]["phase"], &told["progress"]["total"]), (&json!("uploading"), &json!(CLIP.len())));
        goes_out.wait_entered(1);
        assert_eq!(goes_out.overstayed(), 0, "it was told while the clip was on its way");
        let query = |request_id: u64| ask(request_id, json!({ "action": "query", "requestId": id }));
        let half = json!({ "progress": {
            "phase": "uploading", "completed": CLIP.len() / 2, "total": CLIP.len(), "unit": "bytes",
        } });
        assert_eq!(query(2), (id.clone(), half));
        goes_out.open();
        let until = Instant::now() + StepGate::PATIENCE;
        let mut said = query(3).1;
        while said["progress"]["phase"] == "uploading" {
            assert!(Instant::now() < until, "{said}");
            std::thread::yield_now();
            said = query(4).1;
        }
        assert_eq!(said, came_to);
        assert_eq!(cloud.sent(CloudRoute::VideoUnderstand).len(), 1, "the clip was paid for once");
    }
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
    let host = composition.desktop_host(signed_out_config(), environment);
    host.answer_launches(root.claim()).unwrap();
    let rt = signed_in_at(&host, &website);
    let host = host_of(&rt);
    let id = AutomationId::new("nightly").unwrap();
    let task = AutomationTask {
        id: id.clone(),
        name: String::from("review"),
        prompt: String::from("review the changes"),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        catch_up: CatchUpPolicy::SkipMissed,
        anchor,
        next_due: None,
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
    look();
    assert_eq!(run().phase, RunPhase::Succeeded { report });
    assert_eq!(inbox.execution_count(), 1);

    // The user goes on in its chat: what is started there is no part of a run that is over.
    website.cloud.answer(CloudRoute::JobDispatch, accepted("job_by_hand"));
    ask(CloudCallTool::CloudDispatch, staged.session_id.as_str(), r#"{"kind":"research"}"#);
    look();
    assert_eq!(run().cloud_jobs, [linked(CloudJobState::Completed)]);
}

#[test]
fn the_wallet_opens_for_the_account_and_says_when_it_cannot_be_shown() {
    let (unavailable, unreachable) = (Message::AccountWalletUnavailable, Message::AccountUnreachable);
    let cases = [
        ("the website is offline", true, Some(0), Some(0), Some(unreachable)),
        ("there is nothing to draw it", false, None, None, Some(unavailable)),
        ("opened", false, Some(0), Some(1), None),
    ];
    let start = |website: Website, wallet: bool| {
        let root = TempRoot::new("w1-wallet", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let website = Arc::new(website);
        let mut rt = signed_in(&composition, &website, wallet);
        press(&mut rt, "account/top-up");
        (root, website, rt)
    };
    for (case, offline, pages, opened, said) in cases {
        let (_root, website, rt) = start(Website { offline, pages: Mutex::new(pages), ..Website::default() }, true);
        assert_eq!(*website.wallets.lock().unwrap(), ["a-refresh"], "{case}");
        assert_eq!(*website.pages.lock().unwrap(), opened, "{case}");
        assert_eq!(notice(&rt), None, "{case}: it is said in the window of the wallet");
        let mut wallet = host_of(&rt).open_wallet().unwrap().headless(Env::new(false, 2.0));
        wallet.frame(0.0);
        let words = said.map(|said| I18nCatalog::new(codepuppy_ui::Locale::EnUs).text(said).to_owned());
        let drawn = wallet.elements().into_iter().find_map(|info| info.text);
        assert_eq!(drawn, words, "{case}");
        // What its page is called is the name of the window.
        let title = wallet.host.window_title.current();
        assert_eq!(title == Some(WALLET_TITLE), said.is_none(), "{case}: {title:?}");
    }
    // Where no page can be shown at all none is asked for, and no window opens for it.
    let (_root, website, rt) = start(Website { pages: Mutex::new(Some(0)), ..Website::default() }, false);
    assert_eq!(notice(&rt), Some(HostNotice::Says(unavailable)));
    assert_eq!((website.wallets.lock().unwrap().len(), host_of(&rt).open_wallet().is_none()), (0, true));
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
    // It is kept as the platform sent it, for that account, and nothing beside it.
    let kept = || fs::read(composition.layout.path(LayoutKey::LiveModels)).unwrap();
    let kept_for = |tag: &str, catalog: Option<&[&str]>| {
        let account = policy_account(&grant(tag, Edition::Cn, None).identity.account_id).unwrap();
        KeptOffer::file(Some(account.key()), catalog.map(platform_catalog).as_deref()).unwrap()
    };
    assert_eq!(kept(), kept_for("a", Some(&[flash])));

    // The next read is refused for its credential: it is renewed once and the read repeated.
    website
        .catalogs
        .lock()
        .unwrap()
        .extend([Err(CatalogFetchError::Unauthorized), Ok(platform_catalog(&[flash, pro]))]);
    website.cloud.state.lock().unwrap().refused = 2;
    website.cloud.answer(CloudRoute::AccountStatus, status_with(1));
    look_at_account_again(&mut rt);
    assert_eq!(offered(host_of(&rt)), [flash, pro]);
    assert_eq!(*website.renewed.lock().unwrap(), vec![String::from("a-refresh")]);
    assert_eq!(kept(), kept_for("a", Some(&[flash, pro])));

    // No answer, and one this build does not read, keep the catalog in use.
    for answer in [Err(CatalogFetchError::Unavailable), Ok(b"{}".to_vec())] {
        website.catalogs.lock().unwrap().push_back(answer);
        website.cloud.answer(CloudRoute::AccountStatus, status_with(1));
        look_at_account_again(&mut rt);
        assert_eq!(offered(host_of(&rt)), [flash, pro]);
        assert_eq!(notice(&rt), None);
        assert_eq!(kept(), kept_for("a", Some(&[flash, pro])), "only a catalog this build reads replaces the kept one");
    }

    // The answer for account a that arrives after a switch to account b is dropped.
    let gate = Arc::new(StepGate::default());
    *website.held_catalog.lock().unwrap() = Some(Arc::clone(&gate));
    website.catalogs.lock().unwrap().push_back(Ok(platform_catalog(&[flash])));
    website.cloud.answer(CloudRoute::AccountStatus, status_with(1));
    reopen_account(&mut rt);
    let deadline = std::time::Instant::now() + StepGate::PATIENCE;
    while gate.entered() == 0 {
        assert!(std::time::Instant::now() < deadline, "the catalog was not asked for");
        host_of(&rt).poll_background();
        std::thread::yield_now();
    }
    let epoch_a = host_of(&rt).account_snapshot().unwrap().epoch;
    website.browser.will_grant(grant("b", Edition::Cn, None));
    start_sign_in(&mut rt, OTHER_ACCOUNT);
    let (_, nonce, _) = website.browser.last_authorized();
    let link = format!("codepuppy://auth/callback?state={nonce}&code=code-b");
    assert_eq!(host_of(&rt).ingest_deep_link(&link).unwrap(), LinkOutcome::SignedIn { stored: true });
    *website.held_catalog.lock().unwrap() = None;
    gate.open();
    refresh(&mut rt);
    assert_eq!(offered(host_of(&rt)), Vec::<String>::new(), "nor is what account a was offered before");
    host_of(&rt).flush_background();
    assert_eq!(kept(), kept_for("b", None), "nor is either kept for the next start");
    assert_eq!(website.catalogs_for.lock().unwrap().last(), Some(&epoch_a), "a dead network is not asked again");
}

/// What the platform offered an account is there at the next start before the platform answered, for that account and
/// for nobody else, whether it was signed in all along or comes back. While nobody is signed in it is there to look at.
#[test]
fn the_kept_catalog_is_that_of_the_account_it_was_sent_for_and_of_nobody_else() {
    const OFFER: [&str; 2] = ["deepseek-v4-flash", "deepseek-v4-pro"];
    let nothing = Vec::<String>::new();
    let listed = |host: &DesktopHost| {
        let models = host.models_snapshot().choices.into_iter();
        let platform = models.filter(|choice| choice.key.source == ModelSource::Platform);
        platform.map(|choice| choice.key.model_id.as_str().to_owned()).collect::<Vec<_>>()
    };
    for next in ["a", "b"] {
        let root = TempRoot::new("w1-kept-catalog", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let website = Arc::new(Website::default());
        website.catalogs.lock().unwrap().push_back(Ok(platform_catalog(&OFFER)));
        drop(signed_in(&composition, &website, false));
        // From here on the platform does not answer.
        let started = || {
            let website = Arc::new(Website::default());
            (connected(&composition, &website, StartOrder::BeforeFirstFrame, false), website)
        };
        let (host, _) = started();
        assert_eq!(listed(&host), OFFER, "it stayed signed in");
        let mut rt = runtime(host.open_window(Surface::Account), false);
        sign_out_by_menu(&mut rt);
        drop((rt, host));

        let (host, website) = started();
        assert_eq!(listed(&host), OFFER, "nobody is signed in");
        let mut rt = runtime(host.open_window(Surface::Account), false);
        website.browser.will_grant(grant(next, Edition::Cn, None));
        website.cloud.answer(CloudRoute::AccountStatus, status_with(100_000));
        browser_sign_in(&mut rt, &website.browser, "account/sign-in", "code");
        let offer = if next == "a" { OFFER.map(str::to_owned).to_vec() } else { nothing.clone() };
        assert_eq!(listed(&host), offer, "{next} signed in");
        host.flush_background();
        // The next start shows what is kept before it knows who is signed in.
        let kept = fs::read_to_string(composition.layout.path(LayoutKey::LiveModels)).unwrap();
        assert_eq!(OFFER.map(|model| kept.contains(model)), [next == "a"; 2], "{next}: {kept}");
        assert!(!kept.contains("acct_"), "the id is personal");
        drop((rt, host));
        // Without a list it is what the engine registered.
        let offer = if next == "a" { offer } else { vec![String::from("fable")] };
        assert_eq!(listed(&started().0), offer, "{next} at the start after that");
    }
}

/// Once the data root was emptied nothing says any more who was signed in: neither where the services of that
/// account were found nor which models it was offered. A credentials clear leaves both, as a sign-out does.
#[test]
fn a_data_clear_forgets_where_the_account_was_served_and_what_it_was_offered() {
    for level in [ClearLevel::Credentials, ClearLevel::Data] {
        let root = TempRoot::new("w1-traces", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let website = Arc::new(Website::default());
        website.catalogs.lock().unwrap().push_back(Ok(platform_catalog(&["deepseek-v4-flash"])));
        let host = connected(&composition, &website, StartOrder::BeforeFirstFrame, false);
        let known = |host: &DesktopHost| {
            let models = host.models_snapshot().choices.into_iter();
            let platform = models.filter(|choice| choice.key.source == ModelSource::Platform);
            let names: Vec<_> = platform.map(|choice| choice.key.model_id.as_str().to_owned()).collect();
            (host.resolve_endpoints().unwrap(), names)
        };
        let first = known(&host);
        let mut rt = runtime(host.open_window(Surface::Account), false);
        website.browser.will_grant(grant("a", Edition::Cn, Some(found())));
        website.cloud.answer(CloudRoute::AccountStatus, status_with(100_000));
        website.cloud.answer(CloudRoute::ArchiveKeywords, sample(KEYWORDS, |_| ()));
        browser_sign_in(&mut rt, &website.browser, "account/sign-in", "code-a");
        let of_account = known(host_of(&rt));
        assert_eq!(of_account.0.source, EndpointSource::Discovery);
        assert!(first.0 != of_account.0 && first.1 != of_account.1, "{first:?} {of_account:?}");

        host.clear_as_asked(rt.state.window(), level).unwrap();
        let deadline = std::time::Instant::now() + StepGate::PATIENCE;
        while !matches!(host.clear_phase(), ClearPhase::Completed { .. } | ClearPhase::Aborted { .. }) {
            assert!(std::time::Instant::now() < deadline, "{:?}", host.clear_phase());
            host.poll_background();
            std::thread::yield_now();
        }
        host.flush_background();
        assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
        assert_eq!(host.account_snapshot().unwrap().auth_state, AuthState::SignedOut);
        assert_eq!(known(&host), if level == ClearLevel::Data { first } else { of_account });
    }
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
    assert_eq!(notice(&rt), Some(HostNotice::Says(Message::AccountNotKeptKeychain)));
    assert!(!composition.layout.path(LayoutKey::Auth).exists());

    // Switching from an already-persisted account A to account B while the key store is locked keeps B in memory
    // for this run and ends A on disk so unlocking and restarting never brings A back.
    let switch_root = TempRoot::new("w1-unsealed-switch", BuildChannel::Dev);
    let locked_flag = Arc::new(AtomicBool::new(true));
    struct SharedLockable(Arc<AtomicBool>);
    impl CredentialSealer for SharedLockable {
        fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
            if !self.0.load(Ordering::SeqCst) {
                return Err(SealError::Unavailable);
            }
            ReversibleSealer.seal(plaintext)
        }
        fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
            if !self.0.load(Ordering::SeqCst) {
                return Err(SealError::Unavailable);
            }
            ReversibleSealer.open(sealed)
        }
    }
    let shared: Arc<dyn CredentialSealer> = Arc::new(SharedLockable(Arc::clone(&locked_flag)));
    let switch_comp =
        compose_with_sealer(&switch_root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot, Arc::clone(&shared))
            .unwrap()
            .with_package_sealer(shared);
    write_engine_models(&switch_comp, &[(PLATFORM, "fable")]);
    let switch_web = Arc::new(Website::default());
    let mut rt = signed_in(&switch_comp, &switch_web, false);
    assert!(switch_comp.layout.path(LayoutKey::Auth).exists());
    locked_flag.store(false, Ordering::SeqCst);
    switch_web.browser.will_grant(grant("b", Edition::Cn, None));
    let epoch = host_of(&rt).account_snapshot().unwrap().epoch;
    host_of(&rt).account_action(rt.state.window(), feature_account::FeatureAction::Reauthenticate { epoch }).unwrap();
    let (_, nonce_b, _) = switch_web.browser.last_authorized();
    let link_b = format!("codepuppy://auth/callback?state={nonce_b}&code=code-b");
    assert_eq!(host_of(&rt).ingest_deep_link(&link_b).unwrap(), LinkOutcome::SignedIn { stored: false });
    refresh(&mut rt);
    assert_eq!(notice(&rt), Some(HostNotice::Says(Message::AccountNotKeptKeychain)));
    assert_eq!(
        host_of(&rt).account_snapshot().unwrap().account.map(|id| id.as_str().to_owned()),
        Some(String::from("acct_b"))
    );
    drop(rt);
    locked_flag.store(true, Ordering::SeqCst);
    let restarted = connected(&switch_comp, &switch_web, StartOrder::BeforeFirstFrame, false);
    let snap = restarted.account_snapshot().unwrap();
    assert_eq!((snap.auth_state, snap.account), (AuthState::SignedOut, None));
}

/// Another program holds the folder of the credentials when the user signs out, a backup say: the stored sign-in
/// stays there, and no later run takes it up. The user is told, and it goes as soon as it can.
#[cfg(unix)]
#[test]
fn who_signed_out_stays_signed_out_in_later_runs_although_the_stored_sign_in_could_not_be_removed() {
    use std::os::unix::fs::PermissionsExt;
    let root = TempRoot::new("w1-signed-out", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let stored = composition.layout.path(LayoutKey::Auth).to_path_buf();
    let hold = |is_held| {
        let mode = if is_held { 0o500 } else { 0o700 };
        fs::set_permissions(stored.parent().unwrap(), fs::Permissions::from_mode(mode)).unwrap();
    };
    let is_in = |host: &DesktopHost| {
        let account = host.account_snapshot().unwrap();
        (account.auth_state, account.account.map(|account| account.as_str().to_owned()))
    };
    let out = (AuthState::SignedOut, None);

    let mut rt = signed_in(&composition, &Arc::new(Website::default()), false);
    assert!(stored.exists());
    hold(true);
    let window = rt.state.window();
    let epoch = host_of(&rt).account_snapshot().unwrap().epoch;
    let pressed = host_of(&rt).account_action(window, feature_account::FeatureAction::SignOut { epoch });
    refresh(&mut rt);
    assert_eq!(is_in(host_of(&rt)), out);
    assert!(stored.exists());
    let said = codepuppy_desktop::HostError::OperationRefused(Message::AccountSignInLeft);
    assert_eq!(pressed, Err(said));
    drop(rt);

    // The next start finds it held still, and the one after it does not.
    for is_held in [true, false] {
        hold(is_held);
        let host = connected(&composition, &Arc::new(Website::default()), StartOrder::AfterFirstFrame, false);
        let _rt = runtime(host.open_window(Surface::Account), false);
        host.poll_background();
        host.flush_background();
        assert_eq!(is_in(&host), out, "held: {is_held}");
        assert_eq!(stored.exists(), is_held);
    }

    // Whoever signs in then is signed in in the next run.
    drop(signed_in(&composition, &Arc::new(Website::default()), false));
    let host = connected(&composition, &Arc::new(Website::default()), StartOrder::BeforeFirstFrame, false);
    assert_eq!(is_in(&host), (AuthState::SignedIn, Some(String::from("acct_a"))));
}

/// What says that the stored sign-in is over cannot be read as the application starts: it is closed just then, or
/// damaged. Nobody is signed in again by that. The page says that the sign-in cannot be read, and nothing of it goes
/// before it is known what became of it.
#[cfg(unix)]
#[test]
fn who_signed_out_is_not_signed_in_again_by_a_start_that_cannot_read_that() {
    use std::os::unix::fs::PermissionsExt;
    let root = TempRoot::new("w1-signed-out-unread", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let stored = composition.layout.path(LayoutKey::Auth).to_path_buf();
    let note = composition.layout.path(LayoutKey::State).join("signed-out.json");
    let allow = |path: &std::path::Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    let start = || {
        let host = connected(&composition, &Arc::new(Website::default()), StartOrder::AfterFirstFrame, false);
        let rt = runtime(host.open_window(Surface::Account), false);
        host.poll_background();
        host.flush_background();
        let account = host.account_snapshot().unwrap();
        drop(rt);
        (account.auth_state, account.account, host.unreadable_credentials())
    };

    let rt = signed_in(&composition, &Arc::new(Website::default()), false);
    allow(stored.parent().unwrap(), 0o500);
    let epoch = host_of(&rt).account_snapshot().unwrap().epoch;
    let pressed = host_of(&rt).account_action(rt.state.window(), feature_account::FeatureAction::SignOut { epoch });
    assert_eq!(pressed, Err(codepuppy_desktop::HostError::OperationRefused(Message::AccountSignInLeft)));
    drop(rt);
    allow(stored.parent().unwrap(), 0o700);
    let (sign_in, says) = (fs::read(&stored).unwrap(), fs::read(&note).unwrap());

    let out = |unreadable: &[LayoutKey]| (AuthState::SignedOut, None, unreadable.to_vec());
    allow(&note, 0o000);
    assert_eq!(start(), out(&[LayoutKey::Auth]), "it is closed");
    allow(&note, 0o600);
    fs::write(&note, b"{").unwrap();
    assert_eq!(start(), out(&[LayoutKey::Auth]), "it is damaged");
    assert_eq!((fs::read(&stored).unwrap(), fs::read(&note).unwrap()), (sign_in, b"{".to_vec()));

    fs::write(&note, says).unwrap();
    assert_eq!(start(), out(&[]));
    assert!(!stored.exists(), "it is known to be over, so it is gone");
}

/// The stored sign-in cannot be read as the application starts, and the user clears the credentials. The file stays where
/// it is: nothing can be removed there, or the application ended before that. Once all of it can be read again nobody is
/// signed in by it, however many sign-ins there were before it, and be it that what says so can be read last. Whoever
/// signs in after the clear stays signed in.
#[cfg(unix)]
#[test]
fn a_sign_in_that_was_cleared_unread_is_over_and_a_later_one_is_not() {
    use std::os::unix::fs::PermissionsExt;
    let allow = |path: &std::path::Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    let is_in = |rt: &Runtime<WindowShell>| host_of(rt).account_snapshot().unwrap().auth_state;
    let mut seen = Vec::new();
    // Only the file is closed, or nobody can even see it.
    for folder_is in [0o500, 0o000] {
        let root = TempRoot::new("w1-cleared-unread", BuildChannel::Dev);
        let composition = sealed_composition(&root);
        let stored = composition.layout.path(LayoutKey::Auth).to_path_buf();
        let note = composition.layout.path(LayoutKey::State).join("signed-out.json");
        let start = || {
            let host = connected(&composition, &Arc::new(Website::default()), StartOrder::AfterFirstFrame, false);
            let rt = runtime(host.open_window(Surface::Account), false);
            host.poll_background();
            host.flush_background();
            rt
        };
        let website = Arc::new(Website::default());
        let mut rt = signed_in(&composition, &website, false);
        for _ in 0..2 {
            let epoch = host_of(&rt).account_snapshot().unwrap().epoch;
            let sign_out = feature_account::FeatureAction::SignOut { epoch };
            host_of(&rt).account_action(rt.state.window(), sign_out).unwrap();
            refresh(&mut rt);
            website.browser.will_grant(grant("a", Edition::Cn, None));
            browser_sign_in(&mut rt, &website.browser, "account/sign-in", "code-again");
        }
        drop(rt);

        allow(&stored, 0o000);
        allow(stored.parent().unwrap(), folder_is);
        let rt = start();
        host_of(&rt).clear_as_asked(rt.state.window(), ClearLevel::Credentials).unwrap();
        production::poll_until(host_of(&rt), "the clear", |host| {
            matches!(host.clear_phase(), ClearPhase::Completed { .. } | ClearPhase::Aborted { .. })
        });
        drop(rt);
        allow(stored.parent().unwrap(), 0o700);
        allow(&stored, 0o600);

        allow(&note, 0o000);
        let unsaid = is_in(&start());
        allow(&note, 0o600);
        let said = (is_in(&start()), stored.exists());
        let later = (said.0 == AuthState::SignedOut).then(|| {
            drop(signed_in(&composition, &Arc::new(Website::default()), false));
            is_in(&start())
        });
        seen.push((unsaid, said, later));
    }
    let right = (AuthState::SignedOut, (AuthState::SignedOut, false), Some(AuthState::SignedIn));
    assert_eq!(seen, [right, right]);
}

/// The same with everything cleared: what says that the sign-in is over goes no sooner than the sign-in, so the
/// application may end wherever the clear is.
#[cfg(unix)]
#[test]
fn who_cleared_everything_is_signed_out_in_later_runs_although_the_stored_sign_in_could_not_be_removed() {
    use std::os::unix::fs::PermissionsExt;
    let root = TempRoot::new("w1-cleared-out", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let stored = composition.layout.path(LayoutKey::Auth).to_path_buf();
    let hold = |mode| fs::set_permissions(stored.parent().unwrap(), fs::Permissions::from_mode(mode)).unwrap();
    let is_in = |host: &DesktopHost| {
        let account = host.account_snapshot().unwrap();
        (account.auth_state, account.account.map(|account| account.as_str().to_owned()))
    };
    let out = (AuthState::SignedOut, None);

    let rt = signed_in(&composition, &Arc::new(Website::default()), false);
    hold(0o500);
    host_of(&rt).clear_as_asked(rt.state.window(), ClearLevel::Data).unwrap();
    // The application ends after the files went and before it heard of that.
    let deadline = std::time::Instant::now() + StepGate::PATIENCE;
    while !(matches!(host_of(&rt).clear_phase(), ClearPhase::Wiping { .. })
        && host_of(&rt).runtime_diagnostics().lane_loads()["engine"].unread == 1)
    {
        assert!(std::time::Instant::now() < deadline, "{:?}", host_of(&rt).clear_phase());
        if !matches!(host_of(&rt).clear_phase(), ClearPhase::Wiping { .. }) {
            host_of(&rt).poll_background();
        }
        std::thread::yield_now();
    }
    drop(rt);
    assert!(stored.exists());

    for is_held in [true, false] {
        hold(if is_held { 0o500 } else { 0o700 });
        let host = connected(&composition, &Arc::new(Website::default()), StartOrder::AfterFirstFrame, false);
        let _rt = runtime(host.open_window(Surface::Account), false);
        host.poll_background();
        host.flush_background();
        assert_eq!(is_in(&host), out, "held: {is_held}");
        assert_eq!(stored.exists(), is_held);
    }
}

// ── the user's own provider keys (EP-06) ────────────────────────────────────────────────────

fn provider(id: &str) -> ProviderId {
    ProviderId::new(id).unwrap()
}

fn secret(key: &str) -> Redacted<String> {
    Redacted::new(key.to_owned())
}

/// A host over `composition` whose account domain `link` reaches, as Production binds it.
fn linked(composition: &Composition, link: &Arc<AccountLink>) -> DesktopHost {
    let mut environment = outside(&Arc::new(Website::default()), StartOrder::BeforeFirstFrame, false);
    environment.account_link = Some(Arc::clone(link));
    composition.desktop_host(signed_out_config(), environment)
}

#[test]
fn ep06_a_key_saved_through_the_link_is_sealed_and_in_force_at_once_and_a_removed_one_is_not() {
    const FIRST: &str = "sk-w1-first-key";
    const SECOND: &str = "sk-w1-second-key";
    let deepseek = provider("deepseek");
    let root = TempRoot::new("w1-byok", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let link = Arc::new(AccountLink::default());
    assert_eq!(link.byok_status(), ByokKeyStatus::default());
    let unbound = Err(codepuppy_desktop::HostError::AccountUnavailable);
    assert_eq!(link.save_byok_key(deepseek.clone(), secret(FIRST)), unbound, "nobody would hold the key");
    let host = linked(&composition, &link);
    let epoch = host.account_snapshot().unwrap().epoch;
    let sealed = composition.layout.path(LayoutKey::ByokKeys);
    let direct = byok_adapter("deepseek").unwrap().base_url.to_owned();

    // The direct model is picked before its key is there, by an account that could pay for the platform's.
    let mut models = ModelsService::new(Box::new(SwitchableRegistration::ready(&[(PLATFORM, "fable")])), epoch);
    models.refresh().unwrap();
    models
        .apply(ModelsCommand::AccountFactsArrived(codepuppy_models::AccountFacts { epoch, ..support::signed_in() }))
        .unwrap();
    models.apply(ModelsCommand::CatalogChanged(catalog())).unwrap();
    let picked = model_key(ModelSource::Byok, BYOK, "deepseek-chat");
    let chat = codepuppy_models::ChatChoice { explicit: Some(picked.clone()), ..Default::default() };
    let mut judged = |status: &ByokKeyStatus, engine: &[(&str, &str)]| {
        models.apply(ModelsCommand::ConfiguredByokChanged(status.configured.clone())).unwrap();
        models.apply(ModelsCommand::EngineFactsArrived(ready(engine))).unwrap();
        models.snapshot_for(&chat)
    };
    let without = link.byok_status();
    assert!(without.configured.is_empty());
    let blocked = judged(&without, &[(PLATFORM, "fable")]);
    assert_eq!(blocked.missing_key, Some(deepseek.clone()));
    assert_eq!(blocked.executable_target, None, "never the platform's instead");

    // Saved: the next model request carries it, the engine is let out to the provider, and the pick runs.
    let saved = link.save_byok_key(deepseek.clone(), secret(FIRST)).unwrap();
    assert!(saved.revision > without.revision);
    assert_eq!(saved.configured.iter().collect::<Vec<_>>(), [&deepseek]);
    assert_eq!(link.byok_status(), saved);
    let access = link.model_access(epoch).unwrap();
    assert_eq!(access.provider_keys, [(deepseek.clone(), secret(FIRST))]);
    assert!(link.engine_addresses().contains(&direct));
    let waiting = judged(&saved, &[(PLATFORM, "fable")]);
    assert_eq!((waiting.missing_key, waiting.selected_invalid), (None, None));
    let unregistered = SendBlockReason::Preflight(PreflightBlockReason::ByokNotRegistered);
    assert_eq!(waiting.send_block, Some(unregistered), "which starts an engine that has the key");
    let registered = [(PLATFORM, "fable"), (BYOK, "deepseek-chat")];
    let runs = judged(&saved, &registered);
    assert_eq!((runs.send_block, runs.executable_target.is_some()), (None, true));

    // Nothing a page, a log or the disk gets to see says the key.
    let written = fs::read(sealed).unwrap();
    let told = format!("{saved:?} {access:?} {:?} {runs:?}", host.account_snapshot().unwrap());
    for shown in [String::from_utf8_lossy(&written).into_owned(), told] {
        assert!(!shown.contains(FIRST), "{shown}");
    }

    // Replaced: the same provider, another revision, only the new key.
    let replaced = link.save_byok_key(deepseek.clone(), secret(SECOND)).unwrap();
    assert!(replaced.revision > saved.revision);
    assert_eq!(replaced.configured, saved.configured);
    assert_eq!(link.model_access(epoch).unwrap().provider_keys, [(deepseek.clone(), secret(SECOND))]);

    // The next start reads it back; removed there, it is gone everywhere at once, although the engine that
    // runs still has it.
    drop(host);
    let link = Arc::new(AccountLink::default());
    let restarted = linked(&composition, &link);
    let restored = link.byok_status();
    assert_eq!(restored.configured, saved.configured);
    let epoch = restarted.account_snapshot().unwrap().epoch;
    let removed = link.remove_byok_key(deepseek.clone()).unwrap();
    assert!(removed.revision > restored.revision && removed.configured.is_empty());
    assert_eq!(link.model_access(epoch).unwrap().provider_keys, []);
    assert!(!link.engine_addresses().contains(&direct));
    let gone = judged(&removed, &registered);
    assert_eq!((gone.missing_key, gone.executable_target), (Some(deepseek), None));
    assert_eq!(gone.selected, Some(picked), "the pick stays the user's");
    drop(restarted);
    let link = Arc::new(AccountLink::default());
    let _again = linked(&composition, &link);
    assert!(link.byok_status().configured.is_empty(), "no later start brings it back");
}

#[test]
fn ep06_a_key_that_cannot_be_sealed_is_not_kept_and_not_used() {
    let root = TempRoot::new("w1-byok-unsealed", BuildChannel::Dev);
    // Composed without a key store.
    let composition = root.compose();
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    let link = Arc::new(AccountLink::default());
    let host = linked(&composition, &link);
    let before = link.byok_status();
    let refused = link.save_byok_key(provider("deepseek"), secret("sk-w1-unsealed"));
    let of_the_store = |error: &codepuppy_desktop::HostError| {
        matches!(error, codepuppy_desktop::HostError::Account(DomainError::CredentialStore(_)))
    };
    assert!(refused.as_ref().is_err_and(of_the_store), "{refused:?}");
    assert_eq!(link.byok_status(), before);
    let epoch = host.account_snapshot().unwrap().epoch;
    assert_eq!(link.model_access(epoch).unwrap().provider_keys, []);
    assert!(!composition.layout.path(LayoutKey::ByokKeys).exists(), "nor written in clear");
}

/// A key store that holds the first opening it is asked for: whoever asked has read the file by then, and
/// what it read grows old.
struct OpensLater {
    gate: Arc<StepGate>,
    asked: AtomicBool,
}

impl CredentialSealer for OpensLater {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
        ReversibleSealer.seal(plaintext)
    }

    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
        if !self.asked.swap(true, Ordering::SeqCst) {
            self.gate.pass();
        }
        ReversibleSealer.open(sealed)
    }
}

/// When a key is edited in a start that reads the stored ones after its first frame.
#[derive(Clone, Copy, Debug)]
enum Edited {
    BeforeTheyAreRead,
    BetweenReadAndRestored,
}

type Keys = Vec<(ProviderId, Redacted<String>)>;

fn keys(of: &[(&str, &str)]) -> Keys {
    of.iter().map(|(id, key)| (provider(id), secret(key))).collect()
}

/// What models are called with, which is also what a page is told has a key.
fn given(link: &AccountLink, host: &DesktopHost) -> Keys {
    let given = link.model_access(host.account_snapshot().unwrap().epoch).unwrap().provider_keys;
    let named: BTreeSet<ProviderId> = given.iter().map(|(provider, _)| provider.clone()).collect();
    assert_eq!(link.byok_status().configured, named);
    given
}

/// A run over `root` whose stored credentials are there from the start.
fn restarted(root: &TempRoot) -> (Arc<AccountLink>, DesktopHost) {
    let link = Arc::new(AccountLink::default());
    let host = linked(&sealed_composition(root), &link);
    (link, host)
}

/// The sign-ins an engine keeps behind a link in the data root are not of this application: nobody asks it to forget
/// them, and the window names them as what stays.
#[cfg(unix)]
#[test]
fn a_clear_of_the_credentials_leaves_the_sign_ins_an_engine_keeps_behind_a_link() {
    let world = World::new("w1-clear-linked");
    let host = world.start();
    let window = host.open_window(Surface::Settings).window();
    let database = world.engine.state().database.clone();
    let folder = database.parent().unwrap();
    let elsewhere = std::path::Path::new(world.directory().as_str()).join("elsewhere");
    fs::remove_dir_all(folder).ok();
    fs::create_dir_all(folder.parent().unwrap()).unwrap();
    fs::create_dir_all(&elsewhere).unwrap();
    let theirs = elsewhere.join(database.file_name().unwrap());
    fs::write(&theirs, b"of somebody else").unwrap();
    std::os::unix::fs::symlink(&elsewhere, folder).unwrap();
    world.engine.state().sign_ins.insert(String::from("cred_elsewhere"), String::from("mcp_notes"));

    host.clear_as_asked(window, ClearLevel::Credentials).unwrap();
    production::poll_until(&host, "the clear", |host| {
        matches!(host.clear_phase(), ClearPhase::Completed { .. } | ClearPhase::Aborted { .. })
    });
    let connectors = codepuppy_desktop::application::ClearLeftBehind { connectors: true, ..Default::default() };
    let told = Some(codepuppy_desktop::HostError::ClearStayed(connectors));
    assert_eq!((host.job_error(window), world.engine.state().sign_ins.len()), (told, 1));
    assert_eq!(fs::read(&theirs).unwrap(), b"of somebody else");
    world.nothing_left_this_computer();
}

/// The folder an engine keeps its sign-ins in is closed as the user clears the credentials. That nobody can see them
/// does not say that there are none.
#[cfg(unix)]
#[test]
fn a_clear_of_the_credentials_takes_no_sign_ins_it_cannot_see_for_none() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new("w1-clear-unseen");
    let host = world.start();
    let window = host.open_window(Surface::Settings).window();
    let database = world.engine.state().database.clone();
    let folder = database.parent().unwrap();
    fs::create_dir_all(folder).unwrap();
    fs::write(&database, b"").unwrap();
    world.engine.state().sign_ins.insert(String::from("cred_notes"), String::from("mcp_notes"));
    let allow = |mode| fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);

    host.clear_as_asked(window, ClearLevel::Credentials).unwrap();
    production::poll_until(&host, "the clear", |host| {
        matches!(host.clear_phase(), ClearPhase::Completed { .. } | ClearPhase::Aborted { .. })
    });
    allow(0o700);
    let connectors = codepuppy_desktop::application::ClearLeftBehind { connectors: true, ..Default::default() };
    let is_told = host.job_error(window) == Some(codepuppy_desktop::HostError::ClearStayed(connectors));
    let left = world.engine.state().sign_ins.len();
    assert_eq!((left, is_told), if left == 0 { (0, false) } else { (1, true) }, "{:?}", host.job_error(window));
    world.nothing_left_this_computer();
}

/// A key store that gives nothing back for a while, as the one of a system that fails just then: it says of what it
/// holds what it says of what is damaged.
#[derive(Default)]
struct OpensNothing(AtomicBool);

impl CredentialSealer for OpensNothing {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
        ReversibleSealer.seal(plaintext)
    }

    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
        if self.0.load(Ordering::SeqCst) { Err(SealError::Unreadable) } else { ReversibleSealer.open(sealed) }
    }
}

/// The stored keys are there and nobody can open them, as the application starts and when it looks again. A key that is
/// saved costs none of them, whether they can be opened by then or only in a later run.
#[test]
fn a_key_saved_after_the_stored_ones_could_not_be_opened_costs_no_other() {
    let (old, new, last) = (("deepseek", "sk-w1-old"), ("zhipuai", "sk-w1-new"), ("minimax", "sk-w1-last"));
    for opens_again in [true, false] {
        let root = TempRoot::new("w1-byok-unopened", BuildChannel::Dev);
        let sealer = Arc::new(OpensNothing::default());
        let start = || {
            let roots = EngineStorageRoots::IsolatedUnderDataRoot;
            let composition = compose_with_sealer(&root.layout(), &roots, sealer.clone()).unwrap();
            let link = Arc::new(AccountLink::default());
            let host = linked(&composition.with_package_sealer(sealer.clone()), &link);
            (link, host)
        };
        let (link, host) = start();
        link.save_byok_key(provider(old.0), secret(old.1)).unwrap();
        drop(host);

        sealer.0.store(true, Ordering::SeqCst);
        let (link, host) = start();
        link.save_byok_key(provider(new.0), secret(" ")).unwrap_err();
        assert_eq!((given(&link, &host), host.unreadable_credentials()), (keys(&[]), vec![LayoutKey::ByokKeys]));
        sealer.0.store(!opens_again, Ordering::SeqCst);
        link.save_byok_key(provider(new.0), secret(new.1)).unwrap();
        assert_eq!(given(&link, &host), if opens_again { keys(&[old, new]) } else { keys(&[new]) });
        drop(host);
        if !opens_again {
            // Nor can the one that was saved then be opened by the next run.
            let (link, host) = start();
            link.save_byok_key(provider(last.0), secret(last.1)).unwrap();
            assert_eq!(given(&link, &host), keys(&[last]));
        }

        sealer.0.store(false, Ordering::SeqCst);
        let all = if opens_again { vec![old, new] } else { vec![old, last, new] };
        let (link, host) = start();
        assert_eq!(given(&link, &host), keys(&all));
        // A key that is removed then is not in what is beside them either.
        link.remove_byok_key(provider(old.0)).unwrap();
        drop(host);
        let (link, host) = start();
        assert_eq!(given(&link, &host), keys(&all[1..]));
        drop(host);
        // They are cleared while they lie in two files again.
        sealer.0.store(true, Ordering::SeqCst);
        let (link, host) = start();
        link.save_byok_key(provider(old.0), secret(old.1)).unwrap();
        host.clear_as_asked(host.open_window(Surface::Settings).window(), ClearLevel::Credentials).unwrap();
        production::poll_until(&host, "the clear", |host| matches!(host.clear_phase(), ClearPhase::Completed { .. }));
        drop(host);
        sealer.0.store(false, Ordering::SeqCst);
        let (link, host) = start();
        assert_eq!(given(&link, &host), keys(&[]), "nothing of them is left");
    }
}

/// A key store that says of whatever has one of these texts in it what it says of what is damaged.
#[derive(Default)]
struct OpensAllBut(Mutex<Vec<&'static str>>);

impl CredentialSealer for OpensAllBut {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
        ReversibleSealer.seal(plaintext)
    }

    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
        let opened = ReversibleSealer.open(sealed)?;
        let text = String::from_utf8_lossy(&opened);
        let is_closed = self.0.lock().unwrap().iter().any(|closed| text.contains(closed));
        if is_closed { Err(SealError::Unreadable) } else { Ok(opened) }
    }
}

/// The stored keys could not be opened as the user replaced one of them and removed another, and at the next start only
/// what was written then cannot be. Models are called with neither of the two any more, and with every other one still.
/// Whichever is opened first, and wherever the making of one table of both broke off: the key that was saved later is
/// right, and the one that was removed stays so.
#[test]
fn a_key_that_was_replaced_or_removed_does_not_come_back_from_an_older_table() {
    let (older, later) = (("deepseek", "sk-w1-older"), ("deepseek", "sk-w1-later"));
    let (gone, kept, last) = (("zhipuai", "sk-w1-gone"), ("moonshotai", "sk-w1-kept"), ("minimax", "sk-w1-last"));
    let root = TempRoot::new("w1-byok-two-tables", BuildChannel::Dev);
    let table = sealed_composition(&root).layout.path(LayoutKey::ByokKeys).to_path_buf();
    let sealer = Arc::new(OpensAllBut::default());
    let start = |closed: &[&'static str]| {
        *sealer.0.lock().unwrap() = closed.to_vec();
        let composition =
            compose_with_sealer(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot, sealer.clone()).unwrap();
        let link = Arc::new(AccountLink::default());
        let host = linked(&composition.with_package_sealer(sealer.clone()), &link);
        (link, host)
    };
    let save = |link: &AccountLink, (id, key): (&str, &str)| {
        link.save_byok_key(provider(id), secret(key)).unwrap();
    };
    let (link, host) = start(&[]);
    [older, gone, kept].into_iter().for_each(|key| save(&link, key));
    drop(host);

    let (link, host) = start(&[older.1]);
    [later, gone].into_iter().for_each(|key| save(&link, key));
    link.remove_byok_key(provider(gone.0)).unwrap();
    assert_eq!(given(&link, &host), keys(&[later]));
    drop(host);

    let (link, host) = start(&[later.1]);
    let mut called_with = vec![given(&link, &host)];
    assert_eq!(link.byok_status().stored, StoredKeys::PartlyRead, "the page says of the others that it cannot tell");
    let tables: Vec<(std::path::PathBuf, Vec<u8>)> = fs::read_dir(table.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().unwrap().to_str().unwrap().starts_with("byok-keys"))
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect();
    sealer.0.lock().unwrap().clear();
    save(&link, last);
    called_with.push(given(&link, &host));
    link.remove_byok_key(provider(kept.0)).unwrap();
    drop(host);
    // As if the application had ended before the others were gone: the one that has it all is right, opened or not.
    let older_ones = tables.iter().filter(|(path, _)| !path.exists());
    assert!(older_ones.map(|(path, bytes)| fs::write(path, bytes).unwrap()).count() > 0);
    for closed in [&[last.1][..], &[]] {
        let (link, host) = start(closed);
        called_with.push(given(&link, &host));
    }
    let right = [&[kept][..], &[later, last, kept], &[], &[later, last]];
    assert_eq!(called_with, right.map(keys));
}

/// The stored keys are there and cannot be read now. All of them are written at once, so a key that is saved then would
/// cost every other.
#[cfg(unix)]
#[test]
fn a_key_saved_while_the_stored_ones_cannot_be_read_costs_no_other() {
    use std::os::unix::fs::PermissionsExt;
    let root = TempRoot::new("w1-byok-closed", BuildChannel::Dev);
    let (link, host) = restarted(&root);
    for (provider, key) in keys(&[("deepseek", "sk-w1-old"), ("zhipuai", "sk-w1-other")]) {
        link.save_byok_key(provider, key).unwrap();
    }
    drop(host);
    let path = sealed_composition(&root).layout.path(LayoutKey::ByokKeys).to_path_buf();
    let allow = |mode| fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    let (link, host) = restarted(&root);
    let refused = link.save_byok_key(provider("minimax"), secret("sk-w1-new")).unwrap_err();
    let denied = MutationFailure::definite(codepuppy_contracts::storage::StorageFailure::PermissionDenied);
    assert_eq!(refused, codepuppy_desktop::HostError::Account(DomainError::CredentialStore(denied)));
    allow(0o600);
    link.save_byok_key(provider("minimax"), secret("sk-w1-new")).unwrap();
    let all = [("deepseek", "sk-w1-old"), ("minimax", "sk-w1-new"), ("zhipuai", "sk-w1-other")];
    assert_eq!(given(&link, &host), keys(&all));
}

/// A start over the `stored` keys that reads them after its first frame. The first to read them, the start
/// or an edit, waits at the gate with what it read.
fn started_over(root: &TempRoot, stored: &[(&str, &str)]) -> (Arc<AccountLink>, DesktopHost, Arc<StepGate>) {
    let (link, host) = restarted(root);
    for (provider, key) in keys(stored) {
        link.save_byok_key(provider, key).unwrap();
    }
    drop(host);
    let gate = Arc::new(StepGate::default());
    let sealer = Arc::new(OpensLater { gate: Arc::clone(&gate), asked: AtomicBool::default() });
    let composition = compose_with_sealer(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot, sealer.clone())
        .unwrap()
        .with_package_sealer(sealer);
    let link = Arc::new(AccountLink::default());
    let mut environment = outside(&Arc::new(Website::default()), StartOrder::AfterFirstFrame, false);
    environment.account_link = Some(Arc::clone(&link));
    let host = composition.desktop_host(signed_out_config(), environment);
    assert_eq!(given(&link, &host), [], "nothing is read before the first frame");
    (link, host, gate)
}

/// Does `edit` in a start over the `stored` keys. Returns what models are called with right after it, once
/// the start has restored the stored credentials, and in the start after that.
fn edited_in_a_start(stored: &[(&str, &str)], when: Edited, edit: impl Fn(&AccountLink)) -> [Keys; 3] {
    let root = TempRoot::new("w1-byok-start", BuildChannel::Dev);
    let (link, host, gate) = started_over(&root, stored);
    let open_window = || runtime(host.open_window(Surface::Account), false);
    let (_rt, edited) = match when {
        Edited::BeforeTheyAreRead => {
            gate.open();
            edit(&link);
            let edited = given(&link, &host);
            (open_window(), edited)
        }
        Edited::BetweenReadAndRestored => {
            let rt = open_window();
            production::poll_until(&host, "the read", |host| {
                host.schedule_l2_restore();
                gate.entered() == 1
            });
            edit(&link);
            let edited = given(&link, &host);
            gate.open();
            (rt, edited)
        }
    };
    production::poll_until(&host, "the restore", |host| {
        host.schedule_l2_restore() && host.pending_background_jobs() == 0
    });
    assert_eq!(gate.overstayed(), 0, "{when:?}: the edit was made while the start waited");
    let restored = given(&link, &host);
    drop(host);
    let written = fs::read(sealed_composition(&root).layout.path(LayoutKey::ByokKeys)).unwrap();
    assert!(!String::from_utf8_lossy(&written).contains("sk-w1"), "{when:?}: the keys are sealed");
    let (link, host) = restarted(&root);
    [edited, restored, given(&link, &host)]
}

const BOTH_TIMES: [Edited; 2] = [Edited::BetweenReadAndRestored, Edited::BeforeTheyAreRead];

#[test]
fn ep06_a_key_removed_while_the_start_restores_the_stored_ones_stays_removed_and_costs_no_other() {
    let (gone, other) = (("deepseek", "sk-w1-gone"), ("zhipuai", "sk-w1-other"));
    for when in BOTH_TIMES {
        for left in [&[][..], &[other]] {
            let stored = [&[gone], left].concat();
            let remove = |link: &AccountLink| {
                link.remove_byok_key(provider(gone.0)).unwrap();
            };
            assert_eq!(edited_in_a_start(&stored, when, remove), std::array::from_fn(|_| keys(left)), "{when:?}");
        }
    }
}

#[test]
fn ep06_a_key_saved_while_the_start_restores_the_stored_ones_joins_them_and_replaces_only_its_own() {
    let stored = [("deepseek", "sk-w1-old"), ("zhipuai", "sk-w1-other")];
    let edits = [
        (("minimax", "sk-w1-new"), [stored[0], ("minimax", "sk-w1-new"), stored[1]].to_vec()),
        (("deepseek", "sk-w1-new"), [("deepseek", "sk-w1-new"), stored[1]].to_vec()),
    ];
    for when in BOTH_TIMES {
        for ((id, key), expected) in &edits {
            let save = |link: &AccountLink| {
                link.save_byok_key(provider(id), secret(key)).unwrap();
            };
            assert_eq!(
                edited_in_a_start(&stored, when, save),
                std::array::from_fn(|_| keys(expected)),
                "{when:?}: {id}"
            );
        }
    }
}

#[test]
fn ep06_two_keys_edited_at_once_before_the_start_restored_the_stored_ones_both_count() {
    let root = TempRoot::new("w1-byok-twice", BuildChannel::Dev);
    let (gone, other) = (("deepseek", "sk-w1-gone"), ("zhipuai", "sk-w1-other"));
    let (link, host, gate) = started_over(&root, &[gone, other]);
    std::thread::scope(|scope| {
        // It has read the stored keys and still waits when the other edit is done.
        let saving = scope.spawn(|| link.save_byok_key(provider("minimax"), secret("sk-w1-new")).unwrap());
        gate.wait_entered(1);
        link.remove_byok_key(provider(gone.0)).unwrap();
        assert_eq!(given(&link, &host), keys(&[other]));
        gate.open();
        saving.join().unwrap();
    });
    assert_eq!(gate.overstayed(), 0);
    let both = keys(&[("minimax", "sk-w1-new"), other]);
    assert_eq!(given(&link, &host), both);
    drop(host);
    let (link, host) = restarted(&root);
    assert_eq!(given(&link, &host), both, "and so it is stored");
}

// ── a start without an engine (RT-01, AC-07) ────────────────────────────────────────────────

/// `BYOK_CATALOG` is what alpha-platform's own serializer writes.
const BYOK_CATALOG: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v2/fixtures/producer/byok-catalog.json"
);
/// The bytes the published writer stores (`OPENAI_BYTES` of `custom-provider-truth-write.test.ts`).
const OWN_ENDPOINTS: &str = r#"{"v":1,"providers":[{"id":"my-openai","name":"My OpenAI","compat":"openai","baseURL":"https://api.openai.com/v1","models":["gpt-5.4"]}]}
"#;
const OWN_ADDRESS: &str = "https://api.openai.com/v1";

/// Saves `key` as the key of the endpoint of [`OWN_ENDPOINTS`].
fn save_own_key(host: &DesktopHost, key: &str) {
    let service = ServiceAt { provider: provider("my-openai"), address: OWN_ADDRESS.to_owned() };
    let save = codepuppy_account::Command::SetServiceKey { service, api_key: secret(key) };
    host.account_service().unwrap().apply(save).unwrap();
}

/// An engine nobody may start: whoever reads its registration fails the test.
struct Asleep;

impl codepuppy_models::RegistrationSource for Asleep {
    fn snapshot(&self) -> Result<codepuppy_models::EngineModelsSnapshot, codepuppy_models::CatalogError> {
        panic!("the start asked an engine")
    }
}

#[test]
fn rt01_a_cold_start_has_the_stored_models_and_says_what_each_lacks_without_an_engine() {
    let root = TempRoot::new("w1-cold", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let layout = &composition.layout;
    let read = |link: &Arc<AccountLink>| {
        let (link, layout) = (Arc::clone(link), layout.clone());
        // Off the thread that draws.
        std::thread::spawn(move || link.stored_models(&layout)).join().expect("damaged files end no thread")
    };
    let first = Arc::new(AccountLink::default());
    assert_eq!(read(&first), codepuppy_models::StoredModels::default(), "a first start has nothing");

    // The run before: the host kept the platform's catalog as it signed in, and two keys were saved.
    let website = Arc::new(Website::default());
    let served = platform_catalog(&["deepseek-v4-flash", "deepseek-v4-pro"]);
    website.catalogs.lock().unwrap().push_back(Ok(served.clone()));
    let mut environment = outside(&website, StartOrder::BeforeFirstFrame, false);
    environment.account_link = Some(Arc::clone(&first));
    let rt = signed_in_at(&composition.desktop_host(signed_out_config(), environment), &website);
    first.save_byok_key(provider("deepseek"), secret("sk-w1-cold")).unwrap();
    save_own_key(host_of(&rt), "sk-w1-cold");
    drop(rt);
    let direct = serde_json::from_str::<Value>(BYOK_CATALOG).unwrap()["value"].take().to_string().into_bytes();
    write(layout.path(LayoutKey::ByokCatalog), &direct);
    write(layout.path(LayoutKey::CustomProviders), OWN_ENDPOINTS.as_bytes());

    // The next start.
    let start = || {
        let link = Arc::new(AccountLink::default());
        let host = linked(&composition, &link);
        let epoch = host.account_snapshot().unwrap().epoch;
        (link, host, epoch)
    };
    let judged = |stored: codepuppy_models::StoredModels, epoch, pick: &codepuppy_contracts::models::ModelKey| {
        let mut models = ModelsService::new(Box::new(Asleep), epoch);
        let account = policy_account(&grant("a", Edition::Cn, None).identity.account_id).unwrap().key().to_owned();
        let paid = codepuppy_models::AccountFacts { epoch, account: Some(account), ..support::signed_in() };
        models.apply(ModelsCommand::AccountFactsArrived(paid)).unwrap();
        models.apply(ModelsCommand::StoredModelsArrived(stored)).unwrap();
        models.snapshot_for(&codepuppy_models::ChatChoice { explicit: Some(pick.clone()), ..Default::default() })
    };
    let (link, host, epoch) = start();
    assert_eq!(host.account_snapshot().unwrap().auth_state, AuthState::SignedIn);
    let stored = read(&link);
    let own = model_key(ModelSource::Byok, BYOK, "deepseek-v4-pro");
    let snapshot = judged(stored.clone(), epoch, &own);
    let usable = snapshot.choices.iter().filter(|choice| choice.selectable);
    let usable: BTreeSet<_> =
        usable.map(|choice| (choice.key.provider_id.as_str(), choice.key.model_id.as_str())).collect();
    let expected = [
        (PLATFORM, "deepseek-v4-flash"),
        (PLATFORM, "deepseek-v4-pro"),
        (BYOK, "deepseek-flash"),
        (BYOK, "deepseek-v4-pro"),
        ("my-openai", "gpt-5.4"),
    ];
    assert_eq!(usable, expected.into());
    let waits = Some(SendBlockReason::Preflight(PreflightBlockReason::NotReady));
    assert_eq!((snapshot.send_block, snapshot.missing_key), (waits, None), "only the engine is still to come");
    let keyless = model_key(ModelSource::Byok, "zhipuai-byok", "glm-5.3");
    let snapshot = judged(stored.clone(), epoch, &keyless);
    assert_eq!((snapshot.missing_key, snapshot.selected), (Some(provider("zhipuai")), Some(keyless)));

    // Damage to one file costs what that file says and nothing else.
    let unknown = |part: LayoutKey| {
        let mut left = stored.clone();
        match part {
            LayoutKey::LiveModels => left.platform = None,
            LayoutKey::ByokCatalog => left.byok = None,
            _ => left.custom = None,
        }
        left
    };
    for part in [LayoutKey::LiveModels, LayoutKey::ByokCatalog, LayoutKey::CustomProviders] {
        let path = layout.path(part);
        let whole = fs::read(path).unwrap();
        for damage in [&whole[..whole.len() / 2], b"{}", b"", &[0xff, 0x00, 0xfe]] {
            fs::write(path, damage).unwrap();
            let left = read(&link);
            assert_eq!(left, unknown(part), "{part:?}");
            let snapshot = judged(left, epoch, &own);
            assert_eq!((snapshot.selected.as_ref(), snapshot.executable_target), (Some(&own), None), "{part:?}");
            assert_eq!(snapshot.send_block, waits, "{part:?}: the pick is still the user's own provider");
        }
        fs::write(path, whole).unwrap();
    }
    assert_eq!(read(&link), stored);
    drop(host);

    // Without its keys a pick is told what it lacks; it does not go to the platform instead.
    fs::write(layout.path(LayoutKey::ByokKeys), b"damaged").unwrap();
    let (link, _host, epoch) = start();
    let snapshot = judged(read(&link), epoch, &own);
    assert_eq!((snapshot.missing_key, snapshot.executable_target), (Some(provider("deepseek")), None));
    assert_eq!(snapshot.selected, Some(own));
    assert!(!layout.path(LayoutKey::AppliedCatalog).exists(), "which the start of an engine writes");
}

// ── what a managed request carries (l1r-telemetry-credential) ───────────────────────────────

/// Every request the platform received: its line and the credential it carried.
#[derive(Default)]
struct Carried {
    requests: Mutex<Vec<(String, Option<String>)>>,
    /// Whose sign-in the platform ended: none of their credentials is taken or renewed any more.
    revoked: Mutex<Option<String>>,
}

impl Carried {
    /// A world whose platform writes down whole credentials instead of only whose they are.
    fn world(name: &str) -> (World, Arc<Carried>) {
        let carried = Arc::new(Carried::default());
        let (mut world, seen) = (World::new(name), Arc::clone(&carried));
        let state = Arc::clone(&world.platform.state);
        world.platform.url = entrypoints::serve(move |asked| {
            seen.requests.lock().unwrap().push((asked.line.clone(), asked.bearer.clone()));
            let revoked = seen.revoked.lock().unwrap().clone();
            let spent = asked.bearer.clone().or_else(|| asked.body["refresh_token"].as_str().map(str::to_owned));
            match (revoked, spent) {
                (Some(revoked), Some(spent)) if entrypoints::subject_of(&spent) == revoked => {
                    Reply::Json(401, json!({ "error": "invalid_grant" }))
                }
                _ => Platform::answer(&state, asked),
            }
        });
        (world, carried)
    }

    fn taken(&self) -> Vec<(String, Option<String>)> {
        std::mem::take(&mut *self.requests.lock().unwrap())
    }
}

/// The one credential of `subject` the request `line` may carry, as the platform issued it with `serial`.
/// `None` for a request that carries none.
fn credential_of(line: &str, subject: &str, serial: usize) -> Option<String> {
    let purpose = match line {
        "GET /v1/models" | "POST /v1/tools/web_search" => PlatformPurposeScope::ModelInvoke,
        "POST /v1/cloud/jobs" => PlatformPurposeScope::CloudDispatch,
        "GET /v1/cloud/account-status" | "GET /v1/account/summary" | "GET /v1/billing/transactions" => {
            PlatformPurposeScope::AccountRead
        }
        line if line.starts_with("GET /v1/cloud/jobs/") => PlatformPurposeScope::CloudRead,
        "GET /api/chat-archive/keywords" => return Some(format!("archive.sig:{subject}:{serial}")),
        // The code or the refresh credential is what these are about.
        "POST /auth/token" | "POST /api/auth/desktop-session" => return None,
        other => panic!("{other} is no managed request this test knows"),
    };
    Some(access_token(subject, purpose.wire(), serial))
}

/// No environment variable takes part: the process this runs in has none, so what a request carries can
/// only come from the account.
#[test]
fn l1r_telemetry_credential_a_managed_request_carries_its_purpose_and_account_and_stops_with_them() {
    if std::env::var_os("PATH").is_some() {
        let name = "l1r_telemetry_credential_a_managed_request_carries_its_purpose_and_account_and_stops_with_them";
        let mut cleared = std::process::Command::new(std::env::current_exe().unwrap());
        cleared.args(["--exact", name, "--nocapture"]).env_clear();
        // Windows opens no socket without it.
        cleared.envs(std::env::var_os("SystemRoot").map(|root| ("SystemRoot", root)));
        let ran = cleared.output().unwrap();
        let said = [ran.stdout, ran.stderr].map(|said| String::from_utf8_lossy(&said).into_owned()).concat();
        assert!(ran.status.success() && said.contains("1 passed"), "{said}");
        return;
    }
    let ambient: Vec<_> = std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("OTEL")).collect();
    assert_eq!(ambient, []);

    let (world, carried) = Carried::world("w1-l1r");
    let mut rt = entrypoints::opened(runtime(world.start().open_window(Surface::Account), false));
    assert!(carried.taken().iter().all(|(_, credential)| credential.is_none()), "nobody is signed in");
    let every_request_is_of = |subject: &str, serial: usize| {
        let taken = carried.taken();
        for (line, credential) in &taken {
            assert_eq!(*credential, credential_of(line, subject, serial), "{line}");
        }
        taken.into_iter().map(|(line, _)| line).collect::<BTreeSet<_>>()
    };
    let settled = |rt: &Runtime<WindowShell>| host_of(rt).pending_background_jobs() == 0;
    let search = || CloudToolCall::new(FirstPartyCloudTool::WebSearch, br#"{"query":"q"}"#.to_vec());
    let without_account = |host: &DesktopHost| {
        let refused = host.cloud_dispatch(&search());
        let unauthorized = CloudFailure::Unauthorized;
        assert!(
            matches!(&refused, Ok(DispatchOutcome::Refused { failure, .. }) if *failure == unauthorized),
            "{refused:?}"
        );
        host.on_system_wake();
        host.flush_background();
        assert_eq!(carried.taken(), [], "nothing leaves without an account");
    };

    // Every kind of request the host makes for account a carries the credential of its own purpose.
    entrypoints::sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    let searched = host_of(&rt).cloud_dispatch(&search());
    assert!(matches!(searched, Ok(DispatchOutcome::Answered { .. })), "{searched:?}");
    let dispatched = submit(host_of(&rt), dispatch_call());
    entrypoints::until(&mut rt, "the dispatch", |rt| settled(rt));
    let Ok(DispatchOutcome::Accepted { .. }) = dispatched.recv().unwrap() else { panic!("the cloud takes it") };
    look_at_account_again(&mut rt);
    entrypoints::until(&mut rt, "the look at the task", |rt| settled(rt));
    let asked = every_request_is_of("acct_a", 1);
    for line in [
        "GET /v1/models",
        "GET /v1/cloud/account-status",
        "GET /v1/account/summary",
        "GET /v1/billing/transactions",
        "GET /v1/cloud/jobs/job_acct_a_1",
        "GET /api/chat-archive/keywords",
        "POST /v1/cloud/jobs",
        "POST /v1/tools/web_search",
    ] {
        assert!(asked.contains(line), "{line} was not asked for: {asked:?}");
    }

    // A dispatch of account a is with the cloud while the user switches. Its receipt comes late: it is
    // nobody's any more, and from the switch on only account b's credentials leave.
    let gate = Arc::new(StepGate::default());
    world.platform.state().dispatches = Some(Arc::clone(&gate));
    let late = submit(host_of(&rt), dispatch_call());
    gate.wait_entered(1);
    assert_eq!(every_request_is_of("acct_a", 1), [String::from("POST /v1/cloud/jobs")].into());
    world.platform.state().signing_in = String::from("acct_b");
    start_sign_in(&mut rt, OTHER_ACCOUNT);
    let link = format!("codepuppy://auth/callback?state={}&code=code-b", world.browser.last_state());
    assert_eq!(host_of(&rt).ingest_deep_link(&link).unwrap(), LinkOutcome::SigningIn);
    entrypoints::until(&mut rt, "the switch", |rt| production::account_of(host_of(rt)).as_deref() == Some("acct_b"));
    gate.open();
    world.platform.state().dispatches = None;
    entrypoints::until(&mut rt, "account b's own facts", |rt| settled(rt));
    assert!(matches!(late.recv().unwrap(), Ok(DispatchOutcome::DiscardedStaleEpoch { .. })));
    refresh(&mut rt);
    let of_a = |run: &codepuppy_cloud::PendingRun| run.account.as_str() == "acct_a";
    assert!(
        host_of(&rt).cloud_snapshot().unwrap().pending.iter().all(of_a),
        "the task of account a is not account b's"
    );
    assert!(host_of(&rt).cloud_dispatch(&search()).is_ok());
    let asked = every_request_is_of("acct_b", 2);
    assert!(asked.contains("GET /v1/cloud/account-status") && asked.contains("POST /v1/tools/web_search"), "{asked:?}");

    // The platform ends account b's sign-in: the renewal it refuses is the last thing sent for it.
    *carried.revoked.lock().unwrap() = Some(String::from("acct_b"));
    look_at_account_again(&mut rt);
    entrypoints::until(&mut rt, "the end of the sign-in", |rt| {
        settled(rt) && host_of(rt).account_snapshot().unwrap().auth_state != AuthState::SignedIn
    });
    let renewals =
        |taken: &[(String, Option<String>)]| taken.iter().filter(|(line, _)| line == "POST /auth/token").count();
    assert_eq!(renewals(&carried.taken()), 1, "one refused renewal for every refused request");
    without_account(host_of(&rt));

    // The same when the user signs out: nothing goes out without an account.
    let button = if element(&rt, "account/sign-in").is_some() { "account/sign-in" } else { OTHER_ACCOUNT };
    entrypoints::sign_in(&world, &mut rt, button, "acct_c");
    every_request_is_of("acct_c", 3);
    sign_out_by_menu(&mut rt);
    entrypoints::until(&mut rt, "the sign-out", |rt| settled(rt));
    carried.taken();
    without_account(host_of(&rt));
    world.nothing_left_this_computer();
}

/// The epoch a request was made under decides, not who is signed in when it leaves.
#[test]
fn l1r_telemetry_credential_the_link_gives_a_request_only_the_credential_of_its_own_account_and_purpose() {
    use codepuppy_contracts::entities::CloudAuthMode;
    use codepuppy_platform::CloudCredentialPort;
    const PURPOSES: [(CloudRoute, Option<&str>); 15] = [
        (CloudRoute::WebSearch, Some("model.invoke")),
        (CloudRoute::WebFetch, Some("model.invoke")),
        (CloudRoute::Vision, Some("model.invoke")),
        (CloudRoute::ImageGenerate, Some("model.invoke")),
        (CloudRoute::Decide, Some("model.invoke")),
        (CloudRoute::AccountStatus, Some("account.read")),
        (CloudRoute::AccountOverview, Some("account.read")),
        (CloudRoute::LedgerPage, Some("account.read")),
        (CloudRoute::JobDispatch, Some("cloud.dispatch")),
        (CloudRoute::JobCancel, Some("cloud.dispatch")),
        (CloudRoute::VideoUnderstand, Some("cloud.dispatch")),
        (CloudRoute::JobStatus, Some("cloud.read")),
        // The sign-ins of this test bring no archive credential, and nothing else stands in for it.
        (CloudRoute::ArchiveTurn, None),
        (CloudRoute::ArchiveKeywords, None),
        (CloudRoute::WalletTicket, None),
    ];
    let root = TempRoot::new("w1-link", BuildChannel::Dev);
    let composition = sealed_composition(&root);
    let (link, website) = (Arc::new(AccountLink::default()), Arc::new(Website::default()));
    let mut environment = outside(&website, StartOrder::BeforeFirstFrame, false);
    environment.account_link = Some(Arc::clone(&link));
    let mut rt = signed_in_at(&composition.desktop_host(signed_out_config(), environment), &website);
    let holds = |epoch, tag: Option<&str>| {
        for (route, purpose) in PURPOSES {
            let given = link.bearer(epoch, route.required_auth(), route).map(|token| token.expose_secret().clone());
            assert_eq!(given, tag.zip(purpose).map(|(tag, purpose)| format!("{tag}-{purpose}")), "{route:?}");
            for auth in [CloudAuthMode::PlatformAccess, CloudAuthMode::ArchiveAccess, CloudAuthMode::None] {
                assert!(auth == route.required_auth() || link.bearer(epoch, auth, route).is_none(), "{route:?}");
            }
        }
    };
    let epoch_of = |rt: &Runtime<WindowShell>| host_of(rt).account_snapshot().unwrap().epoch;
    let epoch_a = epoch_of(&rt);
    holds(epoch_a, Some("a"));
    website.browser.will_grant(grant("b", Edition::Cn, None));
    browser_sign_in(&mut rt, &website.browser, OTHER_ACCOUNT, "code-b");
    let epoch_b = epoch_of(&rt);
    holds(epoch_a, None);
    holds(epoch_b, Some("b"));
    sign_out_by_menu(&mut rt);
    for epoch in [epoch_a, epoch_b, epoch_of(&rt)] {
        holds(epoch, None);
    }
}

// ── three ways to a model, each to the end of its answer (P0-03, AC-07) ─────────────────────

/// A model service on this computer: whom it was asked by and for what, and the answers the test streams.
#[derive(Default)]
struct ModelPeer {
    asked: Mutex<Vec<(Option<String>, Value)>>,
    answers: Mutex<VecDeque<Receiver<String>>>,
}

impl ModelPeer {
    fn answer(&self, asked: &entrypoints::Asked) -> Reply {
        assert!(asked.line.ends_with("/chat/completions"), "{}", asked.line);
        self.asked.lock().unwrap().push((asked.bearer.clone(), asked.body.clone()));
        let next = self.answers.lock().unwrap().pop_front();
        next.map_or_else(|| Reply::Json(500, json!({ "error": "nobody scripted an answer" })), Reply::Events)
    }

    /// The next answer, piece by piece, until the sender is gone.
    fn streams(&self) -> Sender<String> {
        let (pieces, answer) = channel();
        self.answers.lock().unwrap().push_back(answer);
        pieces
    }

    fn calls(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

/// One event of a streamed answer in the chat completions protocol all three routes speak.
fn piece(text: &str) -> String {
    json!({
        "id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": "peer",
        "choices": [{ "index": 0, "delta": { "content": text }, "finish_reason": null }],
    })
    .to_string()
}

/// The engine of `entrypoints`, which in a turn really calls the model the prompt was sent on: with the
/// address and the credential Production hands an engine ([`AccountLink::model_access`]), over a socket,
/// event by event. It stands in for the engine's own model client. The addresses of the built-in
/// providers are fixed and an endpoint of the user is never on this computer, so `elsewhere` says who
/// answers for each address here.
struct CallingEngine {
    engine: Arc<entrypoints::Engine>,
    account: OnceLock<Arc<AccountLink>>,
    elsewhere: [(&'static str, String); 2],
}

impl CallingEngine {
    /// Where the models of `provider` are and what they are called with; `None` without a credential.
    fn access(&self, provider: &str) -> Option<(String, String)> {
        let epoch = self.engine.state().starts.last()?.account_epoch;
        let access = self.account.get()?.model_access(epoch)?;
        if provider == PLATFORM {
            let platform = access.platform?;
            return Some((platform.base_url.to_string(), platform.credential?.expose_secret().clone()));
        }
        let display = provider.strip_suffix("-byok").unwrap_or(provider);
        let (address, key) = if let Some(adapter) = byok_adapter(display) {
            let (_, key) = access.provider_keys.into_iter().find(|(keyed, _)| keyed.as_str() == display)?;
            (adapter.base_url.to_owned(), key)
        } else {
            let (service, key) =
                access.service_keys.into_iter().find(|(keyed, _)| keyed.provider.as_str() == display)?;
            (service.address, key)
        };
        let (_, here) = self.elsewhere.iter().find(|(there, _)| *there == address)?;
        Some((here.clone(), key.expose_secret().clone()))
    }

    /// Runs the turn of `session`: every piece the model sends is told as it arrives, and the turn ends
    /// with the answer. An answer that breaks off fails the test.
    fn run_turn(&self, session: &str) {
        let (model, prompt) = {
            let state = self.engine.state();
            let text = state.prompts.iter().rfind(|(of, ..)| of == session).unwrap().2.clone();
            (state.chats[session].model.clone(), text)
        };
        let (address, key) = self.access(model["providerID"].as_str().unwrap()).expect("the pick has a credential");
        let (host, path) = address.strip_prefix("http://").unwrap().split_once('/').unwrap();
        let body = json!({ "model": model["id"], "stream": true, "messages": [{ "role": "user", "content": prompt }] });
        let body = body.to_string();
        let mut socket = TcpStream::connect(host).unwrap();
        socket.set_read_timeout(Some(entrypoints::PATIENCE)).unwrap();
        write!(
            socket,
            "POST /{path}/chat/completions HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {key}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut lines = BufReader::new(socket).lines().map(Result::unwrap);
        assert_eq!(lines.next().as_deref(), Some("HTTP/1.1 200 OK"));

        let message = self.engine.state().mint("msg_answer");
        let tell = |kind: &str, more: Value| {
            let mut data = json!({ "sessionID": session, "assistantMessageID": message, "ordinal": 0 });
            data.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            self.engine.state().publish(kind, &data, session);
        };
        tell("session.step.started", json!({}));
        let mut answer = String::new();
        let mut events = lines.filter_map(|line| line.strip_prefix("data: ").map(str::to_owned));
        loop {
            let event = events.next().expect("the answer broke off before its end");
            if event == "[DONE]" {
                break;
            }
            let event: Value = serde_json::from_str(&event).unwrap();
            let said = event["choices"][0]["delta"]["content"].as_str().unwrap();
            answer.push_str(said);
            tell("session.text.delta", json!({ "delta": said }));
        }
        let said = json!({
            "id": message, "type": "assistant", "time": { "created": entrypoints::NOW },
            "content": [{ "type": "text", "text": answer }],
        });
        self.engine.state().chats.get_mut(session).unwrap().messages.push(said);
        tell("session.text.ended", json!({ "text": answer }));
        self.engine.end_turn(session);
    }
}

impl EngineActivatorPort for CallingEngine {
    fn engine_owner(&self) -> codepuppy_contracts::entities::ServerOwner {
        self.engine.engine_owner()
    }

    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        self.engine.activate_engine(start)
    }

    fn deactivate_engine(&self, instance: EngineInstanceId, within_ms: u32) -> StopReport {
        self.engine.deactivate_engine(instance, within_ms)
    }

    fn disconnect_engine(&self, instance: EngineInstanceId) {
        self.engine.disconnect_engine(instance);
    }

    fn watch_losses(&self, watcher: Arc<dyn EngineLossWatcher>) {
        self.engine.watch_losses(watcher);
    }

    fn leave_through(&self, egress: Arc<EngineEgress>) {
        self.engine.leave_through(egress);
    }

    fn call_models_as(&self, account: Arc<AccountLink>) {
        self.account.set(account).ok();
    }

    fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
        self.engine.is_behind(instance, aspect)
    }
}

#[test]
fn p0_03_each_of_the_three_routes_streams_a_whole_answer_and_a_missing_key_never_spends_the_platform() {
    let (paid, direct, own) =
        (Arc::new(ModelPeer::default()), Arc::new(ModelPeer::default()), Arc::new(ModelPeer::default()));
    let serve = |peer: &Arc<ModelPeer>| {
        let peer = Arc::clone(peer);
        format!("{}/v1", entrypoints::serve(move |asked| peer.answer(asked)))
    };
    let mut world = World::new("w1-routes");
    let (state, models) = (Arc::clone(&world.platform.state), Arc::clone(&paid));
    world.platform.url = entrypoints::serve(move |asked| match asked.line.as_str() {
        "POST /v1/chat/completions" => models.answer(asked),
        _ => Platform::answer(&state, asked),
    });
    let elsewhere = [(byok_adapter("deepseek").unwrap().base_url, serve(&direct)), (OWN_ADDRESS, serve(&own))];
    let life = || {
        let (engine, account) = (Arc::clone(&world.engine), OnceLock::new());
        let engine = Arc::new(CallingEngine { engine, account, elsewhere: elsewhere.clone() });
        let host = world.compose_with(engine.clone()).desktop_host(world.config(Some(world.directory())));
        (engine, entrypoints::opened(runtime(host.open_window(Surface::Account), false)))
    };
    write(
        &world.root.path.join(codepuppy_storage::relative_path(LayoutKey::CustomProviders)),
        OWN_ENDPOINTS.as_bytes(),
    );
    let calls = || [paid.calls(), direct.calls(), own.calls()];
    let pick = |rt: &mut Runtime<WindowShell>, key: &codepuppy_contracts::models::ModelKey| {
        let window = rt.state.window();
        host_of(rt).models_action(window, feature_models::FeatureAction::Select(key.clone())).unwrap();
        refresh(rt);
    };
    // Sends `prompt`; its answer shows while the model still speaks, then whole, and the turn is over.
    let converse = |engine: &CallingEngine, rt: &mut Runtime<WindowShell>, peer: &ModelPeer, prompt: &str| {
        let pieces = peer.streams();
        let session = entrypoints::send(&world, rt, prompt);
        std::thread::scope(|scope| {
            scope.spawn(|| engine.run_turn(&session));
            pieces.send(piece("The first half,")).unwrap();
            entrypoints::until(rt, "the first half", |rt| entrypoints::shows(rt, "The first half,"));
            assert!(world.engine.is_running(&session), "the model still speaks");
            pieces.send(piece(" and the rest.")).unwrap();
            pieces.send(String::from("[DONE]")).unwrap();
            drop(pieces);
        });
        entrypoints::until(rt, "the whole answer", |rt| {
            entrypoints::shows(rt, "The first half, and the rest.")
                && entrypoints::node(rt, "conversation/stop").is_none()
        });
        let (bearer, body) = peer.asked.lock().unwrap().last().cloned().unwrap();
        assert_eq!(body["messages"][0]["content"], prompt);
        (bearer.unwrap(), body["model"].as_str().unwrap().to_owned())
    };
    let byok_pick = model_key(ModelSource::Byok, BYOK, "deepseek-v4-pro");
    let own_pick = model_key(ModelSource::Custom, "my-openai", "gpt-5.4");

    // The platform's relay, with the account's own credential for models.
    let (engine, mut rt) = life();
    entrypoints::ready_to_chat(&world, &mut rt, "acct_a");
    let relayed = converse(&engine, &mut rt, &paid, "over the platform");
    assert_eq!(relayed, (access_token("acct_a", "model.invoke", 1), String::from("deepseek-v4-flash")));
    assert_eq!(calls(), [1, 0, 0]);

    // A pick whose key is missing is not sent at all: not to its provider and not to the paid relay.
    for unkeyed in [&byok_pick, &own_pick] {
        pick(&mut rt, unkeyed);
        entrypoints::fill(&mut rt, feature_conversation::COMPOSER, "without a key");
        press(&mut rt, "conversation/send");
        entrypoints::until(&mut rt, "the refusal", |rt| host_of(rt).pending_background_jobs() == 0);
        let snapshot = host_of(&rt).window_models(entrypoints::id_of(&rt));
        assert_eq!(snapshot.selected.as_ref(), Some(unkeyed));
        assert!(matches!(snapshot.send_block, Some(SendBlockReason::Selected(_))), "{:?}", snapshot.send_block);
        assert_eq!((world.engine.prompts_of("without a key"), calls()), (0, [1, 0, 0]));
        assert_eq!(entrypoints::value(&rt, feature_conversation::COMPOSER), "without a key", "nothing typed is lost");
        entrypoints::empty(&mut rt, feature_conversation::COMPOSER);
    }

    // The keys are saved, and an engine that has them registers the provider.
    let link = engine.account.get().unwrap();
    link.save_byok_key(provider("deepseek"), secret("sk-w1-direct")).unwrap();
    save_own_key(host_of(&rt), "sk-w1-own");
    world.engine.state().platform.push((BYOK.to_owned(), String::from("deepseek-v4-pro")));
    drop((engine, rt));
    let (engine, mut rt) = life();
    entrypoints::go(&mut rt, Surface::Models);
    press(&mut rt, "models/picker");
    entrypoints::until(&mut rt, "the engine's models", |rt| {
        let facts = host_of(rt).models_snapshot().engine.facts;
        matches!(facts, codepuppy_contracts::models::EngineModelFacts::Ready(models) if !models.is_empty())
    });
    press(&mut rt, "models/picker");
    entrypoints::go(&mut rt, Surface::Conversation);

    pick(&mut rt, &byok_pick);
    let direct_call = converse(&engine, &mut rt, &direct, "straight to the provider");
    assert_eq!(direct_call, (String::from("sk-w1-direct"), String::from("deepseek-v4-pro")));
    pick(&mut rt, &own_pick);
    let own_call = converse(&engine, &mut rt, &own, "to my own endpoint");
    assert_eq!(own_call, (String::from("sk-w1-own"), String::from("gpt-5.4")));
    assert_eq!(calls(), [1, 1, 1], "each answer came from its own service, and the paid one was asked once");
    world.nothing_left_this_computer();
}
