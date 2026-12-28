//! The desktop's one HTTP client of an engine: every request of the ports, the history reader and
//! the event stream goes through it, with the same credential and the same failure classes.
//!
//! Loopback and other `http://` engines are spoken to directly over a socket, `https://` engines
//! through the system's `curl`. A request is written at most once and never repeated here. What
//! failed is told apart by one question only: could a byte of it have left ([`ExchangeFailure`])?
//! A redirect is an answer like any other and is not followed.

use std::fmt;
use std::io;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::ServerEndpoint;
use codepuppy_contracts::primitives::{AmbiguousCause, Redacted};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use self::curl::{CurlExchange, CurlTool, RunLimit};
use self::wire::{AbortHandle, ExchangeTicket, ReadLimit, ResponseReader, Source, base64, percent_encode, write_by};

mod curl;
pub(crate) mod wire;

pub(crate) use self::wire::Exchanges;

/// Largest answer read: a long history with inline attachments.
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
/// How long an answer already on its way is waited for when the server stopped reading a request.
const EARLY_ANSWER_WAIT: Duration = Duration::from_millis(250);

/// Why an endpoint cannot be connected to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EndpointError {
    #[error("the endpoint is neither an http nor an https address")]
    Scheme,
    #[error("the endpoint carries a user name or password")]
    UserInfo,
    #[error("the endpoint is malformed")]
    Malformed,
}

/// A parsed server address: scheme, host, port and an optional base path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineEndpoint {
    https: bool,
    host: String,
    port: u16,
    /// Empty, or `/segment…` without a trailing slash.
    base_path: String,
}

impl EngineEndpoint {
    pub fn parse(endpoint: &ServerEndpoint) -> Result<Self, EndpointError> {
        let (scheme, rest) = endpoint.as_str().split_once("://").ok_or(EndpointError::Scheme)?;
        let https = match scheme.to_ascii_lowercase().as_str() {
            "http" => false,
            "https" => true,
            _ => return Err(EndpointError::Scheme),
        };
        if rest.contains(['?', '#', '\\']) || !rest.is_ascii() || rest.contains(char::is_whitespace) {
            return Err(EndpointError::Malformed);
        }
        let (authority, path) = rest.find('/').map_or((rest, ""), |at| rest.split_at(at));
        if authority.contains('@') {
            return Err(EndpointError::UserInfo);
        }
        // An IPv6 address is bracketed, so its colons are not the port's.
        let host_end = if authority.starts_with('[') {
            authority.find(']').ok_or(EndpointError::Malformed)? + 1
        } else {
            authority.find(':').unwrap_or(authority.len())
        };
        let (host, port) = authority.split_at(host_end);
        let port = match port.strip_prefix(':') {
            Some(digits) => digits.parse::<u16>().ok().filter(|port| *port != 0).ok_or(EndpointError::Malformed)?,
            None if port.is_empty() => {
                if https {
                    443
                } else {
                    80
                }
            }
            None => return Err(EndpointError::Malformed),
        };
        if host.is_empty() {
            return Err(EndpointError::Malformed);
        }
        Ok(Self { https, host: host.to_ascii_lowercase(), port, base_path: path.trim_end_matches('/').to_owned() })
    }

    pub const fn is_https(&self) -> bool {
        self.https
    }

    /// True for this machine's own addresses.
    pub fn is_loopback(&self) -> bool {
        let host = self.bare_host();
        host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|address| address.is_loopback())
    }

    /// The host without the brackets of an IPv6 address.
    fn bare_host(&self) -> &str {
        self.host.trim_start_matches('[').trim_end_matches(']')
    }

    /// `host[:port]`, without the port the scheme implies.
    fn authority(&self) -> String {
        match (self.https, self.port) {
            (true, 443) | (false, 80) => self.host.clone(),
            (_, port) => format!("{}:{port}", self.host),
        }
    }
}

/// Deadlines of one connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientTimeouts {
    /// Until a connection is open.
    pub connect: Duration,
    /// Until the whole request is written.
    pub write: Duration,
    /// From the written request until the whole answer is read. One that [lasts](EngineRequest::lasting) is waited
    /// for without a limit.
    pub answer: Duration,
    /// How long the event stream may stay silent. The engine sends a heartbeat every 15 seconds.
    pub stream_idle: Duration,
}

impl ClientTimeouts {
    pub const DEFAULT: Self = Self {
        connect: Duration::from_secs(5),
        write: Duration::from_secs(30),
        answer: Duration::from_secs(30),
        stream_idle: Duration::from_secs(45),
    };
}

