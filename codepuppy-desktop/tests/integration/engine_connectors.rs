//! The connectors of the Customization Center on the engine: over a real engine connection to an HTTP
//! server that answers as `packages/protocol/src/groups/{mcp,integration,debug}.ts` declare.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{
    AccountEpoch, EngineGeneration, PackageId, ServerConnectionKey, ServerEndpoint, ServerOwner, SessionId, WindowId,
};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::ports::{IdMintPort, ManualClock, SequentialIdMint};
use codepuppy_contracts::primitives::{LeaseGeneration, LeaseOwner, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason, ActivationRecord, LifecycleScope};
use codepuppy_engine::{
    ConnectionIdentity, ConnectionSpec, EngineApproval, EngineConnections, EngineLiveNotification,
    LiveEngineRegistrationSource,
};
use codepuppy_extensions::definition::{LoginNeed, connector_definitions};
use codepuppy_platform::BrowserError;
use codepuppy_session::HistorySnapshot;
use codepuppy_storage::runtime_snapshot::{RuntimeEntry, RuntimePackage};
use serde_json::json;

use codepuppy_desktop::application::extensions_host::{
    CONNECTOR_NEEDS_SIGN_IN, CONNECTOR_OUT_OF_REACH, ConnectorInstance, ConnectorLaunch, ConnectorLauncher,
    ConnectorSignIns, ConnectorTurn,
};
use codepuppy_desktop::composition::connectors::{EngineConnectorLauncher, EngineConnectors};
use codepuppy_desktop::composition::engine::{
    EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineRuntimePorts, EngineSite, EngineStart, LazyEngine,
};
use codepuppy_desktop::runtime::resource_registry::{CancelFlag, DataRootKey, KeyBase, ResourceKey, ScopeField};
use codepuppy_desktop::runtime::{
    AcquireRequest, Acquisition, ResourceDriver, ResourceKind, ResourceRegistry, RuntimeDiagnostics, StartContext,
    StartFailure, StopReport, ThreadExecutor,
};
use codepuppy_engine::{EngineConnectionHandle, EngineReadError};
use codepuppy_extensions::connection::{AuthorizationFailure, AuthorizationRequest, ConnectorAuthorizerPort};
use codepuppy_platform::{BrowserOpener, HttpUrl};
use codepuppy_storage::runtime_snapshot::RuntimeScope;
use serde_json::Value;

const PACKAGE: &str = "package:notes";
const ADDRESS: &str = "https://notes.example/mcp";
/// `NEUTRALIZED_MCP_SERVER` of `packages/ui-mac/src/main/mcp-default-deny.ts`: the extension switches off
/// whatever points there.
const NOWHERE: &str = "http://127.0.0.1:1/codepuppy-mcp-disabled";

/// What the engine says of its one connector, and what it was asked to do.
#[derive(Default)]
struct Said {
    /// The connector's state; empty while the engine does not list it.
    state: &'static str,
    /// The state a request to connect leads to.
    connects_to: &'static str,
    /// The states of the sign-in, one for each time it is asked; the last one stays.
    sign_in: Vec<&'static str>,
    /// The connector is a process of the engine's: there is no service to sign in with.
    local: bool,
    /// A request to disconnect is refused.
    keeps: bool,
    /// The user signed in with its service, which the engine keeps until it is disconnected.
    signed_in: bool,
    /// Where it was last said to be.
    address: String,
    done: Vec<String>,
}

