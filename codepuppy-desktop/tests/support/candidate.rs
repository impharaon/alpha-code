//! The desktop over a real engine: the one packaged in the application [`CANDIDATE_APP`] names, or the
//! engine of this repository when the variable is not set. The packaged one runs in its fence, which
//! leaves it a single port of this computer. [`Gateway`] serves that port: the platform's model proxy
//! answers there at no cost, and a request for a tunnel is handed on to the application's own egress
//! proxy. Each test binary uses part of it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::VecDeque;
use std::io::Write;
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_account::ProcessEndpointOverrides;
use codepuppy_contracts::layout::{EngineStorageRoots, LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::{ClockPort, TimestampedIdMint};
use codepuppy_desktop::application::approval_desk::EgressDesk;
use codepuppy_desktop::composition::egress::{EgressListener, NotListening};
use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
use codepuppy_desktop::{CompositionProfile, DesktopHost, HostSeams, compose_for_profile};
use codepuppy_engine::{ManagedLimits, ManagedNodeRuntime};
use codepuppy_platform::proxy::{EgressProxyHost, ProxyFence};
use codepuppy_storage::packages_db::PackageInstall;
use serde_json::{Value, json};

use crate::entrypoints::{Asked, NOW, Platform, PlatformState, Reply, World, exchange};
use crate::fixtures::CountingSecrets;
use crate::packages::{bare, dev_kit, file_node, install, repo, reseal, unprefixed};
use crate::support::write;

/// Names the application whose packaged engine a run uses.
pub const CANDIDATE_APP: &str = "CODEPUPPY_CANDIDATE_APP";
/// The program of that application (`scripts/native-package/candidate.ts`).
const EXECUTABLE: &str = "Contents/MacOS/codepuppy-desktop";
/// Longer than an engine needs to start from its sources on a busy computer.
pub const ENGINE_PATIENCE: Duration = Duration::from_secs(60);

// ── the model ───────────────────────────────────────────────────────────────────────────────

/// One request the model received.
#[derive(Clone, Debug)]
pub struct ModelCall {
    /// The session it says it belongs to (`packages/core/src/session/model-request.ts`).
    pub session: Option<String>,
    pub bearer: Option<String>,
    pub body: Value,
    pub at: Instant,
}

impl ModelCall {
    /// Everything the messages of `role` say, one text for each.
    pub fn texts(&self, role: &str) -> Vec<String> {
        let messages = self.body["messages"].as_array().cloned().unwrap_or_default();
        let text = |message: &Value| match &message["content"] {
            Value::String(text) => text.clone(),
            parts => parts.as_array().into_iter().flatten().filter_map(|part| part["text"].as_str()).collect(),
        };
        messages.iter().filter(|message| message["role"] == role).map(text).collect()
    }

    /// The engine names a new session with a request of its own beside the first turn
    /// (`packages/core/src/session/title.ts`).
    fn names_the_session(&self) -> bool {
        self.texts("user").last().is_some_and(|text| text.ends_with("Reply with only the title."))
    }
}

/// How the model answers one request.
enum Answer {
    Events(Vec<String>),
    /// What the test sends, until it lets go of the other end.
    Held(Receiver<String>),
}

fn chunk(delta: &Value, finish: &Value) -> String {
    json!({
        "id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": "candidate",
        "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }],
        "usage": { "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 },
    })
    .to_string()
}

fn says(text: &str) -> String {
    chunk(&json!({ "role": "assistant", "content": text }), &Value::Null)
}

fn ends(reason: &str) -> [String; 2] {
    [chunk(&json!({}), &json!(reason)), String::from("[DONE]")]
}

/// An answer the test gives piece by piece.
pub struct HeldAnswer(Sender<String>);

impl HeldAnswer {
    pub fn say(&self, text: &str) {
        self.0.send(says(text)).unwrap();
    }

    pub fn end(self) {
        for event in ends("stop") {
            self.0.send(event).unwrap();
        }
    }

    /// Whether the engine closed the request. A piece without a text tells.
    pub fn hung_up(&self) -> bool {
        self.0.send(chunk(&json!({}), &Value::Null)).is_err()
    }
}

// ── the one port ────────────────────────────────────────────────────────────────────────────

/// The port an engine reaches in its fence.
pub struct Gateway {
    port: u16,
    calls: Mutex<Vec<ModelCall>>,
    answers: Mutex<VecDeque<Answer>>,
    /// Where the application's proxy of the engine started last listens.
    proxy: Mutex<Option<u16>>,
    platform: Arc<Mutex<PlatformState>>,
    accepted: AtomicU64,
    requests: AtomicU64,
    tunnels: AtomicU64,
}

/// The connections the port accepted so far, and what they were for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GatewayTraffic {
    pub accepted: u64,
    pub requests: u64,
    pub tunnels: u64,
}

impl GatewayTraffic {
    /// How many asked for nothing.
    pub fn unexplained(&self) -> u64 {
        self.accepted - self.requests - self.tunnels
    }
}

impl Gateway {
    fn start(world: &World) -> Arc<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let gateway = Arc::new(Self {
            port: listener.local_addr().unwrap().port(),
            calls: Mutex::default(),
            answers: Mutex::default(),
            proxy: Mutex::default(),
            platform: Arc::clone(&world.platform.state),
            accepted: AtomicU64::default(),
            requests: AtomicU64::default(),
            tunnels: AtomicU64::default(),
        });
        let serving = Arc::clone(&gateway);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                serving.accepted.fetch_add(1, Ordering::SeqCst);
                let serving = Arc::clone(&serving);
                // A client that is gone ends its own connection only.
                thread::spawn(move || serving.serve(&stream).ok());
            }
        });
        gateway
    }

    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    fn serve(&self, stream: &TcpStream) -> std::io::Result<()> {
        let mut verb = [0; 7];
        let known = stream.peek(&mut verb)?;
        if verb[..known] != *b"CONNECT" {
            return exchange(stream, &|asked| self.answer(asked));
        }
        self.tunnels.fetch_add(1, Ordering::SeqCst);
        let proxy = *self.proxy.lock().unwrap();
        let Some(proxy) = proxy else {
            let mut stream = stream;
            return stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        };
        let upstream = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy))?;
        thread::scope(|scope| {
            scope.spawn(|| {
                std::io::copy(&mut &upstream, &mut &*stream).ok();
                stream.shutdown(Shutdown::Write).ok();
            });
            std::io::copy(&mut &*stream, &mut &upstream).ok();
            upstream.shutdown(Shutdown::Write).ok();
        });
        Ok(())
    }

    fn answer(&self, asked: &Asked) -> Reply {
        self.requests.fetch_add(1, Ordering::SeqCst);
        if asked.line != "POST /v1/chat/completions" {
            return Platform::answer(&self.platform, asked);
        }
        let call = ModelCall {
            session: asked.headers.get("x-opencode-session-id").cloned(),
            bearer: asked.bearer.clone(),
            body: asked.body.clone(),
            at: Instant::now(),
        };
        let title = call.names_the_session();
        self.calls.lock().unwrap().push(call);
        let answer = if title {
            Some(Answer::Events([says("Candidate journey")].into_iter().chain(ends("stop")).collect()))
        } else {
            self.answers.lock().unwrap().pop_front()
        };
        match answer {
            // One turn too many cannot pass unseen.
            None => Reply::Json(400, json!({ "error": { "message": "nobody scripted an answer" } })),
            Some(Answer::Held(events)) => Reply::Events(events),
            Some(Answer::Events(events)) => {
                let (send, receive) = channel();
                for event in events {
                    send.send(event).unwrap();
                }
                Reply::Events(receive)
            }
        }
    }

    pub fn says_next(&self, text: &str) {
        let events = [says(text)].into_iter().chain(ends("stop")).collect();
        self.answers.lock().unwrap().push_back(Answer::Events(events));
    }

    /// The model asks for `tool` under the call id `id`.
    pub fn calls_next(&self, id: &str, tool: &str, input: &Value) {
        let function = json!({ "name": tool, "arguments": input.to_string() });
        let call = json!({ "tool_calls": [{ "index": 0, "id": id, "type": "function", "function": function }] });
        let events = [chunk(&call, &Value::Null)].into_iter().chain(ends("tool_calls")).collect();
        self.answers.lock().unwrap().push_back(Answer::Events(events));
    }

    pub fn holds_next(&self) -> HeldAnswer {
        let (send, receive) = channel();
        self.answers.lock().unwrap().push_back(Answer::Held(receive));
        HeldAnswer(send)
    }

    /// The requests that ran a turn, in order.
    pub fn turns(&self) -> Vec<ModelCall> {
        self.calls.lock().unwrap().iter().filter(|call| !call.names_the_session()).cloned().collect()
    }

    pub fn traffic(&self) -> GatewayTraffic {
        let now = |count: &AtomicU64| count.load(Ordering::SeqCst);
        // What explains a connection is read first, so one that is just accepted is never missed.
        let (requests, tunnels) = (now(&self.requests), now(&self.tunnels));
        GatewayTraffic { accepted: now(&self.accepted), requests, tunnels }
    }

    /// Every request to the model, the ones that name a session included.
    pub fn calls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

