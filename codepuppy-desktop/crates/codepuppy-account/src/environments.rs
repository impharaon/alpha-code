//! Locked `EnvironmentsV1` registry and the four-tier endpoint precedence (writer
//! `endpoint-routing`).
//!
//! The registry mirrors `packages/codepuppy-contracts-consumer/src/config.ts` and the vendored
//! `environments.v1.json`; the resolver mirrors `codepuppy-endpoints.ts` and
//! `endpoint-routing.ts`. Precedence, per endpoint key, highest first:
//! process environment > manual `EndpointOverridesV1` > login discovery > locked default.
//! The routed triple (`platform`, `cloud`, `mcp`) switches together: the first tier that sets any
//! of the three decides the [`EndpointSource`], and only the locked default or a discovery that
//! exactly names the registry relay can route through the relay.

use std::collections::BTreeMap;
use std::fmt;

use codepuppy_contracts::settings::EndpointOverridesV1;
use serde::{Deserialize, Serialize};

/// Path of the model proxy API below the platform endpoint (`CODEPUPPY_BASE_URL`).
pub const MODEL_API_PATH: &str = "/v1";
/// Path of the cloud MCP facade below the cloud endpoint.
pub const MCP_PATH: &str = "/mcp";
/// Hands on what GitHub serves, by the same path, to where GitHub itself is hard to reach
/// (`githubContentRelayHost`).
pub const GITHUB_RELAY_HOST: &str = "github-hk.codepuppy.cn";

/// Deployment tier selected by the build (`ALPHA_ENV`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EnvironmentTier {
    Prod,
    Staging,
    Dev,
}

/// Regional edition of an account (`regionRouting`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edition {
    Cn,
    Intl,
}

impl Edition {
    /// Reads the wire form (`cn` / `intl`); any other value is not an edition.
    pub fn parse_wire(text: &str) -> Option<Self> {
        match text {
            "cn" => Some(Self::Cn),
            "intl" => Some(Self::Intl),
            _ => None,
        }
    }
}

/// Whether an edition reaches the routed triple through the relay or directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouteMode {
    Relay,
    Direct,
}

/// The five endpoint keys of `EndpointSet` and `EndpointOverridesV1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EndpointKey {
    Web,
    Platform,
    Account,
    Cloud,
    Mcp,
}

impl EndpointKey {
    pub const ALL: [Self; 5] = [Self::Web, Self::Platform, Self::Account, Self::Cloud, Self::Mcp];
    /// The keys that switch together between relay and direct.
    pub const ROUTED: [Self; 3] = [Self::Platform, Self::Cloud, Self::Mcp];

    /// Process environment variable the composition root reads for this key.
    pub const fn process_variable(self) -> &'static str {
        match self {
            Self::Web => "CODEPUPPY_WEB_URL",
            Self::Platform => "CODEPUPPY_PLATFORM_URL",
            Self::Account => "CODEPUPPY_ACCOUNT_URL",
            Self::Cloud => "CODEPUPPY_CLOUD_URL",
            Self::Mcp => "CODEPUPPY_MCP_URL",
        }
    }
}

/// Why an endpoint value was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum EndpointError {
    #[error("the endpoint is not a valid absolute http(s) URL")]
    Malformed,
    #[error("the endpoint must use https; plain http is allowed only for a loopback host where permitted")]
    InsecureScheme,
    #[error("the endpoint must not embed user information")]
    UserInfo,
    #[error("the endpoint must not carry a query or fragment")]
    QueryOrFragment,
    #[error("the endpoint must be a bare origin without a path or trailing slash")]
    NotOrigin,
}

/// Field of a registry entry, for error reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RegistryField {
    Issuer,
    Direct(EndpointKey),
    Relay(EndpointKey),
    ServiceAccount,
}

/// Why a registry or a resolution request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum EnvironmentsError {
    #[error("{tier:?} {field:?}: {error}")]
    InvalidEndpoint { tier: EnvironmentTier, field: RegistryField, error: EndpointError },
    #[error("{0:?}: the direct mcp endpoint must equal the direct cloud endpoint plus /mcp")]
    McpMismatch(EnvironmentTier),
    #[error("{0:?}: an edition routes through the relay but no relay endpoints are declared")]
    RelayMissing(EnvironmentTier),
    #[error("{0:?} is registered twice")]
    DuplicateTier(EnvironmentTier),
    #[error("a dial code must be one to four digits without a leading zero")]
    InvalidDialCode,
    #[error("{0:?} is not registered")]
    Unregistered(EnvironmentTier),
}