impl Said {
    /// `None` is a path the engine does not have.
    fn answer(&mut self, line: &str, body: &Value) -> Option<Value> {
        let (path, _) = line.split_once('?').unwrap_or((line, ""));
        if !path.starts_with("GET") {
            self.done.push(path.to_owned());
        }
        Some(match path {
            "GET /api/debug/location" => json!([]),
            "GET /api/model" => json!({ "data": [] }),
            "GET /api/mcp" if self.state.is_empty() => json!({ "data": [] }),
            "GET /api/mcp" => {
                let status = json!({ "status": self.state, "error": "said by the engine" });
                let mut listed = json!({ "name": "notes", "status": status });
                if !self.local {
                    listed["integrationID"] = json!("mcp_1");
                }
                json!({ "data": [listed] })
            }
            "PUT /api/experimental/mcp/notes" => {
                let address = body.pointer("/config/url").and_then(Value::as_str).unwrap_or_default();
                if *body != json!({ "config": { "type": "remote", "url": address } }) {
                    return None;
                }
                self.state = match address {
                    ADDRESS if self.signed_in => "connected",
                    ADDRESS => "needs_auth",
                    NOWHERE => "disabled",
                    _ => return None,
                };
                self.address = address.to_owned();
                Value::Null
            }
            "POST /api/experimental/mcp/notes/connect" => {
                self.state = self.connects_to;
                Value::Null
            }
            "POST /api/experimental/mcp/notes/disconnect" if self.keeps => return None,
            "POST /api/experimental/mcp/notes/disconnect" => {
                self.state = "disabled";
                self.signed_in = false;
                Value::Null
            }
            "GET /api/integration/mcp_1" => {
                json!({ "data": { "id": "mcp_1", "methods": [{ "type": "oauth", "id": "m" }] } })
            }
            "POST /api/integration/mcp_1/connect/oauth" => {
                json!({ "data": { "attemptID": "con_1", "url": "https://notes.example/authorize?state=s" } })
            }
            "GET /api/integration/mcp_1/connect/oauth/con_1" => {
                let state = if self.sign_in.len() > 1 { self.sign_in.remove(0) } else { self.sign_in[0] };
                json!({ "data": { "status": state } })
            }
            "DELETE /api/integration/mcp_1/connect/oauth/con_1" => Value::Null,
            _ => return None,
        })
    }
}

/// An engine that already runs, and the pages the user is shown.
struct Engine {
    url: String,
    said: Mutex<Said>,
    connections: EngineConnections,
    pages: Mutex<Vec<String>>,
}

impl Engine {
    fn start(said: Said) -> Arc<Engine> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let engine =
            Engine { url, said: Mutex::new(said), connections: EngineConnections::new(), pages: Mutex::default() };
        let engine = Arc::new(engine);
        let served = Arc::downgrade(&engine);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(&stream);
                let (mut line, mut length) = (String::new(), 0);
                reader.read_line(&mut line).unwrap();
                // A client that is closed before it wrote its request asks nothing.
                if line.trim().is_empty() {
                    continue;
                }
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    let Some((name, value)) = header.trim_end().split_once(": ") else { break };
                    if name.eq_ignore_ascii_case("content-length") {
                        length = value.parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let Some(engine) = served.upgrade() else { return };
                let line = line.trim_end().trim_end_matches(" HTTP/1.1").to_owned();
                let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let answer = engine.said.lock().unwrap().answer(&line, &body);
                let status = if answer.is_some() { "200 OK" } else { "404 Not Found" };
                let body =
                    answer.filter(|answer| !answer.is_null()).map_or_else(String::new, |answer| answer.to_string());
                let length = body.len();
                // One that is gone by now ends its own connection only.
                write!(&stream, "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}")
                    .ok();
            }
        });
        engine
    }

    fn done(&self) -> Vec<String> {
        std::mem::take(&mut self.said.lock().unwrap().done)
    }
}

struct Live(EngineConnectionHandle);

impl EngineLivePort for Live {
    fn next_notification(&self) -> Option<EngineLiveNotification> {
        None
    }

    fn history(&self, session: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
        self.0.fetch_history_snapshot(session)
    }

    fn pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
        self.0.fetch_pending_approvals(session)
    }

    fn connection(&self) -> Option<&EngineConnectionHandle> {
        Some(&self.0)
    }
}

impl EngineActivatorPort for Engine {
    fn engine_owner(&self) -> ServerOwner {
        ServerOwner::External
    }

    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        let key = ServerConnectionKey {
            endpoint: ServerEndpoint::new(self.url.clone()).unwrap(),
            owner: ServerOwner::External,
            generation: start.generation,
        };
        let identity = ConnectionIdentity { key, account_epoch: start.account_epoch, purpose: start.purpose };
        let handle = self.connections.open(ConnectionSpec::new(identity, None)).unwrap();
        let port = Arc::new(handle.clone());
        Ok(EngineRuntimePorts {
            instance: EngineInstanceId(1),
            generation: start.generation,
            prompts: port.clone(),
            control: port.clone(),
            approvals: port.clone(),
            registration: Arc::new(LiveEngineRegistrationSource::new(handle.clone(), None)),
            automation: port,
            live: Arc::new(Live(handle)),
        })
    }

    fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
        StopReport::Released
    }

    fn disconnect_engine(&self, _: EngineInstanceId) {}
}

impl BrowserOpener for Engine {
    fn open(&self, url: &HttpUrl) -> Result<(), BrowserError> {
        self.pages.lock().unwrap().push(url.as_str().to_owned());
        Ok(())
    }
}

