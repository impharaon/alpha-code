//! One HTTP exchange without external crates: a direct HTTP/1.1 client for loopback endpoints and
//! the system `curl` for HTTPS. A bearer token is written only at the outgoing boundary: into the
//! socket, or into the configuration `curl` reads from stdin (`--config -`), never into an argument
//! list, an error or a log line. A body that configuration cannot carry (an uploaded file) reaches
//! `curl` in an owner-only temporary file that is gone when the exchange ends.

use std::ffi::OsString;
use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use codepuppy_contracts::primitives::Redacted;

use super::user_proxy::{UserProxy, user_proxy};
use crate::crypto::{OsSecretSource, SecretSource};
use crate::hardening::restrict_file_to_owner;
use crate::subprocess::{Complaints, RunError, ToolRun, run_hearing, windows_system_tool};

/// Default cap of a response body.
pub const DEFAULT_RESPONSE_CAP: usize = 64 * 1024 * 1024;
/// Largest request body `curl` receives inline in its stdin configuration; a larger one travels in a
/// [`BodyFile`].
const CURL_INLINE_BODY_MAX: usize = 4 * 1024 * 1024;
/// How much of a body goes out at a time.
const BODY_PART: usize = 64 * 1024;
/// Largest response head a client of this computer's own services parses.
pub(crate) const MAX_HEAD_BYTES: usize = 64 * 1024;

/// Request method.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HttpVerb {
    Get,
    Post,
    Patch,
    Delete,
}

impl HttpVerb {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

/// Why a URL or header was refused before anything was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RequestError {
    #[error("the URL is not an absolute http(s) URL")]
    MalformedUrl,
    #[error("plain http is sent only to a loopback host")]
    InsecureScheme,
    #[error("the URL must not embed user information or a fragment")]
    UrlCredentialsOrFragment,
    #[error("the header name or value is not allowed")]
    InvalidHeader,
}

/// A validated absolute URL: `https://`, or `http://` to a loopback host.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct HttpUrl {
    text: String,
    https: bool,
    host: String,
    port: Option<u16>,
    target: String,
}

impl HttpUrl {
    pub fn parse(text: &str) -> Result<Self, RequestError> {
        if text.is_empty() || text.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
            return Err(RequestError::MalformedUrl);
        }
        let (https, rest) = if let Some(rest) = strip_prefix_ignore_case(text, "https://") {
            (true, rest)
        } else if let Some(rest) = strip_prefix_ignore_case(text, "http://") {
            (false, rest)
        } else {
            return Err(RequestError::MalformedUrl);
        };
        if rest.contains('#') {
            return Err(RequestError::UrlCredentialsOrFragment);
        }
        let split = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, target) = rest.split_at(split);
        if authority.contains('@') {
            return Err(RequestError::UrlCredentialsOrFragment);
        }
        let (host, port) = split_authority(authority)?;
        let target = if target.starts_with('?') {
            format!("/{target}")
        } else if target.is_empty() {
            String::from("/")
        } else {
            target.to_owned()
        };
        let url = Self { text: text.to_owned(), https, host: host.to_ascii_lowercase(), port, target };
        if !url.https && !url.is_loopback() {
            return Err(RequestError::InsecureScheme);
        }
        Ok(url)
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub const fn is_https(&self) -> bool {
        self.https
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// The server and the port that is asked, also where the address leaves that out.
    pub fn authority(&self) -> String {
        format!("{}:{}", self.host, self.port.unwrap_or(if self.https { 443 } else { 80 }))
    }

    /// `localhost`, `127.0.0.1` or `[::1]`, the hosts the endpoint registry treats as loopback.
    pub fn is_loopback(&self) -> bool {
        matches!(self.host.as_str(), "localhost" | "127.0.0.1" | "[::1]")
    }

    fn loopback_address(&self) -> Option<SocketAddr> {
        let ip = match self.host.as_str() {
            "localhost" | "127.0.0.1" => IpAddr::V4(Ipv4Addr::LOCALHOST),
            "[::1]" => IpAddr::V6(Ipv6Addr::LOCALHOST),
            _ => return None,
        };
        Some(SocketAddr::new(ip, self.port.unwrap_or(80)))
    }

    fn host_header(&self) -> String {
        self.port.map_or_else(|| self.host.clone(), |port| format!("{}:{port}", self.host))
    }
}