struct ParsedUrl<'a> {
    https: bool,
    host: &'a str,
    path: &'a str,
}

impl ParsedUrl<'_> {
    fn is_loopback(&self) -> bool {
        self.host.eq_ignore_ascii_case("localhost") || self.host == "127.0.0.1" || self.host == "[::1]"
    }
}

fn strip_scheme(raw: &str) -> Option<(bool, &str)> {
    for (prefix, https) in [("https://", true), ("http://", false)] {
        if let Some(head) = raw.get(..prefix.len())
            && head.eq_ignore_ascii_case(prefix)
        {
            return raw.get(prefix.len()..).map(|rest| (https, rest));
        }
    }
    None
}

fn valid_port(port: &str) -> bool {
    !port.is_empty()
        && port.len() <= 5
        && port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u32>().is_ok_and(|value| (1..=65_535).contains(&value))
}

fn split_host_port(authority: &str) -> Result<&str, EndpointError> {
    let (host, port) = if authority.starts_with('[') {
        let close = authority.find(']').ok_or(EndpointError::Malformed)?;
        let (host, rest) = authority.split_at(close.saturating_add(1));
        let inner = host.get(1..host.len().saturating_sub(1)).unwrap_or_default();
        if inner.is_empty() || !inner.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b':' || byte == b'.') {
            return Err(EndpointError::Malformed);
        }
        match rest.strip_prefix(':') {
            Some(port) => (host, Some(port)),
            None if rest.is_empty() => (host, None),
            None => return Err(EndpointError::Malformed),
        }
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    let bracketed = host.starts_with('[');
    if host.is_empty()
        || (!bracketed && !host.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.'))
    {
        return Err(EndpointError::Malformed);
    }
    if port.is_some_and(|port| !valid_port(port)) {
        return Err(EndpointError::Malformed);
    }
    Ok(host)
}

fn parse_url(raw: &str) -> Result<ParsedUrl<'_>, EndpointError> {
    if raw.is_empty() || raw.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err(EndpointError::Malformed);
    }
    let (https, rest) = strip_scheme(raw).ok_or(EndpointError::Malformed)?;
    if raw.contains(['?', '#']) {
        return Err(EndpointError::QueryOrFragment);
    }
    let (authority, path) = rest.find('/').map_or((rest, ""), |index| rest.split_at(index));
    if authority.contains('@') {
        return Err(EndpointError::UserInfo);
    }
    let host = split_host_port(authority)?;
    Ok(ParsedUrl { https, host, path })
}

/// A validated http(s) endpoint without user information, query or fragment.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EndpointUrl(String);

impl EndpointUrl {
    /// Accepts a process environment, manual pin or discovery value (`strip` in
    /// `codepuppy-endpoints.ts`): trailing slashes are removed, and the value must use https or
    /// plain http on a loopback host. A refused value falls through to the next tier.
    pub fn parse_override(raw: &str) -> Result<Self, EndpointError> {
        let trimmed = raw.trim_end_matches('/');
        let parsed = parse_url(trimmed)?;
        if !parsed.https && !parsed.is_loopback() {
            return Err(EndpointError::InsecureScheme);
        }
        Ok(Self(trimmed.to_owned()))
    }

    /// Accepts a locked registry value exactly as written: nothing is normalised, so a trailing
    /// slash or a path on an origin field is an error rather than silently repaired.
    fn parse_registry(raw: &str, allow_loopback_http: bool, origin: bool) -> Result<Self, EndpointError> {
        let parsed = parse_url(raw)?;
        if origin && !parsed.path.is_empty() {
            return Err(EndpointError::NotOrigin);
        }
        if !parsed.https && !(allow_loopback_http && parsed.is_loopback()) {
            return Err(EndpointError::InsecureScheme);
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// This endpoint followed by a fixed API path such as [`MODEL_API_PATH`].
    pub fn joined(&self, path: &str) -> Self {
        Self(format!("{}{path}", self.0))
    }
}

impl fmt::Debug for EndpointUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EndpointUrl({:?})", self.0)
    }
}

