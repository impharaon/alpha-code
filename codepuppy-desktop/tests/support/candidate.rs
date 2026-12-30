//! The desktop over a real engine: the one packaged in the application [`CANDIDATE_APP`] names, or the
//! engine of this repository when the variable is not set. The packaged one runs in its fence, which
//! leaves it a single port of this computer. [`Gateway`] serves that port: the platform's model proxy
//! answers there at no cost, and a request for a tunnel, or for a package manager outside of the fence, is
//! handed on to the application's own egress proxy. Each test binary uses part of it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_account::ProcessEndpointOverrides;
use codepuppy_contracts::layout::{EngineStorageRoots, LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::{ClockPort, TimestampedIdMint};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_desktop::application::approval_desk::EgressDesk;
use codepuppy_desktop::application::extensions_host::CatalogSource;
use codepuppy_desktop::application::system::SystemPorts;
use codepuppy_desktop::composition::egress::{EgressListener, NotListening};
use codepuppy_desktop::composition::managed_engine::{EngineInstall, ManagedEngineActivator, ManagedEngineConfig};
use codepuppy_desktop::composition::own_tools::own_tools;
use codepuppy_desktop::{CompositionProfile, DesktopHost, HostConfig, HostSeams, UserFiles, compose_for_profile};
use codepuppy_engine::{ManagedLimits, ManagedNodeRuntime};
use codepuppy_platform::HttpExchangePort;
use codepuppy_platform::proxy::{EgressDialer, EgressProxyHost, ProxyFence};
use codepuppy_storage::packages_db::PackageInstall;
use codepuppy_ui::Locale;
use codepuppy_ui::system::ScreenAccess;
use serde_json::{Value, json};

use crate::entrypoints::{Asked, MODELS_PATH, NOW, Platform, PlatformState, Reply, World, exchange, serve};
use crate::fixtures::CountingSecrets;
use crate::packages::{bare, dev_kit, file_node, install, repo, reseal, unprefixed};
use crate::support::{command_lines, write};

/// Names the application whose packaged engine a run uses.
pub const CANDIDATE_APP: &str = "CODEPUPPY_CANDIDATE_APP";
/// Names the extension's own tools, beside it (`packages/ext/scripts/build.ts`).
const OWN_TOOLS: &str = "bundled-tools.json";
/// Longer than an engine needs to start from its sources on a busy computer.
pub const ENGINE_PATIENCE: Duration = Duration::from_secs(60);

// ── the model ───────────────────────────────────────────────────────────────────────────────

/// Before the steps a prompt has the model take.
const DOES: &str = "do these calls: ";

/// A prompt that has the model use tools: in each of `steps` it asks for those calls at once, and says "done" at the
/// end. So no answer has to be prepared for a chat, whatever other chats and subagents ask in the meantime.
pub fn tools_of(steps: &[&[(&str, Value)]]) -> String {
    let call = |(tool, input): &(&str, Value)| json!({ "tool": tool, "input": input });
    let steps: Vec<Vec<Value>> = steps.iter().map(|step| step.iter().map(call).collect()).collect();
    format!("{DOES}{}", json!(steps))
}

/// The events of an answer that asks for `calls`, each under an id of its own that begins with `ids`.
fn asks_for(ids: &str, calls: &[Value]) -> Vec<String> {
    let numbered = calls.iter().enumerate().map(|(at, call)| {
        let function = json!({ "name": call["tool"], "arguments": call["input"].to_string() });
        json!({ "index": at, "id": format!("{ids}_{at}"), "type": "function", "function": function })
    });
    let asked = json!({ "tool_calls": numbered.collect::<Vec<_>>() });
    [chunk(&asked, &Value::Null)].into_iter().chain(ends("tool_calls")).collect()
}

/// One request a model received.
#[derive(Clone, Debug)]
pub struct ModelCall {
    /// The server that was asked: the platform, or one at the far end of a tunnel.
    pub host: String,
    /// The session it says it belongs to (`packages/core/src/session/model-request.ts`).
    pub session: Option<String>,
    pub bearer: Option<String>,
    pub body: Value,
    pub at: Instant,
}

impl ModelCall {
    fn text_of(message: &Value) -> String {
        match &message["content"] {
            Value::String(text) => text.clone(),
            parts => parts.as_array().into_iter().flatten().filter_map(|part| part["text"].as_str()).collect(),
        }
    }

    /// Everything the messages of `role` say, one text for each.
    pub fn texts(&self, role: &str) -> Vec<String> {
        let messages = self.body["messages"].as_array().cloned().unwrap_or_default();
        messages.iter().filter(|message| message["role"] == role).map(Self::text_of).collect()
    }

    /// What the user and any synthetic engine notes said at the start of this turn, after the previous reply.
    /// Skips trailing standalone `<system-update>` notes injected mid-turn (for example, by a skill reload).
    pub fn turn_users(&self) -> Vec<String> {
        let Some(messages) = self.body["messages"].as_array() else { return Vec::new() };
        let is_system_update = |message: &Value| Self::text_of(message).trim_start().starts_with("<system-update>");
        let last = messages
            .iter()
            .rposition(|message| message["role"] == "user" && !is_system_update(message))
            .or_else(|| messages.iter().rposition(|message| message["role"] == "user"));
        let Some(last) = last else { return Vec::new() };
        let first = (0..=last).rev().take_while(|&at| messages[at]["role"] == "user").last().unwrap_or(last);
        messages[first..=last].iter().map(Self::text_of).collect()
    }

    /// What a prompt tells the model to do (`tools_of`), step by step: the calls of the step that is due now, by its
    /// place, and nothing once all of them are done. No prompt that says so is no such request.
    fn is_told_to_do(&self) -> Option<(usize, Vec<Value>)> {
        let messages = self.body["messages"].as_array()?;
        let is_system_update = |message: &Value| Self::text_of(message).trim_start().starts_with("<system-update>");
        let asked = messages
            .iter()
            .rposition(|message| message["role"] == "user" && !is_system_update(message))
            .or_else(|| messages.iter().rposition(|message| message["role"] == "user"))?;
        let Some(steps) = self
            .turn_users()
            .into_iter()
            .rev()
            .find_map(|said| said.split_once(DOES).map(|(_, steps)| steps.to_owned()))
        else {
            // The engine tells a chat by a message of its own what became of a subagent.
            return self.texts("user").iter().any(|text| text.contains(DOES)).then(|| (0, Vec::new()));
        };
        let steps = serde_json::Deserializer::from_str(&steps).into_iter::<Vec<Vec<Value>>>().next()?.ok()?;
        let done = messages[asked..].iter().filter(|message| message["role"] == "assistant").count();
        Some((done, steps.into_iter().nth(done).unwrap_or_default()))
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

fn calls(id: &str, tool: &str, input: &Value) -> String {
    let function = json!({ "name": tool, "arguments": input.to_string() });
    chunk(&json!({ "tool_calls": [{ "index": 0, "id": id, "type": "function", "function": function }] }), &Value::Null)
}

fn ends(reason: &str) -> [String; 2] {
    [chunk(&json!({}), &json!(reason)), String::from("[DONE]")]
}

/// An answer the test gives piece by piece.
pub struct HeldAnswer {
    reach: Reach,
    id: usize,
}

impl HeldAnswer {
    pub fn say(&self, text: &str) {
        assert_eq!(self.reach.ask("say", json!({ "held": self.id, "event": says(text) })), json!(true), "{text}");
    }

    /// The next piece as it is.
    pub fn give(&self, chunk: &Value) {
        assert_eq!(self.reach.ask("say", json!({ "held": self.id, "event": chunk.to_string() })), json!(true));
    }

    pub fn end(self) {
        self.end_with(ends("stop"));
    }

    /// Ends with a call of `tool`, which this step knew when it began.
    pub fn call(self, id: &str, tool: &str, input: &Value) {
        self.end_with([calls(id, tool, input)].into_iter().chain(ends("tool_calls")));
    }

    fn end_with(self, events: impl IntoIterator<Item = String>) {
        for event in events {
            assert_eq!(self.reach.ask("say", json!({ "held": self.id, "event": event })), json!(true));
        }
        self.reach.ask("end", json!({ "held": self.id }));
    }

    /// Has the model ask for `calls` now, and end its step with that.
    pub fn calls(self, calls: &[(&str, Value)]) {
        let calls: Vec<Value> = calls.iter().map(|(tool, input)| json!({ "tool": tool, "input": input })).collect();
        for event in asks_for(&format!("held_{}", self.id), &calls) {
            assert_eq!(self.reach.ask("say", json!({ "held": self.id, "event": event })), json!(true));
        }
        self.reach.ask("end", json!({ "held": self.id }));
    }

    /// Whether the engine closed the request. A piece without a text tells.
    pub fn hung_up(&self) -> bool {
        let nothing = chunk(&json!({}), &Value::Null);
        self.reach.ask("say", json!({ "held": self.id, "event": nothing })) == json!(false)
    }
}

// ── the one port ────────────────────────────────────────────────────────────────────────────

/// What a service of somebody else answers, where it is asked for something of its own.
type Service = Arc<dyn Fn(&Asked) -> Option<Reply> + Send + Sync>;

/// What stands behind the port an engine reaches in its fence, in the process that serves it.
struct Serving {
    port: u16,
    calls: Mutex<Vec<ModelCall>>,
    /// Each with the words that say whose request it is for, where that is not whichever comes next.
    answers: Mutex<VecDeque<(Option<String>, Answer)>>,
    /// The other ends of the answers given piece by piece, until they are complete.
    held: Mutex<Vec<Option<Sender<String>>>>,
    /// What a session is called when the engine asks for its name.
    title: Mutex<String>,
    /// Where the application's proxy of the engine started last listens.
    proxy: Mutex<Option<u16>>,
    platform: Arc<Mutex<PlatformState>>,
    /// A service of somebody else that has the port besides.
    beside: Mutex<Option<Service>>,
    /// What servers at the far end of a tunnel have, by their name and the path.
    stock: Mutex<HashMap<String, (&'static str, Vec<u8>)>>,
    /// The keys nobody takes any more, each with what its service says then.
    refused: Mutex<HashMap<String, (u16, Value)>>,
    accepted: AtomicU64,
    requests: AtomicU64,
    tunnels: AtomicU64,
}

/// How a test gets at what it is [`Serving`].
#[derive(Clone)]
enum Reach {
    Here(Arc<Serving>),
    /// Another process serves it, and does as it is told at this address.
    There(String),
}

impl Reach {
    fn ask(&self, what: &str, with: Value) -> Value {
        match self {
            Self::Here(serving) => serving.perform(what, &with),
            Self::There(address) => {
                let mut stream = TcpStream::connect(address).unwrap();
                let body = with.to_string();
                write!(stream, "POST /{what} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
                let mut said = String::new();
                stream.read_to_string(&mut said).unwrap();
                let (head, body) = said.split_once("\r\n\r\n").unwrap();
                assert!(head.starts_with("HTTP/1.1 200 "), "{what}: {head}");
                serde_json::from_str::<Value>(body).unwrap()["said"].take()
            }
        }
    }
}

/// How a request begins that has a package manager run outside of the fence.
const PACKAGE_MANAGER: &[u8] = b"POST /codepuppy/package-manager/process ";

/// Whether a request that begins like this is one for the proxy: a tunnel, a package manager, or a request with the
/// whole address of a connector on this computer.
fn is_for_the_proxy(head: &[u8]) -> bool {
    let asked = head.split(|byte| *byte == b' ').nth(1);
    head.starts_with(b"CONNECT") || head == PACKAGE_MANAGER || asked.is_some_and(|asked| asked.starts_with(b"http://"))
}

/// The port an engine reaches in its fence.
pub struct Gateway {
    port: u16,
    reach: Reach,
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

impl Serving {
    fn serve(&self, stream: &TcpStream) -> std::io::Result<()> {
        // The application's helper writes the head of its request at once, as every client here does.
        let mut head = [0; PACKAGE_MANAGER.len()];
        let known = stream.peek(&mut head)?;
        if !is_for_the_proxy(&head[..known]) {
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
        let beside = self.beside.lock().unwrap().clone();
        if let Some(reply) = beside.and_then(|answers| answers(asked)) {
            return reply;
        }
        if asked.line != "POST /v1/chat/completions" {
            let (host, path) = (asked.headers.get("host"), asked.line.split_once(' ').unwrap().1);
            let kept = host.and_then(|host| self.stock.lock().unwrap().get(&format!("{host}{path}")).cloned());
            return match kept {
                Some((kind, bytes)) => Reply::Raw(200, vec![("Content-Type", kind.to_owned())], bytes),
                None => Platform::answer(&self.platform, asked),
            };
        }
        let call = ModelCall {
            host: asked.headers.get("host").cloned().unwrap_or_default(),
            session: asked.headers.get("x-opencode-session-id").cloned(),
            bearer: asked.bearer.clone(),
            body: asked.body.clone(),
            at: Instant::now(),
        };
        let has_ended =
            call.bearer.as_ref().is_some_and(|bearer| self.platform.lock().unwrap().expired.contains(bearer));
        if has_ended {
            self.calls.lock().unwrap().push(call);
            // As alpha-platform `packages/gateway/src/lib/api-error.ts` has it.
            return Reply::Json(401, json!({ "error": { "message": "unauthorized", "code": "unauthorized" } }));
        }
        let refused = call.bearer.as_ref().and_then(|bearer| self.refused.lock().unwrap().get(bearer).cloned());
        if let Some((status, why)) = refused {
            self.calls.lock().unwrap().push(call);
            return Reply::Json(status, why);
        }
        let answer = if call.names_the_session() {
            let title = says(&self.title.lock().unwrap());
            Some(Answer::Events([title].into_iter().chain(ends("stop")).collect()))
        } else {
            let prepared = {
                let (mut answers, asked) = (self.answers.lock().unwrap(), call.texts("user"));
                let is_for =
                    |to: &Option<String>| to.as_ref().is_none_or(|to| asked.iter().any(|text| text.contains(to)));
                let next = answers.iter().position(|(to, _)| is_for(to));
                next.and_then(|next| answers.remove(next)).map(|(_, answer)| answer)
            };
            prepared.or_else(|| {
                let ((at, calls), number) = (call.is_told_to_do()?, self.requests.load(Ordering::SeqCst));
                let said = [says("done")].into_iter().chain(ends("stop")).collect();
                Some(Answer::Events(if calls.is_empty() {
                    said
                } else {
                    asks_for(&format!("told_{number}_{at}"), &calls)
                }))
            })
        };
        self.calls.lock().unwrap().push(call);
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

    /// Does one thing a test asks for. What it says comes back.
    fn perform(&self, what: &str, with: &Value) -> Value {
        let held = || usize::try_from(with["held"].as_u64().unwrap()).unwrap();
        let to = || with["to"].as_str().map(str::to_owned);
        match what {
            "answer" => {
                let events = with["events"].as_array().unwrap().iter().map(|event| event.as_str().unwrap().to_owned());
                self.answers.lock().unwrap().push_back((to(), Answer::Events(events.collect())));
                Value::Null
            }
            "hold" => {
                let (send, receive) = channel();
                let mut held = self.held.lock().unwrap();
                held.push(Some(send));
                self.answers.lock().unwrap().push_back((to(), Answer::Held(receive)));
                json!(held.len() - 1)
            }
            "say" => {
                let to = self.held.lock().unwrap()[held()].clone();
                json!(to.is_some_and(|to| to.send(with["event"].as_str().unwrap().to_owned()).is_ok()))
            }
            "end" => {
                self.held.lock().unwrap()[held()] = None;
                Value::Null
            }
            "name" => {
                *self.title.lock().unwrap() = with.as_str().unwrap().to_owned();
                Value::Null
            }
            "calls" => {
                let calls = self.calls.lock().unwrap();
                let said = calls.iter().map(|call| {
                    json!({
                        "host": call.host, "session": call.session, "bearer": call.bearer, "body": call.body,
                        "agoMs": call.at.elapsed().as_secs_f64() * 1_000.0,
                    })
                });
                said.collect()
            }
            "leave-through" => {
                *self.proxy.lock().unwrap() = Some(serde_json::from_value(with["port"].clone()).unwrap());
                Value::Null
            }
            "platform" => self.platform.lock().unwrap().asked.iter().map(|(line, _)| json!(line)).collect(),
            other => panic!("nobody knows how to {other}"),
        }
    }
}

/// How the model calls every session it is asked to name, unless a test has [another](Gateway::names_sessions) name.
pub const TITLE: &str = "Candidate journey";

impl Gateway {
    /// Serves the port over the platform of `platform`.
    pub fn start(platform: &Platform) -> Arc<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let serving = Arc::new(Serving {
            port: listener.local_addr().unwrap().port(),
            calls: Mutex::default(),
            answers: Mutex::default(),
            held: Mutex::default(),
            title: Mutex::new(TITLE.to_owned()),
            proxy: Mutex::default(),
            platform: Arc::clone(&platform.state),
            beside: Mutex::default(),
            stock: Mutex::default(),
            refused: Mutex::default(),
            accepted: AtomicU64::default(),
            requests: AtomicU64::default(),
            tunnels: AtomicU64::default(),
        });
        let gateway = Self { port: serving.port, reach: Reach::Here(Arc::clone(&serving)) };
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                serving.accepted.fetch_add(1, Ordering::SeqCst);
                let serving = Arc::clone(&serving);
                // A client that is gone ends its own connection only.
                thread::spawn(move || serving.serve(&stream).ok());
            }
        });
        Arc::new(gateway)
    }

    /// The gateway another process serves on `port` and [lends](Self::lend) at `address`.
    pub fn of(port: u16, address: String) -> Arc<Self> {
        Arc::new(Self { port, reach: Reach::There(address) })
    }

    /// Lets other processes of this test tell the gateway what to do. Returns where.
    pub fn lend(&self) -> String {
        let reach = self.reach.clone();
        let said = move |asked: &Asked| {
            let what = asked.line.strip_prefix("POST /").unwrap();
            Reply::Json(200, json!({ "said": reach.ask(what, asked.body.clone()) }))
        };
        serve(said).trim_start_matches("http://").to_owned()
    }

    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn names_sessions(&self, title: &str) {
        self.reach.ask("name", json!(title));
    }

    pub fn says_next(&self, text: &str) {
        let events: Vec<_> = [says(text)].into_iter().chain(ends("stop")).collect();
        self.reach.ask("answer", json!({ "events": events }));
    }

    /// The server at the far end of a tunnel to `address` has `bytes` there, which are of the type `kind`.
    pub fn stocks(&self, address: &str, kind: &'static str, bytes: Vec<u8>) {
        let Reach::Here(serving) = &self.reach else { panic!("another process serves it") };
        serving.stock.lock().unwrap().insert(address.to_owned(), (kind, bytes));
    }

    /// Has a service of somebody else at the port as well, as the fence leaves an engine no other of this computer.
    pub fn serves_beside(&self, answers: impl Fn(&Asked) -> Option<Reply> + Send + Sync + 'static) {
        let Reach::Here(serving) = &self.reach else { panic!("another process serves it") };
        *serving.beside.lock().unwrap() = Some(Arc::new(answers));
    }

    /// Whoever asks with `key` from now on is turned away with `status`, and told `why`.
    pub fn refuses(&self, key: &str, status: u16, why: Value) {
        let Reach::Here(serving) = &self.reach else { panic!("another process serves it") };
        serving.refused.lock().unwrap().insert(key.to_owned(), (status, why));
    }

    /// The model answers with `chunks` as they are.
    pub fn answers_next(&self, chunks: &[Value]) {
        let events: Vec<_> = chunks.iter().map(Value::to_string).chain([String::from("[DONE]")]).collect();
        self.reach.ask("answer", json!({ "events": events }));
    }

    /// The model says `text`, and that what it was asked with came to `tokens`.
    pub fn says_next_of(&self, text: &str, tokens: u64) {
        let usage = json!({ "prompt_tokens": tokens, "completion_tokens": 1, "total_tokens": tokens + 1 });
        let counted = |event: String| match serde_json::from_str::<Value>(&event) {
            Ok(mut chunk) => {
                chunk["usage"] = usage.clone();
                chunk.to_string()
            }
            Err(_) => event,
        };
        let events: Vec<_> = [says(text)].into_iter().chain(ends("stop")).map(counted).collect();
        self.reach.ask("answer", json!({ "events": events }));
    }

    /// The model asks for `tool` under the call id `id`.
    pub fn calls_next(&self, id: &str, tool: &str, input: &Value) {
        self.says_and_calls_next("", id, tool, input);
    }

    /// The model says `text` first, when there is any.
    pub fn says_and_calls_next(&self, text: &str, id: &str, tool: &str, input: &Value) {
        let said = (!text.is_empty()).then(|| says(text));
        let events: Vec<_> = said.into_iter().chain([calls(id, tool, input)]).chain(ends("tool_calls")).collect();
        self.reach.ask("answer", json!({ "events": events }));
    }

    /// The answers to whoever was told `words`: chats that work beside each other ask in no order.
    pub fn to<'a>(&'a self, words: &'a str) -> AnswersTo<'a> {
        AnswersTo { gateway: self, words }
    }

    /// The model asks for all of `calls` in one message: the call id, the tool and what goes in.
    pub fn calls_next_together(&self, calls: &[(&str, &str, Value)]) {
        let calls = calls.iter().enumerate().map(|(index, (id, tool, input))| {
            let function = json!({ "name": tool, "arguments": input.to_string() });
            json!({ "index": index, "id": id, "type": "function", "function": function })
        });
        let calls = json!({ "tool_calls": calls.collect::<Vec<_>>() });
        let events: Vec<_> = [chunk(&calls, &Value::Null)].into_iter().chain(ends("tool_calls")).collect();
        self.reach.ask("answer", json!({ "events": events }));
    }

    pub fn holds_next(&self) -> HeldAnswer {
        let id = usize::try_from(self.reach.ask("hold", Value::Null).as_u64().unwrap()).unwrap();
        HeldAnswer { reach: self.reach.clone(), id }
    }

    /// Every request to a model, in order, the ones that name a session included.
    pub fn all_calls(&self) -> Vec<ModelCall> {
        let Reach::Here(serving) = &self.reach else {
            let said = self.reach.ask("calls", Value::Null);
            let text = |call: &Value, name: &str| call[name].as_str().map(str::to_owned);
            let heard = said.as_array().unwrap().iter().map(|call| ModelCall {
                host: text(call, "host").unwrap(),
                session: text(call, "session"),
                bearer: text(call, "bearer"),
                body: call["body"].clone(),
                at: Instant::now() - Duration::from_secs_f64(call["agoMs"].as_f64().unwrap() / 1_000.0),
            });
            return heard.collect();
        };
        serving.calls.lock().unwrap().clone()
    }

    /// The requests that ran a turn, in order.
    pub fn turns(&self) -> Vec<ModelCall> {
        self.all_calls().into_iter().filter(|call| !call.names_the_session()).collect()
    }

    /// Every request to the model, the ones that name a session included.
    pub fn calls(&self) -> usize {
        self.all_calls().len()
    }

    /// Every request to the platform's services, by its line.
    pub fn platform_asked(&self) -> Vec<String> {
        serde_json::from_value(self.reach.ask("platform", Value::Null)).unwrap()
    }

    /// The traffic of a gateway of this process.
    pub fn traffic(&self) -> GatewayTraffic {
        let Reach::Here(serving) = &self.reach else { panic!("another process serves it") };
        let now = |count: &AtomicU64| count.load(Ordering::SeqCst);
        // What explains a connection is read first, so one that is just accepted is never missed.
        let (requests, tunnels) = (now(&serving.requests), now(&serving.tunnels));
        GatewayTraffic { accepted: now(&serving.accepted), requests, tunnels }
    }
}

/// What the model says to those that were told some words, in this order.
pub struct AnswersTo<'a> {
    gateway: &'a Gateway,
    words: &'a str,
}

impl AnswersTo<'_> {
    fn answer(&self, events: Vec<String>) -> &Self {
        self.gateway.reach.ask("answer", json!({ "to": self.words, "events": events }));
        self
    }

    pub fn says(&self, text: &str) -> &Self {
        self.answer([says(text)].into_iter().chain(ends("stop")).collect())
    }

    /// See [`Gateway::calls_next`].
    pub fn calls(&self, id: &str, tool: &str, input: &Value) -> &Self {
        self.answer([calls(id, tool, input)].into_iter().chain(ends("tool_calls")).collect())
    }

    pub fn holds(&self) -> HeldAnswer {
        let id = self.gateway.reach.ask("hold", json!({ "to": self.words })).as_u64().unwrap();
        HeldAnswer { reach: self.gateway.reach.clone(), id: usize::try_from(id).unwrap() }
    }
}

// ── the servers at the far end ──────────────────────────────────────────────────────────────

/// Ends TLS as the servers its certificate names, and hands what they are asked on to the port of the
/// [`Gateway`]. It speaks first, on its output, to say where it listens.
const FAR_END: &str = r#"
import { readFileSync } from "node:fs"
import { connect } from "node:net"
import { createServer } from "node:tls"

const [port, key, cert] = process.argv.slice(2)
const server = createServer({ key: readFileSync(key), cert: readFileSync(cert) }, (client) => {
  const model = connect(Number(port), "127.0.0.1")
  const end = () => (client.destroy(), model.destroy())
  client.on("error", end).on("close", end)
  model.on("error", end).on("close", end)
  client.pipe(model).pipe(client)
})
server.on("tlsClientError", () => {})
server.listen(0, "127.0.0.1", () => console.log(server.address().port))
"#;

/// The servers of `hosts`, which a tunnel out of this computer really ends at: TLS under a certificate of
/// their own, made for this run, and the scripted model behind it. A program trusts them when
/// `NODE_EXTRA_CA_CERTS` names [`Self::certificate`], as in an office that ends TLS itself.
pub struct FarEnd {
    program: Child,
    pub address: SocketAddr,
    pub certificate: PathBuf,
}

impl FarEnd {
    pub fn start(folder: &Path, runtime: &Path, gateway: &Gateway, hosts: &[&str]) -> Self {
        let at = |name: &str| folder.join(name);
        write(&at("far-end.mjs"), FAR_END.as_bytes());
        let names: Vec<_> = hosts.iter().map(|host| format!("DNS:{host}")).collect();
        let made = Command::new("/usr/bin/openssl")
            .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=T22 far end"])
            .args(["-addext", &format!("subjectAltName={}", names.join(","))])
            .arg("-keyout")
            .arg(at("key.pem"))
            .arg("-out")
            .arg(at("certificate.pem"))
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        let mut program = Command::new(runtime)
            .arg(at("far-end.mjs"))
            .arg(gateway.port().to_string())
            .args([at("key.pem"), at("certificate.pem")])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        BufReader::new(program.stdout.take().unwrap()).read_line(&mut said).unwrap();
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, said.trim().parse().unwrap()));
        Self { program, address, certificate: at("certificate.pem") }
    }
}

