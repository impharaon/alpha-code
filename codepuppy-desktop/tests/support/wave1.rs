//! Shared fixtures of the wave 1 desktop tests: a reversible stand-in for the key store,
//! deterministic randomness, a scripted browser and token endpoint, issued credentials, and a
//! host assembled over a real data root. Each test binary uses part of it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use codepuppy_account::{
    AccessToken, AccountIdentity, DiscoveredEndpoints, Edition, IssuedCredentials, PkceExchange, PlatformPurposeScope,
    ProcessEndpointOverrides, SignInGrant, TokenPurpose,
};
use codepuppy_contracts::entities::{AccountEpoch, AccountId};
use codepuppy_contracts::layout::EngineStorageRoots;
use codepuppy_contracts::ports::ManualClock;
use codepuppy_contracts::primitives::{Redacted, UtcTimestamp};
use codepuppy_desktop::bindings::account::code_challenge;
use codepuppy_desktop::composition::egress::EngineEgress;
use codepuppy_desktop::{
    AccountEpochSink, AccountGateway, Composition, DesktopHost, GatewayError, HostConfig, LinkOutcome, WindowShell,
    compose_with_sealer,
};
use codepuppy_models::AccountFacts;
use codepuppy_platform::web_surface::{BackendFailure, PartitionSpec, SurfacePlacement};
use codepuppy_platform::{
    EgressProxyHost, ManagedWebSurfaceCarrier, NativeWebViewBackend, SecretSource, SurfacePolicy, WebSurfaceHandle,
};
use codepuppy_storage::{CredentialSealer, SealError};
use codepuppy_ui::Locale;
use codepuppy_ui::host::Runtime;

use crate::support::{
    PLATFORM, TempRoot, catalog, environment, host_of, refresh, settle_writes, start_sign_in, workspace,
    write_engine_models,
};

/// `support::clock()` starts here; issued tokens stay valid for an hour past it.
pub const NOW_MS: i64 = 1_765_000_000_000;
pub const HOUR_MS: i64 = 3_600_000;
pub const MODEL_INVOKE: TokenPurpose = TokenPurpose::platform(PlatformPurposeScope::ModelInvoke);

/// A reversible stand-in for the operating system key store. Not encryption: it only proves the
/// adapter writes what the sealer returned and never the plaintext record.
pub struct ReversibleSealer;

const SEALED_PREFIX: &[u8] = b"test-sealed:";

impl CredentialSealer for ReversibleSealer {
    fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>, SealError> {
        Ok(SEALED_PREFIX.iter().copied().chain(plaintext.iter().map(|byte| byte ^ 0x5a)).collect())
    }

    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
        let body = sealed.strip_prefix(SEALED_PREFIX).ok_or(SealError::Unreadable)?;
        Ok(body.iter().map(|byte| byte ^ 0x5a).collect())
    }
}

/// Deterministic randomness for the verifier, the state nonce and proxy tokens.
#[derive(Default)]
pub struct CountingSecrets(AtomicU8);

impl SecretSource for CountingSecrets {
    fn fill(&self, out: &mut [u8]) -> io::Result<()> {
        let seed = self.0.fetch_add(1, Ordering::SeqCst);
        for (index, byte) in out.iter_mut().enumerate() {
            *byte = seed.wrapping_mul(31).wrapping_add(index as u8);
        }
        Ok(())
    }
}

/// The browser and the token endpoint: records what the host asked for and answers with the
/// next scripted grant.
#[derive(Default)]
pub struct ScriptedGateway {
    /// `(edition, state nonce, code challenge)` of every authorize page opened.
    pub authorized: Mutex<Vec<(Edition, String, String)>>,
    /// `(code, code verifier)` of every exchange.
    pub exchanged: Mutex<Vec<(String, String)>>,
    grants: Mutex<VecDeque<SignInGrant>>,
}

impl ScriptedGateway {
    pub fn will_grant(&self, grant: SignInGrant) {
        self.grants.lock().unwrap().push_back(grant);
    }