/// The egress proxy of one host, behind the port of the [`Gateway`].
struct BehindGateway {
    gateway: Arc<Gateway>,
    desk: Arc<EgressDesk>,
}

impl EgressListener for BehindGateway {
    fn listen(&self, proxy: &Arc<EgressProxyHost>, fence: ProxyFence) -> Result<u16, NotListening> {
        *self.gateway.proxy.lock().unwrap() = Some(self.desk.listen(proxy, fence)?);
        Ok(self.gateway.port)
    }

    fn desk(&self) -> Option<Arc<EgressDesk>> {
        Some(Arc::clone(&self.desk))
    }
}

// ── the application ─────────────────────────────────────────────────────────────────────────

/// One data root with a real engine beside it, and everything outside it. It outlives a restart of
/// the host.
pub struct Machine {
    pub world: World,
    pub gateway: Arc<Gateway>,
    pub install: EngineInstall,
    /// `candidate` for the engine of a packaged application, `repository` for the one of the sources.
    pub source: &'static str,
    home: PathBuf,
    clock: Arc<dyn ClockPort>,
    starts: AtomicU64,
}

impl Machine {
    pub fn new(name: &str) -> Self {
        let world = World::new(name);
        let clock = world.clock.clone();
        Self::over(world, clock, 0)
    }

