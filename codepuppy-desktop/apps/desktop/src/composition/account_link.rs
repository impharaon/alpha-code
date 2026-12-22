//! What the network adapters ask the account domain: which endpoints are in force and which
//! credential a request carries. The adapters are built before the host has its account domain, so
//! the host binds the domain once and until then every question is answered with "nothing". A
//! managed engine asks here too, once per start, for what it calls models with.

use std::sync::{Arc, OnceLock};

use codepuppy_account::{
    AccountService, Edition, EndpointInputs, EndpointSet, EnvironmentTier, EnvironmentsV1, PlatformPurposeScope,
    ProcessEndpointOverrides, RouteSelection, TokenPurpose,
};
use codepuppy_cloud::CloudRoute;
use codepuppy_contracts::entities::{AccountEpoch, CloudAuthMode};
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::Redacted;
use codepuppy_platform::{CloudCredentialPort, EndpointSource};

use crate::bindings::settings::DesktopSettings;

/// The account domain and what its endpoint resolution reads.
pub struct AccountFactsSource {
    pub service: Arc<AccountService>,
    pub settings: Arc<DesktopSettings>,
    pub registry: EnvironmentsV1,
    pub tier: EnvironmentTier,
    pub process: ProcessEndpointOverrides,
}

/// The platform's model proxy and the credential it takes. One is of no use without the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformModels {
    pub base_url: String,
    pub credential: Redacted<String>,
}

/// What an engine of one account calls models with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelAccess {
    /// `None` while the account holds no valid credential for models.
    pub platform: Option<PlatformModels>,
    /// The user's own key of each provider that has one.
    pub provider_keys: Vec<(ProviderId, Redacted<String>)>,
}

/// The account domain of one host, bound when the host is assembled.
#[derive(Default)]
pub struct AccountLink(OnceLock<AccountFactsSource>);

impl AccountLink {
    /// Binds the account domain. The first one stays: a host has one account domain for its life.
    pub fn bind(&self, source: AccountFactsSource) {
        self.0.set(source).ok();
    }

    /// The access token of the route's own purpose, only while `epoch` is the current account.
    fn token(&self, epoch: AccountEpoch, purpose: TokenPurpose) -> Option<Redacted<String>> {
        let lease = self.0.get()?.service.credential_for(purpose).ok()?;
        (lease.epoch == epoch).then_some(lease.token.access_token)
    }

    /// The signed-in account's own endpoints: process pins, then the settings document's, then the
    /// login discovery, then the locked registry.
    fn route(&self) -> Option<RouteSelection> {
        let account = self.0.get()?;
        let manual = account.settings.shared_snapshot().endpoints.clone().unwrap_or_default();
        account.service.resolve_endpoints(&account.process, &manual).ok()
    }

    /// What an engine started for the account of `epoch` calls models with. The platform credential
    /// is handed out only while that account is the current one.
    pub fn model_access(&self, epoch: AccountEpoch) -> ModelAccess {
        let platform = || {
            let credential = self.token(epoch, TokenPurpose::platform(PlatformPurposeScope::ModelInvoke))?;
            Some(PlatformModels { base_url: self.route()?.model_route().base_url.to_string(), credential })
        };
        let own = self.0.get().map(|account| &account.service);
        let provider_keys = own.into_iter().flat_map(|service| {
            let keyed = service.snapshot().byok_providers.into_iter();
            keyed.filter_map(|provider| service.byok_key(&provider).map(|key| (provider, key)))
        });
        ModelAccess { platform: platform(), provider_keys: provider_keys.collect() }
    }
}

impl EndpointSource for AccountLink {
    fn endpoints(&self, _edition: Option<Edition>) -> Option<EndpointSet> {
        self.route().map(|route| route.preferred)
    }
}

/// The endpoints of a browser sign-in. They never come from the discovery of the account signed in
/// before: the authorize page and the code exchange must reach the same issuer, whoever signs in.
pub struct SignInEndpoints(pub Arc<AccountLink>);

impl EndpointSource for SignInEndpoints {
    fn endpoints(&self, edition: Option<Edition>) -> Option<EndpointSet> {
        let account = self.0.0.get()?;
        let manual = account.settings.shared_snapshot().endpoints.clone().unwrap_or_default();
        let inputs = EndpointInputs {
            tier: account.tier,
            edition: edition.or(account.service.snapshot().edition),
            process: &account.process,
            manual: &manual,
            discovery: None,
        };
        account.registry.resolve(&inputs).ok().map(|route| route.preferred)
    }
}

/// The platform purpose each cloud route is authorised by: the gateway refuses a token of another
/// purpose. Mirrors `cloud-native-tools.ts` and `codepuppy-cloud-jobs.ts`. `None` for a route that
/// takes no platform token or that this build has no endpoint for.
const fn platform_purpose(route: CloudRoute) -> Option<PlatformPurposeScope> {
    match route {
        CloudRoute::WebSearch
        | CloudRoute::WebFetch
        | CloudRoute::Vision
        | CloudRoute::ImageGenerate
        | CloudRoute::Decide => Some(PlatformPurposeScope::ModelInvoke),
        CloudRoute::JobDispatch | CloudRoute::JobCancel => Some(PlatformPurposeScope::CloudDispatch),
        CloudRoute::JobStatus => Some(PlatformPurposeScope::CloudRead),
        CloudRoute::AccountStatus => Some(PlatformPurposeScope::AccountRead),
        CloudRoute::VideoUnderstand
        | CloudRoute::ArchiveTurn
        | CloudRoute::ArchiveKeywords
        | CloudRoute::WalletTicket
        | CloudRoute::LedgerPage => None,
    }
}

impl CloudCredentialPort for AccountLink {
    fn bearer(&self, epoch: AccountEpoch, auth: CloudAuthMode, route: CloudRoute) -> Option<Redacted<String>> {
        match auth {
            // A credential is never sent where the route's own purpose does not take it.
            _ if auth != route.required_auth() => None,
            CloudAuthMode::PlatformAccess => self.token(epoch, TokenPurpose::platform(platform_purpose(route)?)),
            CloudAuthMode::ArchiveAccess => self.token(epoch, TokenPurpose::ArchiveAccess),
            CloudAuthMode::None => None,
        }
    }
}