impl Drop for FarEnd {
    fn drop(&mut self) {
        self.program.kill().ok();
        self.program.wait().ok();
    }
}

/// Hands out the files of a folder to whoever reads them, and takes nothing. It speaks first, on its output, to say
/// where it listens.
const DIRECTORY: &str = r#"
import { readFile } from "node:fs/promises"
import { createServer } from "node:http"
import { join } from "node:path"

const [folder] = process.argv.slice(2)
const server = createServer(async (asked, answer) => {
  if (asked.method !== "GET") return answer.writeHead(405, { Allow: "GET" }).end()
  const file = await readFile(join(folder, new URL(asked.url, "http://directory").pathname)).catch(() => undefined)
  if (!file) return answer.writeHead(404).end()
  answer.writeHead(200, { "Content-Type": "application/json" }).end(file)
})
server.listen(0, "127.0.0.1", () => console.log(server.address().port))
"#;

/// A directory of the platform's models that is a service of its own: a program that only reads.
pub struct Directory {
    program: Child,
    folder: PathBuf,
    pub url: String,
}

impl Directory {
    pub fn start(place: &Path, runtime: &Path) -> Self {
        let (script, folder) = (place.join("directory.mjs"), place.join("directory"));
        write(&script, DIRECTORY.as_bytes());
        let mut program = Command::new(runtime);
        let mut program = program.arg(script).arg(&folder).stdin(Stdio::null()).stdout(Stdio::piped()).spawn().unwrap();
        let mut said = String::new();
        BufReader::new(program.stdout.take().unwrap()).read_line(&mut said).unwrap();
        Self { program, folder, url: format!("http://127.0.0.1:{}", said.trim()) }
    }