impl fmt::Display for EndpointUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One complete set of service endpoints.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EndpointSet {
    pub web: EndpointUrl,
    pub platform: EndpointUrl,
    pub account: EndpointUrl,
    pub cloud: EndpointUrl,
    pub mcp: EndpointUrl,
}

impl EndpointSet {
    pub const fn get(&self, key: EndpointKey) -> &EndpointUrl {
        match key {
            EndpointKey::Web => &self.web,
            EndpointKey::Platform => &self.platform,
            EndpointKey::Account => &self.account,
            EndpointKey::Cloud => &self.cloud,
            EndpointKey::Mcp => &self.mcp,
        }
    }
}

/// The routed triple of a relay.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RelayEndpoints {
    pub platform: EndpointUrl,
    pub cloud: EndpointUrl,
    pub mcp: EndpointUrl,
}

/// Raw registry values of one endpoint set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EndpointSpec<'a> {
    pub web: &'a str,
    pub platform: &'a str,
    pub account: &'a str,
    pub cloud: &'a str,
    pub mcp: &'a str,
}

/// Raw registry values of a relay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelaySpec<'a> {
    pub platform: &'a str,
    pub cloud: &'a str,
    pub mcp: &'a str,
}

/// Raw registry values of one environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvironmentSpec<'a> {
    pub issuer: &'a str,
    pub direct: EndpointSpec<'a>,
    pub relay: Option<RelaySpec<'a>>,
    pub route_mode_cn: RouteMode,
    pub route_mode_intl: RouteMode,
    pub service_account: &'a str,
}

/// Raw `regionRouting` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegionRoutingSpec<'a> {
    pub dial_code_editions: &'a [(&'a str, Edition)],
    pub other_edition: Edition,
}

/// Which plain-http endpoints a registry may hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RegistryPolicy {
    /// https everywhere in `Prod` and `Staging`; loopback http only in `Dev`.
    Production,
    /// Explicit test override: loopback http is accepted in every tier.
    AllowLoopbackForTests,
}

impl RegistryPolicy {
    const fn allows_loopback_http(self, tier: EnvironmentTier) -> bool {
        matches!(self, Self::AllowLoopbackForTests) || matches!(tier, EnvironmentTier::Dev)
    }
}

/// One validated registry entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvironmentEntry {
    pub issuer: EndpointUrl,
    pub direct: EndpointSet,
    pub relay: Option<RelayEndpoints>,
    pub route_mode_cn: RouteMode,
    pub route_mode_intl: RouteMode,
    pub service_account: EndpointUrl,
}

impl EnvironmentEntry {
    pub const fn route_mode(&self, edition: Edition) -> RouteMode {
        match edition {
            Edition::Cn => self.route_mode_cn,
            Edition::Intl => self.route_mode_intl,
        }
    }

    fn relayed_direct(&self, relay: &RelayEndpoints) -> EndpointSet {
        EndpointSet {
            platform: relay.platform.clone(),
            cloud: relay.cloud.clone(),
            mcp: relay.mcp.clone(),
            ..self.direct.clone()
        }
    }
}

fn parse_dial_code(raw: &str) -> Result<&str, EnvironmentsError> {
    let digits = raw.strip_prefix('+').unwrap_or(raw);
    let well_formed =
        (1..=4).contains(&digits.len()) && !digits.starts_with('0') && digits.bytes().all(|byte| byte.is_ascii_digit());
    if well_formed { Ok(digits) } else { Err(EnvironmentsError::InvalidDialCode) }
}

const LOCKED_DIAL_CODES: [(&str, Edition); 1] = [("86", Edition::Cn)];

const LOCKED_PROD: EnvironmentSpec<'static> = EnvironmentSpec {
    issuer: "https://auth.codepuppy.cn",
    direct: EndpointSpec {
        web: "https://codepuppy.cn",
        platform: "https://gateway.codepuppy.cn",
        account: "https://account.codepuppy.cn",
        cloud: "https://cloud.codepuppy.cn",
        mcp: "https://cloud.codepuppy.cn/mcp",
    },
    relay: Some(RelaySpec {
        platform: "https://gateway-hk.codepuppy.cn",
        cloud: "https://cloud-hk.codepuppy.cn",
        mcp: "https://cloud-hk.codepuppy.cn/mcp",
    }),
    route_mode_cn: RouteMode::Relay,
    route_mode_intl: RouteMode::Direct,
    service_account: "https://account-edge.codepuppy.cn",
};