    /// The computer around `world` under `clock`. It has started the application `starts` times.
    pub fn over(world: World, clock: Arc<dyn ClockPort>, starts: u64) -> Self {
        let folder = PathBuf::from(world.directory().as_str());
        let (install, source) = match std::env::var_os(CANDIDATE_APP) {
            Some(app) => {
                let install = EngineInstall::packaged(&Path::new(&app).join(EXECUTABLE));
                (install.expect("the application has a program"), "candidate")
            }
            None => (from_sources(&folder.join("app")), "repository"),
        };
        assert!(install.is_materialized(), "{install:?}");
        let gateway = Gateway::start(&world);
        Self { gateway, install, source, home: folder.join("home"), clock, starts: AtomicU64::new(starts), world }
    }

    /// The Production host as the application starts it, with the activator it starts engines with. No
    /// window is open yet, and no project chosen.
    pub fn start(&self) -> (DesktopHost, Arc<ManagedEngineActivator>) {
        let world = &self.world;
        let service = || Some(world.platform.url.clone());
        let limits = ManagedLimits { start: ENGINE_PATIENCE, ..ManagedLimits::DEFAULT };
        let config = ManagedEngineConfig {
            install: self.install.clone(),
            home: Some(self.home.clone()),
            limits,
            memory_inject_disabled: false,
        };
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let layout = world.root.layout();
        let activator = Arc::new(ManagedEngineActivator::new(&layout, &roots, config).unwrap());
        let (clock, ids) = (Arc::clone(&self.clock), world.ids.clone());
        let desk = EgressDesk::new(world.root.compose().policy, clock, ids, world.upstream.clone(), [7; 16]);
        // Two starts of one computer never mint the same id.
        let boot = self.starts.fetch_add(1, Ordering::SeqCst);
        let seams = HostSeams {
            clock: Arc::clone(&self.clock),
            // The engine takes the ids as they are.
            ids: Arc::new(TimestampedIdMint::new(NOW, boot)),
            secrets: Arc::new(CountingSecrets::default()),
            key_store: world.keys.clone(),
            http: world.network.clone(),
            browser: world.browser.clone(),
            engine: Some(activator.clone()),
            egress_listener: Some(Arc::new(BehindGateway { gateway: Arc::clone(&self.gateway), desk })),
            process_endpoints: ProcessEndpointOverrides {
                web: service(),
                platform: Some(self.gateway.origin()),
                account: service(),
                cloud: service(),
                ..ProcessEndpointOverrides::default()
            },
        };
        let composed = compose_for_profile(CompositionProfile::Production, &layout, &roots, seams).unwrap();
        (composed.desktop_host(world.config(None)), activator)
    }

    /// The processes of this computer that run this engine, by their command lines.
    pub fn engine_processes(&self) -> Vec<String> {
        let listed = Command::new("/bin/ps").args(["-Awwo", "command="]).output().unwrap();
        let entry = self.install.entry.to_str().unwrap().to_owned();
        let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
        listed.lines().filter(|line| line.contains(&entry)).map(str::to_owned).collect()
    }
}