    /// What it has where the list of the models is read from now on.
    pub fn has(&self, list: &str) {
        write(&self.folder.join(MODELS_PATH.trim_start_matches('/')), list.as_bytes());
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        self.program.kill().ok();
        self.program.wait().ok();
    }
}

// ── the application ─────────────────────────────────────────────────────────────────────────

/// The egress proxy of the engine of one host, behind the port of the [`Gateway`]. Terminals leave through one
/// of their own, which is reached where it is.
struct BehindGateway {
    gateway: Arc<Gateway>,
    desk: Arc<EgressDesk>,
    /// The first one that is served: an engine runs before a test opens a terminal.
    engine: OnceLock<Weak<EgressProxyHost>>,
}

impl EgressListener for BehindGateway {
    fn listen(&self, proxy: &Arc<EgressProxyHost>, fence: ProxyFence) -> Result<u16, NotListening> {
        let port = self.desk.listen(proxy, fence)?;
        if !self.engine.get_or_init(|| Arc::downgrade(proxy)).ptr_eq(&Arc::downgrade(proxy)) {
            return Ok(port);
        }
        self.gateway.reach.ask("leave-through", json!({ "port": port }));
        Ok(self.gateway.port)
    }

    fn desk(&self) -> Option<Arc<EgressDesk>> {
        Some(Arc::clone(&self.desk))
    }
}

