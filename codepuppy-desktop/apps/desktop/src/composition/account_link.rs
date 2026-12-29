//! What the network adapters ask the account domain: which endpoints are in force and which
//! credential a request carries. The adapters are built before the host has its account domain, so
//! the host binds the domain once and until then every question is answered with "nothing". A
//! managed engine asks here too, once per start, for what it calls models with.

use std::any::Any;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use codepuppy_account::{
    AccountService, ByokKeyStatus, ByokKeyTable, Command as AccountCommand, Edition, EndpointInputs, EndpointSet,
    EnvironmentKey, EnvironmentTier, EnvironmentsV1, ModelAccess, PlatformPurposeScope, Ports,
    ProcessEndpointOverrides, RouteSelection, StoredKeys, TokenPurpose,
};
use codepuppy_cloud::CloudRoute;
use codepuppy_contracts::entities::{AccountEpoch, AccountId, CloudAuthMode};
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, Sha256Hasher};
use codepuppy_contracts::settings::EndpointOverridesV1;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_models::{KeptOffer, RegisteredFor, StoredModels, applied_platform_catalog, byok_adapter};
use codepuppy_permissions::partitions::{account_partition, policy_account};
use codepuppy_permissions::rules::AccountPartition;
use codepuppy_platform::{
    CatalogFetchError, CloudCredentialPort, EndpointSource, PlatformModelCatalog, ProbeFailure, ProbeTarget,
    ServiceProbe,
};
use codepuppy_storage::{CredentialFileStore, CustomProvidersFileStore, read_raw};

use super::PlatformWriteHardening;
use crate::application::HostError;
use crate::bindings::models::custom_list_of;
use crate::bindings::settings::DesktopSettings;

/// The account domain and what its endpoint resolution reads.
pub struct AccountFactsSource {
    pub service: Arc<AccountService>,
    pub settings: Arc<DesktopSettings>,
    pub registry: EnvironmentsV1,
    pub tier: EnvironmentTier,
    pub process: ProcessEndpointOverrides,
}

impl AccountFactsSource {
    /// The endpoints the settings document pins.
    fn manual_endpoints(&self) -> EndpointOverridesV1 {
        self.settings.shared_snapshot().endpoints.clone().unwrap_or_default()
    }
}

/// The provider keys in the credential files the account domain writes.
fn stored_keys(ports: &dyn Ports) -> Result<ByokKeyTable, StorageFailure> {
    let files = (ports as &dyn Any).downcast_ref::<CredentialFileStore>();
    files.map_or_else(|| Ok(ByokKeyTable::default()), CredentialFileStore::read_keys)
}

/// The account domain of one host, bound when the host is assembled.
#[derive(Default)]
pub struct AccountLink {
    account: OnceLock<AccountFactsSource>,
    /// The names the keys of providers have in the environment, with what this process found there.
    environment_keys: Vec<EnvironmentKey>,
}

impl AccountLink {
    pub fn with_keys_in(environment_keys: Vec<EnvironmentKey>) -> Self {
        Self { environment_keys, ..Self::default() }
    }

    /// Binds the account domain. The first one stays: a host has one account domain for its life. From
    /// here on a key can be edited, which a start that restores the stored ones later has not read yet.
    pub fn bind(&self, source: AccountFactsSource) {
        source.service.read_stored_keys_with(stored_keys);
        source.service.look_for_keys_in(self.environment_keys.clone());
        self.account.set(source).ok();
    }

    /// The access token of the route's own purpose, only while `epoch` is the current account.
    fn token(&self, epoch: AccountEpoch, purpose: TokenPurpose) -> Option<Redacted<String>> {
        let lease = self.account.get()?.service.credential_for(purpose).ok()?;
        (lease.epoch == epoch).then_some(lease.token.access_token)
    }

    /// The signed-in account's own endpoints: process pins, then the settings document's, then the
    /// login discovery, then the locked registry.
    fn route(&self) -> Option<RouteSelection> {
        let account = self.account.get()?;
        let manual = account.manual_endpoints();
        account.service.resolve_endpoints(&account.process, &manual).ok()
    }

    /// Who is signed in while `epoch` is the current one's; `None` when nobody is.
    pub fn account_id(&self, epoch: AccountEpoch) -> Option<AccountId> {
        let current = self.account.get()?.service.snapshot();
        current.account.filter(|_| current.epoch == epoch)
    }

    /// Whose rules what works for the user now goes by.
    pub fn policy_partition(&self) -> AccountPartition {
        account_partition(self.account.get().and_then(|account| account.service.snapshot().account).as_ref())
    }