impl Default for ClientTimeouts {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Why a request was never written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotSentReason {
    #[error("the engine cannot be reached")]
    Unreachable,
    #[error("the request cannot be written to this engine")]
    Unencodable,
    #[error("the connection is closed or closing")]
    Closed,
    #[error("the request was ended before it was written")]
    Ended,
}

/// Why an exchange has no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ExchangeFailure {
    /// No byte of the request left, so it had no effect.
    #[error("the request was not sent: {0}")]
    NotSent(NotSentReason),
    /// Bytes left and no usable answer came back: the request may have taken effect.
    #[error("the request was sent but not answered")]
    Unconfirmed(AmbiguousCause),
}

/// The failure of an exchange whose request may have reached the engine.
fn failure_after_send(error: &io::Error) -> ExchangeFailure {
    ExchangeFailure::Unconfirmed(match error.kind() {
        io::ErrorKind::TimedOut => AmbiguousCause::Timeout,
        io::ErrorKind::InvalidData => AmbiguousCause::ServerError,
        _ => AmbiguousCause::Transport,
    })
}

/// One request. Path segments and query values are encoded here, so an identifier can never
/// address another route.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct EngineRequest {
    method: &'static str,
    target: String,
    body: Option<Vec<u8>>,
    last_event_id: Option<EventCursor>,
    /// What [`EngineHttpClient::end`] ends it by, when nobody knows how long its answer takes.
    lasting: Option<String>,
}

impl fmt::Debug for EngineRequest {
    /// Neither the body nor the target, which may name a directory.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineRequest").field("method", &self.method).finish_non_exhaustive()
    }
}

impl EngineRequest {
    fn new(method: &'static str, segments: &[&str]) -> Self {
        let target = segments.iter().map(|segment| format!("/{}", percent_encode(segment))).collect();
        Self { method, target, body: None, last_event_id: None, lasting: None }
    }

    pub fn get(segments: &[&str]) -> Self {
        Self::new("GET", segments)
    }

    pub fn delete(segments: &[&str]) -> Self {
        Self::new("DELETE", segments)
    }

    pub fn post(segments: &[&str], body: &serde_json::Value) -> Self {
        Self { body: Some(body.to_string().into_bytes()), ..Self::new("POST", segments) }
    }

    pub fn put(segments: &[&str], body: &serde_json::Value) -> Self {
        Self { body: Some(body.to_string().into_bytes()), ..Self::new("PUT", segments) }
    }

    pub fn patch(segments: &[&str], body: &serde_json::Value) -> Self {
        Self { body: Some(body.to_string().into_bytes()), ..Self::new("PATCH", segments) }
    }

    /// The engine answers it once everything it asks for is done, and may wait for the user in it. The answer is
    /// waited for until it comes, the connection ends or somebody ends the request by `name`.
    pub fn lasting(self, name: &str) -> Self {
        Self { lasting: Some(name.to_owned()), ..self }
    }

    pub fn query(mut self, name: &str, value: &str) -> Self {
        self.target.push(if self.target.contains('?') { '&' } else { '?' });
        self.target.push_str(&format!("{}={}", percent_encode(name), percent_encode(value)));
        self
    }
}

/// An answer of the engine, whatever its status.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct EngineResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

impl fmt::Debug for EngineResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineResponse").field("status", &self.status).field("bytes", &self.body.len()).finish()
    }
}

/// The error body of the engine: only its tag is read, its message may quote content.
#[derive(Deserialize)]
struct ErrorBody {
    #[serde(rename = "_tag")]
    tag: String,
}

impl EngineResponse {
    pub const fn is_success(&self) -> bool {
        self.status >= 200 && self.status < 300
    }

    pub const fn is_client_error(&self) -> bool {
        self.status >= 400 && self.status < 500
    }

    pub fn json<T: DeserializeOwned>(&self) -> Option<T> {
        serde_json::from_slice(&self.body).ok()
    }

    /// The engine's error tag, such as `SessionNotFoundError`.
    pub fn error_tag(&self) -> Option<String> {
        self.json::<ErrorBody>().map(|body| body.tag)
    }
}

/// Position in the event stream: the id of the last event seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventCursor(String);

impl EventCursor {
    /// `None` for a value that cannot travel in a header.
    pub fn new(value: impl Into<String>) -> Option<Self> {
        let value = value.into();
        let valid = !value.is_empty() && value.len() <= 1024 && value.bytes().all(|byte| (0x21..0x7f).contains(&byte));
        valid.then_some(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What the engine said about itself.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct EngineInfo {
    pub version: String,
}

/// Why the handshake did not reach a usable engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HandshakeError {
    #[error("the engine refused the credential")]
    Unauthorized,
    #[error("the engine cannot be reached")]
    Unreachable(ExchangeFailure),
    #[error("the server at this address is not a supported engine")]
    Malformed,
}

/// Why the event stream did not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamRefusal {
    Unauthorized,
    /// Anything a later attempt may get past.
    Unavailable,
}

/// The open event stream.
pub(crate) struct EventByteStream {
    reader: ResponseReader,
    /// Ends the registration, and with it the process or socket, when the stream is dropped.
    _ticket: ExchangeTicket,
}

impl EventByteStream {
    /// Reads some bytes; 0 once the server ended the stream.
    pub fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.reader.read(out)
    }
}

