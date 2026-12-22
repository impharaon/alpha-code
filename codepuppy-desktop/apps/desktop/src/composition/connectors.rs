//! What the Customization Center asks of connectors, on the engine.
//!
//! The managed engine is the one sandboxed host that runs connectors (ADR-040#host-code): this
//! process neither starts one beside it nor signs in for it. A sign-in is the engine's own as well;
//! it keeps the token under the name and address it reaches the connector by, so no credential comes
//! here. This side finds the connector, opens the service's page and waits for the user.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::Redacted;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_engine::{
    ConnectorSignIn, ConnectorState, EngineConnectionHandle, EngineConnector, EngineReadError, SignInState,
};
use codepuppy_extensions::connection::{
    AuthorizationFailure, AuthorizationRequest, AuthorizedAccount, ConnectorAuthorizerPort,
};
use codepuppy_platform::{BrowserOpener, HttpUrl};
use codepuppy_storage::ExtensionRuntimeSnapshotStore;
use codepuppy_storage::runtime_snapshot::RuntimeScope;
use serde_json::Value;

use super::engine::{EngineDemand, LazyEngine};
use crate::application::extensions_host::{
    CONNECTOR_NEEDS_SIGN_IN, CONNECTOR_OUT_OF_REACH, ConnectorInstance, ConnectorLaunch, ConnectorLauncher,
    ConnectorSignIns,
};
use crate::runtime::{StartContext, StartFailure, StopReport};

/// The authorizer the ledger's connection records name for the engine's own sign-ins.
const HANDLER: &str = "mcp-oauth";
/// How often the engine is asked how far a sign-in is, as V1 does.
const SIGN_IN_POLL: Duration = Duration::from_secs(1);
/// The engine lets an attempt expire well before this.
const SIGN_IN_LIMIT: Duration = Duration::from_secs(15 * 60);
/// How often a connector that is connecting is looked at.
const CONNECT_POLL: Duration = Duration::from_millis(200);
/// How long the engine may take to connect one (`packages/core/src/mcp/client.ts`).
const CONNECT_LIMIT: Duration = Duration::from_secs(30);

/// The connectors of the user's engine. Every call waits, so never on the UI thread.
pub struct EngineConnectors {
    engine: Arc<LazyEngine>,
    browser: Arc<dyn BrowserOpener>,
    /// The packages as the engine is given them: it knows a connector by the name in there.
    packages: ExtensionRuntimeSnapshotStore,
    /// The turn of the sign-in the user asked for last.
    turn: AtomicU64,
}

/// How the engine knows a connector.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Listing {
    name: String,
    /// The project the package is installed for; `None` for one that applies everywhere.
    project: Option<CanonicalDirectory>,
}

/// How the engine knows the connector `entry` of `package` in the published `snapshot`.
fn listing(snapshot: &[u8], package: &str, entry: &str) -> Option<Listing> {
    let snapshot: Value = serde_json::from_slice(snapshot).ok()?;
    let packages = snapshot.get("packages")?.as_array()?;
    packages.iter().filter(|held| held.get("packageId").and_then(Value::as_str) == Some(package)).find_map(|held| {
        let entries = held.get("entries")?.as_array()?;
        let found = entries.iter().find(|held| held.pointer("/entry/id").and_then(Value::as_str) == Some(entry))?;
        let project = held.pointer("/scope/projectPath").and_then(Value::as_str);
        Some(Listing {
            name: found.get("hostName")?.as_str()?.to_owned(),
            project: project.and_then(|path| CanonicalDirectory::new(path).ok()),
        })
    })
}

impl EngineConnectors {
    pub fn new(
        engine: Arc<LazyEngine>,
        browser: Arc<dyn BrowserOpener>,
        packages: ExtensionRuntimeSnapshotStore,
    ) -> Self {
        Self { engine, browser, packages, turn: AtomicU64::new(0) }
    }

