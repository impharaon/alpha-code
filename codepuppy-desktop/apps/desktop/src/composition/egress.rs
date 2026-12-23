//! The engines' way out (ADR-051#sandbox, design §4.3 and §4.9): which proxy an engine leaves
//! through, under which fence, and on which loopback port.
//!
//! [`EgressProxyHost`] decides about requests and owns no socket. What serves it on a port is an
//! [`EgressListener`]; without one the engines have no way out, and nothing says they have.
//!
//! The user is asked about a destination nobody set up. Where the application itself sends its
//! engines is known: [`EngineDestinations`] names it, as `network-egress-registry.ts` and
//! `network-egress-derived.ts` do.
//!
//! Only on macOS does a fence keep a process from every other way out, so only there is anything sent
//! through these proxies. Elsewhere it goes the way the user set up, their own proxy included (BR-06).

use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::entities::{AccountEpoch, EnginePurpose};
use codepuppy_contracts::primitives::Redacted;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_extensions::definition::{ConnectorEndpoint, connector_definitions};
use codepuppy_models::classify_base_url;
use codepuppy_permissions::egress_cua::EgressDestination;
use codepuppy_platform::proxy::{EgressProxyHost, ProxyBindError, ProxyFence};
use codepuppy_platform::{HostTarget, OsSecretSource, host_target};
use codepuppy_storage::{CustomProvidersFileStore, ExtensionRuntimeSnapshotStore};
use serde_json::Value;

use super::account_link::AccountLink;
use super::engine::EngineStart;
use crate::application::approval_desk::EgressDesk;
use crate::runtime::StartFailure;

/// The loopback proxy could not be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the egress proxy is not listening")]
pub struct NotListening;

/// Serves proxies on loopback ports of this computer.
pub trait EgressListener: Send + Sync {
    /// The port on which `proxy` accepts connections now, for the engine of `fence`. A proxy that
    /// is served already keeps its port. Called off the UI thread, before the engine exists.
    fn listen(&self, proxy: &Arc<EgressProxyHost>, fence: ProxyFence) -> Result<u16, NotListening>;

    /// The policy that asks the user about the connections it holds; `None` for a listener that asks
    /// nobody.
    fn desk(&self) -> Option<Arc<EgressDesk>> {
        None
    }
}

/// How a process leaves this computer: the port its proxy listens on, and what it shows there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WayOut {
    pub port: u16,
    /// An engine's is good for the identity it was started under, and gone with it.
    pub credential: Redacted<String>,
}

/// The proxies of the engines of one host, and the only place that moves their fences.
///
/// The interactive and the automation engine have generations of their own, so each has a proxy of
/// its own: a new interactive engine does not cut off a running automation.
pub struct EngineEgress {
    interactive: Arc<EgressProxyHost>,
    automation: Arc<EgressProxyHost>,
    /// The user's own terminals: no change of the account or the engine moves this one, only a data clear.
    terminals: Arc<EgressProxyHost>,
    /// Opened with the first terminal, for all of this run or until a data clear.
    terminals_out: Mutex<Option<WayOut>>,
    listener: Option<Arc<dyn EgressListener>>,
    /// What the engines run on.
    target: HostTarget,
    /// Held while a fence moves: the UI thread moves them with the account, a start with its engine.
    moving: Mutex<()>,
}