    /// What an engine started for the account of `epoch` calls models with; `None` once another
    /// account is the current one. A host without an account domain has nothing to call them with.
    pub fn model_access(&self, epoch: AccountEpoch) -> Option<ModelAccess> {
        let Some(account) = self.account.get() else { return Some(ModelAccess::default()) };
        let manual = account.manual_endpoints();
        account.service.model_access(epoch, &account.process, &manual).ok()
    }

    /// Which providers have a key, and the revision of everything models are called with. It names no
    /// key, so a page may show it.
    pub fn byok_status(&self) -> ByokKeyStatus {
        self.account.get().map(|account| account.service.byok_status()).unwrap_or_default()
    }

    /// Seals `api_key` as the key of `provider`, a built-in one by display id, and returns what has a key then. [`Self::model_access`] gives it out from here on; when it could not
    /// be stored, the key before stays in force. Writes a file, so it is never called from a frame.
    pub fn save_byok_key(&self, provider: ProviderId, api_key: Redacted<String>) -> Result<ByokKeyStatus, HostError> {
        self.edit_byok(AccountCommand::SetByokKey { provider, api_key })
    }

    /// Removes the key of `provider`, on the terms of [`Self::save_byok_key`].
    pub fn remove_byok_key(&self, provider: ProviderId) -> Result<ByokKeyStatus, HostError> {
        self.edit_byok(AccountCommand::RemoveByokKey { provider })
    }

    fn edit_byok(&self, edit: AccountCommand) -> Result<ByokKeyStatus, HostError> {
        let account = self.account.get().ok_or(HostError::AccountUnavailable)?;
        account.service.apply(edit)?;
        Ok(account.service.byok_status())
    }

    /// What an earlier run left of the models in `layout`, with the keys there are now: enough for the
    /// picker and the checks before a send, so neither has to start an engine. What is missing or damaged
    /// is left out. Reads files, so it is never called from a frame, and only once the stored credentials
    /// were restored: until then no provider has a key.
    pub fn stored_models(&self, layout: &ResolvedDataLayout) -> StoredModels {
        let bytes = |key| match read_raw(layout.path(key)) {
            Ok(RawReadOutcome::Bytes(bytes)) => Some(bytes),
            Ok(RawReadOutcome::Missing) | Err(_) => None,
        };
        let (platform, byok) = (bytes(LayoutKey::LiveModels), bytes(LayoutKey::ByokCatalog));
        let ByokKeyStatus { configured, services, stored, .. } = self.byok_status();
        let keyed = services.into_keys().collect();
        let endpoints = CustomProvidersFileStore::new(layout, Arc::new(PlatformWriteHardening)).read_document();
        StoredModels {
            custom: endpoints.ok().flatten().and_then(|document| custom_list_of(&document, &keyed).ok()),
            configured_byok: self.account.get().filter(|_| stored != StoredKeys::Unread).map(|_| configured),
            ..StoredModels::of_catalogs(platform.as_deref(), byok.as_deref())
        }
    }

    /// What an engine that starts now registers its models for. An engine reads all of it as it starts
    /// (`EngineConfigFiles` and the injection of its sidecar): the platform's address and catalog, the
    /// providers there are keys of, the user's own endpoints and configuration, and what this version
    /// comes with. Which keys they are changes no model, and none is taken in here. Reads files, so it
    /// is never called from a frame. Until the stored credentials were restored nobody is signed in and
    /// no provider has a key.
    pub fn registers_for(&self, layout: &ResolvedDataLayout) -> RegisteredFor {
        let account = self.account.get().and_then(|account| account.service.snapshot().account);
        let account = account.and_then(|account| Some(policy_account(&account)?.key().to_owned()));
        let bytes = |key| match read_raw(layout.path(key)) {
            Ok(RawReadOutcome::Bytes(bytes)) => bytes,
            Ok(RawReadOutcome::Missing) | Err(_) => Vec::new(),
        };
        // The same offer may be written differently each time it is fetched.
        let platform = KeptOffer::read(&bytes(LayoutKey::LiveModels)).and_then(|kept| kept.seen_by(account.as_deref()));
        let platform = platform.and_then(|catalog| serde_json::to_vec(&applied_platform_catalog(&catalog, "")).ok());
        let address = self.route().map(|route| route.preferred.platform.to_string());
        let mut parts = vec![
            env!("CARGO_PKG_VERSION").as_bytes().to_vec(),
            address.unwrap_or_default().into_bytes(),
            platform.unwrap_or_default(),
            bytes(LayoutKey::ByokCatalog),
            bytes(LayoutKey::CustomProviders),
            bytes(LayoutKey::Config),
        ];
        let keyed = self.byok_status();
        // What was registered while they could not be read is for none that can.
        parts.extend((keyed.stored != StoredKeys::Read).then(|| b"unread".to_vec()));
        parts.extend(keyed.configured.iter().map(|provider| provider.as_str().as_bytes().to_vec()));
        for service in keyed.services.keys() {
            parts.extend([service.provider.as_str(), &service.address].map(|part| part.as_bytes().to_vec()));
        }
        let mut configuration = Sha256Hasher::new();
        for part in parts {
            // Of equal length each, so that no two configurations read the same.
            configuration.update(Sha256Digest::hash_bytes(&part).as_bytes());
        }
        RegisteredFor { account, configuration: configuration.finalize() }
    }