/// The connectors of `engine` over a data root whose one package has the connector `notes`.
struct Desk {
    connectors: Arc<EngineConnectors>,
    root: PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).ok();
    }
}

fn entry() -> Value {
    json!({ "kind": "mcp", "id": "mcp:notes", "sourceName": "Notes", "transport": "streamable-http",
        "url": [ADDRESS] })
}

fn desk(name: &str, engine: &Arc<Engine>) -> Desk {
    let checkout = Sha256Digest::hash_bytes(env!("CARGO_MANIFEST_DIR").as_bytes()).to_string();
    let root = std::env::temp_dir().join(format!("cp-connectors-{}-{name}", &checkout[..12]));
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.clone()).unwrap() };
    let composition = codepuppy_desktop::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let snapshot = json!({ "packages": [{ "packageId": PACKAGE, "scope": "global",
        "entries": [{ "entry": entry(), "hostName": "notes" }] }] });
    let path = composition.layout.path(LayoutKey::RuntimeSnapshot);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, snapshot.to_string()).unwrap();
    let site = EngineSite {
        channel: BuildChannel::Dev,
        data_root: DataRootKey::of_path(&root),
        account_epoch: AccountEpoch::new(1),
        generation: EngineGeneration::new(1),
    };
    let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1)));
    let (ids, diagnostics) = (Arc::new(SequentialIdMint::default()), Arc::new(RuntimeDiagnostics::default()));
    let lazy = Arc::new(LazyEngine::new(engine.clone(), site, clock, ids, diagnostics));
    let connectors = EngineConnectors::new(lazy, engine.clone(), composition.runtime_snapshot.clone());
    Desk { connectors: Arc::new(connectors), root }
}

fn request() -> AuthorizationRequest {
    AuthorizationRequest {
        package: PackageId::new(PACKAGE).unwrap(),
        entry_id: "mcp:notes".into(),
        connector: "Notes".into(),
        login: LoginNeed { service_id: "notes".into(), server_url: ADDRESS.into() },
    }
}

#[test]
fn the_engine_signs_in_to_a_connector_it_did_not_know_yet_and_keeps_the_credential() {
    let engine = Engine::start(Said { sign_in: vec!["pending", "complete"], ..Said::default() });
    let desk = desk("sign-in", &engine);
    let account = desk.connectors.authorize(&request()).unwrap();
    assert_eq!((account.service_id.as_str(), account.account_label.as_str()), ("notes", "Notes"));
    assert_eq!(desk.connectors.bearer(&account), None);
    assert_eq!(*engine.pages.lock().unwrap(), ["https://notes.example/authorize?state=s"]);
    let asked = ["PUT /api/experimental/mcp/notes", "POST /api/integration/mcp_1/connect/oauth"];
    assert_eq!(engine.done(), asked, "a finished sign-in is not given up");

    engine.said.lock().unwrap().sign_in = vec!["failed"];
    assert_eq!(desk.connectors.authorize(&request()), Err(AuthorizationFailure::Refused));
    let unknown = AuthorizationRequest { entry_id: "mcp:other".into(), ..request() };
    assert_eq!(desk.connectors.authorize(&unknown), Err(AuthorizationFailure::Unreachable));
}

#[test]
fn a_later_sign_in_ends_the_one_whose_page_was_closed() {
    let engine = Engine::start(Said { state: "needs_auth", sign_in: vec!["pending"], ..Said::default() });
    let desk = desk("closed-page", &engine);
    let (waits, skipped) = (desk.connectors.take_turn(), desk.connectors.take_turn());
    assert_eq!(desk.connectors.authorize_in_turn(waits, &request()), Err(AuthorizationFailure::Cancelled));
    assert_eq!(engine.done(), Vec::<String>::new(), "its turn was over before it began");

    let connectors = Arc::clone(&desk.connectors);
    let waiting = thread::spawn(move || connectors.authorize_in_turn(skipped, &request()));
    let until = Instant::now() + Duration::from_secs(10);
    while engine.pages.lock().unwrap().is_empty() {
        assert!(Instant::now() < until, "no page was shown");
        thread::sleep(Duration::from_millis(5));
    }
    desk.connectors.take_turn();
    assert_eq!(waiting.join().unwrap(), Err(AuthorizationFailure::Cancelled));
    let given_up = "DELETE /api/integration/mcp_1/connect/oauth/con_1";
    assert_eq!(engine.done().last().map(String::as_str), Some(given_up));
}

