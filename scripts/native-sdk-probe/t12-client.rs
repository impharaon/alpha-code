//! One model call through the pinned `opencode-ai`, over a real TCP socket.
//!
//! `verify-t12.ts` copies this file into a crate outside the repository, builds it against the pinned upstream source
//! and starts it once per scenario. The first line of standard input is the job, the last line of standard output is
//! what the SDK reported. What went over the wire is judged by the endpoint in the other process, not here.
//!
//! A job `{"bridge":true}` turns the process into the Rust half of the seam that `rust-bridge.ts` drives: many calls in
//! one process, the host's HTTP hooks asked over standard output and input, every event handed to the host as the JSON
//! the SDK gives it. Each call is one `Client::stream`. Tools are declared to the model and never given a handler.

use std::collections::{BTreeMap, HashMap};
use std::future::IntoFuture;
use std::io::BufRead;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use opencode_ai::providers::{anthropic::Anthropic, google::Google, openai_compatible::OpenAiCompatible};
use opencode_ai::transport::{BodyStream, BoxFuture};
use opencode_ai::{
    AiError, AuthSource, Client, EventStream, HttpOptions, HttpRequest, HttpResponse, Message, Model, Request,
    StreamEvent, ToolDefinition, Transport, TransportError, middleware_fn,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

type Failure = Box<dyn std::error::Error + Send + Sync>;

// ── the transport: HTTP/1.1 on a socket to this computer ────────────────────────────────────

/// Counts what the SDK hands over and opens one socket for each. Nothing but 127.0.0.1 is ever dialled: a request for
/// another host is refused here and counted.
#[derive(Clone, Default)]
struct Loopback {
    sends: Arc<AtomicUsize>,
    to_other_hosts: Arc<AtomicUsize>,
    /// Written on every request of a bridged call, below the SDK and out of reach of the host's hooks, so the endpoint
    /// can tell which requests this process sent.
    call: Option<String>,
}

impl Transport for Loopback {
    fn send(&self, mut request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
        self.sends.fetch_add(1, Ordering::SeqCst);
        if let Some(call) = &self.call {
            request.set_header("x-t12-rust-call", call);
        }
        let target = url::Url::parse(&request.url).ok();
        match target.filter(|url| url.scheme() == "http" && url.host_str() == Some("127.0.0.1")) {
            Some(target) => Box::pin(exchange(target, request)),
            None => {
                self.to_other_hosts.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Err(TransportError::new("only a loopback endpoint is dialled")) })
            }
        }
    }
}

fn broken(error: impl std::fmt::Display) -> TransportError {
    TransportError::new(error.to_string())
}

async fn exchange(target: url::Url, request: HttpRequest) -> Result<HttpResponse, TransportError> {
    let port = target.port().ok_or_else(|| broken("the endpoint has no port"))?;
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.map_err(broken)?;

    let path = target.query().map_or_else(|| target.path().to_owned(), |query| format!("{}?{query}", target.path()));
    let body = request.body.unwrap_or_default();
    let mut head = format!("{} {path} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n", request.method);
    for (name, value) in &request.headers {
        head += &format!("{name}: {value}\r\n");
    }
    head += &format!("content-length: {}\r\n\r\n", body.len());
    socket.write_all(head.as_bytes()).await.map_err(broken)?;
    socket.write_all(&body).await.map_err(broken)?;

    let mut buffer = BytesMut::new();
    let end = loop {
        if let Some(end) = find(&buffer, b"\r\n\r\n") {
            break end;
        }
        fill(&mut socket, &mut buffer).await?;
    };
    let head = String::from_utf8(buffer.split_to(end + 4).to_vec()).map_err(broken)?;
    let mut lines = head.split("\r\n");
    let status = lines.next().and_then(|line| line.split(' ').nth(1)).and_then(|code| code.parse().ok());
    let headers: BTreeMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    if headers.get("transfer-encoding").map(String::as_str) != Some("chunked") {
        return Err(broken("the endpoint answers in chunks"));
    }
    // The body owns the socket: whoever drops the body closes the connection.
    let body: BodyStream = Box::pin(futures_util::stream::try_unfold((socket, buffer), |(mut socket, mut buffer)| async {
        let chunk = next_chunk(&mut socket, &mut buffer).await?;
        Ok(chunk.map(|chunk| (chunk, (socket, buffer))))
    }));
    Ok(HttpResponse { status: status.ok_or_else(|| broken("no status line"))?, headers, body })
}

