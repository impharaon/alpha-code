//! HTTPS through the operating system's `curl`, which brings the system trust store. Everything
//! that may be secret (URL, headers, body) goes through the configuration read from stdin, never
//! through an argument, and curl is never told to follow a redirect: a followed redirect would
//! repeat a request, and its credential, to another address.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_platform::{HostTarget, ManagedChild, ProcessSpec, host_target};

use super::wire::{AbortHandle, ExchangeTicket, ResponseReader, Source, lock};
use super::{EngineHttpClient, EngineRequest, ExchangeFailure, NotSentReason, failure_after_send};

/// Longest configuration line curl reads (`MAX_CONFIG_LINE_LENGTH` is 10 MiB); a body is one line.
const MAX_CONFIG_LINE_BYTES: usize = 9 * 1024 * 1024;
/// How long curl is given to exit once its output ended.
const EXIT_WAIT: Duration = Duration::from_secs(2);
const EXIT_POLL: Duration = Duration::from_millis(5);
/// What curl needs of the environment: the proxy and trust settings of the user, and on Windows the
/// system directory. No credential passes.
const CURL_ENVIRONMENT: [&str; 12] = [
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "CURL_CA_BUNDLE",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "SystemRoot",
    "TEMP",
    "TMPDIR",
];

/// How the tool is run. Tests point it at a loopback server without TLS.
#[derive(Clone, Debug)]
pub(super) struct CurlTool {
    pub program: PathBuf,
    /// curl's `proto` value: the only schemes it may speak.
    pub protocols: &'static str,
}

impl CurlTool {
    pub fn system() -> Self {
        let program = if host_target() == HostTarget::Windows {
            let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from);
            root.join("System32").join("curl.exe")
        } else {
            PathBuf::from("/usr/bin/curl")
        };
        Self { program, protocols: "=https" }
    }
}

/// How long a run may take.
#[derive(Clone, Copy, Debug)]
pub(super) enum RunLimit {
    /// The whole exchange.
    Total(Duration),
    /// Only silence ends it.
    Idle(Duration),
    /// Only its answer or its caller ends it.
    Unlimited,
}

/// A running exchange: its response, and the tool that is still delivering it.
pub(super) struct CurlExchange {
    pub reader: ResponseReader,
    child: Arc<Mutex<ManagedChild>>,
}

/// A quoted value of a curl configuration file; `None` for a character it cannot carry.
fn config_value(value: &str) -> Option<String> {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => return None,
            ch => out.push(ch),
        }
    }
    out.push('"');
    Some(out)
}

fn config(client: &EngineHttpClient, tool: &CurlTool, request: &EngineRequest, limit: RunLimit) -> Option<String> {
    let mut config = String::new();
    let mut option = |name: &str, value: &str| -> Option<()> {
        let value = config_value(value)?;
        config.push_str(&format!("{name} = {value}\n"));
        Some(())
    };
    option("url", &client.url(request))?;
    option("request", request.method)?;
    option("proto", tool.protocols)?;
    option("connect-timeout", &format!("{:.3}", client.timeouts().connect.as_secs_f64().max(0.001)))?;
    match limit {
        RunLimit::Total(total) => option("max-time", &format!("{:.3}", total.as_secs_f64().max(0.001)))?,
        RunLimit::Idle(idle) => {
            option("speed-limit", "1")?;
            option("speed-time", &idle.as_secs().max(1).to_string())?;
        }
        RunLimit::Unlimited => {}
    }
    for (name, value) in client.headers(request) {
        option("header", &format!("{name}: {value}"))?;
    }
    if let Some(body) = &request.body {
        option("data-raw", std::str::from_utf8(body).ok()?)?;
    }
    if config.lines().any(|line| line.len() > MAX_CONFIG_LINE_BYTES) {
        return None;
    }
    // `no-buffer` hands over each event as it arrives. The head comes with the first of them, which
    // the engine sends as soon as the stream is open.
    config.push_str("silent\ninclude\nno-buffer\nsuppress-connect-headers\n");
    Some(config)
}

/// What a finished curl says about an exchange that got no answer (curl's `libcurl-errors`).
fn failure_of(code: Option<i32>) -> ExchangeFailure {
    match code {
        // Resolving, connecting or the TLS handshake failed: the request was never written.
        Some(5..=7 | 35 | 60) => ExchangeFailure::NotSent(NotSentReason::Unreachable),
        Some(1..=3) => ExchangeFailure::NotSent(NotSentReason::Unencodable),
        Some(28) => ExchangeFailure::Unconfirmed(AmbiguousCause::Timeout),
        _ => ExchangeFailure::Unconfirmed(AmbiguousCause::Transport),
    }
}

/// Runs `request` and reads its response head.
pub(super) fn open(
    client: &EngineHttpClient,
    tool: &CurlTool,
    request: &EngineRequest,
    limit: RunLimit,
    ticket: &ExchangeTicket,
) -> Result<CurlExchange, ExchangeFailure> {
    let unstarted = ExchangeFailure::NotSent(NotSentReason::Unreachable);
    let config = config(client, tool, request, limit).ok_or(ExchangeFailure::NotSent(NotSentReason::Unencodable))?;
    // `--disable` must come first: no user `.curlrc` may add options.
    let spec = ProcessSpec::new(&tool.program, std::env::temp_dir())
        .arg("--disable")
        .arg("--config")
        .arg("-")
        .inherit_env(&CURL_ENVIRONMENT);
    let mut child = ManagedChild::spawn(&spec).map_err(|_| unstarted)?;
    let (Some(mut stdin), Some(stdout)) = (child.take_stdin(), child.take_stdout()) else {
        return Err(unstarted);
    };
    // Nothing it says is kept; a closed pipe cannot block it.
    drop(child.take_stderr());
    let child = Arc::new(Mutex::new(child));
    ticket.attach(AbortHandle::Process(Arc::clone(&child)));
    // curl reads its whole configuration before it opens a connection.
    if stdin.write_all(config.as_bytes()).is_err() {
        return Err(unstarted);
    }
    drop(stdin);
    match ResponseReader::open(Source::Pipe(Box::new(stdout))) {
        Ok(reader) => Ok(CurlExchange { reader, child }),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Err(failure_of(exit_code(&child))),
        Err(error) => Err(failure_after_send(&error)),
    }
}

/// The tool's exit code once its output ended; `None` when it was ended from outside.
fn exit_code(child: &Mutex<ManagedChild>) -> Option<i32> {
    let deadline = Instant::now() + EXIT_WAIT;
    loop {
        match lock(child).try_status() {
            Ok(None) if Instant::now() < deadline => {}
            Ok(status) => return status.and_then(|status| status.code()),
            Err(_) => return None,
        }
        thread::sleep(EXIT_POLL);
    }
}

impl CurlExchange {
    /// Reads the rest of the answer. curl's exit status tells a complete body from a cut one.
    pub fn read_body(mut self, cap: usize) -> Result<Vec<u8>, ExchangeFailure> {
        let body = self.reader.read_to_end(cap).map_err(|error| failure_after_send(&error))?;
        match exit_code(&self.child) {
            Some(0) => Ok(body),
            Some(28) => Err(ExchangeFailure::Unconfirmed(AmbiguousCause::Timeout)),
            _ => Err(ExchangeFailure::Unconfirmed(AmbiguousCause::Transport)),
        }
    }
}