/// The validated environments registry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvironmentsV1 {
    dial_code_editions: BTreeMap<String, Edition>,
    other_edition: Edition,
    environments: BTreeMap<EnvironmentTier, EnvironmentEntry>,
}

impl EnvironmentsV1 {
    /// The registry compiled into the application (`environments.v1.json`, schema version 1).
    pub fn locked() -> Result<Self, EnvironmentsError> {
        Self::new(
            RegionRoutingSpec { dial_code_editions: &LOCKED_DIAL_CODES, other_edition: Edition::Intl },
            &[(EnvironmentTier::Prod, LOCKED_PROD)],
            RegistryPolicy::Production,
        )
    }

    /// Validates a registry with the invariants of `loadEnvironments`.
    pub fn new(
        region: RegionRoutingSpec<'_>,
        environments: &[(EnvironmentTier, EnvironmentSpec<'_>)],
        policy: RegistryPolicy,
    ) -> Result<Self, EnvironmentsError> {
        let mut dial_code_editions = BTreeMap::new();
        for (code, edition) in region.dial_code_editions {
            dial_code_editions.insert(parse_dial_code(code)?.to_owned(), *edition);
        }
        let mut validated = BTreeMap::new();
        for (tier, spec) in environments {
            let entry = Self::entry_from_spec(*tier, spec, policy)?;
            if validated.insert(*tier, entry).is_some() {
                return Err(EnvironmentsError::DuplicateTier(*tier));
            }
        }
        Ok(Self { dial_code_editions, other_edition: region.other_edition, environments: validated })
    }

    fn entry_from_spec(
        tier: EnvironmentTier,
        spec: &EnvironmentSpec<'_>,
        policy: RegistryPolicy,
    ) -> Result<EnvironmentEntry, EnvironmentsError> {
        let loopback = policy.allows_loopback_http(tier);
        let field = |field: RegistryField, raw: &str, origin: bool| {
            EndpointUrl::parse_registry(raw, loopback, origin).map_err(|error| EnvironmentsError::InvalidEndpoint {
                tier,
                field,
                error,
            })
        };
        let direct = EndpointSet {
            web: field(RegistryField::Direct(EndpointKey::Web), spec.direct.web, true)?,
            platform: field(RegistryField::Direct(EndpointKey::Platform), spec.direct.platform, true)?,
            account: field(RegistryField::Direct(EndpointKey::Account), spec.direct.account, true)?,
            cloud: field(RegistryField::Direct(EndpointKey::Cloud), spec.direct.cloud, true)?,
            mcp: field(RegistryField::Direct(EndpointKey::Mcp), spec.direct.mcp, false)?,
        };
        if direct.mcp != direct.cloud.joined(MCP_PATH) {
            return Err(EnvironmentsError::McpMismatch(tier));
        }
        let relay = match &spec.relay {
            Some(relay) => Some(RelayEndpoints {
                platform: field(RegistryField::Relay(EndpointKey::Platform), relay.platform, true)?,
                cloud: field(RegistryField::Relay(EndpointKey::Cloud), relay.cloud, true)?,
                mcp: field(RegistryField::Relay(EndpointKey::Mcp), relay.mcp, false)?,
            }),
            None => None,
        };
        let relays = [spec.route_mode_cn, spec.route_mode_intl].contains(&RouteMode::Relay);
        if relays && relay.is_none() {
            return Err(EnvironmentsError::RelayMissing(tier));
        }
        Ok(EnvironmentEntry {
            issuer: field(RegistryField::Issuer, spec.issuer, true)?,
            direct,
            relay,
            route_mode_cn: spec.route_mode_cn,
            route_mode_intl: spec.route_mode_intl,
            service_account: field(RegistryField::ServiceAccount, spec.service_account, true)?,
        })
    }

    /// The edition used when no account edition is known (`regionRouting.otherEdition`).
    pub const fn other_edition(&self) -> Edition {
        self.other_edition
    }

    /// Edition of a dial code (`+86`, `86`, `1`, …). An unlisted, well-formed code and an absent
    /// code both resolve to [`EnvironmentsV1::other_edition`].
    pub fn edition_for_dial_code(&self, dial_code: Option<&str>) -> Result<Edition, EnvironmentsError> {
        let Some(raw) = dial_code else {
            return Ok(self.other_edition);
        };
        let digits = parse_dial_code(raw)?;
        Ok(self.dial_code_editions.get(digits).copied().unwrap_or(self.other_edition))
    }

    pub fn entry(&self, tier: EnvironmentTier) -> Result<&EnvironmentEntry, EnvironmentsError> {
        self.environments.get(&tier).ok_or(EnvironmentsError::Unregistered(tier))
    }

    /// Resolves the effective endpoints with the four-tier precedence. Inputs are borrowed
    /// immutably: neither the manual overrides nor the discovery are ever written here.
    pub fn resolve(&self, inputs: &EndpointInputs<'_>) -> Result<RouteSelection, EnvironmentsError> {
        let env = self.entry(inputs.tier)?;
        let pick = |key: EndpointKey| -> Option<EndpointUrl> {
            inputs
                .process
                .accepted(key)
                .or_else(|| manual_value(inputs.manual, key))
                .or_else(|| inputs.discovery.and_then(|discovery| discovery.get(key).cloned()))
        };
        let any_routed = |accepted: &dyn Fn(EndpointKey) -> bool| EndpointKey::ROUTED.into_iter().any(accepted);
        let source = if any_routed(&|key| inputs.process.accepted(key).is_some()) {
            EndpointSource::ProcessEnvironment
        } else if any_routed(&|key| manual_value(inputs.manual, key).is_some()) {
            EndpointSource::Manual
        } else if inputs.discovery.is_some() {
            EndpointSource::Discovery
        } else {
            EndpointSource::Locked { edition: inputs.edition.unwrap_or(self.other_edition) }
        };
        let cloud = pick(EndpointKey::Cloud).unwrap_or_else(|| env.direct.cloud.clone());
        let candidate = EndpointSet {
            web: pick(EndpointKey::Web).unwrap_or_else(|| env.direct.web.clone()),
            platform: pick(EndpointKey::Platform).unwrap_or_else(|| env.direct.platform.clone()),
            account: pick(EndpointKey::Account).unwrap_or_else(|| env.direct.account.clone()),
            mcp: pick(EndpointKey::Mcp).unwrap_or_else(|| cloud.joined(MCP_PATH)),
            cloud,
        };
        let relay = env.relay.as_ref().filter(|relay| match source {
            EndpointSource::Locked { edition } => env.route_mode(edition) == RouteMode::Relay,
            EndpointSource::Discovery => {
                candidate.platform == relay.platform && candidate.cloud == relay.cloud && candidate.mcp == relay.mcp
            }
            EndpointSource::ProcessEnvironment | EndpointSource::Manual => false,
        });
        let locked = matches!(source, EndpointSource::Locked { .. });
        let (route_mode, mut preferred, direct_fallback) = match relay {
            Some(relay) => {
                let preferred = if locked { env.relayed_direct(relay) } else { candidate };
                (RouteMode::Relay, preferred, Some(env.direct.clone()))
            }
            None => (RouteMode::Direct, if locked { env.direct.clone() } else { candidate }, None),
        };
        // `web` and `account` are never routed: they always follow the per-key precedence.
        if let Some(web) = pick(EndpointKey::Web) {
            preferred.web = web;
        }
        if let Some(account) = pick(EndpointKey::Account) {
            preferred.account = account;
        }
        Ok(RouteSelection { tier: inputs.tier, route_mode, source, preferred, direct_fallback })
    }
}

fn manual_value(manual: &EndpointOverridesV1, key: EndpointKey) -> Option<EndpointUrl> {
    let raw = match key {
        EndpointKey::Web => manual.web.as_deref(),
        EndpointKey::Platform => manual.platform.as_deref(),
        EndpointKey::Account => manual.account.as_deref(),
        EndpointKey::Cloud => manual.cloud.as_deref(),
        EndpointKey::Mcp => manual.mcp.as_deref(),
    };
    raw.and_then(|raw| EndpointUrl::parse_override(raw).ok())
}

/// Endpoint values exported in the process environment, captured once by the composition root
/// before the application fills anything (the domain never reads the environment itself).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcessEndpointOverrides {
    pub web: Option<String>,
    pub platform: Option<String>,
    pub account: Option<String>,
    pub cloud: Option<String>,
    pub mcp: Option<String>,
}

impl ProcessEndpointOverrides {
    /// The accepted value for `key`; empty or refused values fall through.
    pub fn accepted(&self, key: EndpointKey) -> Option<EndpointUrl> {
        let raw = match key {
            EndpointKey::Web => self.web.as_deref(),
            EndpointKey::Platform => self.platform.as_deref(),
            EndpointKey::Account => self.account.as_deref(),
            EndpointKey::Cloud => self.cloud.as_deref(),
            EndpointKey::Mcp => self.mcp.as_deref(),
        };
        raw.and_then(|raw| EndpointUrl::parse_override(raw).ok())
    }
}

/// Endpoints announced by the login token response (`setDiscoveredEndpoints`). Like the desktop
/// baseline, the last accepted discovery is kept across sign-out and restarts until a later token
/// response announces another one; it is never written into `EndpointOverridesV1`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DiscoveredEndpoints {
    web: EndpointUrl,
    platform: EndpointUrl,
    account: EndpointUrl,
    cloud: EndpointUrl,
    mcp: Option<EndpointUrl>,
}