impl fmt::Debug for HttpUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The query may carry a signed parameter; only origin and path are shown.
        let path = self.target.split('?').next().unwrap_or_default();
        write!(f, "HttpUrl({}://{}{path})", if self.https { "https" } else { "http" }, self.host_header())
    }
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| text.get(prefix.len()..)).flatten()
}

fn split_authority(authority: &str) -> Result<(&str, Option<u16>), RequestError> {
    let (host, port) = if authority.starts_with('[') {
        let close = authority.find(']').ok_or(RequestError::MalformedUrl)?;
        let (host, rest) = authority.split_at(close + 1);
        match rest.strip_prefix(':') {
            Some(port) => (host, Some(port)),
            None if rest.is_empty() => (host, None),
            None => return Err(RequestError::MalformedUrl),
        }
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    let valid_host = !host.is_empty()
        && host.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'[' | b']' | b':'));
    if !valid_host {
        return Err(RequestError::MalformedUrl);
    }
    let port = match port {
        None => None,
        Some(text) => Some(text.parse::<u16>().ok().filter(|port| *port != 0).ok_or(RequestError::MalformedUrl)?),
    };
    Ok((host, port))
}

/// The header a service of the Anthropic kind reads its key from.
const API_KEY_HEADER: &str = "x-api-key";
/// The header the gateway reads the permit for the user's files from (`codepuppy-cloud-jobs.ts`).
const PERMIT_HEADER: &str = "x-codepuppy-upload-consent";

/// Is told how much of a body has left, again and again while it does.
pub type SentPort = Arc<dyn Fn(usize) + Send + Sync>;

/// Which way a server is reached.
#[derive(Clone)]
enum Way {
    /// It is one of ours.
    Straight,
    /// By the proxy the user has set up, as from any other program of theirs.
    AsTheUser,
    /// By the proxy at this address and no other way.
    Through(Redacted<String>),
}

/// Says whether anybody still waits for something.
type IsWaitedFor = Arc<dyn Fn() -> bool + Send + Sync>;

/// One HTTP request. Headers carry no secret; the bearer token, the key and the permit travel separately.
#[derive(Clone)]
pub struct HttpRequest {
    verb: HttpVerb,
    url: HttpUrl,
    headers: Vec<(String, String)>,
    bearer: Option<Redacted<String>>,
    api_key: Option<Redacted<String>>,
    permit: Option<Redacted<String>>,
    body: Vec<u8>,
    sent: Option<SentPort>,
    timeout: Duration,
    way: Way,
    is_waited_for: Option<IsWaitedFor>,
    response_cap: Option<usize>,
}

impl HttpRequest {
    pub fn new(verb: HttpVerb, url: HttpUrl, timeout: Duration) -> Self {
        Self {
            verb,
            url,
            headers: Vec::new(),
            bearer: None,
            api_key: None,
            permit: None,
            body: Vec::new(),
            sent: None,
            timeout,
            way: Way::Straight,
            is_waited_for: None,
            response_cap: None,
        }
    }

    /// The server is none of ours: it is reached by the proxy the user has set up, as from any other program of theirs.
    #[must_use]
    pub fn to_others(self) -> Self {
        Self { way: Way::AsTheUser, ..self }
    }

    /// The server is reached by the proxy at this address or not at all: it decides about the server.
    #[must_use]
    pub fn through(self, proxy: Redacted<String>) -> Self {
        Self { way: Way::Through(proxy), ..self }
    }

    /// The answer is given up as soon as `is_waited_for` says that nobody waits for it any more.
    #[must_use]
    pub fn while_waited_for(self, is_waited_for: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self { is_waited_for: Some(Arc::new(is_waited_for)), ..self }
    }

    /// Whether anybody still waits for the answer.
    pub fn is_waited_for(&self) -> bool {
        self.is_waited_for.as_ref().is_none_or(|is_waited_for| is_waited_for())
    }

    /// Keeps at most `bytes` of the answer, in place of what the client keeps of any.
    #[must_use]
    pub const fn keeping(mut self, bytes: usize) -> Self {
        self.response_cap = Some(bytes);
        self
    }