/// What a test of the connector `notes` is started from.
fn launch_of(desk: &Desk) -> (ConnectorLaunch, StartContext) {
    let held = RuntimeEntry {
        entry: entry(),
        host_name: Some("notes".into()),
        enabled: true,
        tripped: false,
        host_code: None,
    };
    let package = RuntimePackage {
        package_id: PACKAGE.into(),
        provider: "codepuppy".into(),
        name: "notes".into(),
        scope: RuntimeScope::Global,
        manifest_digest: Sha256Digest::hash_bytes(b"notes"),
        package_root: String::new(),
        executables: None,
        plugin_data: String::new(),
        host_code: false,
        entries: vec![held],
        secrets: Vec::new(),
        option_defs: None,
        defaults: None,
        mcp_versions: None,
        options: Default::default(),
        secret_refs: Default::default(),
        grants: Vec::new(),
    };
    let connector = connector_definitions(&[entry()], &[]).remove(0);
    let launch = ConnectorLaunch { package, connector, directory: None };
    let base = KeyBase::local(BuildChannel::Dev, DataRootKey::of_path(&desk.root));
    let context = StartContext {
        key: ResourceKey::new(
            ResourceKind::Connection,
            base,
            &[
                (ScopeField::WorkspaceId, "no-workspace"),
                (ScopeField::ConnectorId, "notes"),
                (ScopeField::AuthScope, "none"),
            ],
        )
        .unwrap(),
        generation: LeaseGeneration::new(1),
        cancel: CancelFlag::default(),
    };
    (launch, context)
}

