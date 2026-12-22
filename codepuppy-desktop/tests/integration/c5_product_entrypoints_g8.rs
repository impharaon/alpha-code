//! G8 (C5, ADR-063#entry, ADR-059#runtime, ADR-060#boundaries, AC-01, AC-03..AC-15, HC-05): the seven
//! product entries of the desktop, walked the way a user walks them. Every journey runs the
//! Production composition behind real headless Rune windows: presses, typed text, the keyboard and an
//! input method go in, and what counts is what the window draws, what the data root holds and what
//! reached the other side.
//!
//! The other side is on this computer. [`Platform`] answers for the website, the cloud and the
//! published catalog, [`Engine`] speaks the engine's own HTTP protocol and event stream, and
//! [`ToUpstream`] is where every egress tunnel ends. The adapters between them and the host are
//! Production's own, and a request to anywhere else is refused and fails its journey
//! ([`World::nothing_left_this_computer`]).
//!
//! `scripts/native-architecture/g8.ts` reads this file for its proofs.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_account::{PlatformPurposeScope, ProcessEndpointOverrides, base64url};
use codepuppy_automation::{AutomationTask, CatchUpPolicy, OverlapPolicy, RunPhase, RunRecord, ScheduleSpec};
use codepuppy_cloud::{CloudToolCall, DispatchOutcome, FirstPartyCloudTool};
use codepuppy_contracts::entities::{
    AccountEpoch, AutomationId, CanonicalDirectory, EngineGeneration, EnginePurpose, InstallScope, PackageId,
    PreviewResourceRef, ServerConnectionKey, ServerEndpoint, ServerOwner, SessionId, WindowId,
};
use codepuppy_contracts::layout::{BuildChannel, EngineStorageRoots, LayoutKey};
use codepuppy_contracts::models::{ModelSource, SelectedInvalidReason, SendBlockReason};
use codepuppy_contracts::ports::{ClockPort, ManualClock, SequentialIdMint};
use codepuppy_contracts::primitives::{EpochFence, ResourceLease, Sha256Digest, UtcTimestamp};
use codepuppy_contracts::session::PromptDelivery;
use codepuppy_desktop::application::approval_desk::{EgressDesk, EngineControl};
use codepuppy_desktop::application::extensions_host::{
    ConnectorInstance, ConnectorLaunch, ConnectorLauncher, CustomizationServices,
};
use codepuppy_desktop::application::{AskingEngine, BackgroundPlan, BackgroundResume, SidecarAnswers};
use codepuppy_desktop::bindings::status::WINDOW_ERROR_KEY;
use codepuppy_desktop::composition::egress::{EngineEgress, WayOut};
use codepuppy_desktop::composition::engine::{
    EngineActivatorPort, EngineInstanceId, EngineLivePort, EngineLossWatcher, EngineRuntimePorts, EngineStart,
};
use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
use codepuppy_desktop::runtime::resource_registry::CancelFlag;
use codepuppy_desktop::runtime::{StartContext, StartFailure, StopReport};
use codepuppy_desktop::{
    AccountEpochSink, ComposedHost, CompositionProfile, DesktopHost, HostConfig, HostSeams, LinkOutcome,
    PlatformWriteHardening, Surface, WindowShell, compose_for_profile,
};
use codepuppy_engine::sidecar_wire::{
    CloudCallContext, CloudCallReply, CloudCallRequest, CloudCallTool, HostCodeBeginReply, HostCodeBeginRequest,
    HostCodeDigest, HostCodeError, HostCodeRequestId, JsonDocument,
};
use codepuppy_engine::{
    ConnectionIdentity, ConnectionSpec, EngineApproval, EngineConnectionHandle, EngineConnections, EngineEventStream,
    EngineLiveNotification, EngineReadError, HostReply, LiveEngineRegistrationSource, ManagedLimits,
    ManagedNodeRuntime, ProjectionOutcome, SidecarInbound,
};
use codepuppy_extensions::governance::PackageRuntimeState;
use codepuppy_extensions::supervisor::TripReason;
use codepuppy_models::{AccountFacts, CatalogFacts};
use codepuppy_platform::proxy::{DialFailure, DialScope, EgressDialer};
use codepuppy_platform::{
    EgressTarget, HttpExchangePort, HttpRequest, HttpResponse, HttpUrl, ManagedWebSurfaceCarrier, PtyError,
    PtyOutputChunk, PtySessionHandle, PtySessionSpec, PtySize, PtySupervisor, SurfaceSpec, SystemHttpClient,
    TransportFailure, WebOrigin,
};
use codepuppy_session::HistorySnapshot;
use codepuppy_storage::packages_db::{ComponentRecord, LedgerComponentKind, PackageInstall};
use codepuppy_storage::{PackagesDb, RuntimeSnapshotInputs};
use codepuppy_ui::host::{A11yRole, Env, Ime, Key, Mods, Runtime};
use codepuppy_ui::{ChoiceLabel, Locale, Message, Node, ThemeChoice, action_list_key, approval_part_key};
use codepuppy_workspace::ClearPhase;
use feature_conversation::COMPOSER;
use fixtures::{CountingSecrets, NullWebViews};
use packages::{PLUGIN_ENTRY, host_code, install, pid};
use production::{CountingKeys, RecordingBrowser, account_of, poll_until};
use serde_json::{Map, Value, json};
use support::*;

/// 2026-12-22T04:00:00Z: inside the validity of the shipped signed catalog.
const NOW: i64 = 1_797_912_000_000;
const PATIENCE: Duration = Duration::from_secs(10);

const ACCOUNT_STATUS: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/account-status.json"
);
const JOB_STATUS: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/cloud-job-status.json"
);
const KEYWORDS: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-web/contracts/web-chat-archive/fixtures/consumers/alpha-code/keywords-response.json"
);
const MODEL_CATALOG: &str = include_str!(
    "../../../packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
);

/// The value of a recorded contract sample.
fn sample(fixture: &str) -> Value {
    serde_json::from_str::<Value>(fixture).unwrap()["value"].take()
}

// ── servers on this computer ────────────────────────────────────────────────────────────────

/// One request a server of the test received.
struct Asked {
    /// `POST /v1/cloud/jobs`, without the query.
    line: String,
    bearer: Option<String>,
    body: Value,
}

enum Reply {
    Json(u16, Value),
    Raw(u16, Vec<(&'static str, String)>, Vec<u8>),
    /// The connection ends without an answer.
    Lost,
    /// Server-sent events until the sender is gone.
    Events(Receiver<String>),
}

/// Serves `answer` on a loopback port, each connection on a thread of its own. Returns its address.
fn serve(answer: impl Fn(&Asked) -> Reply + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let answer = Arc::new(answer);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let answer = Arc::clone(&answer);
            // A client that is gone ends its own connection only.
            thread::spawn(move || exchange(&stream, answer.as_ref()).ok());
        }
    });
    url
}

fn exchange(stream: &TcpStream, answer: &dyn Fn(&Asked) -> Reply) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let (mut length, mut bearer) = (0, None);
    loop {
        let mut header = String::new();
        reader.read_line(&mut header)?;
        let Some((name, value)) = header.trim_end().split_once(':') else { break };
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().unwrap_or(0),
            "authorization" => bearer = value.trim().strip_prefix("Bearer ").map(str::to_owned),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let line = line.trim_end().trim_end_matches(" HTTP/1.1");
    let line = line.split('?').next().unwrap();
    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let asked = Asked { line: line.to_owned(), bearer, body };
    let mut stream = stream;
    let (status, headers, body) = match answer(&asked) {
        Reply::Json(status, Value::Null) => (status, Vec::new(), Vec::new()),
        Reply::Json(status, body) => (status, Vec::new(), body.to_string().into_bytes()),
        Reply::Raw(status, headers, body) => (status, headers, body),
        Reply::Lost => return Ok(()),
        Reply::Events(events) => {
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")?;
            for event in events {
                write!(stream, "data: {event}\n\n")?;
            }
            return Ok(());
        }
    };
    write!(stream, "HTTP/1.1 {status} Said\r\nContent-Length: {}\r\n", body.len())?;
    for (name, value) in headers {
        write!(stream, "{name}: {value}\r\n")?;
    }
    stream.write_all(b"\r\n")?;
    stream.write_all(&body)
}

// ── the platform ────────────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct PlatformState {
    /// Every request in order: its line, and whose credential it carried.
    asked: Vec<(String, Option<String>)>,
    /// The bodies of the billable dispatches, in order.
    dispatched: Vec<Value>,
    /// Who the browser signs in next.
    signing_in: String,
    /// Tokens issued so far; the last token of a subject is the one in force.
    issued: usize,
    /// Tokens the platform does not take any more, although they have not expired.
    expired: BTreeSet<String>,
    /// How many refused requests have to be in flight before the first one is told.
    refuse_together: Option<Arc<StepGate>>,
    /// While set, a dispatch waits here before it is answered.
    dispatches: Option<Arc<StepGate>>,
    wallets: BTreeMap<String, i64>,
    /// Who has neither a plan nor credit.
    without_credit: BTreeSet<String>,
    /// The models the platform offers now, by their ids in the recorded catalog.
    models: Vec<String>,
    jobs: BTreeMap<String, Value>,
    /// Files of the published catalog by their path below `/catalog/`.
    catalog: BTreeMap<String, Vec<u8>>,
    /// Every connection ends without an answer.
    offline: bool,
}

/// The website, the model gateway, the cloud and the published catalog.
struct Platform {
    url: String,
    state: Arc<Mutex<PlatformState>>,
}

/// Whose token `token` is: the test's own names travel in the unsigned claims.
fn subject_of(token: &str) -> String {
    token.rsplit_once("sig:").map(|(_, named)| named.split(':').next().unwrap().to_owned()).unwrap_or_default()
}

/// An access token as the platform issues it, unsigned: its claims are what the client decodes.
fn access_token(subject: &str, purpose: &str, serial: usize) -> String {
    let payload = json!({
        "schema_version": 1, "sub": subject, "scope": [purpose], "iat": NOW / 1000, "exp": NOW / 1000 + 86_400,
        "iss": "codepuppy-web", "aud": "codepuppy-platform-api", "token_use": "platform_access",
        "purpose": purpose, "edition": "intl",
    });
    let head = base64url(b"{\"alg\":\"EdDSA\"}");
    format!("{head}.{}.sig:{subject}:{serial}", base64url(payload.to_string().as_bytes()))
}

impl PlatformState {
    fn grant(&mut self, subject: &str) -> Value {
        self.issued += 1;
        let serial = self.issued;
        let token = |scope: &PlatformPurposeScope| {
            (scope.wire().to_owned(), Value::String(access_token(subject, scope.wire(), serial)))
        };
        let tokens: Map<String, Value> = PlatformPurposeScope::ROUTE_BUNDLE.iter().map(token).collect();
        json!({
            "platform_access_tokens": tokens,
            "archive_access_token": format!("archive.sig:{subject}:{serial}"),
            "refresh_token": format!("refresh.sig:{subject}:{serial}"),
            "email": format!("{subject}@example.test"),
        })
    }

    fn models(&self) -> Value {
        let mut catalog = sample(MODEL_CATALOG);
        let offered = |model: &Value| self.models.iter().any(|id| model["id"] == json!(id));
        catalog["data"].as_array_mut().unwrap().retain(offered);
        catalog
    }
}

impl Platform {
    fn start() -> Platform {
        let state = PlatformState {
            models: vec!["deepseek-v4-flash".into(), "deepseek-v4-pro".into()],
            ..PlatformState::default()
        };
        let state = Arc::new(Mutex::new(state));
        let held = Arc::clone(&state);
        Platform { url: serve(move |asked| Self::answer(&held, asked)), state }
    }