impl EngineEgress {
    pub fn new(
        interactive: Arc<EgressProxyHost>,
        automation: Arc<EgressProxyHost>,
        listener: Option<Arc<dyn EgressListener>>,
    ) -> Self {
        let terminals = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), interactive.current_fence()));
        Self {
            interactive,
            automation,
            terminals,
            terminals_out: Mutex::default(),
            listener,
            target: host_target(),
            moving: Mutex::new(()),
        }
    }

    /// The same for engines that run on `target`.
    #[must_use]
    pub fn on(self, target: HostTarget) -> Self {
        Self { target, ..self }
    }

    /// What serves the proxies, where processes are sent through them.
    fn listener(&self) -> Option<&Arc<dyn EgressListener>> {
        self.listener.as_ref().filter(|_| self.target == HostTarget::MacOs)
    }

    pub const fn proxy(&self, purpose: EnginePurpose) -> &Arc<EgressProxyHost> {
        match purpose {
            EnginePurpose::Interactive => &self.interactive,
            EnginePurpose::Automation => &self.automation,
        }
    }

    /// Moves the proxy of `purpose` on to `fence` and returns how many tunnels that revoked, or
    /// `None` when it is past `fence` already: an identity that is gone never comes back.
    pub fn advance(&self, purpose: EnginePurpose, fence: ProxyFence) -> Option<usize> {
        let _moving = self.moving.lock().unwrap_or_else(PoisonError::into_inner);
        let (proxy, order) = (self.proxy(purpose), |fence: ProxyFence| (fence.account_epoch, fence.engine_generation));
        (order(fence) >= order(proxy.current_fence())).then(|| proxy.advance_fence(fence).len())
    }

    /// Ends every lease and tunnel of the earlier account. Returns how many tunnels that revoked.
    pub fn account_changed(&self, account_epoch: AccountEpoch) -> usize {
        let _moving = self.moving.lock().unwrap_or_else(PoisonError::into_inner);
        [&self.interactive, &self.automation]
            .into_iter()
            .map(|proxy| proxy.advance_fence(ProxyFence { account_epoch, ..proxy.current_fence() }).len())
            .sum()
    }

    /// What asks the user about the connections of these engines.
    pub fn desk(&self) -> Option<Arc<EgressDesk>> {
        self.listener.as_ref()?.desk()
    }

    /// How the engine of `start` leaves: its proxy accepts connections, under the identity of that
    /// engine and with a credential of its own, before the engine is started. `None` without a
    /// listener, and wherever the engine leaves as the user set up.
    pub fn way_out(&self, start: &EngineStart) -> Result<Option<WayOut>, StartFailure> {
        let superseded = || StartFailure::clean("engine-start-superseded");
        let fence = ProxyFence { account_epoch: start.account_epoch, engine_generation: start.generation };
        self.advance(start.purpose, fence).ok_or_else(superseded)?;
        let Some(listener) = self.listener() else { return Ok(None) };
        let proxy = self.proxy(start.purpose);
        let unavailable = || StartFailure::clean("engine-egress-unavailable");
        let port = listener.listen(proxy, fence).map_err(|NotListening| unavailable())?;
        let minted = proxy.mint_engine_lease(fence).map_err(|error| match error {
            ProxyBindError::StaleFence => superseded(),
            _ => unavailable(),
        })?;
        Ok(Some(WayOut { port, credential: minted.token }))
    }

    /// Forgets everything the user allowed: the remembered sites, and what the terminals were let
    /// through for once, whose connections end. What the engines were let through for once is their
    /// account's and ends as that one changes. The document of the sites is written here, so this runs
    /// before the data root is emptied. Not from a frame.
    pub fn reset(&self) {
        if let Some(desk) = self.desk() {
            desk.set_pass_basis(None);
            // A document that cannot be read allowed nothing.
            for record in desk.sites().unwrap_or_default() {
                desk.forget_site(&record.site).ok();
            }
        }
        let mut opened = self.terminals_out.lock().unwrap_or_else(PoisonError::into_inner);
        let fence = self.terminals.current_fence();
        self.terminals.advance_fence(ProxyFence { engine_generation: fence.engine_generation.next(), ..fence });
        *opened = None;
    }

    /// How the terminals leave. `None` as for [`Self::way_out`].
    pub fn terminals_way_out(&self) -> Result<Option<WayOut>, NotListening> {
        let Some(listener) = self.listener() else { return Ok(None) };
        let mut opened = self.terminals_out.lock().unwrap_or_else(PoisonError::into_inner);
        if opened.is_none() {
            let fence = self.terminals.current_fence();
            let port = listener.listen(&self.terminals, fence)?;
            let minted = self.terminals.mint_engine_lease(fence).map_err(|_| NotListening)?;
            *opened = Some(WayOut { port, credential: minted.token });
        }
        Ok(opened.clone())
    }
}

// ── known destinations ───────────────────────────────────────────────────────────────────────

/// Tells which destinations the user set up or the application comes with.
pub trait KnownDestinations: Send + Sync {
    /// Whether connections to `destination` pass without a question. Asked on the thread of the
    /// connection, again for each one, so what the user changes counts from the next connection on.
    fn knows(&self, destination: &EgressDestination) -> bool;
}

/// What the engine, its package managers, language servers and keyless searches fetch from, on the
/// port of HTTPS (`packages/ui-mac/src/shared/data/egress-static.v1.json`).
const STATIC_HOSTS: [&str; 13] = [
    "models.opencode.ai",
    "registry.npmjs.org",
    "pypi.org",
    "files.pythonhosted.org",
    "github.com",
    "api.githubcopilot.com",
    "api.github.com",
    "download-cdn.jetbrains.com",
    "api.releases.hashicorp.com",
    "www.eclipse.org",
    "release-assets.githubusercontent.com",
    "mcp.exa.ai",
    "search.parallel.ai",
];
const HTTPS_PORT: u16 = 443;

/// The destinations the engines of one data root are set up for: the static ones, the endpoints and
/// model providers of the current account, the user's own model endpoints and the remote connectors
/// they installed. Each source lies outside what a fenced engine can write, so no engine adds one.
pub struct EngineDestinations {
    pub account: Arc<AccountLink>,
    pub custom_providers: CustomProvidersFileStore,
    /// The installed connectors, as the engine is given them.
    pub extensions: ExtensionRuntimeSnapshotStore,
}