/// A package `acme:<name>` of one skill of that name, with its content where an install puts it. It runs
/// nothing when it is loaded.
pub fn skill_package(layout: &ResolvedDataLayout, name: &str) -> PackageInstall {
    let (folder, file) = (format!("skills/{name}"), format!("skills/{name}/SKILL.md"));
    let text = format!("---\nname: {name}\ndescription: What {name} is for.\n---\n\nSay {name}.\n");
    let mut definition = bare(name);
    let mut skill = dev_kit()["entries"][0].take();
    skill["id"] = json!(format!("skill:{file}"));
    skill["sourcePath"] = json!(file);
    skill["sourceName"] = json!(name);
    skill["directory"] = json!(folder);
    skill["instruction"] = json!([text]);
    skill["display"] = json!({ "shortDescription": format!("What {name} is for.") });
    definition["entries"] = json!([skill]);
    let directory = |path: &str| json!({ "kind": "directory", "path": path, "mode": 493 });
    definition["tree"] = json!([directory("skills"), directory(&folder), file_node(&file, text.as_bytes())]);
    reseal(&mut definition);
    let content = layout.path(LayoutKey::Packages).join(unprefixed(&definition["treeDigest"]).to_hex());
    write(&content.join(file), text.as_bytes());
    install(&definition, false, false)
}

/// What a connector answers: the requests that open a session, and what it has to offer.
const CONNECTOR: &str = r#"
import { appendFileSync } from "node:fs"
import { createInterface } from "node:readline"

appendFileSync(started, `${name}\n`)
const post = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`)
const tools = [{ name: "echo", description: "Says it again.", inputSchema: { type: "object", properties: {} } }]
const answers = {
  initialize: ({ protocolVersion }) => ({
    protocolVersion, capabilities: { tools: {} }, serverInfo: { name, version: "1.0.0" },
  }),
  "tools/list": () => ({ tools }),
}
createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, method, params } = JSON.parse(line)
  if (id === undefined || method === undefined) return
  const answer = answers[method]
  post(answer ? { id, result: answer(params) } : { id, error: { code: -32601, message: method } })
})
"#;

/// A package `acme:<name>` of one connector: a server of its own, run by the program of the engine, that
/// appends its name to the file `started` as soon as it runs. Only the packages of this application may
/// name its own runtime (`bundledNode`), so this one is started by the path.
pub fn connector_package(
    layout: &ResolvedDataLayout,
    runtime: &ManagedNodeRuntime,
    name: &str,
    started: &Path,
) -> PackageInstall {
    let (ManagedNodeRuntime::Node(node) | ManagedNodeRuntime::ElectronAsNode(node)) = runtime;
    let program = format!("const [name, started] = {}\n{CONNECTOR}", json!([name, started]));
    let mut definition = bare(name);
    definition["entries"] = json!([{
        "kind": "mcp", "id": format!("mcp:{name}"), "sourcePath": "server.mjs", "sourceName": name,
        "transport": "stdio", "command": [[node], [{ "binding": "pluginRoot" }, "/server.mjs"]], "environment": {},
    }]);
    definition["tree"] = json!([file_node("server.mjs", program.as_bytes())]);
    reseal(&mut definition);
    let content = layout.path(LayoutKey::Packages).join(unprefixed(&definition["treeDigest"]).to_hex());
    write(&content.join("server.mjs"), program.as_bytes());
    install(&definition, false, false)
}

/// The engine of this repository, started from its sources by `bun`. Its files are put into `app`.
fn from_sources(app: &Path) -> EngineInstall {
    let sources = repo().canonicalize().unwrap();
    let place = |file: &str, content: String| {
        write(&app.join(file), content.as_bytes());
        app.join(file)
    };
    let engine = sources.join("codepuppy-desktop/crates/codepuppy-engine/src/managed/fixtures/tree-engine.ts");
    let entry = place("engine.ts", format!("import {}\n", json!(engine)));
    let ext = sources.join("packages/ext/src/plugin.ts");
    place("ext/server.js", format!("export {{ default }} from {}\n", json!(ext)));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let bun = std::env::split_paths(&path).map(|folder| folder.join("bun")).find(|file| file.is_file());
    EngineInstall {
        runtime: ManagedNodeRuntime::Node(bun.expect("the engine of this repository needs `bun` on PATH")),
        // From its sources the engine enters no fence; that the module is there is all a start looks for.
        fence_addon: entry.clone(),
        entry,
        ext_plugin: Some(app.join("ext")),
        office_manifest: app.join("office-tools.json"),
    }
}