    fn answer(state: &Mutex<PlatformState>, asked: &Asked) -> Reply {
        let subject = asked.bearer.as_deref().map(subject_of);
        let (refused, dispatches) = {
            let mut state = state.lock().unwrap();
            state.asked.push((asked.line.clone(), subject.clone()));
            if state.offline {
                return Reply::Lost;
            }
            let refused = asked.bearer.as_ref().is_some_and(|token| state.expired.contains(token));
            (refused.then(|| state.refuse_together.clone()), state.dispatches.clone())
        };
        if let Some(together) = refused {
            if let Some(gate) = together {
                gate.pass();
            }
            return Reply::Json(401, json!({ "error": "expired" }));
        }
        let subject = subject.unwrap_or_default();
        let path = asked.line.split_once(' ').unwrap().1;
        if let Some(file) = path.strip_prefix("/catalog/") {
            let file = state.lock().unwrap().catalog.get(file).cloned();
            return file.map_or(Reply::Json(404, Value::Null), |bytes| Reply::Raw(200, Vec::new(), bytes));
        }
        if path.starts_with("/connector/") {
            // It serves who signed in, and only the engine holds that credential.
            return Reply::Json(401, Value::Null);
        }
        if asked.line == "POST /v1/cloud/jobs" {
            // Decided before the wait: it is the account that asked, whoever is signed in by then.
            let job = {
                let mut state = state.lock().unwrap();
                state.dispatched.push(asked.body.clone());
                let job = format!("job_{}_{}", subject, state.dispatched.len());
                state.jobs.insert(job.clone(), json!("queued"));
                job
            };
            if let Some(gate) = dispatches {
                gate.pass();
            }
            return Reply::Json(202, json!({ "schema_version": 1, "job_id": job, "status": "queued" }));
        }
        let mut state = state.lock().unwrap();
        match asked.line.as_str() {
            "POST /auth/token" if asked.body["grant_type"] == "refresh_token" => {
                let subject = subject_of(asked.body["refresh_token"].as_str().unwrap());
                Reply::Json(200, state.grant(&subject))
            }
            "POST /auth/token" => {
                let subject = state.signing_in.clone();
                Reply::Json(200, state.grant(&subject))
            }
            "POST /api/auth/desktop-session" => {
                let cookie = ("Set-Cookie", String::from("alpha_session=ticket; Path=/; HttpOnly"));
                Reply::Raw(200, vec![cookie], json!({ "expiresAt": NOW + 600_000 }).to_string().into_bytes())
            }
            "GET /v1/cloud/account-status" => {
                let mut status = sample(ACCOUNT_STATUS);
                let fen = state.wallets.get(&subject).copied().unwrap_or(100_000);
                status["account"]["wallet"] = json!({ "balance_fen": fen, "available_fen": fen });
                if state.without_credit.contains(&subject) {
                    status["account"]["plan"] = json!({ "status": "none", "tier": "free" });
                    status["account"]["wallet"] = json!({ "balance_fen": -1, "available_fen": -1 });
                    status["account"]["admission"] = json!({ "ok": false });
                }
                Reply::Json(200, status)
            }
            "POST /v1/tools/web_search" => Reply::Json(200, json!({ "results": [] })),
            "GET /v1/models" => Reply::Json(200, state.models()),
            "GET /api/chat-archive/keywords" => Reply::Json(200, sample(KEYWORDS)),
            line if line.starts_with("GET /v1/cloud/jobs/") => {
                let job = path.rsplit('/').next().unwrap();
                let Some(status) = state.jobs.get(job) else { return Reply::Json(404, Value::Null) };
                let mut known = sample(JOB_STATUS);
                known["job_id"] = json!(job);
                if status != "completed" {
                    known["status"] = status.clone();
                    known["progress"] = json!({ "phase": "review" });
                    known["artifact_ids"] = json!([]);
                    known["artifacts"] = json!([]);
                    known["result"] = Value::Null;
                }
                Reply::Json(200, known)
            }
            _ => Reply::Json(404, json!({ "error": "no such route" })),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, PlatformState> {
        self.state.lock().unwrap()
    }

    /// How often `line` was asked for.
    fn count(&self, line: &str) -> usize {
        self.state().asked.iter().filter(|(asked, _)| asked == line).count()
    }

    /// Whose credentials the requests for `line` carried.
    fn askers(&self, line: &str) -> Vec<String> {
        let state = self.state();
        state.asked.iter().filter(|(asked, _)| asked == line).filter_map(|(_, whose)| whose.clone()).collect()
    }
}

/// Fixed addresses elsewhere, and where the platform of the test answers for them: the published
/// catalog, and the server of the published connector.
const ELSEWHERE: [(&str, &str); 2] =
    [("https://codepuppy.cn/catalog/", "/catalog/"), ("https://mcp.supabase.com/", "/connector/")];

/// The network of Production: its own client, except that this computer is all there is.
struct ThisComputer {
    client: SystemHttpClient,
    platform: String,
    /// Addresses elsewhere that were asked for.
    refused: Mutex<Vec<String>>,
}

impl HttpExchangePort for ThisComputer {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
        let url = request.url();
        if url.is_loopback() && !url.is_https() {
            return self.client.exchange(request);
        }
        let here =
            |(from, to): &(&str, &str)| Some(format!("{}{to}{}", self.platform, url.as_str().strip_prefix(from)?));
        let Some(local) = ELSEWHERE.iter().find_map(here) else {
            self.refused.lock().unwrap().push(url.as_str().to_owned());
            return Err(TransportFailure::Unreachable);
        };
        let local = HttpUrl::parse(&local).unwrap();
        self.client.exchange(&HttpRequest::new(request.verb(), local, request.timeout()))
    }
}

/// Where every tunnel out of this computer ends instead: a server that sends back what it is told.
struct ToUpstream {
    upstream: TcpListener,
    dialled: Mutex<Vec<String>>,
}

impl ToUpstream {
    fn start() -> Arc<ToUpstream> {
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let serving = upstream.try_clone().unwrap();
        thread::spawn(move || {
            for stream in serving.incoming().flatten() {
                thread::spawn(move || {
                    let mut back = stream.try_clone().unwrap();
                    std::io::copy(&mut &stream, &mut back).ok();
                });
            }
        });
        Arc::new(ToUpstream { upstream, dialled: Mutex::default() })
    }
}

impl EgressDialer for ToUpstream {
    fn dial(&self, target: &EgressTarget, _: DialScope, _: Duration) -> Result<TcpStream, DialFailure> {
        self.dialled.lock().unwrap().push(target.authority());
        TcpStream::connect(self.upstream.local_addr().unwrap()).map_err(|_| DialFailure::Unreachable)
    }
}

// ── the engine ──────────────────────────────────────────────────────────────────────────────

/// One session as the engine keeps it.
#[derive(Default)]
struct Chat {
    location: Value,
    model: Value,
    inbox: Vec<Value>,
    messages: Vec<Value>,
    running: bool,
}

#[derive(Default)]
struct EngineState {
    starts: Vec<EngineStart>,
    /// The connections of the engines that run; dropping them closes them.
    open: BTreeMap<EngineInstanceId, EngineConnections>,
    /// Every request in order, without its query.
    served: Vec<String>,
    /// `(session, message, text)` of every prompt that was posted, repeats included.
    prompts: Vec<(String, String, String)>,
    /// The bodies of the prompts, as they came.
    posted: Vec<Value>,
    chats: BTreeMap<String, Chat>,
    /// Permission requests that wait for an answer.
    asking: Vec<Value>,
    /// Every answer to one, in order: the request, the decision, and the capability rules on disk at
    /// the moment it arrived.
    decided: Vec<(String, String, String)>,
    rules: PathBuf,
    /// How every start leaves this computer, as Production gives it to its own engine.
    ways: Vec<WayOut>,
    streams: Vec<Sender<String>>,
    minted: usize,
    /// What the platform offers through the engine, as `(provider, model)`.
    platform: Vec<(String, String)>,
    /// What the engine that runs now registered.
    models: Vec<(String, String)>,
    /// The answer to the next prompt is lost on its way, after the engine took it.
    lose_next_answer: bool,
    /// Its connectors by name, with the state each is in.
    connectors: BTreeMap<String, &'static str>,
    /// Those of them that are a process on this computer: there is no service to sign in with.
    local: BTreeSet<String>,
    /// The engine does not come up.
    broken: bool,
}

/// An engine that speaks its own HTTP protocol, as `protocol-engine.mjs` does, and leaves it to the
/// test when a turn says something, asks for a permission or ends. Its sessions outlive a start.
struct Engine {
    url: String,
    /// The user's own endpoints, which an engine registers as it starts.
    endpoints: PathBuf,
    state: Arc<Mutex<EngineState>>,
    /// What the host that runs now handed over.
    egress: Mutex<Option<Arc<EngineEgress>>>,
    watcher: Mutex<Option<Arc<dyn EngineLossWatcher>>>,
}

impl EngineState {
    fn mint(&mut self, prefix: &str) -> String {
        self.minted += 1;
        format!("{prefix}_{}", self.minted)
    }

    fn publish(&mut self, kind: &str, data: &Value, session: &str) {
        let mut event = json!({ "id": self.mint("evt"), "type": kind, "created": NOW, "data": data });
        if let Some(chat) = self.chats.get(session) {
            event["location"] = chat.location.clone();
        }
        self.streams.retain(|stream| stream.send(event.to_string()).is_ok());
    }

    /// The prompt `item` becomes a message, and its turn runs until the test ends it.
    fn deliver(&mut self, session: &str, item: &Value) {
        let chat = self.chats.get_mut(session).unwrap();
        chat.inbox.retain(|queued| queued["id"] != item["id"]);
        let payload = &item["payload"];
        chat.messages.push(json!({
            "id": item["id"], "type": "user", "time": { "created": NOW }, "text": payload["text"],
            "metadata": payload["metadata"], "files": payload["files"],
        }));
        chat.running = true;
        self.publish("session.inbox.delivered", &json!({ "sessionID": session, "inboxID": item["id"] }), session);
        self.publish("session.execution.started", &json!({ "sessionID": session }), session);
    }

    fn end_turn(&mut self, session: &str, outcome: &str) {
        let idle =
            json!({ "id": self.mint("msg_idle"), "type": "idle", "outcome": outcome, "time": { "created": NOW } });
        let chat = self.chats.get_mut(session).unwrap();
        chat.messages.push(idle);
        chat.running = false;
        self.asking.retain(|asked| asked["sessionID"] != session);
        self.publish(&format!("session.execution.{outcome}"), &json!({ "sessionID": session }), session);
    }
}

impl Engine {
    fn start(data_root: &Path) -> Arc<Engine> {
        let document = |key| data_root.join(codepuppy_storage::relative_path(key));
        let platform = ["deepseek-v4-flash", "deepseek-v4-pro"].map(|model| (PLATFORM.to_owned(), model.to_owned()));
        let rules = document(LayoutKey::PolicyCapabilityRules);
        let state = EngineState { platform: platform.to_vec(), rules, ..EngineState::default() };
        let state = Arc::new(Mutex::new(state));
        let held = Arc::clone(&state);
        let url = serve(move |asked| Self::answer(&mut held.lock().unwrap(), asked));
        let endpoints = document(LayoutKey::CustomProviders);
        Arc::new(Engine { url, endpoints, state, egress: Mutex::default(), watcher: Mutex::default() })
    }

    fn answer(state: &mut EngineState, asked: &Asked) -> Reply {
        state.served.push(asked.line.clone());
        let refused = |status, tag: &str| Reply::Json(status, json!({ "_tag": tag, "message": "said by the engine" }));
        let data = |value: Value| Reply::Json(200, json!({ "data": value }));
        let (method, path) = asked.line.split_once(' ').unwrap();
        let path: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).skip(1).collect();
        match (method, path.as_slice()) {
            ("GET", ["info"]) => Reply::Json(200, json!({ "version": "2.2.5", "channel": "latest" })),
            ("GET", ["event"]) => {
                let (stream, events) = channel();
                let hello = json!({ "id": state.mint("evt"), "type": "server.connected", "data": {} });
                stream.send(hello.to_string()).unwrap();
                state.streams.push(stream);
                Reply::Events(events)
            }
            ("GET", ["model"]) => {
                let row = |(provider, id): &(String, String)| json!({ "id": id, "providerID": provider });
                data(state.models.iter().map(row).collect())
            }
            ("GET", ["experimental", "job"]) => data(json!([])),
            ("GET", ["session", "active"]) => {
                let running = state.chats.iter().filter(|(_, chat)| chat.running);
                data(running.map(|(id, _)| (id.clone(), json!({}))).collect::<Map<_, _>>().into())
            }
            ("POST", ["session"]) => {
                let id = asked.body["id"].as_str().unwrap();
                let chat = state.chats.entry(id.to_owned()).or_default();
                if chat.location.is_null() {
                    chat.location = asked.body["location"].clone();
                }
                data(json!({ "id": id, "location": chat.location }))
            }
            ("GET", ["debug", "location"]) => Reply::Json(200, json!([])),
            ("GET", ["mcp"]) => {
                let row = |(name, status): (&String, &&str)| {
                    let mut listed = json!({ "name": name, "status": { "status": status } });
                    if !state.local.contains(name) {
                        listed["integrationID"] = json!(name);
                    }
                    listed
                };
                data(state.connectors.iter().map(row).collect())
            }
            ("PUT", ["experimental", "mcp", name]) => {
                state.connectors.insert((*name).to_owned(), "needs_auth");
                Reply::Json(204, Value::Null)
            }
            ("POST", ["experimental", "mcp", name, "connect"]) => {
                if let Some(status) = state.connectors.get_mut(*name).filter(|status| **status != "needs_auth") {
                    *status = "connected";
                }
                Reply::Json(204, Value::Null)
            }
            ("POST", ["experimental", "mcp", name, "disconnect"]) => {
                state.connectors.insert((*name).to_owned(), "disabled");
                Reply::Json(204, Value::Null)
            }
            ("GET", ["integration", id]) => data(json!({ "id": id, "methods": [{ "type": "oauth", "id": "oauth" }] })),
            ("POST", ["integration", id, "connect", "oauth"]) => {
                data(json!({ "attemptID": "con_1", "url": format!("https://{id}.example.test/authorize?state=s") }))
            }
            ("GET", ["integration", id, "connect", "oauth", _]) => {
                // The user agreed on the page: the engine holds the token from now on.
                state.connectors.insert((*id).to_owned(), "disabled");
                data(json!({ "status": "complete" }))
            }
            (_, ["session", id, rest @ ..]) => {
                if !state.chats.contains_key(*id) {
                    return refused(404, "SessionNotFoundError");
                }
                Self::in_session(state, method, id, rest, asked)
            }
            _ => refused(404, "RouteNotFound"),
        }
    }