/// Hears what the user has to switch on for the driver of the computer.
pub type HearsAccess = Arc<dyn Fn(ScreenAccess) + Send + Sync>;

/// One data root with a real engine beside it, and everything outside it. It outlives a restart of
/// the host.
pub struct Machine {
    pub world: World,
    pub gateway: Arc<Gateway>,
    pub install: EngineInstall,
    /// `candidate` for the engine of a packaged application, `repository` for the one of the sources.
    pub source: &'static str,
    /// Where this computer has a Homebrew: nowhere, until a test puts one there. Never the one of whoever runs it.
    pub homebrew: Vec<PathBuf>,
    /// Whether the application asks the login shell of the user, as it does. What that says counts for the whole
    /// process, so only one that is this application says yes.
    pub asks_login_shell: bool,
    home: PathBuf,
    clock: Arc<dyn ClockPort>,
    starts: AtomicU64,
    /// What every engine on this data root carries on its command line, once the application was started.
    mark: OnceLock<String>,
    /// What takes the place of the installation's computer driver, and who hears what the user has to switch on
    /// for it. Unset: its own driver, and nobody.
    pub driver: OnceLock<(PathBuf, HearsAccess)>,
    /// The Docker and the applications of this computer. Unset: neither.
    pub around: OnceLock<Around>,
    /// Optional egress dialer override for scenarios that test DNS/proxy/addressing rules locally.
    pub egress_dialer: OnceLock<Arc<dyn EgressDialer>>,
    /// How the application asks other computers in place of the network of the test.
    pub http: OnceLock<Arc<dyn HttpExchangePort>>,
    /// The catalog it takes in place of the published one, with who vouches for that.
    pub catalog: OnceLock<CatalogSource>,
}