    /// Adds a header. `Authorization`, `x-api-key`, the one of a permit, `Host`, `Content-Length`, `Connection` and
    /// `Transfer-Encoding` are owned by the client and refused here.
    pub fn header(mut self, name: &str, value: &str) -> Result<Self, RequestError> {
        let owned = ["authorization", API_KEY_HEADER, PERMIT_HEADER, "host", "content-length", "connection"];
        let mut owned = owned.iter().chain(&["transfer-encoding"]);
        let reserved = owned.any(|owned| name.eq_ignore_ascii_case(owned));
        let name_ok = !name.is_empty()
            && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte));
        let value_ok = value.bytes().all(|byte| byte == b'\t' || (byte >= 0x20 && byte != 0x7f));
        if reserved || !name_ok || !value_ok {
            return Err(RequestError::InvalidHeader);
        }
        self.headers.push((name.to_owned(), value.to_owned()));
        Ok(self)
    }

    /// Sends `Authorization: Bearer <token>`; the token is exposed only when it is written out.
    pub fn bearer(mut self, token: Redacted<String>) -> Result<Self, RequestError> {
        self.bearer = Some(credential(token)?);
        Ok(self)
    }

    /// Sends `x-api-key: <key>`, on the terms of [`Self::bearer`].
    pub fn api_key(mut self, key: Redacted<String>) -> Result<Self, RequestError> {
        self.api_key = Some(credential(key)?);
        Ok(self)
    }

    /// Sends the permit for the files in the body, on the terms of [`Self::bearer`].
    pub fn permit(mut self, permit: Redacted<String>) -> Result<Self, RequestError> {
        self.permit = Some(credential(permit)?);
        Ok(self)
    }

    /// The header lines that carry a secret, as they are written out.
    fn credential_lines(&self) -> impl Iterator<Item = String> + '_ {
        let bearer = self.bearer.iter().map(|token| format!("Authorization: Bearer {}", token.expose_secret()));
        let keys = [(API_KEY_HEADER, &self.api_key), (PERMIT_HEADER, &self.permit)];
        let line = |(name, secret): (&str, &Redacted<String>)| format!("{name}: {}", secret.expose_secret());
        bearer.chain(keys.into_iter().filter_map(|(name, secret)| Some((name, secret.as_ref()?))).map(line))
    }

    pub fn body(mut self, body: Vec<u8>) -> Self {
        self.body = body;
        self
    }

    /// Tells `sent` how much of the body has left while it is on its way.
    #[must_use]
    pub fn telling(self, sent: SentPort) -> Self {
        Self { sent: Some(sent), ..self }
    }

    /// The same request for `url` in its place: for a network that answers for an address itself.
    #[must_use]
    pub fn answered_at(&self, url: HttpUrl) -> Self {
        Self { url, ..self.clone() }
    }

    pub const fn verb(&self) -> HttpVerb {
        self.verb
    }

    pub const fn url(&self) -> &HttpUrl {
        &self.url
    }

    pub fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    pub const fn timeout(&self) -> Duration {
        self.timeout
    }

    pub fn body_bytes(&self) -> &[u8] {
        &self.body
    }

    pub const fn has_bearer(&self) -> bool {
        self.bearer.is_some()
    }
}

/// `secret` when it can stand in a header.
fn credential(secret: Redacted<String>) -> Result<Redacted<String>, RequestError> {
    let fits = secret.expose_secret().bytes().all(|byte| byte >= 0x21 && byte != 0x7f);
    if fits { Ok(secret) } else { Err(RequestError::InvalidHeader) }
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequest")
            .field("verb", &self.verb)
            .field("url", &self.url)
            .field("headers", &self.headers)
            .field("bearer", &self.bearer)
            .field("api_key", &self.api_key)
            .field("permit", &self.permit)
            .field("body_bytes", &self.body.len())
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// A complete response.
#[derive(Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The first header named `name`, case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("headers", &self.headers.len())
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

/// Why an exchange produced no response. Only [`TransportFailure::NotPermitted`] proves that
/// nothing was sent; every other failure may have reached the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum TransportFailure {
    #[error("the exchange did not finish before its deadline")]
    Timeout,
    #[error("the server could not be reached")]
    Unreachable,
    #[error("the connection was lost before the response was complete")]
    ConnectionLost,
    #[error("the TLS session or the HTTP framing failed")]
    TlsOrProtocol,
    #[error("the response exceeds the size this client keeps")]
    ResponseTooLarge,
    #[error("this client does not send this request")]
    NotPermitted,
}