fn find(buffer: &[u8], wanted: &[u8]) -> Option<usize> {
    buffer.windows(wanted.len()).position(|window| window == wanted)
}

async fn fill(socket: &mut TcpStream, buffer: &mut BytesMut) -> Result<(), TransportError> {
    if socket.read_buf(buffer).await.map_err(broken)? == 0 {
        return Err(broken("the endpoint closed the connection in the middle of its answer"));
    }
    Ok(())
}

/// The next chunk of a chunked body, `None` at the last one.
async fn next_chunk(socket: &mut TcpStream, buffer: &mut BytesMut) -> Result<Option<Bytes>, TransportError> {
    loop {
        if let Some(line) = find(buffer, b"\r\n") {
            let size = std::str::from_utf8(&buffer[..line]).map_err(broken)?;
            let size = usize::from_str_radix(size, 16).map_err(broken)?;
            if buffer.len() >= line + 2 + size + 2 {
                let mut chunk = buffer.split_to(line + 2 + size + 2);
                let data = chunk.split_off(line + 2).split_to(size).freeze();
                return Ok((size > 0).then_some(data));
            }
        }
        fill(socket, buffer).await?;
    }
}

// ── the job ─────────────────────────────────────────────────────────────────────────────────

fn text(job: &Value, key: &str) -> Result<String, Failure> {
    job[key].as_str().map(str::to_owned).ok_or_else(|| format!("the job has no {key}").into())
}

/// The model of the job. `auth` is `explicit` with a `key`, `none`, or `environment`: what the provider does by itself.
fn model(job: &Value) -> Result<Model, Failure> {
    let (base, id, auth) = (text(job, "baseUrl")?, text(job, "model")?, text(job, "auth")?);
    let key = if auth == "explicit" { text(job, "key")? } else { String::new() };
    macro_rules! with_auth {
        ($provider:expr) => {
            match auth.as_str() {
                "explicit" => $provider.api_key(key).model(id),
                "none" => $provider.auth(AuthSource::None).model(id),
                "environment" => $provider.model(id),
                other => return Err(format!("unknown auth {other}").into()),
            }
        };
    }
    Ok(match text(job, "provider")?.as_str() {
        "anthropic" => with_auth!(Anthropic::from_env().base_url(base)),
        "google" => with_auth!(Google::from_env().base_url(base)),
        "openai-compatible" => with_auth!(OpenAiCompatible::with_id(text(job, "providerId")?, base)),
        other => return Err(format!("unknown provider {other}").into()),
    })
}

#[derive(Default)]
struct Heard {
    text: String,
    events: Vec<String>,
    tool_calls: Vec<Value>,
    tool_input_deltas: usize,
    finish: Value,
}

impl Heard {
    fn take(&mut self, event: &StreamEvent) -> Result<(), Failure> {
        let kind = serde_json::to_value(event)?["type"].as_str().unwrap_or("?").to_owned();
        if self.events.last() != Some(&kind) {
            self.events.push(kind);
        }
        match event {
            StreamEvent::TextDelta(delta) => self.text += &delta.text,
            StreamEvent::ToolInputDelta(_) => self.tool_input_deltas += 1,
            StreamEvent::ToolCall(call) => self.tool_calls.push(json!({ "name": call.name, "input": call.input })),
            StreamEvent::Finish(finish) => {
                let usage = finish.usage.as_ref();
                self.finish = json!({
                    "reason": finish.finish.reason,
                    "usage": {
                        "input": usage.and_then(|usage| usage.input_tokens),
                        "output": usage.and_then(|usage| usage.output_tokens),
                        "total": usage.and_then(|usage| usage.total_tokens),
                    },
                });
            }
            _ => {}
        }
        Ok(())
    }