    fn in_session(state: &mut EngineState, method: &str, id: &str, rest: &[&str], asked: &Asked) -> Reply {
        let refused = |status, tag: &str| Reply::Json(status, json!({ "_tag": tag, "message": "said by the engine" }));
        let data = |value: Value| Reply::Json(200, json!({ "data": value }));
        let done = || Reply::Json(204, Value::Null);
        let chat = state.chats.get_mut(id).unwrap();
        match (method, rest) {
            ("GET", []) => {
                let mut info = json!({ "id": id, "location": chat.location });
                if !chat.model.is_null() {
                    info["model"] = chat.model.clone();
                }
                data(info)
            }
            ("POST", ["model"]) => {
                chat.model = asked.body["model"].clone();
                done()
            }
            ("POST", ["agent"]) => done(),
            ("POST", ["prompt"]) => {
                let (message, text) = (asked.body["id"].as_str().unwrap(), asked.body["text"].as_str().unwrap());
                state.prompts.push((id.to_owned(), message.to_owned(), text.to_owned()));
                state.posted.push(asked.body.clone());
                let mut payload = json!({ "text": text });
                for field in ["metadata", "files"] {
                    if !asked.body[field].is_null() {
                        payload[field] = asked.body[field].clone();
                    }
                }
                let item = json!({
                    "id": message, "sessionID": id, "time": { "created": NOW }, "type": "user",
                    "payload": payload, "delivery": asked.body["delivery"],
                });
                let known = chat.inbox.iter().chain(&chat.messages).any(|known| known["id"] == message);
                if !known {
                    let waits = asked.body["resume"] == json!(false) || chat.running;
                    chat.inbox.push(item.clone());
                    let queued = json!({ "sessionID": id, "inboxID": message, "item": item });
                    state.publish("session.inbox.enqueued", &queued, id);
                    if !waits {
                        state.deliver(id, &item);
                    }
                }
                if std::mem::take(&mut state.lose_next_answer) { Reply::Lost } else { data(item) }
            }
            ("POST", ["interrupt"]) => {
                if chat.running {
                    state.end_turn(id, "interrupted");
                }
                done()
            }
            ("GET", ["inbox"]) => data(chat.inbox.clone().into()),
            ("PATCH", ["inbox", item]) => {
                let Some(queued) = chat.inbox.iter_mut().find(|queued| queued["id"] == *item) else {
                    return refused(409, "ConflictError");
                };
                queued["delivery"] = asked.body["delivery"].clone();
                if asked.body["delivery"] == "steer" {
                    let queued = queued.clone();
                    state.deliver(id, &queued);
                }
                done()
            }
            ("DELETE", ["inbox", item]) => {
                chat.inbox.retain(|queued| queued["id"] != *item);
                done()
            }
            ("GET", ["message"]) => data(chat.messages.iter().rev().cloned().collect()),
            ("GET", ["message", message]) => {
                let found = chat.messages.iter().find(|known| known["id"] == *message).cloned();
                found.map_or_else(|| refused(404, "MessageNotFoundError"), data)
            }
            ("GET", ["permission"]) => {
                data(state.asking.iter().filter(|asked| asked["sessionID"] == id).cloned().collect())
            }
            ("POST", ["permission", request, "reply"]) => {
                let Some(at) = state.asking.iter().position(|asked| asked["id"] == *request) else {
                    return refused(404, "PermissionNotFoundError");
                };
                state.asking.remove(at);
                let decision = asked.body["decision"].as_str().unwrap().to_owned();
                let rules = std::fs::read_to_string(&state.rules).unwrap_or_default();
                state.decided.push(((*request).to_owned(), decision, rules));
                state.publish("permission.replied", &json!({ "sessionID": id, "requestID": request }), id);
                done()
            }
            _ => refused(404, "RouteNotFound"),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, EngineState> {
        self.state.lock().unwrap()
    }

    /// The engine has the connector `name`, a process on this computer, and it is switched off.
    fn offers_local(&self, name: &str) {
        let mut state = self.state();
        state.local.insert(name.to_owned());
        state.connectors.insert(name.to_owned(), "disabled");
    }

    /// How often the engine was asked for `line`.
    fn asked(&self, line: &str) -> usize {
        self.state().served.iter().filter(|served| *served == line).count()
    }

    /// The models of the endpoints the user stored.
    fn own_models(&self) -> Vec<(String, String)> {
        let Ok(document) = std::fs::read(&self.endpoints) else { return Vec::new() };
        let document: Value = serde_json::from_slice(&document).unwrap();
        let of = |provider: &Value| {
            let id = provider["id"].as_str().unwrap().to_owned();
            let models = provider["models"].as_array().unwrap().clone();
            models.into_iter().map(move |model| (id.clone(), model.as_str().unwrap().to_owned()))
        };
        document["providers"].as_array().unwrap().iter().flat_map(of).collect()
    }

    /// The assistant of `session` says `text`.
    fn say(&self, session: &str, text: &str) -> String {
        let mut state = self.state();
        let message = state.mint("msg_answer");
        let said = json!({
            "id": message, "type": "assistant", "time": { "created": NOW },
            "content": [{ "type": "text", "text": text }],
        });
        state.chats.get_mut(session).unwrap().messages.push(said);
        let of = |more: Value| {
            let mut data = json!({ "sessionID": session, "assistantMessageID": message, "ordinal": 0 });
            data.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            data
        };
        state.publish("session.step.started", &of(json!({})), session);
        state.publish("session.text.delta", &of(json!({ "delta": text })), session);
        state.publish("session.text.ended", &of(json!({ "text": text })), session);
        message
    }

    /// The turn of `session` waits until somebody answers `request`.
    fn ask(&self, session: &str, request: &str, action: &str, resources: &[&str]) {
        let asked = json!({ "id": request, "sessionID": session, "action": action, "resources": resources });
        let mut state = self.state();
        state.asking.push(asked.clone());
        state.publish("permission.asked", &asked, session);
    }

    fn end_turn(&self, session: &str) {
        self.state().end_turn(session, "succeeded");
    }

    /// Breaks every event stream, as a sleeping computer or a dying connection does.
    fn cut_streams(&self) {
        self.state().streams.clear();
    }

    /// Prompts with `text` that were posted, repeats included.
    fn prompts_of(&self, text: &str) -> usize {
        self.state().prompts.iter().filter(|(_, _, sent)| sent == text).count()
    }

    /// The session that got the prompt `text`.
    fn session_of(&self, text: &str) -> String {
        let state = self.state();
        let sent = state.prompts.iter().find(|(_, _, sent)| sent == text);
        sent.unwrap_or_else(|| panic!("nobody sent {text:?}: {:?}", state.prompts)).0.clone()
    }

    /// The answers to `request`: the decision, and the rules on disk when it came.
    fn answers_to(&self, request: &str) -> Vec<(String, String)> {
        let state = self.state();
        let of = state.decided.iter().filter(|(asked, ..)| asked == request);
        of.map(|(_, decision, rules)| (decision.clone(), rules.clone())).collect()
    }

    fn is_running(&self, session: &str) -> bool {
        self.state().chats[session].running
    }

    /// The engine of the windows ends by itself, as a crashed process does. Its sessions are on disk.
    fn crash(&self) {
        let (instance, generation) = {
            let mut state = self.state();
            state.asking.clear();
            state.chats.values_mut().for_each(|chat| chat.running = false);
            let of_windows = |(_, start): &(usize, &EngineStart)| start.purpose == EnginePurpose::Interactive;
            let (at, start) = state.starts.iter().enumerate().rfind(of_windows).unwrap();
            (EngineInstanceId(at as u64 + 1), start.generation)
        };
        self.disconnect_engine(instance);
        let watcher = self.watcher.lock().unwrap().clone();
        watcher.unwrap().engine_lost(generation);
    }

    fn starts_for(&self, purpose: EnginePurpose) -> usize {
        self.state().starts.iter().filter(|start| start.purpose == purpose).count()
    }
}

/// What a running engine says by itself. Automation runs are looked up, never followed.
struct Live {
    connection: EngineConnectionHandle,
    events: Option<EngineEventStream>,
}

impl EngineLivePort for Live {
    fn next_notification(&self) -> Option<EngineLiveNotification> {
        self.events.as_ref()?.recv_timeout(Duration::ZERO)
    }

    fn history(&self, session: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
        self.connection.fetch_history_snapshot(session)
    }

    fn pending_approvals(&self, session: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
        self.connection.fetch_pending_approvals(session)
    }

    fn connection(&self) -> Option<&EngineConnectionHandle> {
        Some(&self.connection)
    }
}

impl EngineActivatorPort for Engine {
    fn engine_owner(&self) -> ServerOwner {
        ServerOwner::Managed
    }

    fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
        let key = ServerConnectionKey {
            endpoint: ServerEndpoint::new(self.url.clone()).unwrap(),
            owner: ServerOwner::Managed,
            generation: start.generation,
        };
        let identity = ConnectionIdentity { key, account_epoch: start.account_epoch, purpose: start.purpose };
        if self.state().broken {
            return Err(StartFailure::clean("engine-exited"));
        }
        let refused = |_| StartFailure::clean("engine-connection-refused");
        let egress = self.egress.lock().unwrap().clone();
        let out = egress.map(|egress| egress.way_out(start)).transpose()?.flatten();
        // A host counts its engine generations from the start again, so each start has a set of its own.
        let connections = EngineConnections::new();
        let handle = connections.open(ConnectionSpec::new(identity, None)).map_err(refused)?;
        handle.handshake().map_err(|_| StartFailure::clean("engine-not-answering"))?;
        let own = self.own_models();
        {
            let mut state = self.state();
            state.models = state.platform.iter().cloned().chain(own).collect();
        }
        let events = (start.purpose == EnginePurpose::Interactive).then(|| handle.subscribe());
        if events.is_some() && !handle.subscription().wait_connected(PATIENCE) {
            return Err(StartFailure::clean("engine-stream-refused"));
        }
        let port = Arc::new(handle.clone());
        let mut state = self.state();
        state.starts.push(start.clone());
        state.ways.extend(out);
        let instance = EngineInstanceId(state.starts.len() as u64);
        state.open.insert(instance, connections);
        Ok(EngineRuntimePorts {
            instance,
            generation: start.generation,
            prompts: port.clone(),
            control: port.clone(),
            approvals: port.clone(),
            registration: Arc::new(LiveEngineRegistrationSource::new(handle.clone(), None)),
            automation: port,
            live: Arc::new(Live { connection: handle, events }),
        })
    }

    fn deactivate_engine(&self, instance: EngineInstanceId, _: u32) -> StopReport {
        self.disconnect_engine(instance);
        StopReport::Released
    }

    fn disconnect_engine(&self, instance: EngineInstanceId) {
        // Closed without the lock: the engine may still have to answer.
        let connections = self.state().open.remove(&instance);
        drop(connections);
    }

    fn watch_losses(&self, watcher: Arc<dyn EngineLossWatcher>) {
        *self.watcher.lock().unwrap() = Some(watcher);
    }

    fn leave_through(&self, egress: Arc<EngineEgress>) {
        *self.egress.lock().unwrap() = Some(egress);
    }
}

// ── the desktop over them ───────────────────────────────────────────────────────────────────

/// Everything outside one data root, and that data root. It outlives a restart of the host.
struct World {
    root: TempRoot,
    /// The folder the user works in.
    folder: TempRoot,
    platform: Platform,
    engine: Arc<Engine>,
    network: Arc<ThisComputer>,
    upstream: Arc<ToUpstream>,
    browser: Arc<RecordingBrowser>,
    keys: Arc<CountingKeys>,
    clock: Arc<ManualClock>,
    ids: Arc<SequentialIdMint>,
}

impl World {
    fn new(name: &str) -> World {
        let folder = TempRoot::new(&format!("{name}-folder"), BuildChannel::Dev);
        std::fs::create_dir_all(&folder.path).unwrap();
        let platform = Platform::start();
        let network = ThisComputer {
            client: SystemHttpClient::default(),
            platform: platform.url.clone(),
            refused: Mutex::default(),
        };
        let root = TempRoot::new(name, BuildChannel::Dev);
        World {
            engine: Engine::start(&root.path),
            root,
            folder,
            platform,
            network: Arc::new(network),
            upstream: ToUpstream::start(),
            browser: Arc::default(),
            keys: Arc::default(),
            clock: Arc::new(ManualClock::starting_at(UtcTimestamp::from_epoch_millis(NOW))),
            ids: Arc::default(),
        }
    }

    fn directory(&self) -> CanonicalDirectory {
        let folder = std::fs::canonicalize(&self.folder.path).unwrap();
        CanonicalDirectory::new(folder.to_str().unwrap().replace('\\', "/")).unwrap()
    }

    /// What the binary starts with, in English.
    fn config(&self, workspace: Option<CanonicalDirectory>) -> HostConfig {
        let account =
            AccountFacts { epoch: AccountEpoch::new(1), logged_in: false, account_usable: false, verified: true };
        HostConfig { workspace, account, catalog: CatalogFacts::default(), locale: Locale::EnUs }
    }

    fn compose(&self) -> ComposedHost {
        self.compose_with(self.engine.clone())
    }

    /// The same with another engine.
    fn compose_with(&self, engine: Arc<dyn EngineActivatorPort>) -> ComposedHost {
        let service = || Some(self.platform.url.clone());
        let (clock, ids) = (self.clock.clone(), self.ids.clone());
        let desk =
            EgressDesk::new(self.root.compose().policy, clock.clone(), ids.clone(), self.upstream.clone(), [7; 16]);
        let seams = HostSeams {
            clock,
            ids,
            secrets: Arc::new(CountingSecrets::default()),
            key_store: self.keys.clone(),
            http: self.network.clone(),
            browser: self.browser.clone(),
            engine: Some(engine),
            egress_listener: Some(desk),
            process_endpoints: ProcessEndpointOverrides {
                web: service(),
                platform: service(),
                account: service(),
                cloud: service(),
                ..ProcessEndpointOverrides::default()
            },
        };
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        compose_for_profile(CompositionProfile::Production, &self.root.layout(), &roots, seams).unwrap()
    }

    /// The Production host as the application starts it in the user's folder.
    fn start(&self) -> DesktopHost {
        self.compose().desktop_host(self.config(Some(self.directory())))
    }

    /// Nothing asked for an address outside this computer.
    fn nothing_left_this_computer(&self) {
        assert_eq!(*self.network.refused.lock().unwrap(), Vec::<String>::new());
    }

    /// What the user agreed to, as `packages.db` has it now: the packages with their grants, and the
    /// sign-ins of their connectors.
    fn agreed(&self) -> String {
        let composed = self.root.compose();
        let ledger = PackagesDb::open_existing(&composed.layout, Arc::new(PlatformWriteHardening)).unwrap().unwrap();
        let inputs = RuntimeSnapshotInputs {
            plugin_data: &composed.engine_storage.interactive.data_home,
            platform: None,
            trust_prompt_version: 1,
            unavailable_entries: &HashSet::new(),
        };
        format!("{:?} {:?}", ledger.runtime_snapshot(&inputs).unwrap().packages, ledger.connections().unwrap())
    }
}

/// Opens a headless window on `surface` and waits until what the start brings back is there.
fn window(host: &DesktopHost, surface: Surface) -> Runtime<WindowShell> {
    let mut rt = host.open_window(surface).headless(VIEWPORT, Env::new(false, 2.0));
    rt.frame(0.0);
    poll_until(host, "the restore", |host| host.schedule_l2_restore() && host.pending_background_jobs() == 0);
    refresh(&mut rt);
    rt
}

fn id_of(rt: &Runtime<WindowShell>) -> WindowId {
    rt.state.window()
}

/// Draws `rt` as its own polls do until `done`.
#[track_caller]
fn until(rt: &mut Runtime<WindowShell>, what: &str, done: impl Fn(&Runtime<WindowShell>) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done(rt) {
        let said = host_of(rt).job_error(id_of(rt));
        assert!(Instant::now() < deadline, "{what} did not happen; the window says {said:?}");
        host_of(rt).poll_background();
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        thread::sleep(Duration::from_millis(2));
    }
    rt.frame(0.0);
}

/// The node behind a drawn control.
fn node(rt: &Runtime<WindowShell>, key: &str) -> Option<Node> {
    host_of(rt).page(id_of(rt)).unwrap().find(key).cloned()
}

fn badge(rt: &Runtime<WindowShell>, key: &str) -> Option<&'static str> {
    match node(rt, key)? {
        Node::Badge { label: ChoiceLabel::Message(message), .. } => Some(message),
        _ => None,
    }
}

/// What a text field holds.
fn value(rt: &Runtime<WindowShell>, key: &str) -> String {
    match node(rt, key) {
        Some(Node::TextInput { value, .. } | Node::Textbox { value, .. }) => value,
        other => panic!("{key}: {other:?}"),
    }
}

/// Shows `surface` in the window by its tab.
fn go(rt: &mut Runtime<WindowShell>, surface: Surface) {
    press(rt, surface.tab_key());
    assert_eq!(host_of(rt).window(id_of(rt)).unwrap().surface, surface);
}

/// Clicks into `field` and types `text` with the keyboard.
fn fill(rt: &mut Runtime<WindowShell>, field: &str, text: &str) {
    press(rt, field);
    type_text(rt, text);
}

/// Clicks into `field` and writes `text` with an input method, which first shows what was typed.
fn compose(rt: &mut Runtime<WindowShell>, field: &str, typed: &str, text: &str) {
    press(rt, field);
    ime(rt, Ime::Preedit(typed.to_owned(), None, Vec::new()));
    ime(rt, Ime::Preedit(String::new(), None, Vec::new()));
    ime(rt, Ime::Commit(text.to_owned()));
}

/// The message of a drawn notice or alert.
fn says(rt: &Runtime<WindowShell>, key: &str) -> Option<&'static str> {
    match node(rt, key)? {
        Node::Alert { message, .. } | Node::Notice { message, .. } => Some(message),
        _ => None,
    }
}

/// Every key on screen with its text.
fn drawn(rt: &Runtime<WindowShell>) -> Vec<(String, String)> {
    rt.elements().into_iter().filter_map(|info| Some((info.key?, info.text?))).collect()
}

/// The option of the list `key` that shows `text`.
fn offers(rt: &Runtime<WindowShell>, key: &str, text: &str) -> Option<String> {
    let option = rt.elements().into_iter().find(|info| {
        let named = info.key.as_deref().is_some_and(|known| known.split('#').next() == Some(key));
        named && [&info.text, &info.label, &info.accessible_name].into_iter().flatten().any(|said| said == text)
    });
    option.and_then(|info| info.key)
}

/// Presses the option of the list `key` that shows `text`.
fn choose(rt: &mut Runtime<WindowShell>, key: &str, text: &str) {
    let option = offers(rt, key, text).unwrap_or_else(|| panic!("{key} does not offer {text}: {:?}", drawn(rt)));
    press(rt, &option);
}

/// Signs `subject` in through `button`: the press opens the browser, the operating system hands the
/// callback link back, and the page shows the account.
fn sign_in(world: &World, rt: &mut Runtime<WindowShell>, button: &str, subject: &str) {
    world.platform.state().signing_in = subject.to_owned();
    let opened = world.browser.opened().len();
    press(rt, button);
    assert_eq!(world.browser.opened().len(), opened + 1, "{button} opens the authorize page");
    let link = format!("codepuppy://auth/callback?state={}&code=code-{subject}", world.browser.last_state());
    assert_eq!(host_of(rt).ingest_deep_link(&link).unwrap(), LinkOutcome::SigningIn);
    until(rt, "the sign-in", |rt| {
        account_of(host_of(rt)).as_deref() == Some(subject) && host_of(rt).pending_background_jobs() == 0
    });
    refresh(rt);
}

/// A connection of an engine to `authority` through the proxy it was given.
fn connect(out: &WayOut, authority: &str) -> TcpStream {
    let mut client = TcpStream::connect(("127.0.0.1", out.port)).unwrap();
    client.set_read_timeout(Some(PATIENCE)).unwrap();
    let bearer = out.credential.expose_secret();
    write!(client, "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Authorization: Bearer {bearer}\r\n\r\n")
        .unwrap();
    client
}

/// What the proxy says to a connection: the status line up to its code.
fn proxy_status(client: &mut TcpStream) -> String {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        client.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    String::from_utf8_lossy(&head[..12]).into_owned()
}

/// Whether an open tunnel still carries bytes both ways.
fn carries(client: &mut TcpStream) -> bool {
    let mut back = [0; 4];
    client.write_all(b"ping").is_ok() && client.read_exact(&mut back).is_ok() && &back == b"ping"
}