/// Sends one request and returns its complete response.
pub trait HttpExchangePort: Send + Sync {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure>;
}

/// Direct HTTP/1.1 over a TCP socket, for `http://` loopback endpoints only. DNS is never asked:
/// `localhost` is `127.0.0.1`.
#[derive(Clone, Copy, Debug)]
pub struct LoopbackHttpClient {
    response_cap: usize,
}

impl Default for LoopbackHttpClient {
    fn default() -> Self {
        Self { response_cap: DEFAULT_RESPONSE_CAP }
    }
}

impl LoopbackHttpClient {
    pub const fn with_response_cap(response_cap: usize) -> Self {
        Self { response_cap }
    }
}

fn remaining(deadline: Instant) -> Result<Duration, TransportFailure> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() { Err(TransportFailure::Timeout) } else { Ok(left) }
}

fn io_failure(kind: ErrorKind) -> TransportFailure {
    match kind {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => TransportFailure::Timeout,
        _ => TransportFailure::ConnectionLost,
    }
}

impl HttpExchangePort for LoopbackHttpClient {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
        if request.url.https {
            return Err(TransportFailure::NotPermitted);
        }
        let address = request.url.loopback_address().ok_or(TransportFailure::NotPermitted)?;
        let response_cap = request.response_cap.unwrap_or(self.response_cap);
        let deadline = Instant::now() + request.timeout;
        let mut stream = TcpStream::connect_timeout(&address, remaining(deadline)?).map_err(|error| {
            if error.kind() == ErrorKind::TimedOut { TransportFailure::Timeout } else { TransportFailure::Unreachable }
        })?;
        stream.set_write_timeout(Some(remaining(deadline)?)).map_err(|_| TransportFailure::ConnectionLost)?;
        let mut head = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept-Encoding: identity\r\nContent-Length: {}\r\n",
            request.verb.as_str(),
            request.url.target,
            request.url.host_header(),
            request.body.len()
        );
        for (name, value) in &request.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        let mut wire = head.into_bytes();
        for line in request.credential_lines() {
            wire.extend_from_slice(line.as_bytes());
            wire.extend_from_slice(b"\r\n");
        }
        wire.extend_from_slice(b"\r\n");
        stream.write_all(&wire).map_err(|error| io_failure(error.kind()))?;
        let mut left = 0;
        for part in request.body.chunks(BODY_PART) {
            stream.write_all(part).map_err(|error| io_failure(error.kind()))?;
            left += part.len();
            request.sent.iter().for_each(|sent| sent(left));
        }
        stream.flush().map_err(|error| io_failure(error.kind()))?;
        let mut received = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        loop {
            stream.set_read_timeout(Some(remaining(deadline)?)).map_err(|_| TransportFailure::ConnectionLost)?;
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    received.extend_from_slice(&chunk[..read]);
                    if received.len() > response_cap.saturating_add(MAX_HEAD_BYTES) {
                        return Err(TransportFailure::ResponseTooLarge);
                    }
                    // A complete framed response ends the read without waiting for the close.
                    if let Some(response) = parse_response(&received, false)? {
                        return capped(response, response_cap);
                    }
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(io_failure(error.kind())),
            }
        }
        let response = parse_response(&received, true)?.ok_or(TransportFailure::ConnectionLost)?;
        capped(response, response_cap)
    }
}