    async fn all_of(&mut self, stream: &mut EventStream) -> Result<Option<AiError>, Failure> {
        while let Some(event) = stream.next().await {
            match event {
                Ok(event) => self.take(&event)?,
                Err(error) => return Ok(Some(error)),
            }
        }
        Ok(None)
    }
}

fn tell(phase: &str) {
    println!("{}", json!({ "phase": phase }));
}

async fn told(lines: &mut UnboundedReceiver<String>, wanted: &str) -> Result<(), Failure> {
    match lines.recv().await {
        Some(line) if line == wanted => Ok(()),
        other => Err(format!("expected {wanted}, got {other:?}").into()),
    }
}

// ── the bridge ──────────────────────────────────────────────────────────────────────────────

/// One bridged call: the questions it put to the host and has no answer to yet.
#[derive(Default)]
struct Seam {
    call: String,
    asked: AtomicUsize,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
}

impl Seam {
    /// Runs one hook of the host, which may refuse. The call waits here, and dropping the call drops the wait.
    async fn ask(&self, hook: &str, facts: Value) -> Result<Value, TransportError> {
        let number = self.asked.fetch_add(1, Ordering::SeqCst) as u64;
        let (answer, answered) = oneshot::channel();
        self.waiting.lock().unwrap().insert(number, answer);
        println!("{}", json!({ "call": self.call, "ask": number, "hook": hook, "facts": facts }));
        let answer = answered.await.map_err(|_| broken("the host went away"))?;
        answer["refuse"].as_str().map_or(Ok(answer.clone()), |reason| Err(broken(reason)))
    }

    fn answer(&self, said: &Value) {
        let waiting = said["ask"].as_u64().and_then(|number| self.waiting.lock().unwrap().remove(&number));
        if let Some(waiting) = waiting {
            let _ = waiting.send(said["answer"].clone());
        }
    }
}

fn headers(value: &Value) -> BTreeMap<String, String> {
    let given = value["headers"].as_object().into_iter().flatten();
    given.map(|(name, value)| (name.to_ascii_lowercase(), value.as_str().unwrap_or_default().to_owned())).collect()
}

fn status(value: &Value) -> Result<u16, TransportError> {
    let status = value["status"].as_u64().and_then(|status| u16::try_from(status).ok());
    status.ok_or_else(|| broken("the host gave no status"))
}

/// The host's `http.request` and `http.response` around one exchange. The host may change the request, or answer it
/// itself, in which case nothing reaches the transport.
async fn hooked(
    seam: Arc<Seam>,
    mut request: HttpRequest,
    next: opencode_ai::Next,
) -> Result<HttpResponse, TransportError> {
    let body = request.body.as_ref().map(|body| String::from_utf8_lossy(body).into_owned());
    let facts = json!({ "method": request.method, "url": request.url, "headers": request.headers, "body": body });
    let answer = seam.ask("http.request", facts).await?;
    if let Some(direct) = answer.get("respond") {
        let body = Bytes::from(direct["body"].as_str().unwrap_or_default().to_owned());
        let body: BodyStream = Box::pin(futures_util::stream::iter([Ok(body)]));
        return Ok(HttpResponse { status: status(direct)?, headers: headers(direct), body });
    }
    let sent = &answer["send"];
    request.url = sent["url"].as_str().ok_or_else(|| broken("the host gave no url"))?.to_owned();
    request.headers = headers(sent);
    request.body = sent["body"].as_str().map(|body| Bytes::from(body.to_owned()));
    let mut response = next.run(request).await?;
    let facts = json!({ "status": response.status, "headers": response.headers });
    let seen = seam.ask("http.response", facts).await?;
    response.status = status(&seen)?;
    response.headers = headers(&seen);
    Ok(response)
}

