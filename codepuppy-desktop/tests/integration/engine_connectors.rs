//! The connectors of the Customization Center on the engine: over a real engine connection to an HTTP
//! server that answers as `packages/protocol/src/groups/{mcp,integration,debug}.ts` declare.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, EngineGeneration, EnginePurpose, InboxItemId, InstallScope, PackageId,
    ServerConnectionKey, ServerEndpoint, ServerOwner, SessionId, WindowId, WorkspaceId,
};
use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::{IdMintPort, ManualClock, SequentialIdMint};
use codepuppy_contracts::primitives::{LeaseGeneration, LeaseOwner, Redacted, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason, ActivationRecord, LifecycleScope};
use codepuppy_engine::{
    ConnectionIdentity, ConnectionSpec, EngineApproval, EngineConnections, EngineLiveNotification,
    LiveEngineRegistrationSource,
};
use codepuppy_extensions::definition::{LoginNeed, connector_definitions};
use codepuppy_platform::BrowserError;
use codepuppy_session::{DraftKey, EngineControl, EngineControlPort, HistorySnapshot, PromptTransportPort, SendNow};
use codepuppy_storage::runtime_snapshot::{RuntimeEntry, RuntimePackage};
use serde_json::json;

use codepuppy_desktop::application::approval_desk::EgressDesk;
use codepuppy_desktop::application::extensions_host::{
    ConnectorInstance, ConnectorLaunch, ConnectorLauncher, ConnectorTurn,
};
use codepuppy_desktop::composition::connectors::{EngineConnectorLauncher, EngineConnectors};
use codepuppy_desktop::composition::egress::{EgressListener, KnownDestinations};
use codepuppy_desktop::composition::engine::{
    Aspect, EngineActivatorPort, EngineDemand, EngineInstanceId, EngineLivePort, EngineRuntimePorts, EngineSite,
    EngineStart, LazyEngine,
};
use codepuppy_desktop::runtime::resource_registry::{CancelFlag, DataRootKey, KeyBase, ResourceKey, ScopeField};
use codepuppy_desktop::runtime::{
    AcquireRequest, Acquisition, ResourceDriver, ResourceKind, ResourceRegistry, RuntimeDiagnostics, StartContext,
    StartFailure, StopReport, ThreadExecutor,
};
use codepuppy_engine::{EngineConnectionHandle, EngineReadError};
use codepuppy_extensions::connection::{
    AuthorizationFailure, AuthorizationRequest, ConnectorAuthorizerPort, ConnectorOf, SignedIn,
};
use codepuppy_extensions::connector_verdict::{CONNECTOR_NEEDS_SIGN_IN, CONNECTOR_OUT_OF_REACH};
use codepuppy_extensions::key::PackageKey;
use codepuppy_extensions::local_app::{AppPlacesNow, AppState, NeededApp};
use codepuppy_extensions::mirrors::DownloadMirrors;
use codepuppy_extensions::reach::ConnectorService;
use codepuppy_extensions::sign_in::{AddressRefusal, SignIn, SignInCourse, SignInFault, SignInStage, SignInWish};
use codepuppy_extensions::standing::Works;
use codepuppy_permissions::egress_cua::EgressDestination;
use codepuppy_platform::proxy::{DialFailure, DialScope, EgressDialer, EgressProxyHost, EgressTarget, ProxyFence};
use codepuppy_platform::{BrowserOpener, HttpUrl, OsSecretSource};
use codepuppy_storage::PolicyJsonStores;
use codepuppy_storage::runtime_snapshot::RuntimeScope;
use serde_json::Value;

const PACKAGE: &str = "package:notes";
const ADDRESS: &str = "https://notes.example/mcp";
/// `NEUTRALIZED_MCP_SERVER` of `packages/ext/host/main/mcp-default-deny.ts`: the extension switches off
/// whatever points there.
const NOWHERE: &str = "http://127.0.0.1:1/codepuppy-mcp-disabled";

/// What the engine says of its one connector, and what it was asked to do.
#[derive(Default)]
struct Said {
    /// The connector's state; empty while the engine does not list it.
    state: &'static str,
    /// The state a request to connect leads to; empty where the engine refuses one.
    connects_to: &'static str,
    /// What the engine says about a connector that is not connected, or about a sign-in that failed.
    why: &'static str,
    /// The states of the sign-in, one for each time it is asked; the last one stays. Nothing is known of one that was
    /// given up before the user finished it.
    sign_in: Vec<&'static str>,
    /// What was asked for as a sign-in began, in order.
    wishes: Vec<Value>,
    /// The connector is a process of the engine's: there is no service to sign in with.
    local: bool,
    /// A request to disconnect is refused.
    keeps: bool,
    /// The user signed in with its service, which the engine keeps until it is disconnected.
    signed_in: bool,
    /// Asked what it knows about the sign-ins with its service, it fails.
    unsaid: bool,
    /// Its service asks for a sign-in as before once the user finished one.
    stays_out: bool,
    /// The address the browser ends at, for a sign-in that takes it from the user.
    takes: &'static str,
    /// Why the engine refuses what it was asked last.
    refuses: Option<&'static str>,
    /// Where it was last said to be.
    address: String,
    /// The connectors that are processes of the engine's, when it is asked about those.
    runs: Option<Runs>,
    done: Vec<String>,
    /// The folders the things in `done` were asked for in; empty where none was named.
    done_in: Vec<String>,
}

/// The processes an engine runs in the folders it has open, as `packages/core/src/mcp/index.ts` goes about
/// them: the same definition again changes nothing, one that was ended stays so until it is connected.
#[derive(Default)]
struct Runs {
    folders: Vec<&'static str>,
    /// The folders where a request to disconnect is refused.
    keeps: Vec<&'static str>,
    /// The folders the engine is still opening, and how often each says so: until then it lists nothing there.
    opening: BTreeMap<&'static str, usize>,
    /// Asked for the plugins of a folder it is opening, it fails.
    fails: bool,
    /// By folder and name: its definition and state.
    held: BTreeMap<(String, String), (Value, &'static str)>,
    /// Optional error message per `(folder, name)` when its state is `"failed"`.
    held_errors: BTreeMap<(String, String), &'static str>,
    /// State assigned on `PUT` instead of `"connected"` when set.
    put_starts_as: Option<&'static str>,
    /// Drops the TCP response without replying on the next `GET /api/mcp` after a `PUT`.
    drop_get_after_put: bool,
    /// Drops the TCP response without replying on the next `PUT` (after applying it when `apply` is true).
    drop_put_answer: Option<bool>,
    /// Drops the TCP response without replying on the next `POST .../connect`, transitioning the entry
    /// to `(state, error)` on the engine.
    drop_connect_answer_as: Option<(&'static str, &'static str)>,
    /// Number of upcoming `DELETE` calls that leave the entry still listed in `held`.
    keep_on_delete: usize,
    /// Active local processes currently running per `(folder, name)`, and highest observed concurrency.
    live_local: BTreeMap<(String, String), usize>,
    max_concurrent_local: usize,
    /// Set by `answer` when the TCP connection should be closed without writing an HTTP response.
    drop_response: bool,
}

impl Runs {
    fn answer(&mut self, line: &str, body: &Value, done: &mut Vec<String>) -> Option<Value> {
        self.drop_response = false;
        let (path, folder) = line.split_once("?location%5Bdirectory%5D=").unwrap_or((line, ""));
        let folder = folder.replace("%2F", "/");
        // How a client finds out whether it speaks to the engine it means.
        if path == "GET /api/model" {
            return Some(json!({ "data": [] }));
        }
        if path == "GET /api/debug/location" {
            return Some(self.folders.iter().map(|folder| json!({ "directory": folder })).collect());
        }
        // A prompt begins with a look at its session.
        if path.starts_with("GET /api/session/") {
            done.push("prompt".to_owned());
            return None;
        }
        let plugins = |is_open: bool| json!({ "data": if is_open { vec![json!({ "id": "codepuppy.ext" })] } else { Vec::new() } });
        if line == "GET /api/plugin" {
            return Some(plugins(true));
        }
        assert!(self.folders.contains(&folder.as_str()), "{line} opens a folder");
        let is_open = self.opening.get(folder.as_str()).is_none_or(|left| *left == 0);
        if path == "GET /api/plugin" {
            if let Some(left) = self.opening.get_mut(folder.as_str()) {
                *left = left.saturating_sub(1);
            }
            return (is_open || !self.fails).then(|| plugins(is_open));
        }
        if path == "GET /api/mcp" && !is_open {
            return Some(json!({ "data": [] }));
        }
        if path == "GET /api/mcp" {
            if self.drop_get_after_put && !self.held.is_empty() {
                self.drop_get_after_put = false;
                self.drop_response = true;
                return None;
            }
            let here = self.held.iter().filter(|((of, _), _)| *of == folder);
            let listed: Vec<_> = here
                .map(|(key @ (_, name), (_, state))| {
                    let mut status = json!({ "status": state });
                    if let Some(error) = self.held_errors.get(key) {
                        status["error"] = json!(error);
                    }
                    json!({ "name": name, "status": status })
                })
                .collect();
            return Some(json!({ "data": listed }));
        }
        let (verb, rest) = path.split_once(" /api/experimental/mcp/")?;
        let (name, act) = rest.split_once('/').unwrap_or((rest, ""));
        let key = (folder.clone(), name.to_owned());
        done.push(format!("{} {name} in {folder}", if act.is_empty() { verb } else { act }));
        match (verb, act) {
            ("PUT", "") => {
                let drop_put = self.drop_put_answer.take();
                let should_apply = drop_put.unwrap_or(true);
                if should_apply {
                    let config = body["config"].clone();
                    let initial = self.put_starts_as.unwrap_or("connected");
                    let is_local = config.get("type").and_then(Value::as_str) != Some("remote");
                    if self.held.get(&key).is_none_or(|(held, _)| *held != config) {
                        if is_local && initial == "connected" {
                            let count = self.live_local.entry(key.clone()).or_insert(0);
                            *count += 1;
                            self.max_concurrent_local = self.max_concurrent_local.max(*count);
                        }
                        self.held_errors.remove(&key);
                        self.held.insert(key, (config, initial));
                    }
                }
                if drop_put.is_some() {
                    self.drop_response = true;
                    return None;
                }
            }
            ("DELETE", "") => {
                if self.keep_on_delete > 0 {
                    self.keep_on_delete -= 1;
                } else {
                    self.live_local.remove(&key);
                    self.held_errors.remove(&key);
                    drop(self.held.remove(&key)?);
                }
            }
            ("POST", "connect") => {
                if let Some((state, error)) = self.drop_connect_answer_as.take() {
                    self.held.get_mut(&key)?.1 = state;
                    if !error.is_empty() {
                        self.held_errors.insert(key, error);
                    }
                    self.drop_response = true;
                    return None;
                }
                self.held_errors.remove(&key);
                self.held.get_mut(&key)?.1 = "connected";
            }
            ("POST", "disconnect") if self.keeps.contains(&folder.as_str()) => return None,
            ("POST", "disconnect") => {
                if self.keep_on_delete == 0 {
                    self.live_local.remove(&key);
                }
                self.held.get_mut(&key)?.1 = "disabled";
            }
            _ => return None,
        }
        Some(Value::Null)
    }