fn capped(response: HttpResponse, cap: usize) -> Result<HttpResponse, TransportFailure> {
    if response.body.len() > cap { Err(TransportFailure::ResponseTooLarge) } else { Ok(response) }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// A response's status line and headers, and where its body starts.
pub(crate) struct ResponseHead {
    pub status: u16,
    headers: Vec<(String, String)>,
    pub body_start: usize,
}

impl ResponseHead {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    /// Its body comes in parts, and nobody knows how long it is before the last of them.
    pub fn is_in_parts(&self) -> bool {
        self.header("transfer-encoding").is_some_and(|value| value.eq_ignore_ascii_case("chunked"))
    }
}

/// Parses one response head: status and headers. `None` when the head is not complete yet.
pub(crate) fn parse_head(bytes: &[u8]) -> Result<Option<ResponseHead>, TransportFailure> {
    let Some(end) = find(bytes, b"\r\n\r\n") else {
        return if bytes.len() > MAX_HEAD_BYTES { Err(TransportFailure::TlsOrProtocol) } else { Ok(None) };
    };
    let head = std::str::from_utf8(&bytes[..end]).map_err(|_| TransportFailure::TlsOrProtocol)?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or(TransportFailure::TlsOrProtocol)?;
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/") {
        return Err(TransportFailure::TlsOrProtocol);
    }
    let status = parts
        .next()
        .and_then(|code| code.parse::<u16>().ok())
        .filter(|code| (100..=599).contains(code))
        .ok_or(TransportFailure::TlsOrProtocol)?;
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(TransportFailure::TlsOrProtocol)?;
        headers.push((name.trim().to_owned(), value.trim().to_owned()));
    }
    Ok(Some(ResponseHead { status, headers, body_start: end + 4 }))
}

/// Parses a whole response once its body is complete. `at_eof` accepts a body delimited by the
/// connection close. `None` while more bytes are needed.
pub(crate) fn parse_response(bytes: &[u8], at_eof: bool) -> Result<Option<HttpResponse>, TransportFailure> {
    let Some(head) = parse_head(bytes)? else {
        return if at_eof { Err(TransportFailure::ConnectionLost) } else { Ok(None) };
    };
    let (status, rest) = (head.status, &bytes[head.body_start..]);
    let body = if head.is_in_parts() {
        match decode_chunked(rest)? {
            Some(body) => body,
            None if at_eof => return Err(TransportFailure::ConnectionLost),
            None => return Ok(None),
        }
    } else if let Some(length) = head.header("content-length") {
        let length: usize = length.parse().map_err(|_| TransportFailure::TlsOrProtocol)?;
        if rest.len() < length {
            return if at_eof { Err(TransportFailure::ConnectionLost) } else { Ok(None) };
        }
        rest[..length].to_vec()
    } else if status == 204 || status == 304 || (100..200).contains(&status) {
        Vec::new()
    } else if at_eof {
        rest.to_vec()
    } else {
        return Ok(None);
    };
    Ok(Some(HttpResponse { status, headers: head.headers, body }))
}

/// Decodes a chunked body; `None` while incomplete.
fn decode_chunked(mut rest: &[u8]) -> Result<Option<Vec<u8>>, TransportFailure> {
    let mut body = Vec::new();
    loop {
        let Some(line_end) = find(rest, b"\r\n") else { return Ok(None) };
        let size_text = std::str::from_utf8(&rest[..line_end]).map_err(|_| TransportFailure::TlsOrProtocol)?;
        let size_text = size_text.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size_text, 16).map_err(|_| TransportFailure::TlsOrProtocol)?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            // Trailers end with an empty line.
            return Ok(find(rest, b"\r\n").map(|_| body));
        }
        if rest.len() < size.saturating_add(2) {
            return Ok(None);
        }
        body.extend_from_slice(&rest[..size]);
        if &rest[size..size + 2] != b"\r\n" {
            return Err(TransportFailure::TlsOrProtocol);
        }
        rest = &rest[size + 2..];
    }
}

/// HTTPS through the operating system's `curl`. Everything that may be secret (URL, headers,
/// bearer, body) is written to its stdin as a configuration file; the argument list is fixed.
#[derive(Clone, Debug)]
pub struct CurlHttpsClient {
    program: PathBuf,
    response_cap: usize,
}

/// The operating system's own `curl`.
pub(crate) fn system_curl() -> PathBuf {
    if cfg!(target_os = "windows") { windows_system_tool("curl.exe") } else { PathBuf::from("/usr/bin/curl") }
}

impl Default for CurlHttpsClient {
    fn default() -> Self {
        Self { program: system_curl(), response_cap: DEFAULT_RESPONSE_CAP }
    }
}