#[test]
fn a_connection_test_is_what_the_engine_that_runs_the_connector_says() {
    let engine = Engine::start(Said::default());
    let desk = desk("launch", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let (launch, context) = launch_of(&desk);
    let refused = || launcher.launch(&launch, &context).err().map(|failure| failure.code.as_str().to_owned());
    assert_eq!(refused().as_deref(), Some(CONNECTOR_OUT_OF_REACH), "the engine does not have it yet");
    for (state, code) in [("needs_auth", CONNECTOR_NEEDS_SIGN_IN), ("failed", "connector-not-connected")] {
        *engine.said.lock().unwrap() = Said { state: "disabled", connects_to: state, ..Said::default() };
        assert_eq!(refused().as_deref(), Some(code));
    }
    *engine.said.lock().unwrap() = Said { state: "failed", connects_to: "connected", ..Said::default() };
    let instance = launcher.launch(&launch, &context).unwrap();
    assert!(instance.answers());
    engine.said.lock().unwrap().state = "failed";
    assert!(!instance.answers());
    assert_eq!(engine.done(), ["POST /api/experimental/mcp/notes/connect"]);
}

const CONNECT: &str = "POST /api/experimental/mcp/notes/connect";
const DISCONNECT: &str = "POST /api/experimental/mcp/notes/disconnect";
/// How long the registry lets a connector take to end.
const STOP_WITHIN_MS: u32 = 5_000;

#[test]
fn a_connector_that_was_switched_on_to_be_used_is_switched_off_when_nobody_uses_it() {
    let engine = Engine::start(Said { state: "disabled", connects_to: "connected", local: true, ..Said::default() });
    let desk = desk("idle", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let (launch, context) = launch_of(&desk);
    let use_it = || launcher.launch(&launch, &context).unwrap();
    let first = use_it();
    assert!(first.answers());
    assert_eq!(first.stop(STOP_WITHIN_MS), StopReport::Released);
    assert_eq!(engine.done(), [CONNECT, DISCONNECT]);
    assert!(!first.answers(), "its transport is gone");

    // The next use connects it again; it goes with the last of those who use it.
    let (second, third) = (use_it(), use_it());
    assert!(second.answers() && third.answers());
    assert_eq!(second.stop(STOP_WITHIN_MS), StopReport::Released);
    assert!(third.answers(), "somebody still uses it");
    assert_eq!(engine.done(), [CONNECT]);

    // An engine that is there and does not end it leaves it running, and that is said.
    engine.said.lock().unwrap().keeps = true;
    assert_eq!(third.stop(STOP_WITHIN_MS), StopReport::Unconfirmed);
    assert!(third.answers());
}

#[test]
fn a_connector_the_engine_runs_by_itself_or_is_signed_in_to_stays_connected() {
    let engine = Engine::start(Said::default());
    let desk = desk("not-ours", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let (launch, context) = launch_of(&desk);
    // Its conversations have the tools of the first two. The engine signs out of the last one when
    // it is disconnected (`packages/core/src/mcp/index.ts`).
    for (state, local, asked) in
        [("connected", true, &[][..]), ("failed", true, &[CONNECT][..]), ("disabled", false, &[CONNECT][..])]
    {
        *engine.said.lock().unwrap() = Said { state, connects_to: "connected", local, ..Said::default() };
        let instance = launcher.launch(&launch, &context).unwrap();
        assert_eq!(instance.stop(STOP_WITHIN_MS), StopReport::Released);
        assert!(instance.answers(), "{state}");
        assert_eq!(engine.done(), asked, "{state}");
    }
}

const ADD: &str = "PUT /api/experimental/mcp/notes";

/// `package-disable-pending-mcp-requests`: the engine ends the calls and the forms of a connector with its
/// transport, so that is what goes when the package does; the sign-in stays with the user.
#[test]
fn a_connector_ends_with_its_package_and_comes_back_with_it_without_a_new_sign_in() {
    let engine = Engine::start(Said::default());
    let desk = desk("package-off", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let turn = |is_on| [ConnectorTurn { name: "notes".into(), project: None, address: Some(ADDRESS.into()), is_on }];
    launcher.follow(&turn(false));
    assert_eq!(engine.done(), Vec::<String>::new(), "no engine is started for it");

    // The engine runs: a page asked it something.
    let (launch, context) = launch_of(&desk);
    launcher.launch(&launch, &context).err().unwrap();
    for (local, ends, comes_back) in [(true, DISCONNECT, CONNECT), (false, ADD, ADD)] {
        let connected =
            Said { state: "connected", connects_to: "connected", local, signed_in: true, ..Said::default() };
        *engine.said.lock().unwrap() = connected;
        launcher.follow(&turn(false));
        assert_eq!((engine.done(), engine.said.lock().unwrap().state), (vec![ends.to_owned()], "disabled"));
        launcher.follow(&turn(false));
        assert_eq!(engine.done(), Vec::<String>::new(), "it ends once");

        launcher.follow(&turn(true));
        assert_eq!((engine.done(), engine.said.lock().unwrap().state), (vec![comes_back.to_owned()], "connected"));
        launcher.follow(&turn(true));
        assert_eq!(engine.done(), Vec::<String>::new(), "only what was ended comes back");
        let said = engine.said.lock().unwrap();
        assert_eq!((said.signed_in, said.address.as_str()), (!local, if local { "" } else { ADDRESS }));
    }
}

/// Starts connectors as the application's registry does.
struct Launches(EngineConnectorLauncher, ConnectorLaunch);

impl ResourceDriver<Arc<dyn ConnectorInstance>> for Launches {
    fn start_instance(&self, context: &StartContext) -> Result<Arc<dyn ConnectorInstance>, StartFailure> {
        self.0.launch(&self.1, context)
    }

    fn stop_instance(&self, instance: &Arc<dyn ConnectorInstance>, within_ms: u32) -> StopReport {
        instance.stop(within_ms)
    }

    fn disconnect_instance(&self, _: &Arc<dyn ConnectorInstance>) {}
}

#[test]
fn a_connector_nobody_waits_for_any_more_is_not_left_connecting() {
    let engine = Engine::start(Said { state: "disabled", connects_to: "pending", local: true, ..Said::default() });
    let desk = desk("withdrawn", &engine);
    let (launch, context) = launch_of(&desk);
    let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1)));
    let (ids, diagnostics) = (Arc::new(SequentialIdMint::default()), Arc::new(RuntimeDiagnostics::default()));
    let activation = ActivationRecord::new(
        ActivationPolicy::OnDemand,
        ActivationReason::UserAction,
        LifecycleScope::Window,
        ids.mint_request_id().unwrap(),
        "notes",
    );
    let registry = ResourceRegistry::new(clock, ids, Arc::new(ThreadExecutor), diagnostics);
    let launches = Launches(EngineConnectorLauncher(Arc::clone(&desk.connectors)), launch);
    registry.register_driver(ResourceKind::Connection, Arc::new(launches));
    let request = AcquireRequest {
        key: context.key,
        owner: LeaseOwner::Window { id: WindowId::new(1) },
        activation: activation.unwrap(),
        wait_ms: 30_000,
    };
    let Ok(Acquisition::Waiting(waiter)) = registry.acquire(request) else { panic!("it starts") };
    let until = |what: &str, done: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while engine.said.lock().unwrap().done.last().map(String::as_str) != Some(done) {
            assert!(Instant::now() < deadline, "{what}");
            thread::sleep(Duration::from_millis(5));
        }
    };
    until("it does not connect", CONNECT);
    assert!(registry.cancel_waiter(waiter));
    until("it goes on connecting", DISCONNECT);
}