/// A cloud tool the engine of the account `epoch` calls in `session`, answered by the host.
fn cloud_tool(
    answers: &SidecarAnswers,
    epoch: AccountEpoch,
    session: &str,
    tool: CloudCallTool,
    input: &str,
) -> CloudCallReply {
    let id = || String::from("id");
    let call = CloudCallContext {
        directory: id(),
        session_id: session.to_owned(),
        agent: id(),
        call_id: id(),
        message_id: id(),
    };
    let input = JsonDocument::from_json_text(input).unwrap();
    let engine = AskingEngine { generation: EngineGeneration::new(1), account_epoch: epoch, fence: None };
    match answers.answer(&engine, &SidecarInbound::CloudCall(CloudCallRequest { call, tool, input })) {
        Some(HostReply::CloudCall(reply)) => reply,
        other => panic!("{other:?}"),
    }
}

// ── 1. account ──────────────────────────────────────────────────────────────────────────────

fn yuan(fen: i64) -> String {
    use codepuppy_contracts::primitives::{CurrencyCode, MoneyMinor};
    codepuppy_ui::format_money(&MoneyMinor::new(fen, CurrencyCode::parse("CNY").unwrap()))
}

/// AC-13: a browser sign-in brings the balance, the membership and the platform's models by itself;
/// two refused calls renew the credential once; another account takes over everything the first one
/// had open, and an answer that was meant for the first one is thrown away.
#[test]
fn the_account_entry_signs_in_renews_once_and_hands_over_to_another_account() {
    let world = World::new("g8-account");
    let mut composed = world.compose();
    // This build has no native web view: its place is taken by one that does what it is told, so the
    // host's own part, wiping the wallet of the account that left, has something to wipe.
    let wallets = WebOrigin::parse("https://wallet.example.test").ok();
    let carrier = Arc::new(ManagedWebSurfaceCarrier::new(NullWebViews, wallets, AccountEpoch::new(1)));
    composed.environment.web_surfaces = Some(carrier.clone() as Arc<dyn AccountEpochSink>);
    let egress = composed.environment.egress.clone().unwrap();
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, Surface::Account);
    assert_eq!(world.platform.state().asked, [], "nobody is asked before the user signs in");

    sign_in(&world, &mut rt, "account/sign-in", "acct_a");
    let opened = world.browser.opened().pop().unwrap();
    assert!(opened.contains("code_challenge_method=S256"), "{opened}");
    assert_eq!(value(&rt, "account/balance"), yuan(100_000));
    assert_eq!(badge(&rt, "account/membership"), Some(Message::AccountMembershipActive.key()));
    let offered = host.models_snapshot().choices;
    assert!(offered.iter().any(|model| model.key.model_id.as_str() == "deepseek-v4-flash"), "{offered:?}");
    assert_eq!(world.platform.askers("GET /v1/models"), ["acct_a"]);

    // The wallet opens in the browser, for a session the website itself vouched for.
    press(&mut rt, "account/wallet");
    assert_eq!(world.platform.count("POST /api/auth/desktop-session"), 1);
    assert_eq!(world.browser.opened().pop().unwrap(), format!("{}/wallet", world.platform.url));

    // The user's dispatch and three tools of an engine are refused at the same moment. One renewal
    // serves them all, and each is sent again.
    let together = Arc::new(StepGate::default());
    let epoch_a = host.account_snapshot().unwrap().epoch;
    {
        let mut state = world.platform.state();
        let serial = state.issued;
        for scope in PlatformPurposeScope::ROUTE_BUNDLE {
            state.expired.insert(access_token("acct_a", scope.wire(), serial));
        }
        state.refuse_together = Some(Arc::clone(&together));
    }
    let dispatch = || CloudToolCall::new(FirstPartyCloudTool::Dispatch, br#"{"kind":"code-review"}"#.to_vec());
    let (answer, dispatched) = channel();
    host.cloud_submit(None, dispatch(), move |outcome| answer.send(outcome).unwrap());
    let answers = host.sidecar_answers();
    let searched = thread::scope(|scope| {
        let search = || cloud_tool(&answers, epoch_a, "ses_a", CloudCallTool::CloudWebSearch, r#"{"query":"q"}"#);
        let searches = [scope.spawn(search), scope.spawn(search), scope.spawn(search)];
        together.wait_entered(4);
        together.open();
        searches.map(|search| search.join().unwrap())
    });
    for reply in searched {
        assert!(matches!(reply, CloudCallReply::Succeeded { ok: true, .. }), "{reply:?}");
    }
    refresh(&mut rt);
    assert!(matches!(dispatched.recv().unwrap(), Ok(DispatchOutcome::Accepted { .. })));
    assert_eq!(together.overstayed(), 0, "all of them were under way at once");
    let exchanges = world.platform.count("POST /auth/token");
    assert_eq!(exchanges, 2, "the sign-in and one renewal");
    assert_eq!(world.platform.state().dispatched.len(), 1, "a refused dispatch had no effect");
    assert_eq!(host.account_snapshot().unwrap().epoch, epoch_a, "a renewal is not another account");

    // Account a has a wallet page, a tunnel of its engine and a dispatch under way.
    let wallet = carrier.open_surface(&SurfaceSpec::WalletSession, epoch_a).unwrap();
    let generation = egress.proxy(EnginePurpose::Interactive).current_fence().engine_generation;
    let (purpose, cancel) = (EnginePurpose::Interactive, CancelFlag::default());
    let start = EngineStart { purpose, account_epoch: epoch_a, generation, cancel };
    let out = egress.way_out(&start).unwrap().unwrap();
    let mut tunnel = connect(&out, "registry.npmjs.org:443");
    assert_eq!(proxy_status(&mut tunnel), "HTTP/1.1 200");
    assert!(carries(&mut tunnel));
    let held = Arc::new(StepGate::default());
    world.platform.state().dispatches = Some(Arc::clone(&held));
    let (answer, late) = channel();
    host.cloud_submit(None, dispatch(), move |outcome| answer.send(outcome).unwrap());
    held.wait_entered(1);
    world.platform.state().wallets.insert("acct_b".into(), 700);

    // The user switches; the browser signs account b in while that answer is still on its way.
    world.platform.state().signing_in = "acct_b".into();
    press_only(&mut rt, "account/switch");
    until(&mut rt, "the authorize page", |_| world.browser.opened().last().unwrap().contains("/auth/authorize"));
    let link = format!("codepuppy://auth/callback?state={}&code=code-b", world.browser.last_state());
    host.ingest_deep_link(&link).unwrap();
    until(&mut rt, "the switch", |rt| account_of(host_of(rt)).as_deref() == Some("acct_b"));
    held.open();
    refresh(&mut rt);
    let change = host.epoch_log().last().cloned().unwrap();
    assert!(change.epoch > epoch_a, "{change:?}");
    assert_eq!(change.models_epoch, change.epoch);
    assert_eq!(change.wiped.closed, [wallet]);
    assert_eq!(change.wiped.wiped.len(), 1, "the wallet's partition is gone: {change:?}");
    assert_eq!(change.wiped.failures, []);
    assert_eq!(change.revoked_tunnels, 1);
    assert_eq!(change.frozen_cloud_runs, 2, "the task it had and the one it asked for");
    assert!(!carries(&mut tunnel), "the tunnel of account a is closed");
    assert_eq!(proxy_status(&mut connect(&out, "registry.npmjs.org:443")), "HTTP/1.1 407");
    let late = late.recv().unwrap();
    assert!(matches!(late, Ok(DispatchOutcome::DiscardedStaleEpoch { .. })), "{late:?}");
    assert_eq!(value(&rt, "account/balance"), yuan(700), "account b sees its own balance");
    assert!(element(&rt, "account/cloud-empty").is_some(), "and none of the tasks of account a");
    assert_eq!(host.job_error(id_of(&rt)), None);
    world.nothing_left_this_computer();
}

// ── 2. models ───────────────────────────────────────────────────────────────────────────────

/// The model of the window cannot run for `reason`: the page, a send of `draft` and the open picker
/// say the same. The picker stays open.
fn assert_blocked(rt: &mut Runtime<WindowShell>, reason: SelectedInvalidReason, draft: &str) {
    let blocked = SendBlockReason::Selected(reason);
    assert_eq!(host_of(rt).models_snapshot().send_block, Some(blocked));
    assert_eq!(says(rt, "models/selected-invalid"), Some(Message::selected_invalid(reason).key()));
    if !draft.is_empty() {
        fill(rt, "models/draft", draft);
    }
    press(rt, "models/send");
    assert_eq!(says(rt, "models/send-blocked"), Some(Message::send_block(blocked).key()));
    press(rt, "models/picker");
    assert_eq!(says(rt, "models/picker-send-blocked"), Some(Message::send_block(blocked).key()));
}

/// AC-03, AC-07: an endpoint of the user's own is typed in, partly with an input method, chosen, and
/// is there after a cold start to be edited. A model the platform takes back stays the user's choice,
/// and every place that shows it gives the same reason why it cannot run.
#[test]
fn the_models_entry_keeps_a_custom_endpoint_and_an_explicit_choice() {
    let world = World::new("g8-models");
    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    press(&mut rt, "models/picker");
    press(&mut rt, "models/custom-add");
    fill(&mut rt, "models/custom-id", "my-lab");
    compose(&mut rt, "models/custom-name", "shi yan shi", "我的实验室");
    fill(&mut rt, "models/custom-url", "https://lab.example.test/v1");
    fill(&mut rt, "models/custom-model", "lab-large");
    fill(&mut rt, "models/custom-key", "sk-g8-own-key");
    press(&mut rt, "models/custom-save");
    until(&mut rt, "the model of the endpoint", |rt| element(rt, "models/picker-option-custom").is_some());
    choose(&mut rt, "models/picker-option-custom", "lab-large");
    let lab = model_key(ModelSource::Custom, "my-lab", "lab-large");
    assert_eq!(host.models_snapshot().selected, Some(lab.clone()));
    host.shutdown(PATIENCE);
    drop(rt);
    drop(host);

    // A new process over the same data root: the endpoint is there under its name, and is edited.
    let host = world.start();
    let mut rt = window(&host, Surface::Models);
    press(&mut rt, "models/picker");
    let row = |part| action_list_key("models/custom-enabled", 0, part);
    press(&mut rt, &row("edit"));
    assert_eq!(value(&rt, "models/custom-name"), "我的实验室");
    compose(&mut rt, "models/custom-name", "er hao", "二号");
    press(&mut rt, "models/custom-save");
    let stored = std::fs::read_to_string(&world.engine.endpoints).unwrap();
    assert!(stored.contains("我的实验室二号") && stored.contains("https://lab.example.test/v1"), "{stored}");
    assert!(!stored.contains("sk-g8-own-key"), "the key is not in the document");
    until(&mut rt, "the model of the endpoint", |rt| element(rt, "models/picker-option-custom").is_some());
    choose(&mut rt, "models/picker-option-custom", "lab-large");
    assert_eq!(host.models_snapshot().send_block, None, "it can be used");

    // The user signs in, picks a platform model, also for new chats, and the platform takes it back.
    go(&mut rt, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_m");
    go(&mut rt, Surface::Models);
    press(&mut rt, "models/picker");
    choose(&mut rt, "models/picker-option-platform", "DeepSeek V4 Pro");
    let pro = model_key(ModelSource::Platform, PLATFORM, "deepseek-v4-pro");
    assert_eq!(host.models_snapshot().selected, Some(pro.clone()));
    assert_eq!(host.models_snapshot().send_block, None);
    go(&mut rt, Surface::Settings);
    press(&mut rt, "settings/tab-models");
    choose(&mut rt, "settings/new-chat-option", "DeepSeek V4 Pro");
    world.platform.state().models.retain(|model| model != "deepseek-v4-pro");
    world.engine.state().platform.retain(|(_, model)| model != "deepseek-v4-pro");
    go(&mut rt, Surface::Account);
    press(&mut rt, "account/refresh");
    let gone = SelectedInvalidReason::ProviderGone;
    go(&mut rt, Surface::Models);
    assert_eq!(host.models_snapshot().selected, Some(pro), "the choice is the user's");
    assert_eq!(host.models_snapshot().executable_target, None, "nothing takes its place");
    assert_eq!(text_of(&rt, "models/selected").as_deref(), Some("codepuppy/deepseek-v4-pro"));
    assert_blocked(&mut rt, gone, "say hello");
    go(&mut rt, Surface::Settings);
    let kept = rt.elements().into_iter().any(|info| info.text.as_deref() == Some("codepuppy/deepseek-v4-pro"));
    assert!(kept, "the settings keep it for new chats too");

    // The same for a model whose account ran out of credit, and here there is a way out.
    choose(&mut rt, "settings/new-chat-option", "DeepSeek V4 Flash");
    go(&mut rt, Surface::Models);
    choose(&mut rt, "models/picker-option-platform", "DeepSeek V4 Flash");
    assert_eq!(host.models_snapshot().send_block, None);
    world.platform.state().without_credit.insert("acct_m".into());
    go(&mut rt, Surface::Account);
    press(&mut rt, "account/refresh");
    let credit = SelectedInvalidReason::NeedsCredit;
    go(&mut rt, Surface::Settings);
    assert_eq!(says(&rt, "settings/models-needs-credit"), Some(Message::selected_invalid(credit).key()));
    assert_eq!(badge(&rt, "settings/new-chat-unavailable"), Some(Message::selected_invalid(credit).key()));
    go(&mut rt, Surface::Models);
    assert_blocked(&mut rt, credit, "");
    assert_eq!(badge(&rt, "models/badge-unavailable"), Some(Message::selected_invalid(credit).key()));
    press(&mut rt, "models/picker-recovery");
    assert_eq!(host.window(id_of(&rt)).unwrap().surface, Surface::Account, "the button leads to the account");
    assert_eq!(host.draft(id_of(&rt)), "say hello", "and what was typed waits");
    assert_eq!(world.engine.prompts_of("say hello"), 0, "a blocked prompt never reached the engine");
    world.nothing_left_this_computer();
}

// ── 3. conversation and approvals ───────────────────────────────────────────────────────────

/// Signs `subject` in, picks a platform model and shows the chat: what a user does before the first
/// prompt.
fn ready_to_chat(world: &World, rt: &mut Runtime<WindowShell>, subject: &str) {
    go(rt, Surface::Account);
    sign_in(world, rt, "account/sign-in", subject);
    go(rt, Surface::Models);
    press(rt, "models/picker");
    until(rt, "the platform's models", |rt| offers(rt, "models/picker-option-platform", "DeepSeek V4 Flash").is_some());
    choose(rt, "models/picker-option-platform", "DeepSeek V4 Flash");
    assert_eq!(host_of(rt).models_snapshot().send_block, None);
    go(rt, Surface::Conversation);
}

/// Whether a row of the timeline on screen reads `text`.
fn shows(rt: &Runtime<WindowShell>, text: &str) -> bool {
    rt.elements().into_iter().any(|info| {
        info.key.is_some_and(|key| key.starts_with("conversation/item-")) && info.text.as_deref() == Some(text)
    })
}

/// Types `text` in the chat, sends it and waits until its turn runs. Returns its session.
fn send(world: &World, rt: &mut Runtime<WindowShell>, text: &str) -> String {
    fill(rt, COMPOSER, text);
    press(rt, "conversation/send");
    until(rt, "the turn", |rt| world.engine.prompts_of(text) > 0 && node(rt, "conversation/stop").is_some());
    world.engine.session_of(text)
}

/// The key of `part` of the approval card.
fn card(part: &str) -> String {
    approval_part_key("conversation/approval", part)
}

/// AC-01, AC-08, AC-09: a chat with an attachment, two windows that answer the same request in
/// opposite ways, a connection the engine keeps open until it is replaced, a stop, and answers that
/// were lost on the way. Nothing is ever sent or answered twice.
#[test]
fn the_conversation_entry_settles_one_answer_and_never_sends_twice() {
    let world = World::new("g8-conversation");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut rt, "acct_c");

    // A film: its digest is taken and its transcript asked for at once. Nobody makes one here, which
    // the chip says, and the file goes out as it is.
    let film = b"not really a film";
    std::fs::write(world.folder.path.join("会议.mp4"), film).unwrap();
    fill(&mut rt, "conversation/attachment-input", "会议.mp4");
    press(&mut rt, "conversation/attach");
    let failed = Some(Message::ConversationTranscriptFailed.key());
    until(&mut rt, "the chip", |rt| badge(rt, "conversation/chip-0:status") == failed);
    let asked = host.engine_controls();
    let digest = Sha256Digest::hash_bytes(film);
    let of_film =
        |control: &EngineControl| matches!(control, EngineControl::StartTranscript { key, .. } if key.digest == digest);
    assert_eq!(asked.iter().filter(|(control, _)| of_film(control)).count(), 1, "{asked:?}");
    let session = send(&world, &mut rt, "整理会议记录");
    let files = world.engine.state().posted[0]["files"].clone();
    assert_eq!(files[0]["name"], "会议.mp4", "{files}");
    world.engine.say(&session, "第一条需求");
    until(&mut rt, "the answer", |rt| shows(rt, "第一条需求"));

    // The same chat in a second window, opened by a link.
    let mut other = window(&host, Surface::Workspace);
    host.ingest_deep_link(&format!("codepuppy://chat?session={session}")).unwrap();
    until(&mut other, "the chat", |rt| shows(rt, "第一条需求"));

    // Both windows show the request; one allows it for good and the other denies it before either
    // answer is through.
    let race = |rt: &mut Runtime<WindowShell>, other: &mut Runtime<WindowShell>, request: &str, answers: [&str; 2]| {
        world.engine.ask(&session, request, "bash", &[&format!("cargo test {request}")]);
        for rt in [&mut *rt, &mut *other] {
            until(rt, "the card", |rt| element(rt, &card("deny")).is_some());
        }
        press_only(rt, &card(answers[0]));
        press_only(other, &card(answers[1]));
        refresh(rt);
        refresh(other);
    };
    race(&mut rt, &mut other, "per_1", ["allow-always", "deny"]);
    let answers = world.engine.answers_to("per_1");
    assert_eq!(answers.len(), 1, "one answer for one request: {answers:?}");
    assert_eq!(answers[0].0, "once", "\"always\" is this desktop's own promise, the engine hears once");
    assert!(answers[0].1.contains("cargo test per_1"), "the rule was on disk before the answer: {}", answers[0].1);
    race(&mut rt, &mut other, "per_2", ["deny", "allow-always"]);
    let answers = world.engine.answers_to("per_2");
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert_eq!(answers[0].0, "reject");
    let rules = std::fs::read_to_string(&world.engine.state().rules).unwrap();
    assert!(!rules.contains("per_2"), "the late answer promised nothing: {rules}");

    // The stream breaks, and the read that catches up still lists the settled request, as one that
    // began before the answer does. No card comes back, and nobody is answered twice.
    let again = json!({
        "id": "per_1", "sessionID": session, "action": "bash", "resources": ["cargo test per_1"],
    });
    world.engine.state().asking.push(again);
    world.engine.cut_streams();
    world.engine.say(&session, "第二条需求");
    until(&mut rt, "what the stream missed", |rt| shows(rt, "第二条需求"));
    refresh(&mut rt);
    assert!(element(&rt, "conversation/approval").is_none(), "{:?}", host.pending_approvals());
    assert_eq!(world.engine.answers_to("per_1").len(), 1);
    world.engine.state().asking.clear();

    // The engine connects to a site nobody allowed yet: the connection waits for its card and then
    // carries bytes.
    let mut tunnel = connect(world.engine.state().ways.last().unwrap(), "docs.example.test:443");
    until(&mut rt, "the card of the connection", |rt| element(rt, &card("allow-once")).is_some());
    assert_eq!(*world.upstream.dialled.lock().unwrap(), Vec::<String>::new(), "nothing left before the answer");
    press(&mut rt, &card("allow-once"));
    assert_eq!(proxy_status(&mut tunnel), "HTTP/1.1 200");
    assert!(carries(&mut tunnel));

    // Stop interrupts the turn once.
    press(&mut rt, "conversation/stop");
    until(&mut rt, "the stop", |rt| node(rt, "conversation/stop").is_none());
    assert!(!world.engine.is_running(&session));
    let interrupts = |world: &World| {
        let interrupt = format!("POST /api/session/{session}/interrupt");
        world.engine.state().served.iter().filter(|line| **line == interrupt).count()
    };
    assert_eq!(interrupts(&world), 1);
    assert!(carries(&mut tunnel), "a stopped turn does not end the engine's connection");

    // The engine takes the next prompt, and its answer is lost: the desktop looks whether it arrived
    // and does not send it again.
    world.engine.state().lose_next_answer = true;
    assert_eq!(send(&world, &mut rt, "继续整理"), session);
    until(&mut rt, "the prompt", |rt| shows(rt, "继续整理") && node(rt, "conversation/reconciling").is_none());
    assert_eq!(world.engine.prompts_of("继续整理"), 1);
    let message = world.engine.state().prompts.last().unwrap().1.clone();
    let lookup = format!("GET /api/session/{session}/message/{message}");
    assert!(world.engine.state().served.contains(&lookup), "it looked for the prompt by its own id");
    assert_eq!(value(&rt, COMPOSER), "", "it was sent, so the field is free");
    world.engine.say(&session, "第三条需求");
    until(&mut rt, "its answer", |rt| shows(rt, "第三条需求"));

    // The engine dies in the middle of that turn. The next prompt starts another one, which closes
    // what the first one had open; its credential opens nothing any more.
    world.engine.crash();
    fill(&mut rt, COMPOSER, "重新开始");
    until(&mut rt, "the end of the turn", |rt| {
        let send = rt.elements().into_iter().find(|info| info.key.as_deref() == Some("conversation/send"));
        send.is_some_and(|send| !send.disabled)
    });
    press(&mut rt, "conversation/send");
    until(&mut rt, "the new turn", |_| world.engine.prompts_of("重新开始") == 1);
    assert_eq!(world.engine.starts_for(EnginePurpose::Interactive), 2);
    assert!(!carries(&mut tunnel), "the connection of the engine that is gone is closed");
    let first = connect(&world.engine.state().ways[0], "docs.example.test:443");
    assert_eq!(proxy_status(&mut { first }), "HTTP/1.1 407");
    for sent in ["整理会议记录", "继续整理", "重新开始"] {
        assert_eq!(world.engine.prompts_of(sent), 1, "{sent}");
    }
    assert_eq!(world.engine.state().decided.len(), 2, "one answer for each request");
    world.nothing_left_this_computer();
}

// ── 4. workspace and preview ────────────────────────────────────────────────────────────────

/// The terminals of Production with a plain shell: the user's own would read and write their files.
struct PlainShells(Arc<dyn PtySupervisor>);

impl PtySupervisor for PlainShells {
    fn open(&self, lease: &ResourceLease, spec: &PtySessionSpec) -> Result<PtySessionHandle, PtyError> {
        let env = vec![("PATH".into(), "/usr/bin:/bin".into())];
        self.0.open(lease, &PtySessionSpec { program: "/bin/sh".into(), args: Vec::new(), env, ..spec.clone() })
    }

    fn write(&self, session: PtySessionHandle, input: &[u8]) -> Result<(), PtyError> {
        self.0.write(session, input)
    }

    fn resize(&self, session: PtySessionHandle, size: PtySize) -> Result<(), PtyError> {
        self.0.resize(session, size)
    }

    fn take_output(&self, session: PtySessionHandle) -> Result<Vec<PtyOutputChunk>, PtyError> {
        self.0.take_output(session)
    }

    fn release(&self, session: PtySessionHandle, grace: Duration) -> Result<(), PtyError> {
        self.0.release(session, grace)
    }

    fn shutdown(&self, deadline: Instant) -> usize {
        self.0.shutdown(deadline)
    }
}

/// Files with everything staged, which is what later changes are compared with.
fn repository(folder: &Path, files: &[(&str, &str)]) {
    for (name, content) in files {
        let file = folder.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
    }
    for step in [["init", "-q"], ["add", "-A"]] {
        assert!(Command::new("git").args(step).current_dir(folder).status().unwrap().success());
    }
}

/// Opens a terminal in the window and returns the process of its shell.
fn terminal(rt: &mut Runtime<WindowShell>) -> u32 {
    press(rt, "workspace/terminal-new");
    until(rt, "the terminal", |rt| element(rt, "workspace/terminal-send").is_some());
    let said = told(rt, "echo pid=$$.", |line| line.starts_with("pid=") && !line.contains('$'));
    said.trim_start_matches("pid=").trim_end_matches('.').parse().unwrap()
}

/// Types `line` in the terminal of the window and returns the first line that `answers`.
fn told(rt: &mut Runtime<WindowShell>, line: &str, answers: impl Fn(&str) -> bool) -> String {
    fill(rt, "workspace/folder-input", line);
    press(rt, "workspace/terminal-send");
    let answer = |rt: &Runtime<WindowShell>| {
        let output = value(rt, "workspace/terminal-output");
        output.lines().map(str::trim).find(|line| answers(line)).map(str::to_owned)
    };
    until(rt, line, |rt| answer(rt).is_some());
    answer(rt).unwrap()
}

/// Whether a process runs; one that ended and was not looked at yet does not.
fn runs(process: u32) -> bool {
    let listed = Command::new("/bin/ps").args(["-p", &process.to_string(), "-o", "stat="]).output().unwrap();
    let state = String::from_utf8_lossy(&listed.stdout).trim().to_owned();
    !state.is_empty() && !state.starts_with('Z')
}

/// AC-06, AC-10: a window without a folder stays without one; the folder the user opens shows its
/// files and what git says about them; each window has terminals of its own; and the preview of a
/// file goes with its folder.
#[test]
fn the_workspace_entry_opens_only_what_was_chosen_and_keeps_windows_apart() {
    let world = World::new("g8-workspace");
    let files = [("src/inner/main.rs", "one\n"), ("src/lib.rs", "lib\n"), ("README.md", "# read me\n")];
    repository(&world.folder.path, &files);
    let folder = world.directory().as_str().to_owned();
    let mut composed = world.compose();
    let terminals = composed.environment.pty.take().unwrap();
    composed.environment.pty = Some(Arc::new(PlainShells(terminals)));
    let host = composed.desktop_host(world.config(None));
    let mut rt = window(&host, Surface::Workspace);
    let id = id_of(&rt);
    let data_root = world.root.path.to_str().unwrap();
    assert_eq!(host.chat(id), None, "no folder was chosen");
    assert!(host.workspaces_snapshot().open.is_empty());
    assert!(element(&rt, "workspace/directory").is_none() && element(&rt, "workspace/terminal-new").is_none());
    assert!(!drawn(&rt).iter().any(|(_, text)| text.contains(data_root)), "the data root is never offered");

    fill(&mut rt, "workspace/folder-input", &folder);
    press(&mut rt, "workspace/choose");
    until(&mut rt, "the folder", |rt| offers(rt, "workspace/file", "▸ src").is_some());
    assert_eq!(text_of(&rt, "workspace/directory").as_deref(), Some(folder.as_str()));
    choose(&mut rt, "workspace/file", "▸ src");
    until(&mut rt, "the folder below", |rt| offers(rt, "workspace/file", "  ▸ inner").is_some());
    choose(&mut rt, "workspace/file", "  ▸ inner");
    until(&mut rt, "the file below", |rt| offers(rt, "workspace/file", "    main.rs").is_some());

    // What git says: seen line by line, put back, staged.
    std::fs::write(world.folder.path.join("src/inner/main.rs"), "two\n").unwrap();
    std::fs::write(world.folder.path.join("src/lib.rs"), "library\n").unwrap();
    press(&mut rt, "workspace/tab-changes");
    let change = |entry, part| action_list_key("workspace/changes", entry, part);
    until(&mut rt, "both changes", |rt| element(rt, &change(1, "open")).is_some());
    press(&mut rt, &change(0, "open"));
    until(&mut rt, "the diff", |rt| element(rt, "workspace/hunks").is_some());
    let line = |rt: &Runtime<WindowShell>, at| text_of(rt, &action_list_key("workspace/hunks", at, "text"));
    assert_eq!([line(&rt, 1), line(&rt, 2)].map(Option::unwrap), ["-one", "+two"]);
    press(&mut rt, &change(0, "revert"));
    until(&mut rt, "the change to go", |rt| element(rt, &change(1, "open")).is_none());
    assert_eq!(std::fs::read_to_string(world.folder.path.join("src/inner/main.rs")).unwrap(), "one\n");
    press(&mut rt, &change(0, "stage"));
    until(&mut rt, "nothing left to stage", |rt| element(rt, "workspace/changes").is_none());
    let staged = Command::new("git").args(["diff", "--name-only"]).current_dir(&world.folder.path).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&staged.stdout), "", "git has it staged");
    assert_eq!(std::fs::read_to_string(world.folder.path.join("src/lib.rs")).unwrap(), "library\n");

    // Two windows, a terminal each. The one that closes takes its own along and no other.
    let mut other = window(&host, Surface::Workspace);
    let (mine, theirs) = (terminal(&mut rt), terminal(&mut other));
    assert_eq!(told(&mut other, "pwd", |line| line.ends_with("folder")), folder);
    host.close_window(id);
    drop(rt);
    until(&mut other, "the end of the closed window's shell", |_| !runs(mine));
    told(&mut other, "echo still=$$.", |line| line == format!("still={theirs}."));
    let mut rt = other;

    // A preview belongs to its folder: opening another one takes it away.
    choose(&mut rt, "workspace/file", "README.md");
    until(&mut rt, "the preview", |rt| node(rt, "workspace/preview-text").is_some());
    assert_eq!(value(&rt, "workspace/preview-text"), "# read me\n");
    let second = TempRoot::new("g8-workspace-second", BuildChannel::Dev);
    std::fs::create_dir_all(&second.path).unwrap();
    press(&mut rt, "workspace/close");
    until(&mut rt, "the closed folder", |rt| element(rt, "workspace/choose").is_some());
    until(&mut rt, "the end of the shell", |_| !runs(theirs));
    fill(&mut rt, "workspace/folder-input", second.path.to_str().unwrap());
    press(&mut rt, "workspace/open-folder");
    until(&mut rt, "the second folder", |rt| element(rt, "workspace/directory").is_some());
    let page = format!("{:?}", host.page(id_of(&rt)).unwrap());
    assert!(!page.contains("read me") && !page.contains(&folder), "nothing of the first folder is left: {page}");
    assert_eq!(host.job_error(id_of(&rt)), None);
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
    world.nothing_left_this_computer();
}