    pub fn last_authorized(&self) -> (Edition, String, String) {
        self.authorized.lock().unwrap().last().cloned().expect("no authorize page was opened")
    }

    pub fn last_exchanged(&self) -> (String, String) {
        self.exchanged.lock().unwrap().last().cloned().expect("no code was exchanged")
    }
}

impl AccountGateway for ScriptedGateway {
    fn open_authorize(&self, edition: Edition, state_nonce: &str, code_challenge: &str) -> Result<(), GatewayError> {
        self.authorized.lock().unwrap().push((edition, state_nonce.to_owned(), code_challenge.to_owned()));
        Ok(())
    }

    fn exchange(&self, exchange: &PkceExchange) -> Result<SignInGrant, GatewayError> {
        self.exchanged
            .lock()
            .unwrap()
            .push((exchange.code.expose_secret().clone(), exchange.code_verifier.expose_secret().clone()));
        self.grants.lock().unwrap().pop_front().ok_or(GatewayError::Refused)
    }
}

/// A native web view that does whatever the carrier asks.
#[derive(Default)]
pub struct NullWebViews;

impl NativeWebViewBackend for NullWebViews {
    fn create(&self, _handle: WebSurfaceHandle, _policy: &SurfacePolicy) -> Result<(), BackendFailure> {
        Ok(())
    }

    fn load(&self, _handle: WebSurfaceHandle, _url: &str) -> Result<(), BackendFailure> {
        Ok(())
    }

    fn place(&self, _handle: WebSurfaceHandle, _placement: SurfacePlacement) -> Result<(), BackendFailure> {
        Ok(())
    }

    fn destroy(&self, _handle: WebSurfaceHandle) -> Result<(), BackendFailure> {
        Ok(())
    }

    fn wipe_partition(&self, _partition: &PartitionSpec) -> Result<(), BackendFailure> {
        Ok(())
    }
}

pub fn issued(tag: &str) -> IssuedCredentials {
    let (issued_at, expires_at) =
        (UtcTimestamp::from_epoch_millis(NOW_MS), UtcTimestamp::from_epoch_millis(NOW_MS + HOUR_MS));
    let platform: BTreeMap<_, _> = PlatformPurposeScope::ROUTE_BUNDLE
        .into_iter()
        .map(|scope| (scope, AccessToken::new(Redacted::new(format!("{tag}-{}", scope.wire())), expires_at).unwrap()))
        .collect();
    let refresh_token = Redacted::new(format!("{tag}-refresh"));
    IssuedCredentials { issued_at, platform, archive: None, refresh_token }
}

pub fn grant(tag: &str, edition: Edition, discovery: Option<DiscoveredEndpoints>) -> SignInGrant {
    SignInGrant {
        identity: AccountIdentity {
            account_id: AccountId::new(format!("acct_{tag}")).unwrap(),
            display_name: format!("User {tag}"),
            masked_phone_or_email: String::from("138****1234"),
        },
        edition: Some(edition),
        credentials: issued(tag),
        discovery,
    }
}

pub fn found() -> DiscoveredEndpoints {
    DiscoveredEndpoints::new(
        "https://found-web.test",
        "https://found-gw.test",
        "https://found-account.test",
        "https://found-cloud.test",
        None,
    )
    .unwrap()
}

/// A first start: no account is signed in and the models domain knows it.
pub fn signed_out_config() -> HostConfig {
    HostConfig {
        workspace: Some(workspace()),
        account: AccountFacts {
            epoch: AccountEpoch::new(1),
            account: None,
            logged_in: false,
            account_usable: false,
            verified: true,
        },
        catalog: catalog(),
        locale: Locale::EnUs,
    }
}

/// A data root whose login credentials are sealed by [`ReversibleSealer`].
pub fn sealed_composition(root: &TempRoot) -> Composition {
    let sealer: Arc<dyn CredentialSealer> = Arc::new(ReversibleSealer);
    let composition =
        compose_with_sealer(&root.layout(), &EngineStorageRoots::IsolatedUnderDataRoot, Arc::clone(&sealer))
            .unwrap()
            .with_package_sealer(sealer);
    write_engine_models(&composition, &[(PLATFORM, "fable")]);
    composition
}