impl DiscoveredEndpoints {
    /// Validates a discovery payload atomically (`decodeEndpointDiscovery`): every present value
    /// must be accepted, or the whole payload is refused.
    pub fn new(
        web: &str,
        platform: &str,
        account: &str,
        cloud: &str,
        mcp: Option<&str>,
    ) -> Result<Self, EndpointError> {
        Ok(Self {
            web: EndpointUrl::parse_override(web)?,
            platform: EndpointUrl::parse_override(platform)?,
            account: EndpointUrl::parse_override(account)?,
            cloud: EndpointUrl::parse_override(cloud)?,
            mcp: mcp.map(EndpointUrl::parse_override).transpose()?,
        })
    }

    pub const fn get(&self, key: EndpointKey) -> Option<&EndpointUrl> {
        match key {
            EndpointKey::Web => Some(&self.web),
            EndpointKey::Platform => Some(&self.platform),
            EndpointKey::Account => Some(&self.account),
            EndpointKey::Cloud => Some(&self.cloud),
            EndpointKey::Mcp => self.mcp.as_ref(),
        }
    }
}

/// Everything one resolution reads. All inputs are borrowed immutably.
#[derive(Clone, Copy, Debug)]
pub struct EndpointInputs<'a> {
    pub tier: EnvironmentTier,
    /// The signed-in account's edition; `None` falls back to the registry's other edition.
    pub edition: Option<Edition>,
    pub process: &'a ProcessEndpointOverrides,
    pub manual: &'a EndpointOverridesV1,
    pub discovery: Option<&'a DiscoveredEndpoints>,
}

/// The tier that decided the routed triple.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EndpointSource {
    ProcessEnvironment,
    Manual,
    Discovery,
    Locked { edition: Edition },
}

/// Outcome of one resolution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteSelection {
    pub tier: EnvironmentTier,
    pub route_mode: RouteMode,
    pub source: EndpointSource,
    /// The endpoints to use while the preferred route is healthy.
    pub preferred: EndpointSet,
    /// The registry's direct endpoints, present only when routing through the relay.
    pub direct_fallback: Option<EndpointSet>,
}

impl RouteSelection {
    /// The model proxy base (`CODEPUPPY_BASE_URL`): the routed platform endpoint plus `/v1`.
    pub fn model_route(&self) -> ModelRoute {
        ModelRoute {
            route_mode: self.route_mode,
            base_url: self.preferred.platform.joined(MODEL_API_PATH),
            direct_fallback: self.direct_fallback.as_ref().map(|direct| direct.platform.joined(MODEL_API_PATH)),
        }
    }
}

/// Effective model proxy route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRoute {
    pub route_mode: RouteMode,
    pub base_url: EndpointUrl,
    pub direct_fallback: Option<EndpointUrl>,
}