/// The preview authority of a folder whose files have a recorded digest. Production records none for
/// a file on disk, so this one stands in for it; the reader and its check are Production's.
struct Recorded {
    root: CanonicalDirectory,
    digest: Sha256Digest,
}

impl codepuppy_preview::Ports for Recorded {
    fn authorise(
        &self,
        resource: &PreviewResourceRef,
        fence: &EpochFence,
    ) -> Result<codepuppy_preview::AuthorisedResource, codepuppy_preview::DomainError> {
        let PreviewResourceRef::WorkspaceFile { relative_path, .. } = resource else {
            return Err(codepuppy_preview::DomainError::NotAuthorised);
        };
        Ok(codepuppy_preview::AuthorisedResource {
            fence: fence.clone(),
            location: Some(codepuppy_preview::ResolvedLocation {
                root: self.root.clone(),
                real_path: format!("{}/{relative_path}", self.root.as_str()),
            }),
            plan: codepuppy_preview::ReadPlan::Bytes {
                facts: codepuppy_preview::ContentFacts { name: relative_path.clone(), ..Default::default() },
                integrity: codepuppy_preview::ExpectedIntegrity {
                    total_bytes: None,
                    final_digest: Some(self.digest),
                    chunk_digests: Vec::new(),
                },
            },
        })
    }
}