/// Where requests to `url` go. Only HTTPS to another computer counts, as when the user adds it.
fn destination(url: &str) -> Option<EgressDestination> {
    classify_base_url(url).ok()?;
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    EgressDestination::new(host, if port.is_empty() { HTTPS_PORT } else { port.parse().ok()? }).ok()
}

/// The addresses of the remote connectors in a runtime snapshot.
fn connector_urls(snapshot: &[u8]) -> Vec<String> {
    let Ok(snapshot) = serde_json::from_slice::<Value>(snapshot) else { return Vec::new() };
    let packages = snapshot.get("packages").and_then(Value::as_array).into_iter().flatten();
    let entries = packages.filter_map(|package| package.get("entries")?.as_array()).flatten();
    let declared: Vec<Value> = entries.filter_map(|entry| entry.get("entry").cloned()).collect();
    let remote = connector_definitions(&declared, &[]).into_iter().filter_map(|connector| match connector.endpoint {
        ConnectorEndpoint::Http { url, .. } => url,
        ConnectorEndpoint::Stdio { .. } | ConnectorEndpoint::LocalApp { .. } | ConnectorEndpoint::Container { .. } => {
            None
        }
    });
    remote.collect()
}

impl KnownDestinations for EngineDestinations {
    /// A source that cannot be read names nothing: its destinations are asked about.
    fn knows(&self, asked: &EgressDestination) -> bool {
        if asked.port() == HTTPS_PORT && STATIC_HOSTS.contains(&asked.host()) {
            return true;
        }
        let among = |urls: Vec<String>| urls.iter().any(|url| destination(url).as_ref() == Some(asked));
        among(self.account.engine_addresses())
            || self.custom_providers.read_document().ok().flatten().is_some_and(|document| {
                among(document.providers.into_iter().map(|provider| provider.base_url).collect())
            })
            || matches!(self.extensions.read(), Ok(RawReadOutcome::Bytes(bytes)) if among(connector_urls(&bytes)))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::EngineGeneration;

    use super::*;
    use crate::runtime::resource_registry::CancelFlag;

    #[test]
    fn the_static_hosts_are_the_published_ones() {
        const PUBLISHED: &str = include_str!("../../../../../packages/ui-mac/src/shared/data/egress-static.v1.json");
        let document: Value = serde_json::from_str(PUBLISHED).unwrap();
        let rows = document["destinations"].as_array().unwrap();
        let published: Vec<_> =
            rows.iter().map(|row| (row["host"].as_str().unwrap(), row["port"].as_u64().unwrap())).collect();
        assert_eq!(published, STATIC_HOSTS.map(|host| (host, u64::from(HTTPS_PORT))));
    }

    #[test]
    fn an_address_counts_for_its_own_host_and_port_over_https_only() {
        let at = |host, port| Some(EgressDestination::new(host, port).unwrap());
        assert_eq!(destination("https://API.deepseek.com/v1"), at("api.deepseek.com", 443));
        assert_eq!(destination("https://models.example:8443?x=1"), at("models.example", 8443));
        for refused in ["http://models.example/v1", "https://localhost:8443", "https://[::1]/v1", "models.example", ""]
        {
            assert_eq!(destination(refused), None, "{refused}");
        }
    }

    /// Serves every proxy, on a port of its own.
    struct Listening;

    impl EgressListener for Listening {
        fn listen(&self, _: &Arc<EgressProxyHost>, _: ProxyFence) -> Result<u16, NotListening> {
            Ok(47011)
        }
    }

    #[test]
    fn only_where_a_fence_closes_every_other_way_are_processes_sent_through_the_policy_proxy() {
        let first = ProxyFence { account_epoch: AccountEpoch::new(1), engine_generation: EngineGeneration::new(1) };
        let proxy = || Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), first));
        for (target, sent) in [
            (HostTarget::MacOs, true),
            (HostTarget::Windows, false),
            (HostTarget::Linux, false),
            (HostTarget::Other, false),
        ] {
            let egress = EngineEgress::new(proxy(), proxy(), Some(Arc::new(Listening))).on(target);
            for (generation, purpose) in [(2, EnginePurpose::Interactive), (3, EnginePurpose::Automation)] {
                let generation = EngineGeneration::new(generation);
                let start = EngineStart {
                    purpose,
                    account_epoch: first.account_epoch,
                    generation,
                    cancel: CancelFlag::default(),
                };
                let port = egress.way_out(&start).unwrap().map(|out| out.port);
                assert_eq!(port, sent.then_some(47011), "{target:?} {purpose:?}");
                // Whoever starts late is refused everywhere alike.
                assert_eq!(egress.proxy(purpose).current_fence().engine_generation, generation, "{target:?}");
            }
            let terminals = egress.terminals_way_out().unwrap().map(|out| out.port);
            assert_eq!(terminals, sent.then_some(47011), "{target:?}");
        }
    }
}