/// The outside world a test stands in for: the browser and token endpoint, process pins, the
/// web surfaces, the egress proxy and the clock. Every store is the data root's own.
pub struct Extras {
    pub process: ProcessEndpointOverrides,
    pub web_surfaces: Option<Arc<ManagedWebSurfaceCarrier<NullWebViews>>>,
    pub egress: Option<Arc<EgressProxyHost>>,
    pub clock: Arc<ManualClock>,
    /// Where the user works without a project; their memories are in it.
    pub user_folder: Option<PathBuf>,
}

impl Extras {
    pub fn none() -> Self {
        Self {
            process: ProcessEndpointOverrides::default(),
            web_surfaces: None,
            egress: None,
            clock: crate::support::clock(),
            user_folder: None,
        }
    }

    /// A user whose own folder is `folder`.
    pub fn of_user(folder: &TempRoot) -> Self {
        Self { user_folder: Some(folder.path.clone()), ..Self::none() }
    }
}

/// The host of `composition`'s data root, built through the same composition path as the binary:
/// only the network, the randomness, the web surfaces, the egress proxy and the clock differ.
pub fn start(composition: &Composition, gateway: &Arc<ScriptedGateway>, extras: Extras) -> DesktopHost {
    let mut environment = environment(None);
    environment.gateway = Arc::clone(gateway) as Arc<dyn AccountGateway>;
    environment.secrets = Arc::new(CountingSecrets::default());
    environment.process_endpoints = extras.process;
    environment.web_surfaces = extras.web_surfaces.map(|carrier| carrier as Arc<dyn AccountEpochSink>);
    environment.egress = extras.egress.map(|proxy| Arc::new(EngineEgress::new(proxy, None)));
    environment.clock = extras.clock;
    environment.user_files.default_folder = extras.user_folder;
    composition.desktop_host(signed_out_config(), environment)
}

/// Presses `button` on the account page, then hands the callback link with `code` to the host
/// the way the operating system would. The exchanged verifier must hash to the challenge the
/// authorize page received.
pub fn browser_sign_in(rt: &mut Runtime<WindowShell>, gateway: &ScriptedGateway, button: &str, code: &str) {
    let opened = gateway.authorized.lock().unwrap().len();
    start_sign_in(rt, button);
    settle_writes(rt);
    assert_eq!(gateway.authorized.lock().unwrap().len(), opened + 1, "{button} opened the authorize page");
    let (_, nonce, challenge) = gateway.last_authorized();
    let outcome = host_of(rt).ingest_deep_link(&format!("codepuppy://auth/callback?state={nonce}&code={code}"));
    assert_eq!(outcome.unwrap(), LinkOutcome::SignedIn { stored: true });
    let (exchanged_code, verifier) = gateway.last_exchanged();
    assert_eq!(exchanged_code, code);
    assert_eq!(code_challenge(&verifier), challenge, "the verifier belongs to the challenge the browser saw");
    refresh(rt);
}

/// The platform model credential the account domain hands out now.
pub fn token(host: &DesktopHost) -> String {
    host.account_service().unwrap().credential_for(MODEL_INVOKE).unwrap().token.access_token.expose_secret().clone()
}

/// A custom endpoint for `id`, serving one model.
pub fn endpoint(id: &str, base_url: &str) -> codepuppy_models::custom_providers::CustomProviderEntryV1 {
    use codepuppy_contracts::models::{ModelId, ProviderId};
    codepuppy_models::custom_providers::CustomProviderEntryV1 {
        provider_id: ProviderId::new(id).unwrap(),
        display_name: format!("{id} endpoint"),
        protocol: codepuppy_models::catalog_wire::ProviderProtocol::OpenAiCompatible,
        base_url: base_url.to_owned(),
        models: vec![codepuppy_models::custom_providers::CustomModelEntryV1 {
            id: ModelId::new("m1").unwrap(),
            image_input: false,
        }],
        enabled: true,
        has_credential: false,
    }
}