/// AC-10: bytes that are not the recorded ones are never shown, and the window says why.
#[test]
fn the_preview_refuses_a_file_that_is_not_the_recorded_one() {
    let world = World::new("g8-digest");
    let report = world.folder.path.join("report.md");
    std::fs::write(&report, "the report").unwrap();
    let mut composed = world.compose();
    let recorded = Recorded { root: world.directory(), digest: Sha256Digest::hash_bytes(b"the report") };
    composed.environment.preview_authority = Some(Arc::new(recorded));
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, Surface::Workspace);
    until(&mut rt, "the file", |rt| offers(rt, "workspace/file", "report.md").is_some());
    choose(&mut rt, "workspace/file", "report.md");
    until(&mut rt, "the preview", |rt| node(rt, "workspace/preview-text").is_some());
    assert_eq!(value(&rt, "workspace/preview-text"), "the report");

    // The same length, one byte changed.
    std::fs::write(&report, "the rep0rt").unwrap();
    choose(&mut rt, "workspace/file", "report.md");
    until(&mut rt, "the refusal", |rt| element(rt, "workspace/preview-blocked").is_some());
    assert_eq!(says(&rt, "workspace/preview-blocked"), Some(Message::WorkspaceIntegrityMismatch.key()));
    assert!(!format!("{:?}", host.page(id_of(&rt)).unwrap()).contains("rep0rt"));
    world.nothing_left_this_computer();
}

// ── 5. customization ────────────────────────────────────────────────────────────────────────

const SEED: &str = "packages/ui-mac/resources/catalog-v2";

/// The catalog this build ships, as it is published: the documents with their real signatures and the
/// packages it has the ZIP of. Its payload.
fn publish_catalog(platform: &Platform) -> Value {
    let read = |file: &str| std::fs::read(packages::repo().join(SEED).join(file)).unwrap();
    let bundle: Value = serde_json::from_slice(&read("snapshot.json")).unwrap();
    let stable = &bundle["channels"]["stable"];
    let channel: Value = serde_json::from_str(stable["doc"]["body"].as_str().unwrap()).unwrap();
    let payload: Value = serde_json::from_str(stable["payload"]["body"].as_str().unwrap()).unwrap();
    let below = |url: &Value| url.as_str().unwrap().strip_prefix("https://codepuppy.cn/catalog/").unwrap().to_owned();
    let mut state = platform.state();
    let documents = [
        ("v2/channels/trust.json".to_owned(), &bundle["trust"]),
        ("v2/channels/advisories.json".to_owned(), &bundle["advisories"]),
        ("v2/channels/stable.json".to_owned(), &stable["doc"]),
        ("v2/channels/snapshot.json".to_owned(), &stable["snapshot"]),
        (below(&channel["target"]["url"]), &stable["payload"]),
    ];
    for (path, signed) in documents {
        state.catalog.insert(format!("{path}.sig"), signed["sig"].as_str().unwrap().into());
        state.catalog.insert(path, signed["body"].as_str().unwrap().into());
    }
    for package in payload["packages"].as_array().unwrap() {
        let address = below(&package["payloadUrl"]);
        let (folder, digest) = address.trim_start_matches("v2/packages/").split_once('/').unwrap();
        if let Ok(zip) = std::fs::read(packages::repo().join(format!("{SEED}/packages/{folder}-{digest}"))) {
            state.catalog.insert(address, zip);
        }
    }
    payload
}

/// The entries of the action list `key` on screen.
fn entries(rt: &Runtime<WindowShell>, key: &str) -> Vec<String> {
    match node(rt, key) {
        Some(Node::ActionList { entries, .. }) => entries,
        _ => Vec::new(),
    }
}

/// AC-14: what the signed catalog offers is installed, tried, switched off and taken away by presses.
/// A connector that was signed in to stays so when nobody uses it for a while; a plugin that takes the
/// engine down stays out until the user lets it back in.
#[test]
fn the_customization_entry_installs_signs_in_quarantines_and_removes() {
    let world = World::new("g8-customization");
    let payload = publish_catalog(&world.platform);
    let mut composed = world.compose();
    let services = composed.environment.customization.take().unwrap();
    let watched = Arc::new(Watched::over(services.launcher.clone().unwrap()));
    composed.environment.customization =
        Some(CustomizationServices { launcher: Some(watched.clone() as Arc<dyn ConnectorLauncher>), ..services });
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, Surface::Customization);
    press(&mut rt, "customization/tab-connectors");
    assert_eq!(world.platform.state().asked, [], "the catalog is asked for by the user");
    press(&mut rt, "customization/refresh");
    let offered = entries(&rt, "customization/catalog");
    assert!(offered.len() > 10, "{offered:?}");

    // A catalog whose signature does not fit is refused, and the last good one stays.
    let sequence = "v2/channels/stable.json";
    let good = world.platform.state().catalog[sequence].clone();
    let changed = String::from_utf8(good.clone()).unwrap().replace("\"sequence\": 10", "\"sequence\": 11");
    world.platform.state().catalog.insert(sequence.into(), changed.into());
    press(&mut rt, "customization/refresh");
    assert!(host.job_error(id_of(&rt)).is_some(), "the page says that the refresh failed");
    assert!(element(&rt, WINDOW_ERROR_KEY).is_some());
    assert_eq!(entries(&rt, "customization/catalog"), offered);
    world.platform.state().catalog.insert(sequence.into(), good);
    press(&mut rt, "customization/refresh");
    assert_eq!(host.job_error(id_of(&rt)), None);

    // The signed package with a connector: installed from its own ZIP, tried on the engine, switched
    // off and taken away.
    let video = pid("package:video");
    let state_of = |host: &DesktopHost, id: &PackageId| host.package_state(id, &InstallScope::Global);
    let status = |rt: &Runtime<WindowShell>| badge(rt, "customization/detail-status").unwrap();
    install_offered(&mut rt, "Audio and video", &video);
    assert_eq!(state_of(&host, &video), Some(PackageRuntimeState::PendingReload));
    world.engine.offers_local("codepuppy-video");
    press(&mut rt, "customization/detail-test");
    let healthy = Some(Message::CustomizationConnectorHealthy.key());
    assert_eq!((host.job_error(id_of(&rt)), says(&rt, "customization/notice")), (None, healthy));

    // Nobody uses it for longer than an idle connector is kept: the engine ends its transport, what
    // the user agreed to stays in the ledger, and the next use connects it anew.
    let (started, stopped) = (|| watched.started.load(SeqCst), || watched.stopped.load(SeqCst));
    let asked = |what: &str| world.engine.asked(&format!("POST /api/experimental/mcp/codepuppy-video/{what}"));
    let agreed = world.agreed();
    assert!(agreed.contains(video.as_str()), "{agreed}");
    world.clock.advance_millis(300_000);
    until(&mut rt, "the end of the idle connector", |rt| {
        world.clock.advance_millis(1_000);
        host_of(rt).poll_background();
        asked("disconnect") == 1
    });
    assert_eq!(world.engine.state().connectors["codepuppy-video"], "disabled");
    assert!(!watched.last().answers());
    assert_eq!((asked("connect"), world.agreed()), (1, agreed));
    until(&mut rt, "the connector to be let go of", |_| stopped() == 1);
    press(&mut rt, "customization/detail-test");
    assert_eq!((host.job_error(id_of(&rt)), says(&rt, "customization/notice")), (None, healthy));
    assert_eq!((asked("connect"), started()), (2, 2), "the next use connected it once more");
    press(&mut rt, "customization/detail-enabled");
    assert_eq!(status(&rt), Message::CustomizationStatusDisabled.key());
    press(&mut rt, "customization/detail-uninstall");
    assert_eq!((host.job_error(id_of(&rt)), state_of(&host, &video)), (None, None));

    // The one signed connector that wants a sign-in is published without a copy in this build, so its
    // definition goes into the ledger directly. The rest is the user's: signed in on the engine, tried.
    let supabase = pid("package:supabase");
    host.install_package(&connector_of(&payload, &supabase)).unwrap();
    refresh(&mut rt);
    choose(&mut rt, "customization/installed-item", supabase.as_str());
    assert_eq!(status(&rt), Message::CustomizationNeedsAuth.key());
    press(&mut rt, "customization/detail-authorize");
    assert_eq!(host.job_error(id_of(&rt)), None);
    assert_eq!(world.browser.opened(), ["https://supabase.example.test/authorize?state=s"]);
    assert_eq!(status(&rt), Message::CustomizationStatusPendingReload.key());
    press(&mut rt, "customization/detail-test");
    assert_eq!((host.job_error(id_of(&rt)), says(&rt, "customization/notice")), (None, healthy));

    // Nobody uses it for longer than an idle connector is kept: it goes, the sign-in stays, and the
    // next test starts it again without one.
    until(&mut rt, "the end of the removed connector", |_| stopped() == 2);
    assert_eq!(started(), 3);
    world.clock.advance_millis(300_000);
    until(&mut rt, "the end of the idle connector", |rt| {
        world.clock.advance_millis(1_000);
        host_of(rt).poll_background();
        stopped() == 3
    });
    assert_eq!(world.engine.asked("POST /api/experimental/mcp/supabase/disconnect"), 0, "that would sign it out");
    assert_eq!(status(&rt), Message::CustomizationStatusPendingReload.key(), "never back to the sign-in");
    assert!(element(&rt, "customization/detail-authorize").is_none());
    press(&mut rt, "customization/detail-test");
    assert_eq!((host.job_error(id_of(&rt)), says(&rt, "customization/notice")), (None, healthy));
    assert_eq!(started(), 4, "the next use started it once more");
    assert_eq!(world.browser.opened().len(), 1, "nobody had to sign in again");

    // A plugin takes the engine down while it loads: it is not loaded again until the user lets it,
    // which outlives a cold start, as the tombstone of the first package does.
    let guard = host_code("guard");
    let guard_id = pid(guard["id"].as_str().unwrap());
    install_plugin(&world, &host, &guard);
    let answers = host.sidecar_answers();
    let begin = |generation: u64| {
        let load = SidecarInbound::HostCodeBegin(HostCodeBeginRequest {
            request_id: HostCodeRequestId::new("load").unwrap(),
            package_id: guard_id.clone(),
            scope_key: String::new(),
            entry_id: PLUGIN_ENTRY.into(),
            directory: world.directory(),
            digest: HostCodeDigest::Pinned { runtime_digest: Sha256Digest::hash_bytes(b"guard runtime") },
        });
        let epoch = host.account_snapshot().unwrap().epoch;
        let engine = AskingEngine { generation: EngineGeneration::new(generation), account_epoch: epoch, fence: None };
        match answers.answer(&engine, &load) {
            Some(HostReply::HostCodeBegin(reply)) => reply,
            other => panic!("{other:?}"),
        }
    };
    let first = begin(11);
    assert!(matches!(first, HostCodeBeginReply::Admitted(_)), "{first:?}");
    answers.engine_broke(EngineGeneration::new(11), TripReason::SidecarUnexpectedExit);
    refresh(&mut rt);
    assert!(matches!(state_of(&host, &guard_id), Some(PackageRuntimeState::Quarantined(_))));
    assert_eq!(begin(12), HostCodeBeginReply::Refused(HostCodeError::Quarantined));
    host.shutdown(PATIENCE);
    drop((rt, answers, host));

    let host = world.start();
    let mut rt = window(&host, Surface::Customization);
    assert!(host.package_tombstoned(&video).unwrap(), "what the user removed is not brought back");
    assert_eq!(state_of(&host, &video), None);
    assert_eq!(state_of(&host, &supabase), Some(PackageRuntimeState::PendingReload), "still signed in");
    assert!(element(&rt, "customization/quarantined").is_some());
    press(&mut rt, "customization/tab-packages");
    choose(&mut rt, "customization/installed-item", guard_id.as_str());
    assert_eq!(status(&rt), Message::CustomizationQuarantined.key());
    press(&mut rt, "customization/detail-reset");
    assert_eq!(state_of(&host, &guard_id), Some(PackageRuntimeState::PendingReload));
    assert!(element(&rt, "customization/quarantined").is_none());
    assert_eq!(host.job_error(id_of(&rt)), None);
    world.nothing_left_this_computer();
}

/// Installs `plugin` with the user's consent, and its runtime where the published snapshot has an
/// engine load it from.
fn install_plugin(world: &World, host: &DesktopHost, plugin: &Value) {
    host.install_package(&install(plugin, false, true)).unwrap();
    let snapshot = std::fs::read(world.root.compose().runtime_snapshot.path()).unwrap();
    let snapshot: Value = serde_json::from_slice(&snapshot).unwrap();
    let packages = snapshot["packages"].as_array().unwrap();
    let installed = packages.iter().find(|package| package["packageId"] == plugin["id"]).unwrap();
    let load_target = Path::new(installed["entries"][0]["hostCode"]["loadTarget"].as_str().unwrap());
    std::fs::create_dir_all(load_target).unwrap();
    std::fs::write(load_target.join("server.mjs"), "export default async () => ({})").unwrap();
}

/// The connector launcher of Production, which counts what it starts and what is ended.
struct Watched {
    launcher: Arc<dyn ConnectorLauncher>,
    started: AtomicUsize,
    stopped: Arc<AtomicUsize>,
    last: Mutex<Option<Arc<dyn ConnectorInstance>>>,
}

struct WatchedConnector {
    connector: Arc<dyn ConnectorInstance>,
    stopped: Arc<AtomicUsize>,
}

impl Watched {
    fn over(launcher: Arc<dyn ConnectorLauncher>) -> Watched {
        Watched { launcher, started: AtomicUsize::new(0), stopped: Arc::default(), last: Mutex::default() }
    }

    /// The connector that was started last.
    fn last(&self) -> Arc<dyn ConnectorInstance> {
        self.last.lock().unwrap().clone().expect("a connector was started")
    }
}

impl ConnectorLauncher for Watched {
    fn launch(
        &self,
        launch: &ConnectorLaunch,
        start: &StartContext,
    ) -> Result<Arc<dyn ConnectorInstance>, StartFailure> {
        let connector = self.launcher.launch(launch, start)?;
        self.started.fetch_add(1, SeqCst);
        *self.last.lock().unwrap() = Some(Arc::clone(&connector));
        Ok(Arc::new(WatchedConnector { connector, stopped: Arc::clone(&self.stopped) }))
    }
}

impl ConnectorInstance for WatchedConnector {
    fn answers(&self) -> bool {
        self.connector.answers()
    }

    fn stop(&self, within_ms: u32) -> StopReport {
        self.stopped.fetch_add(1, SeqCst);
        self.connector.stop(within_ms)
    }
}

/// The published connector of the package `id`, as the materializer hands it to the host.
fn connector_of(payload: &Value, id: &PackageId) -> PackageInstall {
    let packages = payload["packages"].as_array().unwrap();
    let published = packages.iter().find(|package| package["id"] == id.as_str()).unwrap();
    let entries = published["manifest"]["entries"].as_array().unwrap();
    let mut connector = entries.iter().find(|entry| entry["kind"] == "mcp").unwrap().clone();
    connector["sourcePath"] = json!("README.md");
    let mut definition = packages::bare("supabase");
    definition["id"] = json!(id.as_str());
    definition["tree"].as_array_mut().unwrap().push(packages::file_node("README.md", b"supabase"));
    packages::reseal(&mut definition);
    let mut installed = install(&definition, false, false);
    definition["entries"] = json!([connector]);
    installed.manifest_json = definition.to_string();
    installed.manifest_digest = Sha256Digest::hash_bytes(packages::canonical(&definition).as_bytes());
    installed.components.push(ComponentRecord {
        kind: LedgerComponentKind::Mcp,
        name: connector["sourceName"].as_str().unwrap().to_owned(),
        entry_id: connector["id"].as_str().unwrap().to_owned(),
        component_digest: Sha256Digest::hash_bytes(connector.to_string().as_bytes()),
        enabled: true,
        policy_resources_json: None,
        runtime: None,
    });
    installed
}