impl CurlHttpsClient {
    /// A client running `program` as curl, keeping at most `response_cap` body bytes.
    pub fn new(program: PathBuf, response_cap: usize) -> Self {
        Self { program, response_cap }
    }
}

/// A quoted value of a curl configuration file; `None` for a character it cannot carry.
pub(crate) fn config_value(value: &str) -> Option<String> {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0b}' => out.push_str("\\v"),
            ch if ch.is_control() => return None,
            ch => out.push(ch),
        }
    }
    out.push('"');
    Some(out)
}

/// A request body in a temporary file only this user can read, removed when it is dropped.
struct BodyFile(PathBuf);

impl BodyFile {
    fn create(body: &[u8]) -> std::io::Result<Self> {
        let mut nonce = [0_u8; 16];
        OsSecretSource.fill(&mut nonce)?;
        let name: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = std::env::temp_dir().join(format!("codepuppy-upload-{name}"));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
        let held = Self(path);
        // Nothing is in it before nobody else can read it.
        restrict_file_to_owner(&held.0)?;
        file.write_all(body)?;
        Ok(held)
    }
}

impl Drop for BodyFile {
    fn drop(&mut self) {
        // A file that is already gone is what this is for.
        std::fs::remove_file(&self.0).ok();
    }
}

/// `body` as a quoted value of the configuration, when it can carry it.
fn inline_body(body: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(body).ok().filter(|_| body.len() <= CURL_INLINE_BODY_MAX)?;
    config_value(text)
}

/// The configuration curl reads from stdin for `request`, whose body is in `file` when it is not
/// carried here. curl is never told to follow a redirect:
/// a followed 307 or 308 sends the body a second time and to another address, so the redirect is
/// the answer and the caller decides, as with [`LoopbackHttpClient`].
fn curl_config(request: &HttpRequest, file: Option<&BodyFile>) -> Result<String, TransportFailure> {
    let value = |text: &str| config_value(text).ok_or(TransportFailure::NotPermitted);
    let seconds = request.timeout.as_secs_f64().max(0.001);
    let mut config = String::new();
    config.push_str(&format!("url = {}\n", value(request.url.as_str())?));
    config.push_str(&format!("request = \"{}\"\n", request.verb.as_str()));
    for line in [
        // The bar is all it says of itself, and [`bar_of`] reads it.
        if request.sent.is_some() { "progress-bar" } else { "silent" },
        "show-error",
        "include",
        "suppress-connect-headers",
        "proto = \"=https\"",
        "header = \"Accept-Encoding: identity\"",
    ] {
        config.push_str(line);
        config.push('\n');
    }
    config.push_str(&format!("max-time = \"{seconds:.3}\"\n"));
    for (name, header) in &request.headers {
        config.push_str(&format!("header = {}\n", value(&format!("{name}: {header}"))?));
    }
    for line in request.credential_lines() {
        config.push_str(&format!("header = {}\n", value(&line)?));
    }
    if let Some(BodyFile(path)) = file {
        config.push_str(&format!("data-binary = {}\n", value(&format!("@{}", path.display()))?));
    } else if !request.body.is_empty() || request.verb == HttpVerb::Post {
        let body = inline_body(&request.body).ok_or(TransportFailure::NotPermitted)?;
        config.push_str(&format!("data-raw = {body}\n"));
    }
    Ok(config)
}

/// Has curl go by `proxy`, but for the hosts the user reaches without it.
pub(crate) fn proxy_config(proxy: Option<&UserProxy>) -> Result<String, TransportFailure> {
    let value = |text: &str| config_value(text).ok_or(TransportFailure::NotPermitted);
    let Some(UserProxy { url, bypass }) = proxy else { return Ok(String::new()) };
    Ok(format!("proxy = {}\nnoproxy = {}\n", value(url.expose_secret())?, value(&bypass.join(","))?))
}