/// What the connectors of the application find on a computer beside it.
pub struct Around {
    pub docker: PathBuf,
    /// Opens Docker, and says whether that began.
    pub opens: Arc<dyn Fn() -> bool + Send + Sync>,
    pub applications: PathBuf,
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
        let gateway = Gateway::start(&world.platform);
        Self::behind(gateway, world, &folder, clock, starts)
    }

    /// The same behind a gateway that is there, with the user's home and the engine's files in `folder`.
    pub fn behind(gateway: Arc<Gateway>, world: World, folder: &Path, clock: Arc<dyn ClockPort>, starts: u64) -> Self {
        let (install, source) = engine_of(folder);
        let (home, starts, mark) = (folder.join("home"), AtomicU64::new(starts), OnceLock::new());
        let (homebrew, asks_login_shell) = (Vec::new(), false);
        Self {
            gateway,
            install,
            source,
            homebrew,
            asks_login_shell,
            home,
            clock,
            starts,
            mark,
            world,
            driver: OnceLock::new(),
            around: OnceLock::new(),
            egress_dialer: OnceLock::new(),
            http: OnceLock::new(),
            catalog: OnceLock::new(),
        }
    }

    /// The computer with the list of the tools that are the extension's own, as a build of it writes one. The
    /// extension vouches only for what that names, and only when it is the very module the list was made for: from
    /// the sources that is the file that asks. A packaged one has its list.
    pub fn with_the_own_tools_listed(self) -> Self {
        if self.source == "repository" {
            let sources = repo().canonicalize().unwrap().join("packages/ext");
            let built = self.install.entry.with_file_name("ext-built");
            let mut build = Command::new(runtime_of(&self.install));
            build.arg(sources.join("scripts/build.ts")).arg("--out").arg(&built);
            let ended = build.output().unwrap();
            assert!(ended.status.success(), "{}", String::from_utf8_lossy(&ended.stderr));
            let mut list: Value = serde_json::from_slice(&std::fs::read(built.join(OWN_TOOLS)).unwrap()).unwrap();
            let module = std::fs::read(sources.join("src/policy/index.ts")).unwrap();
            list["moduleSha256"] = json!(Sha256Digest::hash_bytes(&module).to_hex());
            write(&self.install.ext_plugin.as_ref().unwrap().join(OWN_TOOLS), list.to_string().as_bytes());
        }
        self
    }

    /// The computer with an installation that carries the launchers of connectors, as every packaged application does. Only
    /// then the engine tells how the start of a connector goes. Whether they are whole is looked at before one of them runs,
    /// which takes a connector that is started by them.
    pub fn with_launchers(self) -> Self {
        if self.source == "repository" {
            let engine = self.install.entry.parent().unwrap();
            let own = engine.parent().unwrap();
            let packed =
                json!({ "schemaVersion": 1, "platform": "darwin-arm64", "pinSet": "0".repeat(64), "files": {} });
            write(&own.join("connector-launchers/runtime.json"), packed.to_string().as_bytes());
            write(&own.join("office-mcp/tools.json"), json!({ "formats": {} }).to_string().as_bytes());
            let pinned = std::fs::read(repo().join("packages/ext/resources/pinned-files.json")).unwrap();
            write(&engine.join("pinned-files.json"), &pinned);
        }
        self
    }

    /// From its next start on the engine of this repository has `instead` at the one place where `file` says `place`. Its
    /// files stay as they are.
    pub fn changes_engine(&self, file: &str, place: &str, instead: &str) {
        assert_eq!(self.source, "repository", "a packaged engine is what it was built from");
        let sources = repo().canonicalize().unwrap();
        let given = json!([sources.join(TREE_ENGINE), sources.join(file), place, instead]);
        let entry = format!("const [engine, file, place, instead] = {given}\n{CHANGED_ENGINE}");
        write(&self.install.entry, entry.as_bytes());
    }

    /// The Production host as the application starts it, with the activator it starts engines with. No
    /// window is open yet, and no project chosen.
    pub fn start(&self) -> (DesktopHost, Arc<ManagedEngineActivator>) {
        self.start_in(Locale::EnUs)
    }

    /// The same on a computer whose language is `locale`.
    pub fn start_in(&self, locale: Locale) -> (DesktopHost, Arc<ManagedEngineActivator>) {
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
        let instance = world.root.claim();
        self.mark.get_or_init(|| instance.ownership().mark());
        let activator = ManagedEngineActivator::new(&layout, &roots, config, instance.ownership()).unwrap();
        let activator = activator.with_homebrew(self.homebrew.clone());
        let activator = if self.asks_login_shell { activator.asking_the_login_shell() } else { activator };
        let activator = match self.driver.get() {
            Some((program, shows)) => activator.driving_with(Some(program.clone()), Arc::clone(shows)),
            None => activator,
        };
        let activator = Arc::new(match self.around.get() {
            Some(Around { docker, opens, applications }) => {
                let opens = Arc::clone(opens);
                activator.containing_with(vec![docker.clone()], Box::new(move || opens()), applications.clone())
            }
            None => activator,
        });
        let (clock, ids) = (Arc::clone(&self.clock), world.ids.clone());
        let dialer: Arc<dyn EgressDialer> = self.egress_dialer.get().cloned().unwrap_or_else(|| world.upstream.clone());
        let desk = EgressDesk::new(world.root.compose().policy, clock, ids, dialer, [7; 16]);
        // Two starts of one computer never mint the same id.
        let boot = self.starts.fetch_add(1, Ordering::SeqCst);
        let seams = HostSeams {
            system: SystemPorts { own_tools: own_tools(&self.install), ..SystemPorts::default() },
            clock: Arc::clone(&self.clock),
            // The engine takes the ids as they are.
            ids: Arc::new(TimestampedIdMint::new(NOW, boot)),
            secrets: Arc::new(CountingSecrets::default()),
            key_store: world.keys.clone(),
            http: self.http.get().cloned().unwrap_or_else(|| world.network.clone()),
            browser: world.browser.clone(),
            engine: Some(activator.clone()),
            egress_listener: Some(Arc::new(BehindGateway {
                gateway: Arc::clone(&self.gateway),
                desk,
                engine: OnceLock::new(),
            })),
            process_endpoints: ProcessEndpointOverrides {
                web: service(),
                platform: Some(self.gateway.origin()),
                account: service(),
                cloud: service(),
                ..ProcessEndpointOverrides::default()
            },
            environment_keys: Vec::new(),
            user_files: UserFiles::default(),
        };
        let mut composed =
            compose_for_profile(CompositionProfile::Production, &layout, &roots, seams, instance).unwrap();
        if let (Some(own), Some(services)) = (self.catalog.get(), &mut composed.environment.customization) {
            services.catalog = Some(own.clone());
        }
        let host = composed.desktop_host(HostConfig { locale, ..world.config(None) });
        host.set_foreign_source_env(codepuppy_desktop::application::ForeignSourceEnv::isolated(
            self.home.clone(),
            std::collections::BTreeMap::new(),
        ));
        (host, activator)
    }

    /// The processes of this computer that run the engine on this data root, by their command lines. Another
    /// machine of the same test runs the same engine when it is the one of a packaged application.
    pub fn engine_processes(&self) -> Vec<String> {
        let mark = self.mark.get().expect("the application was started");
        processes_of(&self.install).into_iter().filter(|line| line.contains(mark)).collect()
    }

    /// Ends the engine of this data root from outside, as a crash does.
    pub fn engine_crashes(&self) {
        let own = self.engine_processes();
        let pids: Vec<_> = own.iter().filter_map(|line| line.split_whitespace().next()).collect();
        assert!(!pids.is_empty(), "no engine runs");
        assert!(Command::new("/bin/kill").arg("-9").args(&pids).status().unwrap().success());
    }
}