/// Installs the package the catalog on screen offers as `name`, and selects it.
fn install_offered(rt: &mut Runtime<WindowShell>, name: &str, id: &PackageId) {
    let offered = entries(rt, "customization/catalog");
    let at = offered.iter().position(|offer| offer == name).unwrap_or_else(|| panic!("{name}: {offered:?}"));
    press(rt, &action_list_key("customization/catalog", at, "install"));
    choose(rt, "customization/installed-item", id.as_str());
}

// ── 6. automation ───────────────────────────────────────────────────────────────────────────

/// A task that is due every hour from now on.
fn hourly(world: &World, id: &str, prompt: &str) -> AutomationTask {
    AutomationTask {
        id: AutomationId::new(id).unwrap(),
        name: id.to_owned(),
        prompt: prompt.to_owned(),
        enabled: true,
        schedule: ScheduleSpec::Interval { every_minutes: 60 },
        overlap: OverlapPolicy::Skip,
        catch_up: CatchUpPolicy::SkipMissed,
        anchor: world.clock.now_utc(),
        next_due: None,
        queued: None,
    }
}

/// The runs the ledger knows, oldest first.
fn runs_of(host: &DesktopHost) -> Vec<RunRecord> {
    host.automation_snapshot().expect("the ledger can be read").runs
}

/// Keeps the schedule going without a window until `done`, as the application's own loop does.
#[track_caller]
fn keep_going(world: &World, host: &DesktopHost, what: &str, done: impl Fn(&DesktopHost) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done(host) {
        assert!(Instant::now() < deadline, "{what} did not happen: {:?}", runs_of(host));
        host.poll_background();
        host.on_system_wake();
        world.clock.advance_millis(100);
        thread::sleep(Duration::from_millis(2));
    }
}

/// Whether the run `at` in the ledger is over and has a report.
fn has_ended(host: &DesktopHost, at: usize) -> bool {
    matches!(runs_of(host).get(at), Some(RunRecord { phase: RunPhase::Succeeded { .. }, .. }))
}

/// AC-06, AC-11: a task that is due runs without a window, once however often the system wakes the
/// application; one started from a window goes on when the window closes; one whose start got no
/// answer is found again after a restart; and its report and cloud task are looked at without
/// running anything.
#[test]
fn the_automation_entry_runs_each_slot_once_with_and_without_a_window() {
    let world = World::new("g8-automation");
    let host = world.start();
    let mut rt = window(&host, Surface::Account);
    sign_in(&world, &mut rt, "account/sign-in", "acct_r");
    host.upsert_automation(hourly(&world, "brief", "写一份晨报")).unwrap();
    host.shutdown(PATIENCE);
    drop((rt, host));

    // An hour later the operating system starts the application for its schedule, without a window.
    world.clock.advance_millis(3_600_000);
    let host = world.start();
    let plan = BackgroundPlan { id: String::from("automations"), revision: 1 };
    let sent = || world.engine.prompts_of("写一份晨报");
    assert_eq!(host.run_background_schedule(&plan, || sent() > 0), BackgroundResume::Resumed);
    assert_eq!(host.resume_background_schedule(&plan), BackgroundResume::AlreadyResumed);
    let session = world.engine.session_of("写一份晨报");
    keep_going(&world, &host, "the turn", |_| world.engine.is_running(&session));
    for _ in 0..3 {
        host.on_system_wake();
        host.flush_background();
    }
    assert_eq!((sent(), runs_of(&host).len()), (1, 1), "one slot, one run");
    assert_eq!(world.engine.starts_for(EnginePurpose::Interactive), 0, "no window's engine was needed");
    world.engine.say(&session, "今天有三件事");
    world.engine.end_turn(&session);
    keep_going(&world, &host, "the end of the run", |host| has_ended(host, 0));

    // A window comes up and shows its report. The engine of the runs is only read, and only once.
    let mut rt = window(&host, Surface::Automations);
    choose(&mut rt, "automation/task", "brief");
    let last_run = |rt: &Runtime<WindowShell>| badge(rt, "automation/last-run");
    assert_eq!(last_run(&rt), Some(Message::AutomationRunSucceeded.key()));
    let served = || world.engine.state().served.clone();
    let before = served().len();
    press(&mut rt, "automation/view-report");
    until(&mut rt, "the report", |rt| host_of(rt).preview_pane(id_of(rt)).is_some());
    go(&mut rt, Surface::Workspace);
    assert_eq!(value(&rt, "workspace/preview-text"), "今天有三件事");
    let read = served().split_off(before);
    assert!(read.iter().all(|line| line.starts_with("GET ")), "a report is only read: {read:?}");
    let before = served().len();
    go(&mut rt, Surface::Automations);
    press(&mut rt, "automation/view-report");
    go(&mut rt, Surface::Workspace);
    assert_eq!(value(&rt, "workspace/preview-text"), "今天有三件事");
    assert_eq!(served().split_off(before), Vec::<String>::new(), "opening it again asks the engine nothing");

    // The user runs it now, its engine starts a cloud task, and the window closes in the middle. The
    // run belongs to the application: it goes on and ends without a window, once its task has ended.
    go(&mut rt, Surface::Automations);
    press(&mut rt, "automation/run-now");
    until(&mut rt, "the run", |rt| sent() == 2 && runs_of(host_of(rt)).len() == 2);
    let session = runs_of(&host)[1].staged.session_id.as_str().to_owned();
    until(&mut rt, "the turn", |_| world.engine.is_running(&session));
    let epoch = host.account_snapshot().unwrap().epoch;
    let review = r#"{"kind":"code-review"}"#;
    let reply = cloud_tool(&host.sidecar_answers(), epoch, &session, CloudCallTool::CloudDispatch, review);
    assert!(matches!(reply, CloudCallReply::Succeeded { ok: true, .. }), "{reply:?}");
    let job = "job_acct_r_1";
    host.on_system_wake();
    until(&mut rt, "the cloud task", |rt| text_of(rt, "automation/cloud-0-job").is_some());
    assert!(text_of(&rt, "automation/cloud-0-job").unwrap().starts_with(job));
    let closed = id_of(&rt);
    host.close_window(closed);
    drop(rt);
    assert!(host.window(closed).is_none(), "no window is left");
    world.engine.say(&session, "评审完成");
    world.engine.end_turn(&session);
    for _ in 0..3 {
        host.on_system_wake();
        host.flush_background();
    }
    assert!(matches!(runs_of(&host)[1].phase, RunPhase::Running { .. }), "its turn is over, its cloud task is not");
    world.platform.state().jobs.insert(job.to_owned(), json!("completed"));
    keep_going(&world, &host, "the end of the run", |host| has_ended(host, 1));
    let mut rt = window(&host, Surface::Automations);
    choose(&mut rt, "automation/task", "brief");
    assert_eq!(badge(&rt, "automation/cloud-0-status"), Some(Message::AutomationRunSucceeded.key()));
    assert_eq!(world.platform.state().dispatched.len(), 1);

    // The engine takes the next one, and its answer is lost before the application ends. The next
    // start finds that very run by its own id and lets it go on; nothing is sent again.
    world.engine.state().lose_next_answer = true;
    press(&mut rt, "automation/run-now");
    until(&mut rt, "the run", |rt| sent() == 3 && runs_of(host_of(rt)).len() == 3);
    let lost = runs_of(&host)[2].clone();
    host.shutdown(PATIENCE);
    drop((rt, host));
    let host = world.start();
    let mut rt = window(&host, Surface::Automations);
    let session = lost.staged.session_id.as_str();
    keep_going(&world, &host, "the run that was found", |_| world.engine.is_running(session));
    world.engine.end_turn(session);
    keep_going(&world, &host, "the end of the run", |host| has_ended(host, 2));
    let runs = runs_of(&host);
    assert_eq!((runs.len(), sent()), (3, 3), "every run was sent once: {runs:?}");
    assert_eq!((&runs[2].run_id, &runs[2].staged), (&lost.run_id, &lost.staged));
    choose(&mut rt, "automation/task", "brief");
    assert_eq!(last_run(&rt), Some(Message::AutomationRunSucceeded.key()));
    world.nothing_left_this_computer();
}

// ── 7. settings, and what every page owes its user ──────────────────────────────────────────

/// Clicks into `field` and removes what it holds.
fn empty(rt: &mut Runtime<WindowShell>, field: &str) {
    press(rt, field);
    for _ in value(rt, field).chars() {
        key(rt, Key::Backspace, Mods::NONE);
    }
    assert_eq!(value(rt, field), "");
}

/// AC-04, AC-05, AC-06, AC-15: two windows change neighbouring fields at the same moment and both
/// changes last; the two kinds of engine each keep their own copy of what the capability editor saves;
/// and the reset of all data ends every terminal and leaves a first run.
#[test]
fn the_settings_entry_keeps_every_windows_edit_and_a_reset_leaves_nothing_running() {
    let world = World::new("g8-settings");
    let mut composed = world.compose();
    let terminals = composed.environment.pty.take().unwrap();
    composed.environment.pty = Some(Arc::new(PlainShells(terminals)));
    let composition = composed.composition.clone();
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let (mut rt, mut other) = (window(&host, Surface::Settings), window(&host, Surface::Settings));
    for rt in [&mut rt, &mut other] {
        press(rt, "settings/tab-appearance");
    }

    // Both edit the same group while neither has seen the other's change.
    empty(&mut rt, "settings/font-sans");
    compose(&mut rt, "settings/font-sans", "song ti", "宋体");
    press_only(&mut rt, "settings/fonts-apply");
    type_font_size(&mut other, 17);
    press_only(&mut rt, "settings/tab-general");
    press_only(&mut rt, "settings/followup-steer");
    for rt in [&mut rt, &mut other] {
        refresh(rt);
        assert_eq!(host.presented(id_of(rt)).unwrap().font_size, 17);
    }
    let saved = |host: &DesktopHost| {
        let ui = host.settings_snapshot().ui.unwrap().value;
        (ui.appearance.sans, ui.appearance.font_size, ui.general.followup)
    };
    let expected = (String::from("宋体"), 17, PromptDelivery::Steer);
    assert_eq!(saved(&host), expected);
    host.shutdown(PATIENCE);
    drop((rt, other, host));

    // A cold start shows them again.
    let mut composed = world.compose();
    let terminals = composed.environment.pty.take().unwrap();
    composed.environment.pty = Some(Arc::new(PlainShells(terminals)));
    let host = composed.desktop_host(world.config(Some(world.directory())));
    let (mut rt, mut other) = (window(&host, Surface::Settings), window(&host, Surface::Workspace));
    assert_eq!(saved(&host), expected);
    press(&mut rt, "settings/tab-appearance");
    assert_eq!(value(&rt, "settings/font-sans"), "宋体");

    // The capability document, typed on the page. An engine takes a copy when it starts: each purpose
    // its own, and neither ever that of the other.
    let kept = |purpose| std::fs::read_to_string(composition.engine_config.last_good_path(purpose)).unwrap_or_default();
    let project = |purpose| composition.project_engine_config(purpose).outcome;
    let server = |name: &str| {
        let servers = json!({ name: { "type": "remote", "url": format!("https://{name}.example.test") } });
        json!({ "mcp": { "servers": servers } }).to_string()
    };
    press(&mut rt, "settings/tab-permissions");
    let write = |rt: &mut Runtime<WindowShell>, text: &str| {
        empty(rt, "settings/capability-text");
        type_text(rt, text);
        press(rt, "settings/capability-save");
        assert_eq!(host.job_error(id_of(rt)), None);
    };
    write(&mut rt, &server("docs"));
    assert_eq!(project(EnginePurpose::Interactive), ProjectionOutcome::Written);
    assert_eq!(kept(EnginePurpose::Automation), "", "the other one has not started");
    write(&mut rt, &server("search"));
    assert_eq!(project(EnginePurpose::Automation), ProjectionOutcome::Written);
    assert!(kept(EnginePurpose::Automation).contains("search.example.test"));
    let interactive = kept(EnginePurpose::Interactive);
    assert!(interactive.contains("docs.example.test") && !interactive.contains("search.example.test"), "{interactive}");
    std::fs::write(composition.layout.path(LayoutKey::Config), "{ \"mcp\": ").unwrap();
    for (purpose, own) in [(EnginePurpose::Interactive, "docs"), (EnginePurpose::Automation, "search")] {
        assert!(matches!(project(purpose), ProjectionOutcome::KeptLastGood { .. }), "{purpose:?}");
        assert!(kept(purpose).contains(&format!("{own}.example.test")), "{purpose:?} keeps its own");
    }

    // Two windows have a terminal each. The reset runs behind the page, ends both, and every window
    // shows a first run.
    let second = terminal(&mut other);
    go(&mut rt, Surface::Workspace);
    let first = terminal(&mut rt);
    assert!(runs(first) && runs(second));
    go(&mut rt, Surface::Settings);
    press(&mut rt, "settings/tab-general");
    press_only(&mut rt, "settings/clear-data");
    until(&mut rt, "the reset", |rt| matches!(host_of(rt).clear_phase(), ClearPhase::Completed { .. }));
    assert!(!runs(first) && !runs(second), "no terminal is left");
    refresh(&mut other);
    assert_eq!(host.presented(id_of(&other)).unwrap().font_size, 14);
    assert!(!composition.layout.path(LayoutKey::Settings).exists());
    assert_eq!((host.job_error(id_of(&rt)), host.job_error(id_of(&other))), (None, None));
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
    world.nothing_left_this_computer();
}

/// AC-05: Chinese goes in through the input method. What is being composed is shown and is not part of
/// the text; the choice is; a composition that is given up leaves nothing behind.
#[test]
fn chinese_is_composed_chosen_given_up_and_sent_as_it_was_written() {
    let world = World::new("g8-input-method");
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    ready_to_chat(&world, &mut rt, "acct_i");
    let composing = |rt: &Runtime<WindowShell>| match node(rt, COMPOSER) {
        Some(Node::Textbox { preedit, .. }) => preedit,
        other => panic!("{other:?}"),
    };
    press(&mut rt, COMPOSER);
    ime(&mut rt, Ime::Preedit("qing zheng li".into(), Some((13, 13)), Vec::new()));
    assert_eq!(composing(&rt).as_deref(), Some("qing zheng li"), "it is shown while it is composed");
    assert_eq!(host.draft(id_of(&rt)), "", "and is no text yet");
    assert_eq!(a11y_node(&rt, COMPOSER).unwrap().value().unwrap_or_default(), "");
    ime(&mut rt, Ime::Commit("请整理".into()));
    assert_eq!((composing(&rt), value(&rt, COMPOSER)), (None, "请整理".into()));

    // Given up: the composition goes, the text stays.
    ime(&mut rt, Ime::Preedit("ji yao".into(), Some((6, 6)), Vec::new()));
    ime(&mut rt, Ime::Preedit(String::new(), None, Vec::new()));
    assert_eq!((composing(&rt), value(&rt, COMPOSER)), (None, "请整理".into()));
    ime(&mut rt, Ime::Commit("纪要吧".into()));
    // One press of Backspace takes one whole character.
    key(&mut rt, Key::Backspace, Mods::NONE);
    assert_eq!(value(&rt, COMPOSER), "请整理纪要");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the turn", |_| world.engine.prompts_of("请整理纪要") == 1);
    let session = world.engine.session_of("请整理纪要");
    world.engine.say(&session, "好的，马上开始");
    until(&mut rt, "the answer", |rt| shows(rt, "好的，马上开始") && shows(rt, "请整理纪要"));
    world.nothing_left_this_computer();
}