struct ClientInner {
    endpoint: EngineEndpoint,
    /// The whole header value.
    authorization: Option<Redacted<String>>,
    timeouts: ClientTimeouts,
    /// The tool that carries the requests of an `https` engine; `None` speaks over a socket.
    curl: Option<CurlTool>,
    exchanges: Arc<Exchanges>,
}

/// The HTTP client of one engine. Clones share the connection's lifetime.
#[derive(Clone)]
pub struct EngineHttpClient {
    inner: Arc<ClientInner>,
}

impl fmt::Debug for EngineHttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EngineHttpClient").field("endpoint", &self.inner.endpoint).finish_non_exhaustive()
    }
}

impl EngineHttpClient {
    pub fn new(
        endpoint: EngineEndpoint,
        password: Option<&Redacted<String>>,
        timeouts: ClientTimeouts,
    ) -> EngineHttpClient {
        let curl = endpoint.https.then(CurlTool::system);
        Self::with_curl(endpoint, password, timeouts, curl)
    }

    fn with_curl(
        endpoint: EngineEndpoint,
        password: Option<&Redacted<String>>,
        timeouts: ClientTimeouts,
        curl: Option<CurlTool>,
    ) -> Self {
        let authorization = password.map(|password| {
            // The engine's Basic authentication has one user.
            let pair = format!("opencode:{}", password.expose_secret());
            Redacted::new(format!("Basic {}", base64(pair.as_bytes())))
        });
        Self { inner: Arc::new(ClientInner { endpoint, authorization, timeouts, curl, exchanges: Arc::default() }) }
    }

    pub fn endpoint(&self) -> &EngineEndpoint {
        &self.inner.endpoint
    }

    fn timeouts(&self) -> &ClientTimeouts {
        &self.inner.timeouts
    }

    fn url(&self, request: &EngineRequest) -> String {
        let endpoint = &self.inner.endpoint;
        let scheme = if endpoint.https { "https" } else { "http" };
        format!("{scheme}://{}{}{}", endpoint.authority(), endpoint.base_path, request.target)
    }

    /// Every header but the framing ones the transport owns.
    fn headers(&self, request: &EngineRequest) -> Vec<(&'static str, String)> {
        let mut headers = vec![("Accept-Encoding", String::from("identity"))];
        if let Some(authorization) = &self.inner.authorization {
            headers.push(("Authorization", authorization.expose_secret().clone()));
        }
        if request.body.is_some() {
            headers.push(("Content-Type", String::from("application/json")));
        }
        if let Some(cursor) = &request.last_event_id {
            headers.push(("Last-Event-ID", cursor.as_str().to_owned()));
        }
        headers
    }

    /// Sends `request` once and reads its answer. Never repeated, whatever happens.
    pub(crate) fn send(&self, request: &EngineRequest) -> Result<EngineResponse, ExchangeFailure> {
        let lasting = request.lasting.as_deref();
        let ticket = self.inner.exchanges.begin_named(lasting).map_err(ExchangeFailure::NotSent)?;
        if let Some(curl) = &self.inner.curl {
            let limit = match lasting {
                Some(_) => RunLimit::Unlimited,
                None => RunLimit::Total(self.inner.timeouts.write + self.inner.timeouts.answer),
            };
            let exchange: CurlExchange = curl::open(self, curl, request, limit, &ticket)?;
            let status = exchange.reader.status;
            return exchange.read_body(MAX_BODY_BYTES).map(|body| EngineResponse { status, body });
        }
        let mut reader = self.exchange_over_socket(request, &ticket)?;
        let body = reader.read_to_end(MAX_BODY_BYTES).map_err(|error| failure_after_send(&error))?;
        Ok(EngineResponse { status: reader.status, body })
    }