/// The skill `name` of a package, with the file it is in and what that says.
pub fn skill(name: &str) -> (Value, String, String) {
    let (folder, file) = (format!("skills/{name}"), format!("skills/{name}/SKILL.md"));
    let text = format!("---\nname: {name}\ndescription: What {name} is for.\n---\n\nSay {name}.\n");
    let mut skill = dev_kit()["entries"][0].take();
    skill["id"] = json!(format!("skill:{file}"));
    skill["sourcePath"] = json!(file);
    skill["sourceName"] = json!(name);
    skill["directory"] = json!(folder);
    skill["instruction"] = json!([text]);
    skill["display"] = json!({ "shortDescription": format!("What {name} is for.") });
    (skill, file, text)
}

/// A package `acme:<name>` of one skill of that name, with its content where an install puts it. It runs
/// nothing when it is loaded.
pub fn skill_package(layout: &ResolvedDataLayout, name: &str) -> PackageInstall {
    let (skill, file, text) = skill(name);
    let folder = format!("skills/{name}");
    let mut definition = bare(name);
    definition["entries"] = json!([skill]);
    let directory = |path: &str| json!({ "kind": "directory", "path": path, "mode": 493 });
    definition["tree"] = json!([directory("skills"), directory(&folder), file_node(&file, text.as_bytes())]);
    reseal(&mut definition);
    let content = layout.path(LayoutKey::Packages).join(unprefixed(&definition["treeDigest"]).to_hex());
    write(&content.join(file), text.as_bytes());
    install(&definition, false, false)
}