/// Hears the bar curl draws of a body of `length` bytes: `####   14.4%`, each over the one before.
fn bar_of(sent: SentPort, length: usize) -> Complaints {
    let mut line = Vec::new();
    Box::new(move |said| {
        for byte in said {
            match byte {
                b'\r' | b'\n' => line.clear(),
                b'%' => {
                    let digits = String::from_utf8_lossy(&line);
                    let share = digits.trim_start_matches('#').trim().parse::<f64>().ok();
                    if let Some(share) = share.filter(|share| (0.0..=100.0).contains(share)) {
                        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss, clippy::cast_sign_loss)]
                        sent((length as f64 * share / 100.0) as usize);
                    }
                }
                // Longer than any bar it draws.
                _ if line.len() < 512 => line.push(*byte),
                _ => {}
            }
        }
    })
}

/// Maps a curl exit status (curl's `libcurl-errors`) to a transport failure.
pub(crate) fn curl_failure(code: Option<i32>) -> TransportFailure {
    match code {
        Some(28) => TransportFailure::Timeout,
        Some(5..=7) => TransportFailure::Unreachable,
        Some(1..=3) => TransportFailure::NotPermitted,
        Some(18 | 52 | 55 | 56) => TransportFailure::ConnectionLost,
        Some(63) => TransportFailure::ResponseTooLarge,
        _ => TransportFailure::TlsOrProtocol,
    }
}

/// Splits curl's `--include` output: the interim (1xx) heads, then the response head and its body.
fn parse_curl_output(mut bytes: &[u8]) -> Result<HttpResponse, TransportFailure> {
    loop {
        let ResponseHead { status, headers, body_start } = parse_head(bytes)?.ok_or(TransportFailure::TlsOrProtocol)?;
        bytes = &bytes[body_start..];
        if !(100..200).contains(&status) {
            return Ok(HttpResponse { status, headers, body: bytes.to_vec() });
        }
    }
}

impl HttpExchangePort for CurlHttpsClient {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
        if !request.url.https {
            return Err(TransportFailure::NotPermitted);
        }
        let file = match inline_body(&request.body) {
            Some(_) => None,
            None => Some(BodyFile::create(&request.body).map_err(|_| TransportFailure::NotPermitted)?),
        };
        let mut config = curl_config(request, file.as_ref())?;
        let proxy = match &request.way {
            Way::Straight => None,
            Way::AsTheUser => user_proxy().map_err(|_| TransportFailure::Unreachable)?,
            Way::Through(proxy) => Some(UserProxy { url: proxy.clone(), bypass: Vec::new() }),
        };
        config.push_str(&proxy_config(proxy.as_ref())?);
        let response_cap = request.response_cap.unwrap_or(self.response_cap);
        let tool = ToolRun {
            program: &self.program,
            // `--disable` must come first: no user `.curlrc` may add options.
            args: vec![OsString::from("--disable"), OsString::from("--config"), OsString::from("-")],
            stdin: config.into_bytes(),
            // curl enforces `max-time` itself; this is the backstop for a hung tool.
            timeout: request.timeout.saturating_add(Duration::from_secs(5)),
            stdout_cap: response_cap.saturating_add(MAX_HEAD_BYTES * 4),
        };
        let bar = request.sent.clone().map(|sent| bar_of(sent, request.body.len()));
        let hears = bar.unwrap_or_else(|| Box::new(|_| ()));
        let output = run_hearing(tool, &mut || request.is_waited_for(), hears).map_err(|error| match error {
            RunError::Spawn(_) => TransportFailure::NotPermitted,
            RunError::TimedOut => TransportFailure::Timeout,
            RunError::Wait(_) => TransportFailure::ConnectionLost,
        })?;
        if output.truncated {
            return Err(TransportFailure::ResponseTooLarge);
        }
        if !output.status.success() {
            return Err(curl_failure(output.status.code()));
        }
        capped(parse_curl_output(&output.stdout)?, response_cap)
    }
}

/// Sends `http://` loopback requests directly and `https://` requests through curl.
#[derive(Clone, Debug, Default)]
pub struct SystemHttpClient {
    loopback: LoopbackHttpClient,
    https: CurlHttpsClient,
}

impl SystemHttpClient {
    pub const fn new(loopback: LoopbackHttpClient, https: CurlHttpsClient) -> Self {
        Self { loopback, https }
    }
}

impl HttpExchangePort for SystemHttpClient {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
        if request.url.https { self.https.exchange(request) } else { self.loopback.exchange(request) }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