    /// What runs in `folder` under `name`.
    fn config(&self, folder: &str, name: &str) -> Option<&Value> {
        let (config, state) = self.held.get(&(folder.to_owned(), name.to_owned()))?;
        (*state == "connected").then_some(config)
    }
}

impl Said {
    /// `None` is a path the engine does not have.
    fn answer(&mut self, line: &str, body: &Value) -> Option<Value> {
        if let Some(runs) = &mut self.runs {
            return runs.answer(line, body, &mut self.done);
        }
        let (path, place) = line.split_once('?').unwrap_or((line, ""));
        if !path.starts_with("GET") {
            self.done.push(path.to_owned());
            self.done_in.push(place.trim_start_matches("location%5Bdirectory%5D=").replace("%2F", "/"));
        }
        Some(match path {
            "GET /api/debug/location" => json!([{ "directory": "/work" }]),
            "GET /api/model" => json!({ "data": [] }),
            "GET /api/plugin" => json!({ "data": [{ "id": "codepuppy.ext" }] }),
            "GET /api/mcp" if self.state.is_empty() => json!({ "data": [] }),
            "GET /api/mcp" => {
                let status = json!({ "status": self.state, "error": self.why });
                let mut listed = json!({ "name": "notes", "status": status });
                if !self.local {
                    listed["integrationID"] = json!("mcp_1");
                }
                json!({ "data": [listed] })
            }
            "PUT /api/experimental/mcp/notes" => {
                let address = body.pointer("/config/url").and_then(Value::as_str).unwrap_or_default();
                let mut config = json!({ "type": "remote", "url": address });
                // One that is left to the user is not even listed where they have none.
                if address == NOWHERE && body.pointer("/config/disabled").is_some() {
                    config["disabled"] = json!(true);
                }
                if *body != json!({ "config": config }) {
                    return None;
                }
                if address == self.address {
                    // The same definition again changes nothing, as in `packages/core/src/mcp/index.ts`.
                    return Some(Value::Null);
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
            "POST /api/experimental/mcp/notes/connect" if self.connects_to.is_empty() => return None,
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
            "GET /api/integration/mcp_1" if self.unsaid => return None,
            "GET /api/integration/mcp_1" => {
                let held = json!({ "type": "credential", "method": "oauth", "id": "cred_1", "label": "notes" });
                let held = if self.signed_in { vec![held] } else { Vec::new() };
                let methods = json!([{ "type": "oauth", "id": "m" }]);
                json!({ "data": { "id": "mcp_1", "methods": methods, "connections": held } })
            }
            "DELETE /api/credential/cred_1" if self.signed_in => {
                self.signed_in = false;
                Value::Null
            }
            "POST /api/integration/mcp_1/connect/oauth" => {
                self.wishes.push(body.clone());
                let (page, takes) = ("https://notes.example/authorize?state=s", !self.takes.is_empty());
                json!({ "data": { "attemptID": "con_1", "url": page, "paste": takes } })
            }
            "POST /api/integration/mcp_1/connect/oauth/con_1/complete" => {
                if *body != json!({ "code": self.takes }) {
                    // `InvalidRequestError` of `packages/server/src/handlers/integration.ts`.
                    self.refuses = Some("This URL belongs to a different sign-in");
                    return None;
                }
                self.sign_in = vec!["complete"];
                Value::Null
            }
            "GET /api/integration/mcp_1/connect/oauth/con_1" => {
                let state = if self.sign_in.len() > 1 { self.sign_in.remove(0) } else { *self.sign_in.first()? };
                if state == "complete" && self.state == "needs_auth" && !self.stays_out {
                    // It connects by itself then.
                    (self.state, self.signed_in) = ("connected", true);
                }
                json!({ "data": { "status": state, "message": self.why } })
            }
            "DELETE /api/integration/mcp_1/connect/oauth/con_1" => {
                self.sign_in.retain(|state| *state == "complete");
                Value::Null
            }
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
    /// How often it was started.
    starts: AtomicU64,
    /// The starts whose fence still has a folder open that was taken back.
    stale: AtomicU64,
    /// How often somebody who can wait for a later one asked for it.
    looks: AtomicU64,
    /// How it is with every application of this computer.
    app: Mutex<Option<AppState>>,
    /// What happens as soon as it is asked for what begins like this, before it does any of that.
    meanwhile: Mutex<Option<Meanwhile>>,
}

type Meanwhile = (&'static str, Box<dyn FnOnce() + Send>);

impl Engine {
    fn start(said: Said) -> Arc<Engine> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let engine = Arc::new(Engine {
            url,
            said: Mutex::new(said),
            connections: EngineConnections::new(),
            pages: Mutex::default(),
            starts: AtomicU64::new(0),
            stale: AtomicU64::new(0),
            looks: AtomicU64::new(0),
            app: Mutex::default(),
            meanwhile: Mutex::default(),
        });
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
                let happens = engine.meanwhile.lock().unwrap().take_if(|(asked, _)| line.starts_with(*asked));
                if let Some((_, happens)) = happens {
                    happens();
                }
                let (answer, refuses, drop_response) = {
                    let mut said = engine.said.lock().unwrap();
                    let answer = said.answer(&line, &body);
                    let drop_response = said.runs.as_ref().is_some_and(|runs| runs.drop_response);
                    (answer, said.refuses.take(), drop_response)
                };
                if drop_response {
                    continue;
                }
                let status = match (&answer, refuses) {
                    (Some(_), _) => "200 OK",
                    (None, Some(_)) => "400 Bad Request",
                    (None, None) => "404 Not Found",
                };
                let refused = |words| json!({ "_tag": "InvalidRequestError", "message": words });
                let answer = answer.or_else(|| refuses.map(refused));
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

    /// `happens` as soon as it is asked for what begins with `asked`.
    fn meanwhile(&self, asked: &'static str, happens: impl FnOnce() + Send + 'static) {
        *self.meanwhile.lock().unwrap() = Some((asked, Box::new(happens)));
    }

    /// Whether the connector `name` is connected somewhere.
    fn runs_one(&self, name: &str) -> bool {
        let said = self.said.lock().unwrap();
        let Some(runs) = &said.runs else { return said.state == "connected" };
        runs.held.iter().any(|((_, own), (_, state))| own == name && *state == "connected")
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
            instance: EngineInstanceId(self.starts.fetch_add(1, Ordering::SeqCst) + 1),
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

    fn refresh_models(&self, _: EngineInstanceId) {
        self.looks.fetch_add(1, Ordering::SeqCst);
    }

    fn app_state(&self, _: EngineInstanceId, _: &NeededApp<'_>) -> Option<AppState> {
        self.app.lock().unwrap().clone()
    }

    fn folder_taken_back(&self) {
        self.stale.store(self.starts.load(Ordering::SeqCst), Ordering::SeqCst);
    }

    fn is_behind(&self, instance: EngineInstanceId, aspect: Aspect) -> bool {
        aspect == Aspect::Folders && instance.0 <= self.stale.load(Ordering::SeqCst)
    }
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
    engine: Arc<LazyEngine>,
    egress: Option<Arc<EgressDesk>>,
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
    desk_with(name, engine, |_| None)
}

/// [`desk`] whose connections leave through what `egress` makes of the policy documents.
fn desk_with(
    name: &str,
    engine: &Arc<Engine>,
    egress: impl FnOnce(PolicyJsonStores) -> Option<Arc<EgressDesk>>,
) -> Desk {
    let checkout = Sha256Digest::hash_bytes(env!("CARGO_MANIFEST_DIR").as_bytes()).to_string();
    let root = std::env::temp_dir().join(format!("cp-connectors-{}-{name}", &checkout[..12]));
    let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.clone()).unwrap() };
    let composition = codepuppy_desktop::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
    let site = EngineSite {
        channel: BuildChannel::Dev,
        data_root: DataRootKey::of_path(&root),
        account_epoch: AccountEpoch::new(1),
        generation: EngineGeneration::new(1),
    };
    let clock = Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1)));
    let (ids, diagnostics) = (Arc::new(SequentialIdMint::default()), Arc::new(RuntimeDiagnostics::default()));
    let lazy = Arc::new(LazyEngine::new(engine.clone(), site, clock, ids, diagnostics));
    let egress = egress(composition.policy);
    let connectors = EngineConnectors::new(Arc::clone(&lazy), engine.clone(), egress.clone());
    Desk { connectors: Arc::new(connectors), engine: lazy, egress, root }
}

fn request() -> AuthorizationRequest {
    AuthorizationRequest {
        of: ConnectorOf::Package {
            package: PackageKey { id: PackageId::new(PACKAGE).unwrap(), scope: InstallScope::Global },
            entry: "mcp:notes".into(),
            login: LoginNeed { service_id: "notes".into(), server_url: ADDRESS.into() },
        },
        name: "notes".into(),
        project: None,
        connector: "Notes".into(),
    }
}

/// The user's own connectors by these `names`, each as `text` says it.
fn written(names: &[&str], text: &str) -> BTreeMap<String, Sha256Digest> {
    names.iter().map(|name| ((*name).to_owned(), Sha256Digest::hash_bytes(text.as_bytes()))).collect()
}

/// What is asked of the account with the user's own connector `name`, which is written as `text` says.
fn own(name: &str, text: &str) -> AuthorizationRequest {
    let of = ConnectorOf::Written { name: name.into(), written: Sha256Digest::hash_bytes(text.as_bytes()) };
    AuthorizationRequest { of, name: name.into(), project: None, connector: name.into() }
}

/// The sign-in of `request` that nobody watches.
fn authorize(desk: &Desk, request: &AuthorizationRequest) -> Result<SignedIn, AuthorizationFailure> {
    desk.connectors.authorize_in_turn(desk.connectors.take_turn(), request, &SignInCourse::default())
}

#[test]
fn the_engine_signs_in_to_a_connector_it_did_not_know_yet_and_keeps_the_credential() {
    let engine = Engine::start(Said { sign_in: vec!["pending", "complete"], ..Said::default() });
    let desk = desk("sign-in", &engine);
    let SignedIn { account, is_confirmed } = authorize(&desk, &request()).unwrap();
    assert!(is_confirmed, "there was nothing to take back");
    assert_eq!((account.service_id.as_str(), account.account_label.as_str()), ("notes", "Notes"));
    assert_eq!(*engine.pages.lock().unwrap(), ["https://notes.example/authorize?state=s"]);
    let asked = ["PUT /api/experimental/mcp/notes", "POST /api/integration/mcp_1/connect/oauth"];
    assert_eq!(engine.done(), asked, "a finished sign-in is not given up");
}

fn until(what: &str, is_so: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(30);
    while !is_so() {
        assert!(Instant::now() < until, "{what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// The sign-in `course` with the service of the connector `notes`, once the user has its page.
fn signs_in(desk: &Desk, course: &SignInCourse) -> thread::JoinHandle<Result<SignedIn, AuthorizationFailure>> {
    let (connectors, turn, own) = (Arc::clone(&desk.connectors), desk.connectors.take_turn(), course.clone());
    let signs_in = thread::spawn(move || connectors.authorize_in_turn(turn, &request(), &own));
    until("no page was shown", || matches!(course.now().stage(), SignInStage::InBrowser { .. }));
    signs_in
}

const SIGN_IN: &str = "POST /api/integration/mcp_1/connect/oauth";
/// What a sign-out has the engine do with the connector.
const LEAVES: [&str; 2] = ["POST /api/experimental/mcp/notes/disconnect", "POST /api/experimental/mcp/notes/connect"];
const GIVE_UP: &str = "DELETE /api/integration/mcp_1/connect/oauth/con_1";

/// The browser that finished the sign-in and did not find its way back: the user opens the page again, or hands in the
/// address it ended at.
#[test]
fn a_page_is_opened_again_and_the_address_the_browser_ended_at_ends_the_sign_in() {
    const BACK: &str = "http://127.0.0.1:19876/callback?code=c&state=s";
    let said = Said { state: "needs_auth", sign_in: vec!["pending"], takes: BACK, ..Said::default() };
    let engine = Engine::start(said);
    let desk = desk("handed-in", &engine);
    let course = SignInCourse::default();
    let waiting = signs_in(&desk, &course);
    assert_eq!(course.now().stage(), &SignInStage::InBrowser { takes_address: true });
    assert!(course.ask(SignInWish::OpenAgain));
    until("the page is not shown again", || engine.pages.lock().unwrap().len() == 2);

    let hands_in = |address: &str| course.ask(SignInWish::HandIn(Redacted::new(address.to_owned())));
    assert!(hands_in("http://127.0.0.1:19876/callback?code=c&state=another"));
    until("nobody says that it was not taken", || course.now().refused() == Some(AddressRefusal::OfAnother));
    assert!(!waiting.is_finished(), "it goes on");
    assert!(hands_in(&format!(" {BACK}\n")));
    waiting.join().unwrap().unwrap();
    assert_eq!(engine.said.lock().unwrap().state, "connected");
    assert!(!engine.done().contains(&GIVE_UP.to_owned()), "a finished sign-in is not given up");
}

#[test]
fn a_sign_in_the_user_gives_up_ends_in_the_engine_as_well() {
    let engine = Engine::start(Said { state: "needs_auth", sign_in: vec!["pending"], ..Said::default() });
    let desk = desk("given-up", &engine);
    let course = SignInCourse::default();
    let waiting = signs_in(&desk, &course);
    assert!(course.ask(SignInWish::GiveUp));
    assert_eq!(waiting.join().unwrap(), Err(AuthorizationFailure::Cancelled));
    assert_eq!(engine.done(), [SIGN_IN, GIVE_UP]);
}

/// The service takes its time for the page, and the user is not shown one they gave up meanwhile.
#[test]
fn no_page_opens_for_a_sign_in_that_was_given_up_by_then() {
    let engine = Engine::start(Said { state: "needs_auth", sign_in: vec!["pending"], ..Said::default() });
    let desk = desk("given-up-first", &engine);
    let (course, turn) = (SignInCourse::default(), desk.connectors.take_turn());
    assert!(course.ask(SignInWish::GiveUp));
    let given_up = desk.connectors.authorize_in_turn(turn, &request(), &course);
    assert_eq!(given_up, Err(AuthorizationFailure::Cancelled));
    assert_eq!((engine.pages.lock().unwrap().len(), engine.done()), (0, vec![SIGN_IN.to_owned(), GIVE_UP.to_owned()]));
}

/// The browser had come back as the user gave up. The engine keeps what they finished, so it counts.
#[test]
fn a_sign_in_the_user_finished_as_they_gave_it_up_counts() {
    let states = vec!["pending", "pending", "pending", "complete"];
    let engine = Engine::start(Said { state: "needs_auth", sign_in: states, ..Said::default() });
    let desk = desk("finished-first", &engine);
    let (course, turn) = (SignInCourse::default(), desk.connectors.take_turn());
    assert!(course.ask(SignInWish::GiveUp));
    assert!(desk.connectors.authorize_in_turn(turn, &request(), &course).is_ok());
    assert!(engine.said.lock().unwrap().signed_in);
}

/// What the engine says of the end is what the user is told, and one they finished is none if the service asks for it as
/// before.
#[test]
fn a_sign_in_that_came_to_nothing_says_why() {
    let denied = "[codepuppy:access_denied] Authorization was denied";
    let refused = "[codepuppy:invalid_client] The provider rejected this connector's OAuth client";
    for (state, why, end) in [
        ("failed", denied, Some((SignInFault::Denied, "access_denied: Authorization was denied"))),
        (
            "failed",
            refused,
            Some((SignInFault::ClientInvalid, "invalid_client: The provider rejected this connector's OAuth client")),
        ),
        ("failed", "[codepuppy:cancelled] Authorization was cancelled", None),
        ("expired", "", Some((SignInFault::Expired, "expired"))),
        ("complete", "HTTP 401", Some((SignInFault::StillWanted, "needs_auth: HTTP 401"))),
    ] {
        let said = Said { state: "needs_auth", sign_in: vec![state], why, stays_out: true, ..Said::default() };
        let engine = Engine::start(said);
        let desk = desk("came-to-nothing", &engine);
        let failure = authorize(&desk, &request()).unwrap_err();
        let told = match &failure {
            AuthorizationFailure::Failed(failure) => Some((failure.fault, failure.diagnosis())),
            AuthorizationFailure::Cancelled | AuthorizationFailure::Gone => None,
        };
        assert_eq!(told, end.map(|(fault, passed_on)| (fault, passed_on.to_owned())), "{state} {why}");
    }
}

/// The service does not take the client this app registered there, or the user wants another account: the engine
/// registers another one. Nothing of what is signed in goes before that: the user may still give it up.
#[test]
fn a_sign_in_that_begins_anew_has_the_engine_register_there_again_and_takes_nothing_away_before() {
    let anew = json!({ "methodID": "m", "answer": { "codepuppy.anew": true } });
    for (sign_in, wish) in [(SignIn::default(), json!({ "methodID": "m" })), (SignIn::anew(), anew)] {
        let said = Said { state: "connected", signed_in: true, sign_in: vec!["complete"], ..Said::default() };
        let engine = Engine::start(said);
        let desk = desk("anew", &engine);
        let (course, turn) = (SignInCourse::new(sign_in, || {}), desk.connectors.take_turn());
        let signed_in = desk.connectors.authorize_in_turn(turn, &request(), &course).unwrap();
        assert!(!signed_in.is_confirmed, "this engine cannot say what the service said of the sign-in before");
        assert_eq!((engine.done(), &engine.said.lock().unwrap().wishes), (vec![SIGN_IN.to_owned()], &vec![wish]));
    }
}

/// The engine has the service take back what it gave and forgets that, and the connector asks for a sign-in from then on.
/// One that is off stays so.
#[test]
fn a_sign_out_ends_the_sign_in_in_the_engine_and_leaves_the_connector_as_it_was() {
    let said = || Said { state: "connected", signed_in: true, connects_to: "needs_auth", ..Said::default() };
    let engine = Engine::start(said());
    let desk_of_it = desk("signs-out", &engine);
    assert_eq!(
        desk_of_it.connectors.sign_out(&request(), &|| true),
        Ok(false),
        "this engine cannot say what the service said"
    );
    assert_eq!(engine.done(), LEAVES);
    let now = engine.said.lock().unwrap();
    assert_eq!((now.state, now.signed_in), ("needs_auth", false));
    drop(now);

    // The engine does not do it: nobody is told that they are signed out.
    let engine = Engine::start(Said { keeps: true, ..said() });
    let desk = desk("stays-in", &engine);
    let failure = desk.connectors.sign_out(&request(), &|| true).unwrap_err();
    assert!(matches!(failure, AuthorizationFailure::Failed(failure) if failure.fault == SignInFault::OutOfReach));
    assert!(engine.said.lock().unwrap().signed_in);
}

/// A connector the user wrote into the configuration the engine has from there. The sign-in is with that as it stands, and
/// so is the way out: nobody tells the engine of another one. Whether it keeps a sign-in it says with how the connector is.
#[test]
fn the_user_signs_in_to_a_connector_of_their_own_and_out_of_it_as_the_engine_has_it() {
    let own = |name| own(name, "as it is written");
    let sign_in = vec!["pending", "complete"];
    let engine = Engine::start(Said { state: "needs_auth", connects_to: "needs_auth", sign_in, ..Said::default() });
    let desk = desk("own-account", &engine);
    let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    launcher.leave_to_the_user(written(&["notes", "another"], "as it is written"));
    let says = || launcher.listed(&[], &[String::from("notes")]).map(|listed| listed.written);
    assert_eq!(says(), Some(vec![(Works::NeedsSignIn, Some(false))]));
    assert_eq!(authorize(&desk, &own("notes")).unwrap().account.service_id, "notes");
    assert_eq!((engine.done(), says()), (vec![SIGN_IN.to_owned()], Some(vec![(Works::Yes, Some(true))])));
    // It fails to say so once, which is no answer.
    for (unsaid, is_signed_in) in [(true, None), (false, Some(true))] {
        engine.said.lock().unwrap().unsaid = unsaid;
        assert_eq!(says(), Some(vec![(Works::Yes, is_signed_in)]));
    }
    assert_eq!(
        desk.connectors.sign_out(&own("notes"), &|| true),
        Ok(false),
        "this engine cannot say what the service said"
    );
    let asks = Some(vec![(Works::NeedsSignIn, Some(false))]);
    assert_eq!((engine.done(), says()), (LEAVES.map(String::from).to_vec(), asks));
    assert_eq!(engine.said.lock().unwrap().done_in, ["/work"; 3]);

    // One it does not have stays as unknown to it.
    let unknown = authorize(&desk, &own("another")).unwrap_err();
    assert!(matches!(unknown, AuthorizationFailure::Failed(failure) if failure.fault == SignInFault::OutOfReach));
    assert_eq!(engine.done(), Vec::<String>::new());
}

#[test]
fn a_sign_in_is_for_the_connector_of_the_project_it_was_asked_for() {
    for project in [None, Some("/work")] {
        let engine = Engine::start(Said { sign_in: vec!["complete"], ..Said::default() });
        let desk = desk("sign-in-of", &engine);
        let request = AuthorizationRequest {
            project: project.map(|folder| CanonicalDirectory::new(folder).unwrap()),
            ..request()
        };
        authorize(&desk, &request).unwrap();
        let told = engine.said.lock().unwrap().done_in[0].clone();
        assert_eq!(told, project.unwrap_or_default(), "the engine has one of that name for everybody and one here");
    }
}

#[test]
fn a_later_sign_in_ends_the_one_whose_page_was_closed() {
    let engine = Engine::start(Said { state: "needs_auth", sign_in: vec!["pending"], ..Said::default() });
    let desk = desk("closed-page", &engine);
    let (waits, skipped) = (desk.connectors.take_turn(), desk.connectors.take_turn());
    let course = SignInCourse::default();
    assert_eq!(desk.connectors.authorize_in_turn(waits, &request(), &course), Err(AuthorizationFailure::Cancelled));
    assert_eq!(engine.done(), Vec::<String>::new(), "its turn was over before it began");

    let connectors = Arc::clone(&desk.connectors);
    let waiting = thread::spawn(move || connectors.authorize_in_turn(skipped, &request(), &course));
    until("no page was shown", || !engine.pages.lock().unwrap().is_empty());
    desk.connectors.take_turn();
    assert_eq!(waiting.join().unwrap(), Err(AuthorizationFailure::Cancelled));
    assert_eq!(engine.done().last().map(String::as_str), Some(GIVE_UP));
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
    let launch = ConnectorLaunch { package, connector, credentials: BTreeMap::new(), directory: None, mirrors: None };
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
    launcher.launch(&launch, &context).unwrap();
    assert_eq!((engine.runs_one("notes"), engine.done()), (true, vec![CONNECT.to_owned()]));

    // What it lists may be from the last time it ran; without an answer to this start nobody knows.
    *engine.said.lock().unwrap() = Said { state: "connected", ..Said::default() };
    assert_eq!(refused().as_deref(), Some(CONNECTOR_OUT_OF_REACH));
}

/// An engine lists a program that waits for its first use as connected, and says what became of it only once it was
/// started (`mcp-first-use.engine.cases.ts` of the desktop client; the words are what the engine lists there).
#[test]
fn a_test_starts_a_connector_that_waits_for_its_first_use_and_says_why_it_does_not_run() {
    let engine = Engine::start(Said::default());
    let desk = desk("first-use", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let (launch, context) = launch_of(&desk);
    for (why, code) in [
        ("[codepuppy:spawn_failed] MCP server process exited with code 3", "spawn_failed"),
        ("[codepuppy:dependency_missing] ENOENT: no such file or directory, posix_spawn '/x'", "dependency_missing"),
    ] {
        *engine.said.lock().unwrap() =
            Said { state: "connected", connects_to: "failed", why, local: true, ..Said::default() };
        let failed = launcher.launch(&launch, &context).err().map(|failure| failure.code.as_str().to_owned());
        assert_eq!((failed.as_deref(), engine.done()), (Some(code), vec![CONNECT.to_owned()]));
    }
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
    assert!(engine.runs_one("notes"));
    assert_eq!(first.stop(STOP_WITHIN_MS), StopReport::Released);
    assert_eq!(engine.done(), [CONNECT, DISCONNECT]);
    assert!(!engine.runs_one("notes"), "its transport is gone");

    // The next use connects it again; it goes with the last of those who use it.
    let (second, third) = (use_it(), use_it());
    assert!(engine.runs_one("notes"));
    assert_eq!(second.stop(STOP_WITHIN_MS), StopReport::Released);
    assert!(engine.runs_one("notes"), "somebody still uses it");
    assert_eq!(engine.done(), [CONNECT, CONNECT], "each use has it answer");

    // An engine that is there and does not end it leaves it running, and that is said.
    engine.said.lock().unwrap().keeps = true;
    assert_eq!(third.stop(STOP_WITHIN_MS), StopReport::Unconfirmed);
    assert!(engine.runs_one("notes"));
}

/// It answers without the application it works in, too: only its tools fail then, once somebody uses them.
#[test]
fn a_connector_works_only_when_the_application_it_works_in_can_be_reached() {
    let engine = Engine::start(Said { state: "disabled", connects_to: "connected", local: true, ..Said::default() });
    let desk = desk("application", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let (mut launch, context) = launch_of(&desk);
    launch.package.entries[0].entry = json!({ "kind": "mcp", "id": "mcp:notes", "sourceName": "Notes",
        "transport": "stdio", "command": [["uvx"], ["notes"]], "appEndpoints": { "bundleId": "org.example.notes" } });
    let refused = || launcher.launch(&launch, &context).err().map(|failure| failure.code.as_str().to_owned());
    let is_now = |state| *engine.app.lock().unwrap() = Some(state);
    for (state, code) in [
        (AppState::Missing, "app_missing"),
        (AppState::Closed, "app_closed"),
        (AppState::Silent, "app_silent"),
        (AppState::Displaced { port: 9876 }, "app_displaced"),
    ] {
        is_now(state);
        assert_eq!(refused().as_deref(), Some(code));
        assert_eq!(engine.done(), [CONNECT, DISCONNECT], "it is as it was before");
    }
    // What the engine says of one that did not start is no help while the application is not open.
    is_now(AppState::Closed);
    engine.said.lock().unwrap().connects_to = "failed";
    assert_eq!(refused().as_deref(), Some("app_closed"));
    // It did not come as far as the application: that is what has to be mended first.
    engine.said.lock().unwrap().why = "[codepuppy:dependency_missing] ENOENT: no such file or directory";
    assert_eq!(refused().as_deref(), Some("dependency_missing"));
    // The user opens it: nothing else has to be started anew.
    is_now(AppState::Listens(AppPlacesNow { ports: [9876].into(), ..AppPlacesNow::default() }));
    *engine.said.lock().unwrap() = Said { state: "disabled", connects_to: "connected", local: true, ..Said::default() };
    launcher.launch(&launch, &context).unwrap();
    assert!(engine.runs_one("notes"));
    is_now(AppState::Closed);
    assert_eq!(refused().as_deref(), Some("app_closed"), "it was closed since");
}

#[test]
fn a_connector_the_engine_runs_by_itself_or_is_signed_in_to_stays_connected() {
    let engine = Engine::start(Said::default());
    let desk = desk("not-ours", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let (launch, context) = launch_of(&desk);
    // Its conversations have the tools of the first two. The engine signs out of the last one when
    // it is disconnected (`packages/core/src/mcp/index.ts`).
    for (state, local) in [("connected", true), ("failed", true), ("disabled", false)] {
        *engine.said.lock().unwrap() = Said { state, connects_to: "connected", local, ..Said::default() };
        let instance = launcher.launch(&launch, &context).unwrap();
        assert_eq!(instance.stop(STOP_WITHIN_MS), StopReport::Released);
        assert_eq!((engine.runs_one("notes"), engine.done()), (true, vec![CONNECT.to_owned()]), "{state}");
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
    let turn = |is_on| {
        let setup = Sha256Digest::hash_bytes(b"notes");
        [ConnectorTurn { name: "notes".into(), project: None, setup, is_on }]
    };
    launcher.follow(&turn(false), &[]);
    assert_eq!(engine.done(), Vec::<String>::new(), "no engine is started for it");

    // The engine runs: a page asked it something.
    let (launch, context) = launch_of(&desk);
    launcher.launch(&launch, &context).err().unwrap();
    let work = CanonicalDirectory::new("/work").unwrap();
    let off = || launcher.follow(&turn(false), &[]);
    let on = || launcher.follow(&turn(true), std::slice::from_ref(&launch));
    for (local, ends, comes_back) in [(true, DISCONNECT, &[ADD, CONNECT][..]), (false, ADD, &[ADD][..])] {
        let signed_in = Said { connects_to: "connected", local, signed_in: true, ..Said::default() };
        *engine.said.lock().unwrap() = signed_in;
        launcher.opened(std::slice::from_ref(&work), std::slice::from_ref(&launch));
        assert_eq!((engine.done(), engine.said.lock().unwrap().state), (vec![ADD.to_owned()], "connected"));

        assert_eq!(off(), []);
        assert_eq!((engine.done(), engine.said.lock().unwrap().state), (vec![ends.to_owned()], "disabled"));
        assert_eq!(off(), []);
        assert_eq!(engine.done(), Vec::<String>::new(), "it ends once");

        assert_eq!(on(), []);
        assert_eq!(engine.done(), comes_back);
        assert_eq!(on(), []);
        assert_eq!(engine.done(), Vec::<String>::new(), "only what was ended comes back");
        let said = engine.said.lock().unwrap();
        assert_eq!((said.state, said.signed_in, said.address.as_str()), ("connected", !local, ADDRESS));
    }
}

/// The user has written one of the name a connector of a package runs under, and the engine runs theirs there. Where the
/// package's ends, only what the engine was told of that goes: theirs is not disconnected, nor removed. From then on what
/// is there under the name is the user's.
#[test]
fn a_connector_that_ends_under_a_name_the_user_has_taken_ends_nothing_of_theirs() {
    let engine = Engine::start(Said::default());
    let desk = desk("gives-way", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let (launch, context) = launch_of(&desk);
    launcher.launch(&launch, &context).err().unwrap();
    let work = CanonicalDirectory::new("/work").unwrap();
    let name = String::from("notes");
    let theirs = || launcher.listed(&[], std::slice::from_ref(&name)).unwrap().written[0].0;
    for local in [true, false] {
        let said = Said { connects_to: "connected", local, signed_in: true, ..Said::default() };
        *engine.said.lock().unwrap() = said;
        launcher.leave_to_the_user(BTreeMap::new());
        launcher.opened(std::slice::from_ref(&work), std::slice::from_ref(&launch));
        assert_eq!((engine.done(), engine.said.lock().unwrap().state), (vec![ADD.to_owned()], "connected"));

        launcher.leave_to_the_user(written(&[&name], "theirs"));
        assert_eq!(theirs(), Works::Unseen, "what is there was told of the package's");
        assert_eq!(launcher.follow(&[turn_of(&launch, false)], &[]), []);
        assert_eq!((engine.done(), &*engine.said.lock().unwrap().address), (vec![ADD.to_owned()], NOWHERE));
        // The engine goes by what the user wrote, whatever it was told before.
        engine.said.lock().unwrap().state = "connected";
        assert_eq!(theirs(), Works::Yes);
        assert_eq!(launcher.follow(&[turn_of(&launch, false)], &[]), []);
        assert_eq!(engine.done(), Vec::<String>::new(), "it ends once");
    }
}

/// What was begun or asked of a package's connector before the user took its name is over with that: whoever used it
/// does not switch theirs off, and a sign-in or a way out that had to wait for its turn does nothing to theirs.
#[test]
fn what_was_asked_of_a_package_under_a_name_the_user_has_taken_since_does_nothing_to_theirs() {
    let engine = Engine::start(Said { state: "disabled", connects_to: "connected", local: true, ..Said::default() });
    let desk = desk("name-taken-since", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let (launch, context) = launch_of(&desk);
    let taken = written(&["notes"], "theirs");
    let used = launcher.launch(&launch, &context).unwrap();
    assert_eq!(engine.done(), [CONNECT]);
    launcher.leave_to_the_user(taken.clone());
    assert_eq!(used.stop(STOP_WITHIN_MS), StopReport::Released);
    assert_eq!((engine.done(), engine.runs_one("notes")), (Vec::new(), true));

    let work = CanonicalDirectory::new("/work").unwrap();
    for is_off in [false, true] {
        *engine.said.lock().unwrap() = Said { connects_to: "connected", signed_in: true, ..Said::default() };
        launcher.leave_to_the_user(BTreeMap::new());
        launcher.opened(std::slice::from_ref(&work), std::slice::from_ref(&launch));
        if is_off {
            assert_eq!(launcher.follow(&[turn_of(&launch, false)], &[]), []);
        }
        assert_eq!(engine.done().len(), 1 + usize::from(is_off));
        launcher.leave_to_the_user(taken.clone());
        // The engine has read what the user wrote.
        engine.said.lock().unwrap().state = "connected";
        assert_eq!(authorize(&desk, &request()), Err(AuthorizationFailure::Gone));
        assert_eq!(desk.connectors.sign_out(&request(), &|| true), Err(AuthorizationFailure::Gone));
        assert_eq!((engine.done(), engine.said.lock().unwrap().signed_in), (Vec::new(), true), "{is_off}");
        assert_eq!(launcher.follow(&[turn_of(&launch, false)], &[]), []);
        engine.done();
    }
}

/// The name goes to one of the user's, or theirs is written otherwise, while the engine still says how the connector is
/// that has it. An engine does what it is told to whatever has the name then: whoever only looked before that signs the
/// user out of the other one, or in to it. So nobody is asked anything, and the press is told that its connector is gone.
#[test]
fn who_has_the_name_by_then_is_asked_nothing_that_was_meant_for_the_one_before() {
    type Ask<'a> = &'a dyn Fn(&Desk, &AuthorizationRequest) -> Option<AuthorizationFailure>;
    let work = CanonicalDirectory::new("/work").unwrap();
    let anew = SignInCourse::new(SignIn::anew(), || {});
    let asks: [Ask; 3] = [
        &|desk, request| desk.connectors.sign_out(request, &|| true).err(),
        &|desk, request| authorize(desk, request).err(),
        &|desk, request| desk.connectors.authorize_in_turn(desk.connectors.take_turn(), request, &anew).err(),
    ];
    // One that was off is on for the sign-in alone: what the engine was told for that goes again.
    let ones = [("theirs", &[][..]), ("on", &[]), ("off", &[ADD, ADD])];
    for ask in asks {
        for (one, told) in ones {
            let engine = Engine::start(Said { connects_to: "connected", signed_in: true, ..Said::default() });
            engine.said.lock().unwrap().sign_in = vec!["complete"];
            let desk = desk("name-lost", &engine);
            let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
            let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();
            let request = if one == "theirs" {
                launcher.leave_to_the_user(written(&["notes"], "one"));
                engine.said.lock().unwrap().state = "connected";
                own("notes", "one")
            } else {
                let launch = launch_of(&desk).0;
                launcher.opened(std::slice::from_ref(&work), std::slice::from_ref(&launch));
                if one == "off" {
                    assert_eq!(launcher.follow(&[turn_of(&launch, false)], &[]), []);
                }
                request()
            };
            engine.done();
            let connectors = Arc::clone(&desk.connectors);
            let taken = written(&["notes"], "another");
            engine.meanwhile("GET /api/mcp", move || _ = EngineConnectorLauncher(connectors).leave_to_the_user(taken));
            assert_eq!(ask(&desk, &request), Some(AuthorizationFailure::Gone), "{one}");
            assert_eq!(engine.done(), told, "{one}");
            assert!(engine.said.lock().unwrap().signed_in, "{one}: they are still in");
            assert!(engine.pages.lock().unwrap().is_empty(), "{one}: nobody is shown a page for that");
        }
    }
}

/// The same of what goes on without the user: the one of theirs is not tested, replaced or switched off in the place of a
/// package's that had the name as somebody looked.
#[test]
fn what_a_package_runs_leaves_the_one_alone_that_has_its_name_by_then() {
    let work = CanonicalDirectory::new("/work").unwrap();
    for (state, is_tested, directory) in [
        ("disabled", true, None),
        ("disabled", true, Some(&work)),
        ("", true, Some(&work)),
        ("disabled", false, None),
        ("", false, None),
    ] {
        let engine = Engine::start(Said { state, connects_to: "connected", local: true, ..Said::default() });
        let desk = desk("name-lost-on-the-way", &engine);
        let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
        let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();
        let (launch, context) = launch_of(&desk);
        let launch = ConnectorLaunch { directory: directory.cloned(), ..launch };
        let connectors = Arc::clone(&desk.connectors);
        let taken = written(&["notes"], "theirs");
        engine.meanwhile("GET /api/mcp", move || _ = EngineConnectorLauncher(connectors).leave_to_the_user(taken));
        if is_tested {
            let failure = launcher.launch(&launch, &context).err().unwrap();
            assert_eq!(failure.code.as_str(), CONNECTOR_OUT_OF_REACH, "it says nothing about the package's");
        } else {
            launcher.opened(std::slice::from_ref(&work), std::slice::from_ref(&launch));
        }
        let told = (engine.done(), engine.said.lock().unwrap().state);
        assert_eq!(told, (Vec::new(), state), "{is_tested} {directory:?}");
    }
}

/// Another package has the name by the time the engine has said how the connector is, and the user signed in to that long
/// ago. The engine is asked for nothing: it would sign them out of that one. Red before: whichever package's had the name
/// was signed out.
#[test]
fn a_sign_out_touches_nothing_of_another_package_that_has_the_name_by_then() {
    let engine =
        Engine::start(Said { state: "connected", signed_in: true, connects_to: "needs_auth", ..Said::default() });
    let desk = desk("name-of-another", &engine);
    let is_anothers = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let comes = Arc::clone(&is_anothers);
    engine.meanwhile("GET /api/mcp", move || comes.store(true, std::sync::atomic::Ordering::SeqCst));
    let is_still = || !is_anothers.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(desk.connectors.sign_out(&request(), &is_still), Err(AuthorizationFailure::Gone));
    assert_eq!((engine.done(), engine.said.lock().unwrap().signed_in), (Vec::new(), true));
}

/// The user writes one of the name while the engine signs them out of the package's. Whoever gives the name away waits for
/// nothing: it stays with the package's until the engine has answered, and they hear of that. Everything else they wrote is
/// theirs at once, and what is still to be told goes to the one it is meant for.
#[test]
fn a_name_changes_hands_once_the_engine_has_done_what_it_was_told_of_the_one_before() {
    const FREE: &str = "the name is free";
    let said = Said { state: "connected", signed_in: true, connects_to: "needs_auth", ..Said::default() };
    let engine = Engine::start(said);
    let desk = desk("name-in-turn", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let hears = Arc::clone(&engine);
    launcher.when_free(Box::new(move || hears.said.lock().unwrap().done.push(FREE.to_owned())));
    let all = written(&["notes", "search"], "theirs");
    let (gives, given) = std::sync::mpsc::channel();
    let (connectors, wrote) = (Arc::clone(&desk.connectors), all.clone());
    engine.meanwhile(LEAVES[0], move || {
        // The engine answers only once that has come back.
        gives.send(EngineConnectorLauncher(connectors).leave_to_the_user(wrote)).unwrap();
    });
    assert_eq!(desk.connectors.sign_out(&request(), &|| true), Ok(false));
    assert_eq!(given.recv().unwrap(), written(&["search"], "theirs"));
    assert_eq!(engine.done(), [LEAVES[0], LEAVES[1], FREE]);

    // Nobody begins anything under it any more, and the next who asks for it has it.
    assert_eq!(desk.connectors.sign_out(&request(), &|| true), Err(AuthorizationFailure::Gone));
    assert_eq!(launcher.leave_to_the_user(all.clone()), all);
    assert_eq!(engine.done(), Vec::<String>::new());
}

/// A package that waits for another sign-in is out of use until then, and so is its connector.
#[test]
fn a_connector_that_is_off_can_be_signed_in_to_and_stays_off_until_its_package_is_in_use() {
    let engine = Engine::start(Said { sign_in: vec!["complete"], ..Said::default() });
    let desk = desk("off-sign-in", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let (launch, context) = launch_of(&desk);
    launcher.launch(&launch, &context).err().unwrap();
    launcher.opened(&[CanonicalDirectory::new("/work").unwrap()], std::slice::from_ref(&launch));
    assert_eq!(launcher.follow(&[turn_of(&launch, false)], &[]), []);
    assert_eq!(engine.done(), [ADD, ADD]);

    for (ends, asked) in [("failed", &[ADD, SIGN_IN, GIVE_UP, ADD][..]), ("complete", &[ADD, SIGN_IN, ADD][..])] {
        engine.said.lock().unwrap().sign_in = vec![ends];
        assert_eq!(authorize(&desk, &request()).is_ok(), ends == "complete");
        assert_eq!(engine.done(), asked, "{ends}");
        assert_eq!(engine.said.lock().unwrap().address, NOWHERE, "{ends}");
    }
    assert_eq!(launcher.follow(&[turn_of(&launch, true)], &[launch]), []);
    assert_eq!((engine.done(), engine.said.lock().unwrap().address.as_str()), (vec![ADD.to_owned()], ADDRESS));
}

/// The package `id` with one connector the engine calls `name`: a process that is told its project and the
/// key the user entered.
fn process(id: &str, name: &str, scope: RuntimeScope, key: Option<&str>) -> ConnectorLaunch {
    let entry = json!({ "kind": "mcp", "id": "mcp:one", "sourceName": name, "transport": "stdio",
        "command": [["serve"], [{ "binding": "projectDir" }]],
        "environment": { "KEY": [{ "secret": "key" }] } });
    let need = json!({ "id": "key", "componentId": "mcp:one", "label": "Key", "targets": [] });
    let held = RuntimeEntry {
        entry: entry.clone(),
        host_name: Some(name.into()),
        enabled: true,
        tripped: false,
        host_code: None,
    };
    let package = RuntimePackage {
        package_id: id.into(),
        provider: "claude-code".into(),
        name: name.into(),
        scope,
        manifest_digest: Sha256Digest::hash_bytes(id.as_bytes()),
        package_root: "/packages/one".into(),
        executables: None,
        plugin_data: std::env::temp_dir().join("cp-connectors-data").to_str().unwrap().into(),
        host_code: false,
        entries: vec![held],
        secrets: vec![need.clone()],
        option_defs: None,
        defaults: None,
        mcp_versions: None,
        options: Default::default(),
        secret_refs: Default::default(),
        grants: Vec::new(),
    };
    let connector = connector_definitions(&[entry], &[need]).remove(0);
    let credentials = key.map(|key| ("key".to_owned(), Redacted::new(key.to_owned()))).into_iter().collect();
    ConnectorLaunch { package, connector, credentials, directory: None, mirrors: None }
}

fn turn_of(launch: &ConnectorLaunch, is_on: bool) -> ConnectorTurn {
    ConnectorTurn {
        name: launch.entry().unwrap().host_name.clone().unwrap(),
        project: launch.project(),
        setup: launch.package.manifest_digest,
        is_on,
    }
}

/// `plugin-local-mcp`: the engine finds no connector of a package by itself, so it is told of it wherever
/// it applies, and told again when it is set otherwise, opens a folder or the package goes.
#[test]
fn a_connector_that_is_a_process_runs_wherever_its_package_applies_and_nowhere_once_that_is_off() {
    let site = CanonicalDirectory::new("/work/site").unwrap();
    let runs = Runs { folders: vec!["/work/site", "/other"], ..Runs::default() };
    let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
    let desk = desk("processes", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let global = |key| process("local:1", "notes", RuntimeScope::Global, key);
    let told = |folder: &str, key: &str| {
        let engine = engine.said.lock().unwrap();
        let config = engine.runs.as_ref().unwrap().config(folder, "notes").cloned();
        config.is_some_and(|config| {
            assert_eq!((&config["type"], &config["disabled"]), (&json!("local"), &json!(false)));
            config["command"] == json!(["serve", folder]) && config["environment"]["KEY"] == key
        })
    };
    launcher.follow(&[turn_of(&global(Some("FAKE-1")), true)], &[global(Some("FAKE-1"))]);
    assert_eq!(engine.done(), Vec::<String>::new(), "no engine is started for it");

    // A page asks for it in one folder: the engine learns of it there.
    let (_, context) = launch_of(&desk);
    let used = ConnectorLaunch { directory: Some(site.clone()), ..global(Some("FAKE-1")) };
    let instance = launcher.launch(&used, &context).unwrap();
    assert!(told("/work/site", "FAKE-1") && !told("/other", "FAKE-1"));
    assert_eq!(instance.stop(STOP_WITHIN_MS), StopReport::Released);
    assert!(engine.runs_one("notes"), "the conversations of that folder use it");
    assert_eq!(engine.done(), ["PUT notes in /work/site", "connect notes in /work/site"]);

    // Now everywhere, and with another key.
    launcher.follow(&[turn_of(&global(Some("FAKE-1")), true)], &[global(Some("FAKE-1"))]);
    assert!(told("/work/site", "FAKE-1") && told("/other", "FAKE-1"));
    launcher.follow(&[turn_of(&global(Some("FAKE-2")), true)], &[global(Some("FAKE-2"))]);
    assert!(told("/work/site", "FAKE-2") && told("/other", "FAKE-2"));
    engine.done();

    // Off, it is ended before it is forgotten with the key it was given; on, it runs again.
    launcher.follow(&[turn_of(&global(Some("FAKE-2")), false)], &[]);
    let ended = ["/work/site", "/other"]
        .map(|folder| [format!("disconnect notes in {folder}"), format!("DELETE notes in {folder}")]);
    assert_eq!(engine.done(), ended.concat());
    launcher.follow(&[turn_of(&global(Some("FAKE-2")), false)], &[]);
    assert_eq!(engine.done(), Vec::<String>::new(), "it ends once");
    launcher.follow(&[turn_of(&global(Some("FAKE-2")), true)], &[global(Some("FAKE-2"))]);
    assert!(told("/work/site", "FAKE-2") && told("/other", "FAKE-2"));

    // It downloads from where the application says.
    let registry = || {
        let engine = engine.said.lock().unwrap();
        let config = engine.runs.as_ref().unwrap().config("/other", "notes").unwrap();
        config["environment"].get("npm_config_registry").cloned()
    };
    assert_eq!(registry(), None);
    let in_china = ConnectorLaunch { mirrors: DownloadMirrors::of("zh"), ..global(Some("FAKE-2")) };
    launcher.follow(&[turn_of(&in_china, true)], std::slice::from_ref(&in_china));
    assert_eq!(registry(), Some(json!("https://registry.npmmirror.com")));
    assert!(told("/other", "FAKE-2"));

    // Without the key it cannot do without, it does not go on with the one it had.
    launcher.follow(&[turn_of(&global(None), true)], &[global(None)]);
    assert!(engine.said.lock().unwrap().runs.as_ref().unwrap().held.is_empty());
}

/// Where the settings of a project name a registry, npm takes that one there: what is told by a variable would count
/// over it.
#[test]
fn a_connector_downloads_from_where_the_user_set_it_to_and_else_from_where_the_application_says() {
    let shop = std::env::temp_dir().join("cp-connectors-registry").join("shop");
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::write(shop.with_file_name(".npmrc"), "registry=https://own.example/\n").unwrap();
    let shop: &'static str = String::leak(shop.to_str().unwrap().to_owned());
    let runs = Runs { folders: vec![shop, "/other"], ..Runs::default() };
    let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
    let desk = desk("registries", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let (_, context) = launch_of(&desk);
    let in_china = ConnectorLaunch {
        mirrors: DownloadMirrors::of("zh"),
        ..process("local:1", "notes", RuntimeScope::Global, Some("FAKE-1"))
    };
    let used = ConnectorLaunch { directory: Some(CanonicalDirectory::new("/other").unwrap()), ..in_china.clone() };
    launcher.launch(&used, &context).unwrap();
    launcher.follow(&[turn_of(&in_china, true)], std::slice::from_ref(&in_china));
    let told = |folder: &str| {
        let engine = engine.said.lock().unwrap();
        let config = engine.runs.as_ref().unwrap().config(folder, "notes").unwrap();
        ["npm_config_registry", "PIP_INDEX_URL"].map(|name| config["environment"].get(name).cloned())
    };
    let (npm, python) = ("https://registry.npmmirror.com", "https://pypi.tuna.tsinghua.edu.cn/simple");
    assert_eq!(told("/other"), [Some(json!(npm)), Some(json!(python))]);
    assert_eq!(told(shop), [None, Some(json!(python))]);
}

#[test]
fn a_folder_that_was_just_opened_gets_the_connectors_of_its_project_and_leaves_the_users_own_alone() {
    let site = CanonicalDirectory::new("/work/site").unwrap();
    let runs = Runs { folders: vec!["/work/site"], ..Runs::default() };
    let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
    let desk = desk("opened", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let of_site = RuntimeScope::Project { scope_key: "p1".into(), project_path: "/work/site".into() };
    let global = process("local:1", "notes", RuntimeScope::Global, Some("FAKE-global"));
    let project = process("local:2", "notes", of_site, Some("FAKE-project"));
    let tracker = process("local:3", "tracker", RuntimeScope::Global, Some("FAKE-tracker"));
    let on = [global.clone(), project.clone(), tracker.clone()];
    let key = |folder: &str, name: &str| {
        let engine = engine.said.lock().unwrap();
        engine.runs.as_ref().unwrap().config(folder, name).map(|config| config["environment"]["KEY"].clone())
    };
    launcher.opened(std::slice::from_ref(&site), &on);
    assert_eq!(engine.done(), Vec::<String>::new(), "no engine is started for it");
    let (_, context) = launch_of(&desk);
    let used = ConnectorLaunch { directory: Some(site.clone()), ..tracker.clone() };
    launcher.launch(&used, &context).unwrap();

    // The engine opens another folder, where the user has a `tracker` of their own.
    {
        let mut said = engine.said.lock().unwrap();
        let runs = said.runs.as_mut().unwrap();
        runs.folders.push("/other");
        runs.opening.insert("/other", 20);
        let own = json!({ "type": "local", "command": ["my-tracker"], "environment": { "KEY": "own" } });
        runs.held.insert(("/other".into(), "tracker".into()), (own, "connected"));
    }
    let other = CanonicalDirectory::new("/other").unwrap();
    launcher.opened(&[site.clone(), other.clone()], &on);
    assert_eq!(key("/work/site", "notes"), Some(json!("FAKE-project")), "the one of the project counts there");
    assert_eq!(key("/other", "notes"), Some(json!("FAKE-global")));
    assert_eq!(
        (key("/work/site", "tracker"), key("/other", "tracker")),
        (Some(json!("FAKE-tracker")), Some(json!("own")))
    );

    // The package of the project goes: the other one of that name takes its place.
    launcher.follow(&[turn_of(&global, true)], &[global.clone(), tracker.clone()]);
    assert_eq!(key("/work/site", "notes"), Some(json!("FAKE-global")));
    // What goes with a package is what came with it.
    launcher.follow(&[turn_of(&tracker, false)], &[global]);
    assert_eq!((key("/work/site", "tracker"), key("/other", "tracker")), (None, Some(json!("own"))));
}

/// How the engine that runs says the connectors of `on` are.
fn listed(launcher: &EngineConnectorLauncher, on: &[ConnectorLaunch]) -> Option<Vec<Works>> {
    launcher.listed(on, &[]).map(|listed| listed.of_packages)
}

/// An engine says of the connectors it was told of how they are as they are set now, each by the folder where it is
/// worst off. To ask it does nothing else, and starts none.
#[test]
fn the_engine_says_how_the_connectors_are_that_it_was_told_of_as_they_are_set_now() {
    let folder = |path: &str| CanonicalDirectory::new(path).unwrap();
    let runs = Runs { folders: vec!["/work/a", "/work/b"], ..Runs::default() };
    let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
    let desk = desk("listed", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let of_b = RuntimeScope::Project { scope_key: "b".into(), project_path: "/work/b".into() };
    let notes = || process("local:1", "notes", RuntimeScope::Global, Some("FAKE-notes"));
    let on = [
        notes(),
        process("local:2", "tracker", RuntimeScope::Global, Some("FAKE-tracker")),
        process("local:3", "board", of_b, Some("FAKE-board")),
        // No folder of its project is open.
        process(
            "local:4",
            "shop",
            RuntimeScope::Project { scope_key: "c".into(), project_path: "/work/c".into() },
            Some("FAKE-shop"),
        ),
    ];
    let says = |on: &[ConnectorLaunch]| listed(&launcher, on);
    assert_eq!(says(&on), None, "no engine is started for it");
    let (_, context) = launch_of(&desk);
    launcher.launch(&ConnectorLaunch { directory: Some(folder("/work/a")), ..on[0].clone() }, &context).unwrap();
    {
        // The user has a `tracker` of their own in both.
        let mut said = engine.said.lock().unwrap();
        let runs = said.runs.as_mut().unwrap();
        for path in ["/work/a", "/work/b"] {
            runs.held.insert((path.into(), "tracker".into()), (json!({ "command": ["my-tracker"] }), "failed"));
        }
    }
    launcher.opened(&[folder("/work/a"), folder("/work/b")], &on);
    engine.done();
    assert_eq!(says(&on), Some(vec![Works::Yes, Works::Unseen, Works::Yes, Works::Unseen]));
    assert_eq!(launcher.listed(&on, &[]).map(|listed| listed.by), desk.engine.running_generation());

    for (state, works) in [
        ("failed", Works::Failed(None)),
        ("needs_auth", Works::NeedsSignIn),
        ("pending", Works::Loading),
        ("disabled", Works::Yes),
    ] {
        let mut said = engine.said.lock().unwrap();
        said.runs.as_mut().unwrap().held.get_mut(&("/work/b".into(), "notes".into())).unwrap().1 = state;
        drop(said);
        assert_eq!(says(&on).unwrap()[0], works, "{state} in one of its folders");
    }
    let mut updated = notes();
    updated.package.package_root = "/another/version".into();
    assert_eq!(says(&[updated]), Some(vec![Works::Unseen]), "it was not told of that yet");

    // Of those the user has in the configuration it says how they are as well, and of no package under such a name.
    let own = ["tracker", "notes", "nowhere"].map(String::from);
    let of_the_user = |on: &[ConnectorLaunch]| launcher.listed(on, &own).map(|listed| listed.written);
    let says_so = |tracker| Some([tracker, Works::Unseen, Works::Unseen].map(|works| (works, Some(false))).to_vec());
    assert_eq!((of_the_user(&on), of_the_user(&[])), (says_so(Works::Failed(None)), says_so(Works::Failed(None))));
    for path in ["/work/a", "/work/b"] {
        let mut said = engine.said.lock().unwrap();
        said.runs.as_mut().unwrap().held.get_mut(&(path.into(), "tracker".into())).unwrap().1 = "connected";
        drop(said);
        let is_everywhere = path == "/work/b";
        assert_eq!(of_the_user(&[]), says_so(if is_everywhere { Works::Yes } else { Works::Failed(None) }), "{path}");
    }
    assert_eq!(engine.done(), Vec::<String>::new(), "to ask does nothing");
}

/// A connector of the user's own is started once more in the folder that is asked for, also in one the engine is only
/// opening for that. An answer that does not come says nothing of the start, which goes on. No engine is started for it.
#[test]
fn a_connector_of_the_users_own_is_started_once_more_where_that_is_asked_for() {
    let folder = |path: &str| CanonicalDirectory::new(path).unwrap();
    let own = |path: &str| {
        let entry = json!({ "type": "local", "command": ["my-tracker"] });
        ((path.to_owned(), String::from("tracker")), (entry, "failed"))
    };
    let runs = Runs {
        folders: vec!["/work/site", "/work/new"],
        opening: BTreeMap::from([("/work/new", 2)]),
        held: ["/work/site", "/work/new"].map(own).into(),
        ..Runs::default()
    };
    let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
    let desk = desk("once-more", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    assert!(!launcher.start_again("tracker", &folder("/work/site")));
    assert_eq!(engine.starts.load(Ordering::SeqCst), 0);

    let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();
    for path in ["/work/site", "/work/new"] {
        assert!(launcher.start_again("tracker", &folder(path)), "{path}");
        assert_eq!(engine.done(), [format!("connect tracker in {path}")]);
    }
    assert!(!launcher.start_again("notes", &folder("/work/site")), "it knows none of that name");
    engine.said.lock().unwrap().runs.as_mut().unwrap().drop_connect_answer_as = Some(("pending", ""));
    assert!(launcher.start_again("tracker", &folder("/work/site")));
    assert_eq!(engine.done(), ["connect tracker in /work/site"]);
}

/// An engine that does not say what a folder has, or has not opened it in time, did not say that the name is free.
#[test]
fn a_connector_of_the_users_own_stays_in_a_folder_the_engine_cannot_say_it_has_opened() {
    for fails in [true, false] {
        let own = json!({ "type": "local", "command": ["my-tracker"], "environment": { "KEY": "own" } });
        let runs = Runs {
            folders: vec!["/work/site", "/other"],
            opening: BTreeMap::from([("/other", usize::MAX)]),
            fails,
            held: BTreeMap::from([(("/other".into(), "tracker".into()), (own, "connected"))]),
            ..Runs::default()
        };
        let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
        let desk = desk(&format!("undecided-{fails}"), &engine);
        let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
        let [site, other] = ["/work/site", "/other"].map(|folder| CanonicalDirectory::new(folder).unwrap());
        let key = |folder: &str, name: &str| {
            let engine = engine.said.lock().unwrap();
            engine.runs.as_ref().unwrap().config(folder, name).map(|config| config["environment"]["KEY"].clone())
        };
        let of = |name: &str| process(&format!("local:{name}"), name, RuntimeScope::Global, Some("FAKE-package"));
        let on = ["notes", "tracker"].map(of);
        let (_, context) = launch_of(&desk);
        launcher.launch(&ConnectorLaunch { directory: Some(site.clone()), ..on[0].clone() }, &context).unwrap();

        let left = launcher.opened(&[site, other], &on);
        assert_eq!(key("/other", "tracker"), Some(json!("own")), "nobody knew whose name that is (fails: {fails})");
        assert_eq!(key("/other", "notes"), None);
        assert_eq!(key("/work/site", "tracker"), Some(json!("FAKE-package")), "the other folder has it");
        let names = |left: &[ConnectorTurn]| left.iter().map(|turn| turn.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&left), ["notes", "tracker"], "both are told of again");

        // Still opening, it is asked again; open, it gets what it does not have.
        let left = launcher.follow(&left, &on);
        assert_eq!((names(&left).len(), key("/other", "tracker")), (2, Some(json!("own"))));
        engine.said.lock().unwrap().runs.as_mut().unwrap().opening.clear();
        assert_eq!(launcher.follow(&left, &on), []);
        assert_eq!(
            (key("/other", "notes"), key("/other", "tracker")),
            (Some(json!("FAKE-package")), Some(json!("own")))
        );
    }
}

/// A step takes the tools its engine knows when it begins. So whatever the page shows as switched on the engine
/// has before a prompt gets there, whether it only just started, never had the folder open, or was still to hear
/// of a change that is on its way; and what is gone it does not have.
#[test]
fn a_prompt_reaches_a_folder_after_the_connectors_that_are_on_there() {
    let runs = Runs { folders: vec!["/work/site", "/other"], ..Runs::default() };
    let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
    let desk = desk("prompts", &engine);
    let on = Arc::new(Mutex::new(Vec::new()));
    let (launcher, is_on) = (EngineConnectorLauncher(Arc::clone(&desk.connectors)), Arc::clone(&on));
    desk.engine.prepare_folders_with(move |folder| launcher.prepare(folder, &is_on.lock().unwrap()));
    let prompt = |folder: &str| {
        let submission = json!({ "messageId": "msg_1", "sessionId": "ses_1", "directory": folder,
            "delivery": "queue", "text": "ask it", "parts": [] });
        desk.engine.submit(&serde_json::from_value(submission).unwrap());
        engine.done()
    };
    let notes = |root: &str| {
        let mut launch = process("local:1", "notes", RuntimeScope::Global, Some("FAKE"));
        launch.package.package_root = root.into();
        launch
    };
    let told = |folder: &str| vec![format!("PUT notes in {folder}"), "prompt".to_owned()];
    assert_eq!(prompt("/work/site"), ["prompt"], "nothing is on");

    // Imported a moment ago; the engine is told of it on a lane of its own, which has not got to it.
    *on.lock().unwrap() = vec![notes("/packages/one")];
    assert_eq!(prompt("/work/site"), told("/work/site"));
    assert_eq!(prompt("/work/site"), ["prompt"], "it has it");
    assert_eq!(prompt("/other"), told("/other"), "another project");
    // Set to something else: the old live process is taken off and verified gone before the new setup is PUT once
    // (I-46 / AC-14: a prior live listing must never be confused with the new setup).
    *on.lock().unwrap() = vec![notes("/packages/two")];
    assert_eq!(
        prompt("/work/site"),
        ["disconnect notes in /work/site", "DELETE notes in /work/site", "PUT notes in /work/site", "prompt"]
    );
    // Forgotten because the engine opened the folder anew.
    engine.said.lock().unwrap().runs.as_mut().unwrap().held.clear();
    assert_eq!(prompt("/work/site"), told("/work/site"));
    // One of the user's own under that name stays, and so does one that broke: nobody asked for it.
    let own = json!({ "type": "local", "command": ["my-tracker"] });
    let tracker = process("local:2", "tracker", RuntimeScope::Global, Some("FAKE"));
    {
        let mut said = engine.said.lock().unwrap();
        let held = &mut said.runs.as_mut().unwrap().held;
        held.insert(("/work/site".into(), "tracker".into()), (own, "connected"));
        held.get_mut(&("/work/site".into(), "notes".into())).unwrap().1 = "failed";
    }
    on.lock().unwrap().push(tracker);
    assert_eq!(prompt("/work/site"), ["prompt"]);

    // Another account has an engine of its own, which knows nothing yet.
    let runs = Runs { folders: vec!["/work/site", "/other"], ..Runs::default() };
    engine.said.lock().unwrap().runs = Some(runs);
    desk.engine.account_changed(AccountEpoch::new(2));
    let both = ["PUT notes in /work/site", "PUT tracker in /work/site", "prompt"];
    assert_eq!(prompt("/work/site"), both);

    // Removed: the step must not be offered what is gone.
    on.lock().unwrap().remove(0);
    assert_eq!(prompt("/work/site"), ["disconnect notes in /work/site", "DELETE notes in /work/site", "prompt"]);

    // Switched off and on again. Whoever has the engine connect one waits for its service, which may never
    // answer: the engine is to start it by itself while the prompt goes on.
    let (service, _) = launch_of(&desk);
    engine.said.lock().unwrap().runs.as_mut().unwrap().held.clear();
    *on.lock().unwrap() = vec![service.clone()];
    assert_eq!(prompt("/work/site"), told("/work/site"));
    on.lock().unwrap().clear();
    assert_eq!(prompt("/work/site"), ["disconnect notes in /work/site", "prompt"]);
    on.lock().unwrap().push(service);
    let anew = ["DELETE notes in /work/site", "PUT notes in /work/site", "prompt"];
    assert_eq!(prompt("/work/site"), anew);
    assert_eq!(prompt("/work/site"), ["prompt"], "it has it");

    // An engine that cannot say what a folder has gets the prompt all the same.
    let other = Runs { opening: BTreeMap::from([("/other", usize::MAX)]), fails: true, ..Runs::default() };
    engine.said.lock().unwrap().runs = Some(Runs { folders: vec!["/work/site", "/other"], ..other });
    assert_eq!(prompt("/other"), ["prompt"]);
}

/// `engineRestart`: the engine that follows one that is gone knows of no connector, whatever this process told the
/// earlier one. It is told of them once more, before whatever goes on first in the folder: a message, one that waited
/// and is sent at once, or the sum of a chat, behind which what waits there goes out. That goes out once.
#[test]
fn an_engine_that_follows_one_that_is_gone_is_told_of_the_connectors_before_the_chat_goes_on() {
    let new_process = || Some(Runs { folders: vec!["/work/site"], ..Runs::default() });
    let engine = Engine::start(Said { runs: new_process(), ..Said::default() });
    let desk = desk("follows", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let on = [process("local:1", "notes", RuntimeScope::Global, Some("FAKE"))];
    desk.engine.prepare_folders_with(move |folder| launcher.prepare(folder, &on));
    let prompt = |id: &str| {
        let submission = json!({ "messageId": id, "sessionId": "ses_1", "directory": "/work/site",
            "delivery": "queue", "text": "ask it", "parts": [] });
        desk.engine.submit(&serde_json::from_value(submission).unwrap());
        engine.done()
    };
    assert_eq!(prompt("msg_1"), ["PUT notes in /work/site", "prompt"]);
    assert_eq!(prompt("msg_2"), ["prompt"], "it has it");

    let (session, directory) = (SessionId::new("ses_1").unwrap(), CanonicalDirectory::new("/work/site").unwrap());
    let key = DraftKey {
        window: WindowId::new(1),
        workspace: WorkspaceId::new("ws_1").unwrap(),
        session: Some(session.clone()),
    };
    let waits = SendNow {
        key,
        session: session.clone(),
        directory: directory.clone(),
        item: InboxItemId::new("msg_0").unwrap(),
        tier: Some(PermissionTier::Auto),
        is_chosen: false,
        is_kept: false,
    };
    let compact = EngineControl::Compact { session, directory, tier: None };
    let goes_on = |control: &EngineControl| {
        // Which is refused, as this engine has no chat.
        desk.engine.control(control).unwrap_err();
        engine.done()
    };
    let ways: [&dyn Fn() -> Vec<String>; 3] =
        [&|| prompt("msg_3"), &|| goes_on(&EngineControl::SendNow(waits.clone())), &|| goes_on(&compact)];
    for (at, goes_on) in ways.into_iter().enumerate() {
        let before = desk.engine.running_generation();
        desk.engine.end_running(EngineDemand::user("test"));
        engine.said.lock().unwrap().runs = new_process();
        assert_eq!(goes_on(), ["PUT notes in /work/site", "prompt"], "{at}");
        assert!(desk.engine.running_generation() > before, "{at}: it is another one");
    }
}

/// Two projects may each have a connector of one name, and one of them may stand in for one of all projects.
#[test]
fn a_connector_that_goes_off_leaves_those_of_the_same_name_of_other_packages_running() {
    let folders = ["/work/a", "/work/b"];
    let [a, b] = folders.map(|folder| CanonicalDirectory::new(folder).unwrap());
    let engine =
        Engine::start(Said { runs: Some(Runs { folders: folders.to_vec(), ..Runs::default() }), ..Said::default() });
    let desk = desk("same-name", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let of = |folder: &CanonicalDirectory| RuntimeScope::Project {
        scope_key: format!("of {folder:?}"),
        project_path: folder.as_str().to_owned(),
    };
    let [of_a, of_b] = [&a, &b].map(|folder| process("local:1", "notes", of(folder), Some("FAKE-project")));
    let global = process("local:2", "notes", RuntimeScope::Global, Some("FAKE-global"));
    let key = |folder: &str| {
        let engine = engine.said.lock().unwrap();
        engine.runs.as_ref().unwrap().config(folder, "notes").map(|config| config["environment"]["KEY"].clone())
    };
    let (_, context) = launch_of(&desk);
    launcher.launch(&of_a, &context).unwrap();
    launcher.opened(&[a.clone(), b.clone()], &[of_a.clone(), of_b.clone()]);
    assert_eq!((key("/work/a"), key("/work/b")), (Some(json!("FAKE-project")), Some(json!("FAKE-project"))));
    engine.done();

    launcher.follow(&[turn_of(&of_a, false)], std::slice::from_ref(&of_b));
    assert_eq!(engine.done(), ["disconnect notes in /work/a", "DELETE notes in /work/a"], "the other one goes on");

    // One for all projects runs wherever no project has its own, and goes from there only.
    launcher.follow(&[turn_of(&global, true)], &[of_b.clone(), global.clone()]);
    assert_eq!((key("/work/a"), key("/work/b")), (Some(json!("FAKE-global")), Some(json!("FAKE-project"))));
    engine.done();
    launcher.follow(&[turn_of(&global, false)], std::slice::from_ref(&of_b));
    let done = engine.done();
    assert!(done.iter().all(|done| done.ends_with(" in /work/a")), "{done:?}");
    assert_eq!((key("/work/a"), key("/work/b")), (None, Some(json!("FAKE-project"))));
}

/// Whatever is asked for is this server.
struct ToTestServer(TcpListener);

impl EgressDialer for ToTestServer {
    fn dial(&self, _: &EgressTarget, _: DialScope, _: Duration) -> Result<TcpStream, DialFailure> {
        TcpStream::connect(self.0.local_addr().unwrap()).map_err(|_| DialFailure::Unreachable)
    }
}

/// Knows what the connectors reach, and nothing else.
struct Reached(Arc<EngineConnectors>);

impl KnownDestinations for Reached {
    fn knows(&self, asked: &EgressDestination) -> bool {
        self.0.reaches(|url| url.contains(asked.host()))
    }
}

/// A command reaches the service of a connector while somebody works in its project. What it still holds open to it
/// then ends with the folder the engine has left (scene `pooled`, net:AC-18).
#[test]
fn a_connection_to_the_service_of_a_project_ends_once_the_engine_has_left_that_project() {
    let folders = ["/work/a", "/work/b"];
    let [a, b] = folders.map(|folder| CanonicalDirectory::new(folder).unwrap());
    let engine =
        Engine::start(Said { runs: Some(Runs { folders: folders.to_vec(), ..Runs::default() }), ..Said::default() });
    let (clock, ids) = (ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1)), SequentialIdMint::default());
    let dialer = Arc::new(ToTestServer(TcpListener::bind("127.0.0.1:0").unwrap()));
    let desk = desk_with("left", &engine, |policy| {
        Some(EgressDesk::new(policy, Arc::new(clock), Arc::new(ids), dialer, [1; 16]))
    });
    let egress = desk.egress.clone().unwrap();
    egress.send_engines_to(Arc::new(Reached(Arc::clone(&desk.connectors))));
    let fence = ProxyFence { account_epoch: AccountEpoch::new(1), engine_generation: EngineGeneration::new(1) };
    let proxy = Arc::new(EgressProxyHost::new(Box::new(OsSecretSource), fence));
    let (port, lease) = (egress.listen(&proxy, fence).unwrap(), proxy.mint_engine_lease(fence).unwrap());
    let opens = |host: &str| {
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let bearer = lease.token.expose_secret();
        write!(client, "CONNECT {host}:443 HTTP/1.1\r\nHost: {host}\r\nProxy-Authorization: Bearer {bearer}\r\n\r\n")
            .unwrap();
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            client.read_exact(&mut byte).unwrap();
            answer.extend(byte);
        }
        assert!(answer.starts_with(b"HTTP/1.1 200"), "{host}");
        client
    };
    let is_open = |client: &mut TcpStream| match client.read(&mut [0; 8]) {
        Ok(count) => count > 0,
        Err(error) => error.kind() != std::io::ErrorKind::ConnectionReset,
    };

    let service = |project: &CanonicalDirectory, host: &str| ConnectorService {
        project: Some(project.clone()),
        url: format!("https://{host}/mcp"),
    };
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    launcher.serve(vec![service(&a, "a.example"), service(&b, "b.example")]);
    let (_, context) = launch_of(&desk);
    let used = process("local:1", "used", RuntimeScope::Global, Some("FAKE"));
    launcher.launch(&ConnectorLaunch { directory: Some(a.clone()), ..used.clone() }, &context).unwrap();
    launcher.opened(&[a, b], std::slice::from_ref(&used));
    let (mut in_a, mut in_b) = (opens("a.example"), opens("b.example"));

    engine.said.lock().unwrap().runs.as_mut().unwrap().folders.remove(0);
    launcher.follow(&[turn_of(&used, true)], std::slice::from_ref(&used));
    assert!(!is_open(&mut in_a), "nobody works there any more");
    in_b.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    assert!(is_open(&mut in_b), "there the engine still works");
}

/// The user has a service of their own under the name of a connector of a package, which leaves it alone.
#[test]
fn a_service_of_the_users_own_outlasts_a_package_that_has_a_connector_of_its_name() {
    let engine = Engine::start(Said::default());
    let desk = desk("own-service", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let (launch, context) = launch_of(&desk);
    launcher.launch(&launch, &context).err().unwrap();
    let work = CanonicalDirectory::new("/work").unwrap();
    // With a service to sign in with, and without.
    for local in [false, true] {
        let connected =
            Said { state: "connected", connects_to: "connected", local, signed_in: true, ..Said::default() };
        *engine.said.lock().unwrap() = connected;
        launcher.opened(std::slice::from_ref(&work), std::slice::from_ref(&launch));
        for is_on in [true, false] {
            assert_eq!(launcher.follow(&[turn_of(&launch, is_on)], &[]), []);
            assert_eq!(engine.done(), Vec::<String>::new(), "it is not the package's");
        }
        let said = engine.said.lock().unwrap();
        assert_eq!((said.state, said.signed_in), ("connected", true));
    }
}

/// The user has a connector of that name in the project: it is not what a test of the package is about, and a sign-in to
/// the service of the package neither goes to it nor takes its place.
#[test]
fn a_package_is_neither_tested_nor_signed_in_to_through_a_connector_of_the_users_own() {
    let site = CanonicalDirectory::new("/work/site").unwrap();
    let own = json!({ "type": "local", "command": ["my-notes"] });
    let runs = Runs {
        folders: vec!["/work/site"],
        held: BTreeMap::from([(("/work/site".into(), "notes".into()), (own.clone(), "connected"))]),
        ..Runs::default()
    };
    let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
    let desk = desk("own-of-that-name", &engine);
    let (launch, context) = launch_of(&desk);
    let launch = ConnectorLaunch { directory: Some(site.clone()), ..launch };
    let tested = EngineConnectorLauncher(Arc::clone(&desk.connectors)).launch(&launch, &context);
    let request = AuthorizationRequest { project: Some(site), ..request() };
    let fault = match authorize(&desk, &request) {
        Err(AuthorizationFailure::Failed(failure)) => Some(failure.fault),
        Ok(_) | Err(AuthorizationFailure::Cancelled | AuthorizationFailure::Gone) => None,
    };
    let said = engine.said.lock().unwrap();
    let stands = said.runs.as_ref().unwrap().config("/work/site", "notes").cloned();
    assert_eq!(
        (tested.err().map(|failure| failure.code.as_str().to_owned()), fault, stands),
        (Some(CONNECTOR_OUT_OF_REACH.to_owned()), Some(SignInFault::OutOfReach), Some(own))
    );
}

#[test]
fn a_folder_where_a_connector_cannot_be_ended_holds_up_no_other_and_is_asked_again() {
    let folders = ["/work/a", "/work/b"];
    let [a, b] = folders.map(|folder| CanonicalDirectory::new(folder).unwrap());
    let engine = Engine::start(Said {
        runs: Some(Runs { folders: folders.to_vec(), keeps: vec!["/work/a"], ..Runs::default() }),
        ..Said::default()
    });
    let desk = desk("refused-once", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let notes = process("local:1", "notes", RuntimeScope::Global, Some("FAKE-key"));
    let (_, context) = launch_of(&desk);
    launcher.launch(&ConnectorLaunch { directory: Some(a.clone()), ..notes.clone() }, &context).unwrap();
    launcher.opened(&[a, b], std::slice::from_ref(&notes));
    engine.done();

    let off = [turn_of(&notes, false)];
    assert_eq!(launcher.follow(&off, &[]), off, "it still runs in one of them");
    let ended = ["disconnect notes in /work/a", "disconnect notes in /work/b", "DELETE notes in /work/b"];
    assert_eq!(engine.done(), ended, "the first folder refuses, the second is done all the same");

    engine.said.lock().unwrap().runs.as_mut().unwrap().keeps.clear();
    assert_eq!(launcher.follow(&off, &[]), []);
    assert_eq!(engine.done(), ["disconnect notes in /work/a", "DELETE notes in /work/a"], "only what was left");
    assert!(engine.said.lock().unwrap().runs.as_ref().unwrap().held.is_empty());
}

/// An engine that starts with the packages installed holds the name of each of their connectors, switched
/// off, and waits to be told what it is.
#[test]
fn the_place_an_engine_holds_for_a_connector_of_a_package_is_taken_by_it() {
    let folders = ["/work/site", "/other"];
    let placeholder = || (json!({ "type": "remote", "url": NOWHERE, "disabled": true }), "disabled");
    let mut runs = Runs { folders: folders.to_vec(), ..Runs::default() };
    for (folder, name) in folders.iter().flat_map(|folder| [(folder, "notes"), (folder, "tracker")]) {
        runs.held.insert(((*folder).to_owned(), name.to_owned()), placeholder());
    }
    let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
    let desk = desk("placeholders", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let config = |folder: &str, name: &str| {
        let engine = engine.said.lock().unwrap();
        engine.runs.as_ref().unwrap().config(folder, name).cloned().unwrap_or_default()
    };
    let (remote, context) = launch_of(&desk);
    let tracker = process("local:3", "tracker", RuntimeScope::Global, Some("FAKE-tracker"));
    let [site, other] = folders.map(|folder| CanonicalDirectory::new(folder).unwrap());
    for launch in [&remote, &tracker] {
        let used = ConnectorLaunch { directory: Some(site.clone()), ..launch.clone() };
        launcher.launch(&used, &context).unwrap();
        assert!(engine.runs_one(launch.entry().unwrap().host_name.as_deref().unwrap()));
    }
    launcher.opened(&[other], &[remote, tracker]);
    for folder in folders {
        assert_eq!(config(folder, "notes")["url"], ADDRESS, "{folder}");
        assert_eq!(config(folder, "tracker")["command"], json!(["serve", folder]));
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
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.said.lock().unwrap().done.last().map(String::as_str) != Some(done) {
            assert!(Instant::now() < deadline, "{what}");
            thread::sleep(Duration::from_millis(5));
        }
    };
    until("it does not connect", CONNECT);
    assert!(registry.cancel_waiter(waiter));
    until("it goes on connecting", DISCONNECT);
}

/// A process of the engine's works inside the fence the engine was started with. One with a folder open that
/// the user took back starts none, whoever wants it: a package, a folder, or the user who tests it.
#[test]
fn a_connector_that_is_a_process_starts_in_the_engine_without_the_folder_that_was_taken_back() {
    let site = CanonicalDirectory::new("/work/site").unwrap();
    let runs = Runs { folders: vec!["/work/site"], ..Runs::default() };
    let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
    let desk = desk("taken-back", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let notes = process("local:1", "notes", RuntimeScope::Global, Some("FAKE-1"));
    let chat = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();
    desk.engine.folder_taken_back();

    let turned = [turn_of(&notes, true)];
    let on = std::slice::from_ref(&notes);
    assert_eq!((launcher.follow(&turned, on), engine.done()), (turned.to_vec(), Vec::new()), "it is told again");
    let left = launcher.opened(std::slice::from_ref(&site), on);
    assert_eq!((left, engine.done()), (Vec::from_iter(notes.turned_on()), Vec::new()));

    let used = ConnectorLaunch { directory: Some(site.clone()), ..notes.clone() };
    let (_, context) = launch_of(&desk);
    thread::scope(|scope| {
        engine.looks.store(0, Ordering::SeqCst);
        let test = scope.spawn(|| launcher.launch(&used, &context));
        // Asked for the second time it waits.
        while engine.looks.load(Ordering::SeqCst) < 2 && !test.is_finished() {
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(engine.done(), Vec::<String>::new(), "it writes where the chat still may");
        desk.engine.give_back(chat);
        test.join().unwrap().unwrap()
    });
    let started = ["PUT notes in /work/site", "connect notes in /work/site"].map(str::to_owned);
    assert_eq!((engine.done(), engine.starts.load(Ordering::SeqCst)), (started.to_vec(), 2));
}

/// A service elsewhere writes in no folder of this computer: nobody waits to use it.
#[test]
fn a_connector_that_is_a_service_is_tested_on_the_engine_that_works() {
    let engine = Engine::start(Said { state: "disabled", connects_to: "connected", ..Said::default() });
    let desk = desk("taken-back-service", &engine);
    let _chat = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();
    desk.engine.folder_taken_back();
    let (launch, context) = launch_of(&desk);
    EngineConnectorLauncher(Arc::clone(&desk.connectors)).launch(&launch, &context).unwrap();
    assert!(engine.runs_one("notes") && engine.starts.load(Ordering::SeqCst) == 1);
}

/// What runs in its fence ends with it, and nobody has to send something first.
#[test]
fn an_engine_that_nothing_needs_ends_as_a_folder_is_taken_back() {
    let engine = Engine::start(Said { state: "connected", ..Said::default() });
    let desk = desk("taken-back-idle", &engine);
    let runs = || desk.engine.is_running(EnginePurpose::Interactive);
    let chat = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();
    desk.engine.folder_taken_back();
    assert!(runs(), "a chat goes on with what it began with");
    desk.engine.give_back(chat);
    desk.engine.folder_taken_back();
    assert!(!runs(), "it still has the folder open");
}

/// I-46 / AC-14 / AC-19: a local connector whose follow-up lookup after PUT was lost is already registered;
/// the next round looks first and neither PUTs nor starts it a second time.
#[test]
fn a_local_connector_whose_lookup_after_put_was_lost_is_not_registered_or_started_again() {
    let site = CanonicalDirectory::new("/work/site").unwrap();
    let runs = Runs { folders: vec!["/work/site"], drop_get_after_put: true, ..Runs::default() };
    let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
    let desk = desk("lost-get-after-put", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let notes = process("local:1", "notes", RuntimeScope::Global, Some("FAKE-1"));
    let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();

    let turn = turn_of(&notes, true);
    let left = launcher.follow(std::slice::from_ref(&turn), std::slice::from_ref(&notes));
    assert_eq!(left, vec![turn.clone()], "follow-up lookup was lost so it is checked once more");
    assert_eq!(engine.done(), ["PUT notes in /work/site"]);

    // Now the engine answers GET /api/mcp with `notes` connected: look first, settle without a second PUT.
    let left = launcher.follow(&left, std::slice::from_ref(&notes));
    assert_eq!(left, [], "confirmed running by lookup");
    assert_eq!(engine.done(), Vec::<String>::new(), "registered once, never PUT or started a second time");
    assert_eq!(listed(&launcher, std::slice::from_ref(&notes)), Some(vec![Works::Yes]));
    // Preparing the folder before a prompt does not PUT it again either.
    launcher.prepare(&site, std::slice::from_ref(&notes));
    assert_eq!(engine.done(), Vec::<String>::new());
}

/// I-46 / AC-14 / AC-19: a local connector whose PUT answer itself was lost looks first on the next turn;
/// if the engine lists it running it confirms without a second PUT (and can still turn it off later), and if
/// the engine does not confirm it, it stops as unclear without blindly sending a second PUT.
#[test]
fn a_local_connector_whose_put_answer_was_lost_looks_first_and_never_registers_twice() {
    let site = CanonicalDirectory::new("/work/site").unwrap();
    let notes = process("local:1", "notes", RuntimeScope::Global, Some("FAKE-1"));
    let turn = turn_of(&notes, true);

    // Case 1: PUT took effect on the engine, but the HTTP answer was lost.
    {
        let runs = Runs { folders: vec!["/work/site"], drop_put_answer: Some(true), ..Runs::default() };
        let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
        let desk = desk("lost-put-applied", &engine);
        let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
        let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();

        let left = launcher.follow(std::slice::from_ref(&turn), std::slice::from_ref(&notes));
        assert_eq!(left, vec![turn.clone()]);
        assert_eq!(engine.done(), ["PUT notes in /work/site"]);

        // Next turn looks first: sees `notes` connected, confirms it without a second PUT.
        let left = launcher.follow(&left, std::slice::from_ref(&notes));
        assert_eq!(left, []);
        assert_eq!(engine.done(), Vec::<String>::new(), "never PUT a second time");
        assert_eq!(listed(&launcher, std::slice::from_ref(&notes)), Some(vec![Works::Yes]));

        // Because the domain retained ownership of the unconfirmed registration, turning it off still ends it.
        let off = turn_of(&notes, false);
        assert_eq!(launcher.follow(&[off], &[]), []);
        assert_eq!(engine.done(), ["disconnect notes in /work/site", "DELETE notes in /work/site"]);
    }

    // Case 2: PUT answer was lost and the engine does not list it yet (effect unclear -> no automatic second PUT).
    {
        let runs = Runs { folders: vec!["/work/site"], drop_put_answer: Some(false), ..Runs::default() };
        let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
        let desk = desk("lost-put-unclear", &engine);
        let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
        let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();

        let left = launcher.follow(std::slice::from_ref(&turn), std::slice::from_ref(&notes));
        assert_eq!(left, vec![turn.clone()]);
        assert_eq!(engine.done(), ["PUT notes in /work/site"]);

        // Look first finds nothing: effect of the lost PUT stays unclear -> stops retrying, never PUTs twice.
        let left = launcher.follow(&left, std::slice::from_ref(&notes));
        assert_eq!(left, [], "stays unclear without automatic second PUT");
        assert_eq!(engine.done(), Vec::<String>::new(), "zero automatic second PUT when effect is unknown");
        assert_eq!(listed(&launcher, std::slice::from_ref(&notes)), Some(vec![Works::Unseen]));
        // Preparing a folder before a prompt does not blindly re-PUT an unclear registration either.
        launcher.prepare(&site, std::slice::from_ref(&notes));
        assert_eq!(engine.done(), Vec::<String>::new());
    }
}

/// Review #1 (I-46 / AC-14): when a live connector (`FAKE-1`) has its key replaced (`FAKE-2`), the old live
/// listing never confirms the new registration; the old one is taken off first, looked up as gone, then
/// registered once so the old key is never left running and the page never says ready while unclear.
#[test]
fn a_changed_local_key_whose_put_answer_is_lost_never_confirms_the_old_key_as_ready() {
    let site = CanonicalDirectory::new("/work/site").unwrap();
    let notes_1 = process("local:1", "notes", RuntimeScope::Global, Some("FAKE-1"));
    let notes_2 = process("local:1", "notes", RuntimeScope::Global, Some("FAKE-2"));
    let turn_1 = turn_of(&notes_1, true);
    let turn_2 = turn_of(&notes_2, true);
    let key_in = |engine: &Arc<Engine>, expected: &str| {
        engine
            .said
            .lock()
            .unwrap()
            .runs
            .as_ref()
            .unwrap()
            .config("/work/site", "notes")
            .is_some_and(|cfg| cfg.pointer("/environment/KEY").and_then(Value::as_str) == Some(expected))
    };

    // Sub-case A: FAKE-1 runs, FAKE-2 is saved, PUT is lost BEFORE it arrived.
    {
        let runs = Runs { folders: vec!["/work/site"], ..Runs::default() };
        let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
        let desk = desk("key-replace-lost-before", &engine);
        let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
        let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();

        assert_eq!(launcher.follow(std::slice::from_ref(&turn_1), std::slice::from_ref(&notes_1)), []);
        assert_eq!(listed(&launcher, std::slice::from_ref(&notes_1)), Some(vec![Works::Yes]));
        assert!(key_in(&engine, "FAKE-1"));
        engine.done();

        // Replace with FAKE-2; next PUT drops before reaching the engine.
        engine.said.lock().unwrap().runs.as_mut().unwrap().drop_put_answer = Some(false);
        let left = launcher.follow(std::slice::from_ref(&turn_2), std::slice::from_ref(&notes_2));
        assert_eq!(left, vec![turn_2.clone()]);
        assert_eq!(
            engine.done(),
            ["disconnect notes in /work/site", "DELETE notes in /work/site", "PUT notes in /work/site"],
            "old FAKE-1 must be taken off before PUTting FAKE-2"
        );
        assert!(!key_in(&engine, "FAKE-1"), "old key must no longer be running after user replaced it");
        assert_eq!(
            listed(&launcher, std::slice::from_ref(&notes_2)),
            Some(vec![Works::Unseen]),
            "page must not say ready while new key is unconfirmed"
        );

        // Next look sees nothing -> settles as unclear with zero automatic second PUT and zero old key.
        let left = launcher.follow(&left, std::slice::from_ref(&notes_2));
        assert_eq!(left, []);
        assert_eq!(engine.done(), Vec::<String>::new(), "no automatic second PUT");
        assert_eq!(listed(&launcher, std::slice::from_ref(&notes_2)), Some(vec![Works::Unseen]));
        assert!(!key_in(&engine, "FAKE-1"));
        launcher.prepare(&site, std::slice::from_ref(&notes_2));
        assert_eq!(engine.done(), Vec::<String>::new());
    }

    // Sub-case B: FAKE-1 runs, FAKE-2 is saved, PUT is lost AFTER it arrived.
    {
        let runs = Runs { folders: vec!["/work/site"], ..Runs::default() };
        let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
        let desk = desk("key-replace-lost-after", &engine);
        let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
        let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();

        assert_eq!(launcher.follow(std::slice::from_ref(&turn_1), std::slice::from_ref(&notes_1)), []);
        assert!(key_in(&engine, "FAKE-1"));
        engine.done();

        // Replace with FAKE-2; next PUT is applied by engine and then its HTTP answer drops.
        engine.said.lock().unwrap().runs.as_mut().unwrap().drop_put_answer = Some(true);
        let left = launcher.follow(std::slice::from_ref(&turn_2), std::slice::from_ref(&notes_2));
        assert_eq!(left, vec![turn_2.clone()]);
        assert_eq!(
            engine.done(),
            ["disconnect notes in /work/site", "DELETE notes in /work/site", "PUT notes in /work/site"],
            "old FAKE-1 taken off first so live listing after PUT proves FAKE-2"
        );
        assert!(key_in(&engine, "FAKE-2") && !key_in(&engine, "FAKE-1"));

        // Next look sees FAKE-2 live: confirms without a second PUT.
        let left = launcher.follow(&left, std::slice::from_ref(&notes_2));
        assert_eq!(left, []);
        assert_eq!(engine.done(), Vec::<String>::new(), "never PUT FAKE-2 a second time");
        assert_eq!(listed(&launcher, std::slice::from_ref(&notes_2)), Some(vec![Works::Yes]));
    }
}

/// Review #2 (AC-18): after an automatic turn ended as unclear, the user's explicit press on the connection
/// test is a new request: it looks first, sees the slot is free, and registers once for that press.
#[test]
fn after_an_unclear_registration_a_user_connection_test_registers_once_and_connects() {
    let site = CanonicalDirectory::new("/work/site").unwrap();
    let runs = Runs { folders: vec!["/work/site"], drop_put_answer: Some(false), ..Runs::default() };
    let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
    let desk = desk("unclear-then-user-test", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let notes = process("local:1", "notes", RuntimeScope::Global, Some("FAKE-1"));
    let turn = turn_of(&notes, true);
    let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();

    // Automatic turn loses PUT before arriving, then looks and settles as Unclear.
    let left = launcher.follow(std::slice::from_ref(&turn), std::slice::from_ref(&notes));
    assert_eq!(launcher.follow(&left, std::slice::from_ref(&notes)), []);
    assert_eq!(engine.done(), ["PUT notes in /work/site"]);
    assert_eq!(listed(&launcher, std::slice::from_ref(&notes)), Some(vec![Works::Unseen]));

    // Explicit user press on the connection test looks first, sees nothing, registers once and connects.
    let used = ConnectorLaunch { directory: Some(site), ..notes.clone() };
    let (_, context) = launch_of(&desk);
    let instance = launcher.launch(&used, &context).expect("explicit user test must register once when absent");
    assert_eq!(instance.stop(STOP_WITHIN_MS), StopReport::Released);
    assert_eq!(
        engine.done(),
        ["PUT notes in /work/site", "connect notes in /work/site"],
        "registered once and connected for the user's press"
    );
    assert_eq!(listed(&launcher, std::slice::from_ref(&notes)), Some(vec![Works::Yes]));
}

/// Review #6: a failure the engine itself lists is shown as that failure even while the registration is
/// unconfirmed/unclear, and triggers no automatic retry.
#[test]
fn an_engine_failure_listed_while_registration_is_unclear_is_shown_without_retrying() {
    let site = CanonicalDirectory::new("/work/site").unwrap();
    let runs = Runs {
        folders: vec!["/work/site"],
        put_starts_as: Some("disabled"),
        drop_connect_answer_as: Some(("failed", "missing runtime binary")),
        ..Runs::default()
    };
    let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
    let desk = desk("unclear-listed-failed", &engine);
    let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
    let notes = process("local:1", "notes", RuntimeScope::Global, Some("FAKE-1"));
    let turn = turn_of(&notes, true);
    let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();

    // PUT succeeds (disabled), then connect's HTTP answer is lost while the engine records a failure.
    let left = launcher.follow(std::slice::from_ref(&turn), std::slice::from_ref(&notes));
    assert_eq!(left, vec![turn.clone()]);
    assert_eq!(engine.done(), ["PUT notes in /work/site", "connect notes in /work/site"]);

    // Page listing shows the engine's reported failure (not Unseen) even before/after follow settles unclear.
    assert!(
        matches!(listed(&launcher, std::slice::from_ref(&notes)).as_deref(), Some([Works::Failed(_)])),
        "listed failure must be shown while unconfirmed"
    );
    assert_eq!(launcher.follow(&left, std::slice::from_ref(&notes)), []);
    assert_eq!(engine.done(), Vec::<String>::new(), "no automatic retry on listed failure");
    assert!(
        matches!(listed(&launcher, std::slice::from_ref(&notes)).as_deref(), Some([Works::Failed(_)])),
        "listed failure must still be shown while unclear"
    );
    launcher.prepare(&site, std::slice::from_ref(&notes));
    assert_eq!(engine.done(), Vec::<String>::new(), "prepare does not retry unclear failure");
}

/// Review #1a (I-46 / AC-14): when the old local connector stays listed after the first DELETE, it becomes
/// unclear without PUTting beside it and without looping; on the next turn that needs it AND on an explicit
/// user press it takes off again, verifies absent, and registers once — never two local processes at once.
#[test]
fn a_local_connector_that_stayed_after_first_delete_recovers_on_next_turn_and_user_press_with_one_process() {
    let site = CanonicalDirectory::new("/work/site").unwrap();
    let notes_1 = process("local:1", "notes", RuntimeScope::Global, Some("FAKE-1"));
    let notes_2 = process("local:1", "notes", RuntimeScope::Global, Some("FAKE-2"));
    let turn_1 = turn_of(&notes_1, true);
    let turn_2 = turn_of(&notes_2, true);
    let key_in = |engine: &Arc<Engine>, expected: &str| {
        engine
            .said
            .lock()
            .unwrap()
            .runs
            .as_ref()
            .unwrap()
            .config("/work/site", "notes")
            .is_some_and(|cfg| cfg.pointer("/environment/KEY").and_then(Value::as_str) == Some(expected))
    };
    let max_procs = |engine: &Arc<Engine>| engine.said.lock().unwrap().runs.as_ref().unwrap().max_concurrent_local;

    // Sub-case A: automatic turn (prepare before next prompt) recovers when 2nd DELETE clears the old one.
    {
        let runs = Runs { folders: vec!["/work/site"], ..Runs::default() };
        let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
        let desk = desk("sticky-delete-auto", &engine);
        let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
        let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();

        assert_eq!(launcher.follow(std::slice::from_ref(&turn_1), std::slice::from_ref(&notes_1)), []);
        assert!(key_in(&engine, "FAKE-1") && max_procs(&engine) == 1);
        engine.done();

        // First DELETE leaves old FAKE-1 still listed -> unclear, no PUT, no loop, never ready.
        engine.said.lock().unwrap().runs.as_mut().unwrap().keep_on_delete = 1;
        let left = launcher.follow(std::slice::from_ref(&turn_2), std::slice::from_ref(&notes_2));
        assert_eq!(left, [], "stops as unclear without looping by itself");
        assert_eq!(engine.done(), ["disconnect notes in /work/site", "DELETE notes in /work/site"]);
        assert_eq!(listed(&launcher, std::slice::from_ref(&notes_2)), Some(vec![Works::Unseen]));
        assert_eq!(max_procs(&engine), 1, "never two processes of one name beside each other");

        // Next turn that needs it (prepare) takes off again (now cleared), looks absent, registers FAKE-2 once.
        launcher.prepare(&site, std::slice::from_ref(&notes_2));
        assert_eq!(engine.done(), ["DELETE notes in /work/site", "PUT notes in /work/site"]);
        assert!(key_in(&engine, "FAKE-2") && !key_in(&engine, "FAKE-1"));
        assert_eq!(listed(&launcher, std::slice::from_ref(&notes_2)), Some(vec![Works::Yes]));
        assert_eq!(max_procs(&engine), 1, "never two processes of one name beside each other");
    }

    // Sub-case B: explicit user press recovers when 2nd DELETE clears old one; stays out-of-reach if still stuck.
    {
        let runs = Runs { folders: vec!["/work/site"], ..Runs::default() };
        let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
        let desk = desk("sticky-delete-press", &engine);
        let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
        let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();

        assert_eq!(launcher.follow(std::slice::from_ref(&turn_1), std::slice::from_ref(&notes_1)), []);
        engine.done();

        // First DELETE and second DELETE both leave it listed; third DELETE finally removes it.
        engine.said.lock().unwrap().runs.as_mut().unwrap().keep_on_delete = 2;
        assert_eq!(launcher.follow(std::slice::from_ref(&turn_2), std::slice::from_ref(&notes_2)), []);
        engine.done();

        // First user press: tries DELETE #2, old one is STILL listed -> reports out-of-reach (never connects old!).
        let used_2 = ConnectorLaunch { directory: Some(site.clone()), ..notes_2.clone() };
        let (_, context) = launch_of(&desk);
        let err = launcher.launch(&used_2, &context).err().expect("still-present old connector must stay unclear");
        assert_eq!(err.code.as_str(), "connector-out-of-reach");
        assert_eq!(engine.done(), ["DELETE notes in /work/site"]);
        assert_eq!(listed(&launcher, std::slice::from_ref(&notes_2)), Some(vec![Works::Unseen]));

        // Second user press: tries DELETE #3, old one is now gone -> PUTs FAKE-2 once and connects cleanly.
        let instance = launcher.launch(&used_2, &context).expect("recovers once old connector is gone");
        assert_eq!(instance.stop(STOP_WITHIN_MS), StopReport::Released);
        assert_eq!(
            engine.done(),
            ["DELETE notes in /work/site", "PUT notes in /work/site", "connect notes in /work/site"]
        );
        assert!(key_in(&engine, "FAKE-2"));
        assert_eq!(listed(&launcher, std::slice::from_ref(&notes_2)), Some(vec![Works::Yes]));
        assert_eq!(max_procs(&engine), 1, "never two processes of one name beside each other");
    }
}

/// Review #1b (I-46 / AC-14): a remote connector whose changed address PUT lost its answer (before or after
/// arriving) stops without looping, never says ready while unclear, and is made clear by one replacement PUT
/// on the next turn that needs it or on a user press, starting zero local processes.
#[test]
fn a_remote_connector_whose_changed_address_put_was_lost_recovers_once_per_turn_or_press_without_looping() {
    let site = CanonicalDirectory::new("/work/site").unwrap();
    let remote = |desk: &Desk, url: &str| {
        let (mut launch, ctx) = launch_of(desk);
        launch.connector.endpoint = codepuppy_extensions::definition::ConnectorEndpoint::Http {
            url: Some(url.to_owned()),
            event_stream: false,
        };
        launch.package.entries[0].entry["url"] = json!([url]);
        launch.package.manifest_digest = Sha256Digest::hash_bytes(url.as_bytes());
        (launch, ctx)
    };
    let url_in = |engine: &Arc<Engine>, expected: &str| {
        engine
            .said
            .lock()
            .unwrap()
            .runs
            .as_ref()
            .unwrap()
            .config("/work/site", "notes")
            .is_some_and(|cfg| cfg.get("url").and_then(Value::as_str) == Some(expected))
    };

    // Sub-case A: remote PUT lost BEFORE arriving -> stops without looping, next turn (prepare) makes it clear once.
    {
        let runs = Runs { folders: vec!["/work/site"], ..Runs::default() };
        let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
        let desk = desk("remote-change-lost-before", &engine);
        let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
        let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();

        let (r1, _) = remote(&desk, "https://notes-v1.example/mcp");
        let (r2, _) = remote(&desk, "https://notes-v2.example/mcp");
        assert_eq!(launcher.follow(&[turn_of(&r1, true)], std::slice::from_ref(&r1)), []);
        assert!(url_in(&engine, "https://notes-v1.example/mcp"));
        engine.done();

        engine.said.lock().unwrap().runs.as_mut().unwrap().drop_put_answer = Some(false);
        let left = launcher.follow(&[turn_of(&r2, true)], std::slice::from_ref(&r2));
        assert_eq!(left, [], "unclear remote replacement must not loop automatically");
        assert_eq!(engine.done(), ["PUT notes in /work/site"]);
        assert_eq!(listed(&launcher, std::slice::from_ref(&r2)), Some(vec![Works::Unseen]));

        // Next turn that needs it sends replacement PUT once -> confirmed with v2, 0 local processes.
        launcher.prepare(&site, std::slice::from_ref(&r2));
        assert_eq!(engine.done(), ["PUT notes in /work/site"]);
        assert!(url_in(&engine, "https://notes-v2.example/mcp"));
        assert_eq!(listed(&launcher, std::slice::from_ref(&r2)), Some(vec![Works::Yes]));
        assert_eq!(engine.said.lock().unwrap().runs.as_ref().unwrap().max_concurrent_local, 0);
    }

    // Sub-case B: remote PUT lost AFTER arriving -> stops without looping, user press confirms with one PUT.
    {
        let runs = Runs { folders: vec!["/work/site"], ..Runs::default() };
        let engine = Engine::start(Said { runs: Some(runs), ..Said::default() });
        let desk = desk("remote-change-lost-after", &engine);
        let launcher = EngineConnectorLauncher(Arc::clone(&desk.connectors));
        let _running = desk.engine.request_blocking(LeaseOwner::Application, EngineDemand::user("chat")).unwrap();

        let (r1, _) = remote(&desk, "https://notes-v1.example/mcp");
        let (r2, ctx) = remote(&desk, "https://notes-v2.example/mcp");
        assert_eq!(launcher.follow(&[turn_of(&r1, true)], std::slice::from_ref(&r1)), []);
        engine.done();

        engine.said.lock().unwrap().runs.as_mut().unwrap().drop_put_answer = Some(true);
        let left = launcher.follow(&[turn_of(&r2, true)], std::slice::from_ref(&r2));
        assert_eq!(left, [], "unclear remote replacement must not loop automatically");
        assert_eq!(engine.done(), ["PUT notes in /work/site"]);
        assert_eq!(listed(&launcher, std::slice::from_ref(&r2)), Some(vec![Works::Unseen]));

        // User press sends the same replacement PUT once (idempotent on engine) and tests the connection.
        let used_2 = ConnectorLaunch { directory: Some(site), ..r2.clone() };
        let instance = launcher.launch(&used_2, &ctx).expect("user press must clear and test remote connector");
        assert_eq!(instance.stop(STOP_WITHIN_MS), StopReport::Released);
        assert_eq!(engine.done(), ["PUT notes in /work/site", "connect notes in /work/site"]);
        assert!(url_in(&engine, "https://notes-v2.example/mcp"));
        assert_eq!(listed(&launcher, std::slice::from_ref(&r2)), Some(vec![Works::Yes]));
        assert_eq!(engine.said.lock().unwrap().runs.as_ref().unwrap().max_concurrent_local, 0);
    }
}