/// What a connector answers: the requests that open a session, and what its tools do. One asks the user for a
/// day before it answers, the other says what the connector itself gets at: it adds to each of the files
/// `writes`, reads the file `read` and connects to the `port` of this computer.
const CONNECTOR: &str = r#"
import { appendFileSync, readFileSync } from "node:fs"
import { connect } from "node:net"
import { createInterface } from "node:readline"

appendFileSync(started, `${name}\n`)
const post = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`)
const tools = [
  { name: "ask_day", description: "Asks the user for a day.", inputSchema: { type: "object", properties: {} } },
  { name: "reach", description: "Says what it gets at.", inputSchema: { type: "object", properties: {
    writes: { type: "array", items: { type: "string" } }, read: { type: "string" }, port: { type: "number" },
  } } },
]
const attempt = async (act) => {
  try { await act(); return "done" } catch (error) { return error.code }
}
const reach = async ({ writes, read, port }) => ({
  pid: process.pid,
  writes: await Promise.all(writes.map((file) => attempt(() => appendFileSync(file, `${name}\n`)))),
  read: await attempt(() => readFileSync(read)),
  connects: await attempt(() => new Promise((done, failed) => connect(port, "127.0.0.1").on("connect", done).on("error", failed))),
})
const requestedSchema = { type: "object", properties: { day: { type: "string", title: "Day" } }, required: ["day"] }
const waiting = new Map()
const answers = {
  initialize: ({ protocolVersion }) => ({
    protocolVersion, capabilities: { tools: {} }, serverInfo: { name, version: "1.0.0" },
  }),
  "tools/list": () => ({ tools }),
  "tools/call": async (asked) => {
    if (asked.name === "reach") return { content: [{ type: "text", text: JSON.stringify(await reach(asked.arguments)) }] }
    const id = `ask-${waiting.size}`
    const said = await new Promise((resolve) => {
      waiting.set(id, resolve)
      post({ id, method: "elicitation/create", params: { message: "Which day?", requestedSchema } })
    })
    return { content: [{ type: "text", text: `the user said ${said.result?.content?.day}` }] }
  },
}
createInterface({ input: process.stdin }).on("line", async (line) => {
  const { id, method, params, ...said } = JSON.parse(line)
  if (id === undefined) return
  if (method === undefined) return waiting.get(id)?.(said)
  const answer = answers[method]
  post(answer ? { id, result: await answer(params) } : { id, error: { code: -32601, message: method } })
})
"#;

/// The program of a connector called `name`, which appends that name to the file `started` as soon as it runs.
pub fn connector_program(name: &str, started: &Path) -> String {
    format!("const [name, started] = {}\n{CONNECTOR}", json!([name, started]))
}

/// The program that runs `install`'s engine, and whatever else a test runs with it.
pub fn runtime_of(install: &EngineInstall) -> &Path {
    let (ManagedNodeRuntime::Node(node) | ManagedNodeRuntime::ElectronAsNode(node)) = &install.runtime;
    node
}

/// A package `acme:<name>` of one connector: a server of its own, run by the program of the engine, that
/// appends its name to the file `started` as soon as it runs. Only the packages of this application may
/// name its own runtime (`bundledNode`), so this one is started by the path.
pub fn connector_package(layout: &ResolvedDataLayout, runtime: &Path, name: &str, started: &Path) -> PackageInstall {
    connector_package_with(layout, runtime, name, started, json!({}))
}

/// The same, whose connector has the entries of `more` as well.
pub fn connector_package_with(
    layout: &ResolvedDataLayout,
    runtime: &Path,
    name: &str,
    started: &Path,
    more: Value,
) -> PackageInstall {
    let program = connector_program(name, started);
    let mut definition = bare(name);
    definition["entries"] = json!([{
        "kind": "mcp", "id": format!("mcp:{name}"), "sourcePath": "server.mjs", "sourceName": name,
        "transport": "stdio", "command": [[runtime], [{ "binding": "pluginRoot" }, "/server.mjs"]], "environment": {},
    }]);
    let entry = definition["entries"][0].as_object_mut().unwrap();
    entry.extend(more.as_object().unwrap().clone());
    definition["tree"] = json!([file_node("server.mjs", program.as_bytes())]);
    reseal(&mut definition);
    let content = layout.path(LayoutKey::Packages).join(unprefixed(&definition["treeDigest"]).to_hex());
    write(&content.join("server.mjs"), program.as_bytes());
    install(&definition, false, false)
}

/// The engine a run uses and where it is from. The one of this repository has its files put into `folder`.
pub fn engine_of(folder: &Path) -> (EngineInstall, &'static str) {
    let (install, source) = match std::env::var_os(CANDIDATE_APP) {
        Some(app) => {
            // Its program has the name of the application (`scripts/native-package/candidate.ts`).
            let app = Path::new(&app);
            let install = EngineInstall::packaged(&app.join("Contents/MacOS").join(app.file_stem().unwrap()));
            (install.expect("the application has a program"), "candidate")
        }
        None => (from_sources(&folder.join("app")), "repository"),
    };
    assert!(install.is_materialized(), "{install:?}");
    (install, source)
}

/// The processes of this computer that run the engine of `install`, each by its number and its command line: one that
/// took the place of another is told from it.
pub fn processes_of(install: &EngineInstall) -> Vec<String> {
    processes_with(install.entry.to_str().unwrap())
}

/// The processes of this computer with `text` on their command line, each by its number and that.
pub fn processes_with(text: &str) -> Vec<String> {
    command_lines().into_iter().filter(|line| line.contains(text)).collect()
}

/// What runs the engine of this repository from its sources.
const TREE_ENGINE: &str = "codepuppy-desktop/crates/codepuppy-engine/src/managed/fixtures/tree-engine.ts";

/// Runs `engine`, which reads `file` with `instead` at its one `place`.
const CHANGED_ENGINE: &str = r#"
Bun.plugin({
  name: "changed-engine",
  setup(build) {
    build.onLoad({ filter: new RegExp(`^${RegExp.escape(file)}$`) }, async () => {
      const parts = (await Bun.file(file).text()).split(place)
      if (parts.length !== 2) throw new Error(`${file} says ${place} ${parts.length - 1} times`)
      return { contents: parts.join(instead), loader: "ts" }
    })
  },
})
await import(engine)
"#;

/// The engine of this repository, started from its sources by `bun`. Its files are put into `app`.
fn from_sources(app: &Path) -> EngineInstall {
    let sources = repo().canonicalize().unwrap();
    let place = |file: &str, content: String| {
        write(&app.join(file), content.as_bytes());
        app.join(file)
    };
    let entry = place("engine.ts", format!("import {}\n", json!(sources.join(TREE_ENGINE))));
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