    /// Connects, writes the request and reads the response head.
    fn exchange_over_socket(
        &self,
        request: &EngineRequest,
        ticket: &ExchangeTicket,
    ) -> Result<ResponseReader, ExchangeFailure> {
        let unreachable = ExchangeFailure::NotSent(NotSentReason::Unreachable);
        let socket = self.connect().ok_or(unreachable)?;
        ticket.attach(AbortHandle::Socket(socket.try_clone().map_err(|_| unreachable)?));
        let mut bytes = format!(
            "{} {}{} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
            request.method,
            self.inner.endpoint.base_path,
            request.target,
            self.inner.endpoint.authority()
        );
        for (name, value) in self.headers(request) {
            bytes.push_str(&format!("{name}: {value}\r\n"));
        }
        let body = request.body.as_deref();
        if let Some(body) = body {
            bytes.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        bytes.push_str("\r\n");
        let mut bytes = bytes.into_bytes();
        bytes.extend_from_slice(body.unwrap_or_default());

        let limit = match write_by(&socket, &bytes, Instant::now() + self.inner.timeouts.write) {
            Ok(()) if request.lasting.is_some() => ReadLimit::Unlimited,
            Ok(()) => ReadLimit::Until(Instant::now() + self.inner.timeouts.answer),
            Err((false, _)) => return Err(unreachable),
            // A server may answer and close before it read everything, as for a body it refuses.
            Err((true, error)) => {
                let limit = ReadLimit::Until(Instant::now() + EARLY_ANSWER_WAIT);
                return ResponseReader::open(Source::Socket { socket, limit }).map_err(|_| failure_after_send(&error));
            }
        };
        ResponseReader::open(Source::Socket { socket, limit }).map_err(|error| failure_after_send(&error))
    }

    /// Opens a socket to the first address of the host that accepts one.
    fn connect(&self) -> Option<TcpStream> {
        let deadline = Instant::now() + self.inner.timeouts.connect;
        let endpoint = &self.inner.endpoint;
        let addresses: Vec<SocketAddr> = (endpoint.bare_host(), endpoint.port).to_socket_addrs().ok()?.collect();
        addresses.iter().find_map(|address| {
            let wait = deadline.saturating_duration_since(Instant::now());
            let socket = TcpStream::connect_timeout(address, wait.max(Duration::from_millis(1))).ok()?;
            socket.set_nodelay(true).ok()?;
            Some(socket)
        })
    }

    /// `GET /api/info`: proves the address, the protocol and the credential.
    pub fn handshake(&self) -> Result<EngineInfo, HandshakeError> {
        let answer = self.send(&EngineRequest::get(&["api", "info"])).map_err(|failure| match failure {
            // Something answered, but not as an engine does.
            ExchangeFailure::Unconfirmed(AmbiguousCause::ServerError) => HandshakeError::Malformed,
            failure => HandshakeError::Unreachable(failure),
        })?;
        match answer.status {
            401 | 403 => Err(HandshakeError::Unauthorized),
            200 => answer.json::<EngineInfo>().filter(|info| !info.version.is_empty()).ok_or(HandshakeError::Malformed),
            500..600 => Err(HandshakeError::Unreachable(ExchangeFailure::Unconfirmed(AmbiguousCause::ServerError))),
            _ => Err(HandshakeError::Malformed),
        }
    }

    /// Opens the event stream after `cursor`. The stream is registered with `exchanges`, so its
    /// owner can end it while it is read.
    pub(crate) fn open_events(
        &self,
        cursor: Option<&EventCursor>,
        exchanges: &Arc<Exchanges>,
    ) -> Result<EventByteStream, StreamRefusal> {
        let ticket = exchanges.begin().ok_or(StreamRefusal::Unavailable)?;
        let request = EngineRequest { last_event_id: cursor.cloned(), ..EngineRequest::get(&["api", "event"]) };
        let idle = self.inner.timeouts.stream_idle;
        let mut reader = match &self.inner.curl {
            Some(curl) => {
                curl::open(self, curl, &request, RunLimit::Idle(idle), &ticket).map(|exchange| exchange.reader)
            }
            None => self.exchange_over_socket(&request, &ticket),
        }
        .map_err(|_| StreamRefusal::Unavailable)?;
        match reader.status {
            200 => {
                reader.set_limit(ReadLimit::Idle(idle));
                Ok(EventByteStream { reader, _ticket: ticket })
            }
            401 | 403 => Err(StreamRefusal::Unauthorized),
            _ => Err(StreamRefusal::Unavailable),
        }
    }

    /// How many requests were sent so far, answered or not. Each has a socket of its own.
    pub(crate) fn requests_begun(&self) -> u64 {
        self.inner.exchanges.begun()
    }

    /// Ends the request that [lasts](EngineRequest::lasting) as `name`: its caller sees it as unconfirmed, and one
    /// that was not sent yet is not sent.
    pub(crate) fn end(&self, name: &str) {
        self.inner.exchanges.end(name);
    }

    /// Refuses new requests from now on.
    pub(crate) fn close(&self) {
        self.inner.exchanges.close();
    }

    /// Refuses new requests, waits up to `grace` for the answers still due and ends the rest, which
    /// their callers see as unconfirmed. Returns how many were ended.
    pub(crate) fn drain(&self, grace: Duration) -> usize {
        self.inner.exchanges.drain(grace)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