    /// Runs `call` on the user's engine, which is not reclaimed meanwhile. `None` when there is none
    /// to ask.
    fn on_engine<T>(&self, call: impl FnOnce(&EngineConnectionHandle) -> T) -> Option<T> {
        self.engine.on_connection(EngineDemand::user("customization.connector"), call)
    }

    fn is_turn(&self, turn: u64) -> bool {
        self.turn.load(Ordering::SeqCst) == turn
    }

    /// The connector a sign-in is for. An engine that runs since before the package was installed
    /// does not list it yet; it takes it as it runs, under the same name and address, so what is
    /// signed in to now is what it finds when it starts anew (`package-mcp-oauth.ts` does the same).
    fn to_sign_in(
        engine: &EngineConnectionHandle,
        listing: &Listing,
        url: &str,
    ) -> Result<EngineConnector, EngineReadError> {
        let find = || engine.connector(&listing.name, listing.project.as_ref());
        if let Some(found) = find()?.filter(EngineConnector::signs_in) {
            return Ok(found);
        }
        engine.add_remote_connector(&listing.name, url, listing.project.as_ref())?;
        find()?.ok_or(EngineReadError::Refused)
    }

    /// Shows the page of `sign_in` and waits for the user.
    fn wait_for_user(
        &self,
        engine: &EngineConnectionHandle,
        sign_in: &ConnectorSignIn,
        turn: u64,
    ) -> Result<(), AuthorizationFailure> {
        let page = HttpUrl::parse(&sign_in.page).map_err(|_| AuthorizationFailure::Refused)?;
        self.browser.open(&page).map_err(|_| AuthorizationFailure::Unreachable)?;
        let until = Instant::now() + SIGN_IN_LIMIT;
        while Instant::now() < until && self.is_turn(turn) {
            match engine.sign_in_state(sign_in).map_err(unanswered)? {
                SignInState::Pending => thread::sleep(SIGN_IN_POLL),
                SignInState::Complete => return Ok(()),
                SignInState::Failed => return Err(AuthorizationFailure::Refused),
                SignInState::Expired => break,
            }
        }
        Err(AuthorizationFailure::Cancelled)
    }
}

const fn unanswered(error: EngineReadError) -> AuthorizationFailure {
    match error {
        EngineReadError::Refused | EngineReadError::SessionNotFound => AuthorizationFailure::Refused,
        EngineReadError::Unavailable(_) | EngineReadError::Malformed => AuthorizationFailure::Unreachable,
    }
}

impl ConnectorAuthorizerPort for EngineConnectors {
    fn authorize(&self, request: &AuthorizationRequest) -> Result<AuthorizedAccount, AuthorizationFailure> {
        self.authorize_in_turn(self.take_turn(), request)
    }

    /// The engine keeps it and sends it.
    fn bearer(&self, _account: &AuthorizedAccount) -> Option<Redacted<String>> {
        None
    }
}

impl ConnectorSignIns for EngineConnectors {
    fn take_turn(&self) -> u64 {
        self.turn.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn authorize_in_turn(
        &self,
        turn: u64,
        request: &AuthorizationRequest,
    ) -> Result<AuthorizedAccount, AuthorizationFailure> {
        if !self.is_turn(turn) {
            return Err(AuthorizationFailure::Cancelled);
        }
        let Ok(RawReadOutcome::Bytes(snapshot)) = self.packages.read() else {
            return Err(AuthorizationFailure::Unreachable);
        };
        let listing = listing(&snapshot, request.package.as_str(), &request.entry_id);
        let listing = listing.ok_or(AuthorizationFailure::Unreachable)?;
        self.on_engine(|engine| {
            let connector = Self::to_sign_in(engine, &listing, &request.login.server_url).map_err(unanswered)?;
            let sign_in = engine.start_sign_in(&connector).map_err(unanswered)?;
            let ended = self.wait_for_user(engine, &sign_in, turn);
            if ended.is_err() {
                // It may have ended by itself, and the engine lets one expire that this cannot reach.
                engine.cancel_sign_in(&sign_in).ok();
            }
            ended
        })
        .unwrap_or(Err(AuthorizationFailure::Unreachable))?;
        Ok(AuthorizedAccount {
            handler_id: HANDLER.to_owned(),
            service_id: request.login.service_id.clone(),
            // The engine does not learn who signed in, and keeps one sign-in for each connector.
            account_label: request.connector.clone(),
            reuse_key: request.login.service_id.clone(),
            expires_at: None,
        })
    }
}

/// A connector the engine runs.
struct Connected {
    connectors: Arc<EngineConnectors>,
    listing: Listing,
}

impl ConnectorInstance for Connected {
    fn answers(&self) -> bool {
        let found =
            self.connectors.on_engine(|engine| engine.connector(&self.listing.name, self.listing.project.as_ref()));
        matches!(found, Some(Ok(Some(connector))) if connector.state == ConnectorState::Connected)
    }