/// AC-04, AC-05: every page is reached with the keyboard alone, in a light and in a dark system, and a
/// screen reader hears a role and a name for everything it can operate.
#[test]
fn every_page_is_operated_by_keyboard_and_named_for_a_screen_reader() {
    let world = World::new("g8-keyboard");
    let host = world.start();
    let mut drawn_as = Vec::new();
    for dark in [false, true] {
        let mut rt = host.open_window(Surface::Account).headless(VIEWPORT, Env::new(dark, 2.0));
        rt.frame(0.0);
        assert_eq!(host.presented(id_of(&rt)).unwrap().system_dark, dark);
        let mut pages = Vec::new();
        for surface in Surface::ALL {
            // The arrows move among the pages and open none; the space bar does.
            let selected = host.window(id_of(&rt)).unwrap().surface.tab_key();
            tab_to(&mut rt, selected);
            for _ in Surface::ALL {
                if focused(&rt).as_deref() == Some(surface.tab_key()) {
                    break;
                }
                key(&mut rt, Key::Right, Mods::NONE);
            }
            type_text(&mut rt, " ");
            assert_eq!(host.window(id_of(&rt)).unwrap().surface, surface, "the arrows lead to it");
            let tab = a11y_node(&rt, surface.tab_key()).unwrap();
            assert_eq!((tab.role(), tab.is_selected()), (A11yRole::Tab, Some(true)), "{surface:?}");
            assert!(tab.label().is_some_and(|label| !label.trim().is_empty()), "{surface:?} has no label");
            assert_accessible(&rt);
            pages.push(rendered(&rt));
        }
        // A switch and a field of a page, by the keyboard.
        go(&mut rt, Surface::Settings);
        press(&mut rt, "settings/tab-appearance");
        tab_to(&mut rt, "settings/font-size");
        let field = a11y_node(&rt, "settings/font-size").unwrap();
        assert_eq!((field.label(), field.value()), (Some("Font size"), Some("14")));
        assert_eq!(element(&rt, "settings/font-size").unwrap().role, "textbox");
        tab_to(&mut rt, "settings/theme-option#0");
        key(&mut rt, Key::Down, Mods::NONE);
        key(&mut rt, Key::Enter, Mods::NONE);
        assert_eq!(host.window(id_of(&rt)).unwrap().theme, ThemeChoice::Light);
        host.close_window(id_of(&rt));
        drawn_as.push(pages);
    }
    assert_eq!(drawn_as[0], drawn_as[1], "the theme changes colours, not what is there");
}

/// AC-06: two windows of one application share the account and nothing else: page, draft, folder and
/// what they opened are their own, and closing one takes nothing from the other.
#[test]
fn two_windows_share_the_account_and_keep_everything_else_apart() {
    let world = World::new("g8-windows");
    let host = world.start();
    let mut rt = host.open_window(Surface::Account).headless(VIEWPORT, Env::new(false, 2.0));
    let mut other = host.open_window(Surface::Models).headless(VIEWPORT, Env::new(true, 2.0));
    for rt in [&mut rt, &mut other] {
        rt.frame(0.0);
        refresh(rt);
    }
    ready_to_chat(&world, &mut rt, "acct_w");
    go(&mut other, Surface::Account);
    assert_eq!(value(&other, "account/balance"), yuan(100_000), "one sign-in serves both");
    go(&mut other, Surface::Conversation);
    fill(&mut rt, COMPOSER, "from the first");
    fill(&mut other, COMPOSER, "from the second");
    assert_eq!([value(&rt, COMPOSER), value(&other, COMPOSER)], ["from the first", "from the second"]);
    press(&mut rt, "conversation/send");
    until(&mut rt, "the turn", |_| world.engine.prompts_of("from the first") == 1);
    refresh(&mut other);
    assert_eq!(value(&other, COMPOSER), "from the second", "a send takes only its own draft");
    assert!(node(&other, "conversation/stop").is_none(), "nor does the other window stand in that chat");
    let session = world.engine.session_of("from the first");
    host.close_window(id_of(&rt));
    drop(rt);
    refresh(&mut other);
    assert_eq!(value(&other, COMPOSER), "from the second");
    // It chose no model yet, which the chat says instead of doing nothing.
    press(&mut other, "conversation/send");
    assert!(element(&other, WINDOW_ERROR_KEY).is_some());
    assert_eq!(world.engine.prompts_of("from the second"), 0);
    go(&mut other, Surface::Models);
    press(&mut other, "models/picker");
    choose(&mut other, "models/picker-option-platform", "DeepSeek V4 Pro");
    go(&mut other, Surface::Conversation);
    assert!(element(&other, WINDOW_ERROR_KEY).is_none());
    press(&mut other, "conversation/send");
    until(&mut other, "its own turn", |_| world.engine.prompts_of("from the second") == 1);
    assert_ne!(world.engine.session_of("from the second"), session, "it is another chat");
    world.nothing_left_this_computer();
}

/// AC-01, AC-13, AC-14: what goes wrong outside is said in the window that asked, nothing the user
/// made is lost, and the same press works once the cause is gone.
#[test]
fn every_failure_is_said_in_its_window_and_the_next_press_can_succeed() {
    let world = World::new("g8-faults");
    publish_catalog(&world.platform);
    let host = world.start();
    let mut rt = window(&host, Surface::Customization);
    let other = window(&host, Surface::Customization);
    let alert = |rt: &Runtime<WindowShell>| element(rt, WINDOW_ERROR_KEY).is_some();

    world.platform.state().offline = true;
    press(&mut rt, "customization/tab-connectors");
    press(&mut rt, "customization/refresh");
    assert!(alert(&rt) && host.job_error(id_of(&rt)).is_some(), "no catalog could be had");
    assert_eq!(host.job_error(id_of(&other)), None, "the window that did not ask hears nothing");
    world.platform.state().offline = false;
    press(&mut rt, "customization/refresh");
    assert_eq!(host.job_error(id_of(&rt)), None);
    assert!(!alert(&rt) && !entries(&rt, "customization/catalog").is_empty());

    // The engine does not come up. The prompt stays typed, and goes out once with the next press.
    ready_to_chat(&world, &mut rt, "acct_f");
    world.engine.crash();
    world.engine.state().broken = true;
    fill(&mut rt, COMPOSER, "try this");
    press(&mut rt, "conversation/send");
    until(&mut rt, "the failure", alert);
    assert_eq!((value(&rt, COMPOSER).as_str(), world.engine.prompts_of("try this")), ("try this", 0));
    world.engine.state().broken = false;
    press(&mut rt, "conversation/send");
    until(&mut rt, "the turn", |_| world.engine.prompts_of("try this") == 1);
    refresh(&mut rt);
    assert_eq!((value(&rt, COMPOSER), alert(&rt)), (String::new(), false));
    world.nothing_left_this_computer();
}

// ── HC-05: one user, one data root, from the first start to a scheduled run ─────────────────

/// HC-05: an endpoint of the user's own, a package, a project, a prompt, its approval, a stop, a restart
/// and a task that is due, in one go. What the desktop calls a thing is what the other side calls it,
/// so each step can be followed across the restart, and a failure on the way is said where it happened.
#[test]
fn one_user_goes_from_the_first_start_to_a_scheduled_run() {
    let world = World::new("g8-journey");
    publish_catalog(&world.platform);
    repository(&world.folder.path, &[("README.md", "# project\n")]);
    let folder = world.directory().as_str().to_owned();
    let host = world.compose().desktop_host(world.config(None));
    let mut rt = window(&host, Surface::Models);

    // The endpoint, and the model of it that the chat runs on. Nobody is signed in.
    press(&mut rt, "models/picker");
    press(&mut rt, "models/custom-add");
    for (field, text) in [
        ("models/custom-id", "my-lab"),
        ("models/custom-url", "https://lab.example.test/v1"),
        ("models/custom-model", "lab-large"),
        ("models/custom-key", "sk-g8-journey"),
    ] {
        fill(&mut rt, field, text);
    }
    compose(&mut rt, "models/custom-name", "shi yan shi", "实验室");
    press(&mut rt, "models/custom-save");
    until(&mut rt, "the model of the endpoint", |rt| offers(rt, "models/picker-option-custom", "lab-large").is_some());
    choose(&mut rt, "models/picker-option-custom", "lab-large");

    // The first try at the catalog fails, which the window says; the second one brings the package.
    go(&mut rt, Surface::Customization);
    press(&mut rt, "customization/tab-connectors");
    world.platform.state().offline = true;
    press(&mut rt, "customization/refresh");
    assert!(element(&rt, WINDOW_ERROR_KEY).is_some());
    world.platform.state().offline = false;
    press(&mut rt, "customization/refresh");
    assert!(element(&rt, WINDOW_ERROR_KEY).is_none());
    let video = pid("package:video");
    install_offered(&mut rt, "Audio and video", &video);
    assert!(host.package_state(&video, &InstallScope::Global).is_some());

    // The project, a prompt in it, and the permission its turn asks for.
    go(&mut rt, Surface::Workspace);
    fill(&mut rt, "workspace/folder-input", &folder);
    press(&mut rt, "workspace/choose");
    until(&mut rt, "the folder", |rt| offers(rt, "workspace/file", "README.md").is_some());
    go(&mut rt, Surface::Conversation);
    let session = send(&world, &mut rt, "检查这个项目");
    {
        let engine = world.engine.state();
        assert_eq!(engine.chats[&session].location["directory"], json!(folder), "it works in the project");
        assert_eq!(engine.chats[&session].model, json!({ "id": "lab-large", "providerID": "my-lab" }));
    }
    let chat = host.chat(id_of(&rt)).unwrap();
    assert_eq!(chat.session.as_ref().map(SessionId::as_str), Some(session.as_str()), "both sides name the chat alike");
    world.engine.ask(&session, "per_journey", "bash", &["cargo test"]);
    until(&mut rt, "the card", |rt| element(rt, &card("allow-once")).is_some());
    press(&mut rt, &card("allow-once"));
    let decisions: Vec<String> = world.engine.answers_to("per_journey").into_iter().map(|(said, _)| said).collect();
    assert_eq!(decisions, ["once"], "the answer names the request it is for");
    world.engine.say(&session, "发现一处问题");
    until(&mut rt, "the answer", |rt| shows(rt, "发现一处问题"));
    press(&mut rt, "conversation/stop");
    until(&mut rt, "the stop", |rt| node(rt, "conversation/stop").is_none());
    assert!(!world.engine.is_running(&session));
    host.upsert_automation(hourly(&world, "patrol", "巡检项目")).unwrap();
    host.shutdown(PATIENCE);
    drop((rt, host));

    // An hour later the application starts again: everything is where it was, the chat is read back
    // from the engine and not sent again, and the task that is due runs under its own id.
    world.clock.advance_millis(3_600_000);
    let host = world.start();
    let mut rt = window(&host, Surface::Conversation);
    assert!(host.package_state(&video, &InstallScope::Global).is_some());
    host.ingest_deep_link(&format!("codepuppy://chat?session={session}")).unwrap();
    until(&mut rt, "the chat", |rt| shows(rt, "检查这个项目") && shows(rt, "发现一处问题"));
    until(&mut rt, "the task", |rt| world.engine.prompts_of("巡检项目") == 1 && !runs_of(host_of(rt)).is_empty());
    let run = runs_of(&host)[0].clone();
    let posted = world.engine.state().posted.last().unwrap().clone();
    assert_eq!(posted["metadata"]["codepuppyAutomationRunId"], json!(run.run_id.as_str()));
    assert_eq!(world.engine.session_of("巡检项目"), run.staged.session_id.as_str());
    until(&mut rt, "its turn", |_| world.engine.is_running(run.staged.session_id.as_str()));
    world.engine.say(run.staged.session_id.as_str(), "一切正常");
    world.engine.end_turn(run.staged.session_id.as_str());
    keep_going(&world, &host, "the end of the run", |host| has_ended(host, 0));
    go(&mut rt, Surface::Automations);
    choose(&mut rt, "automation/task", "patrol");
    assert_eq!(badge(&rt, "automation/last-run"), Some(Message::AutomationRunSucceeded.key()));
    assert_eq!((world.engine.prompts_of("检查这个项目"), runs_of(&host).len()), (1, 1), "nothing ran twice");
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
    world.nothing_left_this_computer();
}

// ── the engine's own process ────────────────────────────────────────────────────────────────

/// A plugin that asks for the installed items of one kind gets those only. The question goes through
/// the pipe of a real engine process, whose envelope has a `kind` of its own.
#[test]
fn an_engine_process_that_asks_for_one_kind_of_item_gets_no_other() {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let node = std::env::split_paths(&path).map(|folder| folder.join("node")).find(|file| file.is_file());
    let node = node.expect("the live test needs `node` on PATH");
    let world = World::new("g8-kinds");
    write_engine_models(&world.root.compose(), &[(BYOK, "deepseek-chat")]);
    let folder = std::fs::canonicalize(&world.folder.path).unwrap();
    let guard = host_code("guard");
    let ask = |id: u32, kind: &str| json!({ "type": "codepuppy.hub.status.request", "id": id, "directory": folder, "kind": kind });
    let questions = json!([ask(1, "opencode-plugin"), ask(2, "mcp")]);

    // The server that speaks the engine's protocol, which asks before it says that it is ready.
    let script = include_str!("../../crates/codepuppy-engine/src/managed/fixtures/protocol-engine.mjs");
    let ready = r#"port.postMessage({ type: "ready", prewarmOutcome: "ready", prewarmMs: 1 })"#;
    assert_eq!(script.matches(ready).count(), 1);
    let asks = format!(
        r#"const asked = {questions}
        const answers = Promise.withResolvers()
        waiting.push({{ left: asked.length, received: [], answers }})
        asked.forEach((message) => port.postMessage(message))
        answers.promise.then(({{ received }}) => {{
          received.forEach((reply) => console.log("told", JSON.stringify(reply)))
          {ready}
        }})"#
    );
    let entry = folder.join("engine.mjs");
    std::fs::write(&entry, script.replace(ready, &asks)).unwrap();
    std::fs::create_dir_all(folder.join("ext")).unwrap();
    std::fs::write(folder.join("ext/server.js"), "").unwrap();
    let install = EngineInstall {
        runtime: ManagedNodeRuntime::Node(node),
        entry: entry.clone(),
        fence_addon: entry,
        ext_plugin: Some(folder.join("ext")),
        office_manifest: folder.join("office-tools.json"),
    };
    let config = ManagedEngineConfig { install, home: Some(folder.join("home")), limits: ManagedLimits::DEFAULT };
    let roots = EngineStorageRoots::IsolatedUnderDataRoot;
    let activator = Arc::new(ManagedEngineActivator::new(&world.root.layout(), &roots, config).unwrap());
    let host = world.compose_with(activator.clone()).desktop_host(world.config(Some(world.directory())));
    let mut rt = window(&host, Surface::Models);
    install_plugin(&world, &host, &guard);
    press(&mut rt, "models/picker");
    press(&mut rt, "models/picker-option-byok");
    fill(&mut rt, "models/draft", "hello engine");
    press(&mut rt, "models/send");
    until(&mut rt, "the engine", |_| activator.process(EnginePurpose::Interactive).is_some());
    let told = || -> Vec<Value> {
        let output = activator.process(EnginePurpose::Interactive).unwrap().output();
        let replies = output.iter().filter_map(|line| line.strip_prefix("told "));
        replies.map(|reply| serde_json::from_str(reply).unwrap()).collect()
    };
    until(&mut rt, "both answers", |_| told().len() == 2);
    let told = told();
    let items = |id: u32| told.iter().find(|reply| reply["id"] == id).unwrap()["items"].as_array().unwrap().clone();
    let plugins: Vec<Value> = items(1).iter().map(|item| item["packageId"].clone()).collect();
    assert_eq!(plugins, [guard["id"].clone()]);
    assert_eq!(items(2), Vec::<Value>::new(), "the installed package is no connector");
    assert_eq!(host.shutdown(PATIENCE).owned_children_remaining, 0);
}