async fn bridged(job: &Value, seam: &Arc<Seam>, transport: &Loopback) -> Result<Option<AiError>, Failure> {
    let client = Client::builder().transport(Arc::new(transport.clone())).build()?;
    let messages: Vec<Message> = serde_json::from_value(job["messages"].clone())?;
    let tools: Vec<ToolDefinition> = serde_json::from_value(job["tools"].clone())?;
    let mut request = Request::messages(model(job)?, messages).tools(tools);
    if let Some(system) = job["system"].as_str() {
        request = request.system(system);
    }
    if let Some(limit) = job["maxTokens"].as_u64() {
        request = request.max_tokens(limit);
    }
    request = request
        .http(headers(job).into_iter().fold(HttpOptions::default(), |http, (name, value)| http.header(name, value)));
    let hooks = Arc::clone(seam);
    let call = client.stream(request).middleware(middleware_fn(move |request, next| hooked(Arc::clone(&hooks), request, next)));
    let mut stream = match call.await {
        Ok(stream) => stream,
        Err(error) => return Ok(Some(error)),
    };
    while let Some(event) = stream.next().await {
        match event {
            Ok(event) => println!("{}", json!({ "call": seam.call, "event": event })),
            Err(error) => return Ok(Some(error)),
        }
    }
    Ok(None)
}

/// The name upstream gives the reason in both languages, such as `RateLimit`.
fn reason(error: &AiError) -> String {
    format!("{:?}", error.reason()).chars().take_while(char::is_ascii_alphanumeric).collect()
}

fn described(error: &AiError) -> Value {
    json!({
        "reason": reason(error),
        "message": error.message(),
        "status": error.status(),
        "retryable": error.is_retryable(),
        "retryAfterMs": error.retry_after().map(|after| after.as_millis() as u64),
    })
}