    /// The conversations of the engine use it too: it goes when the engine does.
    fn stop(&self, _within_ms: u32) -> StopReport {
        StopReport::Released
    }
}

/// Has the engine run the connectors this process wants to know about.
pub struct EngineConnectorLauncher(pub Arc<EngineConnectors>);

impl ConnectorLauncher for EngineConnectorLauncher {
    fn launch(
        &self,
        launch: &ConnectorLaunch,
        context: &StartContext,
    ) -> Result<Arc<dyn ConnectorInstance>, StartFailure> {
        let out_of_reach = || StartFailure::clean(CONNECTOR_OUT_OF_REACH);
        let of_entry = |entry: &Value| entry.get("id").and_then(Value::as_str) == Some(&launch.connector.entry_id);
        let entry = launch.package.entries.iter().find(|held| of_entry(&held.entry));
        let project = match &launch.package.scope {
            RuntimeScope::Project { project_path, .. } => CanonicalDirectory::new(project_path.as_str()).ok(),
            RuntimeScope::Global => launch.directory.clone(),
        };
        let name = entry.and_then(|entry| entry.host_name.clone()).ok_or_else(out_of_reach)?;
        let listing = Listing { name, project };
        let ended = self.0.on_engine(|engine| connect(engine, &listing, &|| context.cancel.is_cancelled()));
        match ended {
            Some(Ok(Some(ConnectorState::Connected))) => {
                Ok(Arc::new(Connected { connectors: Arc::clone(&self.0), listing }))
            }
            Some(Ok(Some(ConnectorState::NeedsAuth))) => Err(StartFailure::clean(CONNECTOR_NEEDS_SIGN_IN)),
            Some(Ok(Some(ConnectorState::Failed | ConnectorState::Pending | ConnectorState::Disabled))) => {
                Err(StartFailure::clean("connector-not-connected"))
            }
            // The engine does not know it yet, or cannot be asked: that says nothing about it.
            Some(Ok(None) | Err(_)) | None => Err(out_of_reach()),
        }
    }
}

/// Has `engine` connect the connector and waits until it did or could not. `None` when the engine
/// does not have it.
fn connect(
    engine: &EngineConnectionHandle,
    listing: &Listing,
    withdrawn: &dyn Fn() -> bool,
) -> Result<Option<ConnectorState>, EngineReadError> {
    let find = || engine.connector(&listing.name, listing.project.as_ref());
    let Some(connector) = find()? else { return Ok(None) };
    if connector.state == ConnectorState::Connected {
        return Ok(Some(ConnectorState::Connected));
    }
    if connector.state != ConnectorState::Pending {
        // Its state says how this ends, also when the answer does not come.
        engine.connect_connector(&connector).ok();
    }
    let until = Instant::now() + CONNECT_LIMIT;
    loop {
        let state = find()?.map(|connector| connector.state);
        if state != Some(ConnectorState::Pending) || withdrawn() || Instant::now() >= until {
            return Ok(state);
        }
        thread::sleep(CONNECT_POLL);
    }
}