    /// The addresses an engine of the current account is sent to: the platform's website, models and
    /// account service, and the service of each provider the user has a key of. The cloud and its
    /// tools are the host's own to call (ADR-055#cloud), so they are not among them.
    pub fn engine_addresses(&self) -> Vec<String> {
        let Some(account) = self.account.get() else { return Vec::new() };
        let route = self.route();
        let sets = route.iter().flat_map(|route| [Some(&route.preferred), route.direct_fallback.as_ref()]).flatten();
        let platform = sets.flat_map(|set| [&set.web, &set.platform, &set.account]).map(ToString::to_string);
        let keyed = self.model_access(account.service.snapshot().epoch).unwrap_or_default().provider_keys;
        let providers = keyed.iter().filter_map(|(provider, _)| byok_adapter(provider.as_str()));
        platform.chain(providers.map(|adapter| adapter.base_url.to_owned())).collect()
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
        let account = self.0.account.get()?;
        let manual = account.manual_endpoints();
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
        // A video question is a job too; its clip travels with the dispatch.
        CloudRoute::JobDispatch
        | CloudRoute::JobCancel
        | CloudRoute::UploadPermit
        | CloudRoute::VideoUnderstand
        | CloudRoute::ScheduleMake
        | CloudRoute::ScheduleChange
        | CloudRoute::ScheduleEnd => Some(PlatformPurposeScope::CloudDispatch),
        CloudRoute::JobStatus | CloudRoute::Schedules | CloudRoute::FiredJobs | CloudRoute::ScheduleRuns => {
            Some(PlatformPurposeScope::CloudRead)
        }
        CloudRoute::JobFiles => Some(PlatformPurposeScope::ArtifactRead),
        CloudRoute::AccountStatus | CloudRoute::AccountOverview | CloudRoute::LedgerPage => {
            Some(PlatformPurposeScope::AccountRead)
        }
        // The archive takes its own credential, never a platform one.
        CloudRoute::ArchiveTurn | CloudRoute::ArchiveKeywords | CloudRoute::WalletTicket => None,
    }
}

/// Where the models a user can choose come from. None of it is called from a frame.
pub trait CatalogFeedPort: Send + Sync {
    /// The platform catalog as the account of `epoch` sees it.
    fn fetch(&self, epoch: AccountEpoch) -> Result<Vec<u8>, CatalogFetchError>;

    /// The providers a user can bring a key of, which are the same for everybody.
    fn fetch_providers(&self) -> Result<Vec<u8>, CatalogFetchError>;

    /// How long the service of `target` takes to answer with its key.
    fn ask_service(&self, target: ProbeTarget) -> Result<Duration, ProbeFailure>;
}

/// The lists of the platform, the first of them read with the credential the account calls models with.
pub struct AccountCatalog {
    pub catalog: PlatformModelCatalog,
    pub account: Arc<AccountLink>,
    pub services: ServiceProbe,
}

impl CatalogFeedPort for AccountCatalog {
    fn fetch(&self, epoch: AccountEpoch) -> Result<Vec<u8>, CatalogFetchError> {
        let purpose = TokenPurpose::platform(PlatformPurposeScope::ModelInvoke);
        self.catalog.fetch(self.account.token(epoch, purpose).ok_or(CatalogFetchError::Unauthorized)?)
    }

    fn fetch_providers(&self) -> Result<Vec<u8>, CatalogFetchError> {
        self.catalog.fetch_providers()
    }

    fn ask_service(&self, target: ProbeTarget) -> Result<Duration, ProbeFailure> {
        self.services.ask(target)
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