/// Runs calls until the host closes its end. Aborting the task of a call drops everything the SDK holds for it.
async fn bridge(mut lines: UnboundedReceiver<String>) -> Result<(), Failure> {
    let mut calls: HashMap<String, (Arc<Seam>, JoinHandle<()>)> = HashMap::new();
    while let Some(line) = lines.recv().await {
        let said: Value = serde_json::from_str(&line)?;
        let id = text(&said, "call")?;
        match said["do"].as_str() {
            Some("start") => {
                let seam = Arc::new(Seam { call: id.clone(), ..Seam::default() });
                let (asking, job, call) = (Arc::clone(&seam), said["job"].clone(), id.clone());
                let task = tokio::spawn(async move {
                    let transport = Loopback { call: Some(call.clone()), ..Loopback::default() };
                    let (error, failure) = match bridged(&job, &asking, &transport).await {
                        Ok(error) => (error.as_ref().map(described), None),
                        Err(failure) => (None, Some(failure.to_string())),
                    };
                    println!("{}", json!({ "call": call, "end": {
                        "sends": transport.sends.load(Ordering::SeqCst),
                        "sendsToOtherHosts": transport.to_other_hosts.load(Ordering::SeqCst),
                        "error": error,
                        "failure": failure,
                    } }));
                });
                calls.insert(id, (seam, task));
            }
            Some("answer") => {
                if let Some((seam, _)) = calls.get(&id) {
                    seam.answer(&said);
                }
            }
            Some("cancel") => {
                if let Some((_, task)) = calls.remove(&id) {
                    task.abort();
                    // The task is over only when its future, and with it the socket, is gone.
                    let cancelled = task.await.is_err_and(|ended| ended.is_cancelled());
                    let alive = tokio::runtime::Handle::current().metrics().num_alive_tasks();
                    println!("{}", json!({ "call": id, "dropped": { "cancelled": cancelled, "tasksAlive": alive } }));
                }
            }
            other => return Err(format!("the host said {other:?}").into()),
        }
    }
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<(), Failure> {
    // A plain thread reads the orchestrator, so that every task of the runtime is one the SDK started.
    let (sender, mut lines) = unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let job: Value = serde_json::from_str(&lines.recv().await.ok_or("no job")?)?;
    if job["bridge"] == true {
        return bridge(lines).await;
    }

    let transport = Loopback::default();
    let client = Client::builder().transport(Arc::new(transport.clone())).build()?;
    let mut request = Request::prompt(model(&job)?, "What is the weather in Paris?");
    if job["tool"].is_string() {
        let schema = json!({ "type": "object", "properties": { "city": { "type": "string" } }, "required": ["city"] });
        request = request.tool(ToolDefinition::new(text(&job, "tool")?, "Get current weather for a city.", schema));
    }

    // The platform route: what the extension's `http.request` hook does to a request, done by a middleware.
    let before = Arc::new(Mutex::new(Value::Null));
    let start = || {
        let mut call = client.stream(request.clone());
        if let Some(rewrite) = job["rewrite"].as_object() {
            let (rewrite, before) = (rewrite.clone(), Arc::clone(&before));
            call = call.middleware(middleware_fn(move |mut request, next| {
                *before.lock().unwrap() =
                    json!({ "url": request.url, "authorized": request.headers.contains_key("authorization") });
                request.url = rewrite["url"].as_str().unwrap_or_default().to_owned();
                for (name, value) in rewrite["headers"].as_object().into_iter().flatten() {
                    request.set_header(name, value.as_str().unwrap_or_default());
                }
                next.run(request)
            }));
        }
        call.into_future()
    };

    let mut heard = Heard::default();
    let mut error = None;
    match job["cancel"].as_str() {
        // The stream is dropped after its first text. The client stays, so the drop alone ends the connection.
        Some("after-first-text") => {
            let mut stream = start().await?;
            while heard.text.is_empty() {
                heard.take(&stream.next().await.ok_or("the stream ended early")??)?;
            }
            drop(stream);
            tell("dropped");
            told(&mut lines, "disconnected").await?;
        }
        // The call is dropped while the endpoint has the request and has not answered.
        Some("before-headers") => {
            let mut call = Box::pin(start());
            tokio::select! {
                _ = &mut call => return Err("the endpoint answered".into()),
                line = lines.recv() => if line.as_deref() != Some("cancel") { return Err("no cancel".into()) },
            }
            drop(call);
            tell("dropped");
            told(&mut lines, "disconnected").await?;
        }
        Some(other) => return Err(format!("unknown cancel {other}").into()),
        None => {
            for _ in 0..job["calls"].as_u64().unwrap_or(1) {
                error = match start().await {
                    Ok(mut stream) => heard.all_of(&mut stream).await?,
                    Err(error) => Some(error),
                };
            }
        }
    }

    // Long enough for a repeat the SDK would have scheduled by itself, or for a task it left behind to show.
    tokio::time::sleep(Duration::from_millis(job["settleMs"].as_u64().unwrap_or(100))).await;
    let error = error.map(|error| {
        json!({
            "status": error.status(),
            "retryable": error.is_retryable(),
            "retryAfterMs": error.retry_after().map(|after| after.as_millis() as u64),
        })
    });
    let report = json!({
        "phase": "done",
        "sends": transport.sends.load(Ordering::SeqCst),
        "sendsToOtherHosts": transport.to_other_hosts.load(Ordering::SeqCst),
        "text": heard.text,
        "events": heard.events,
        "toolCalls": heard.tool_calls,
        "toolInputDeltas": heard.tool_input_deltas,
        "finish": heard.finish,
        "error": error,
        "beforeRewrite": *before.lock().unwrap(),
        "tasksAlive": tokio::runtime::Handle::current().metrics().num_alive_tasks(),
    });
    println!("{report}");
    // Stay until the orchestrator has looked for open sockets: the end of the process would close them all.
    while lines.recv().await.is_some() {}
    Ok(())
}
