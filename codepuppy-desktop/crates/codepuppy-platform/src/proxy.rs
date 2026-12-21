//! Loopback egress proxy host (`egress-proxy-host` writer) and the per-instance plugin MCP
//! bearer leases (`local-connector-reach`).
//!
//! The fence lets fenced processes reach the network only through this proxy. This module
//! parses each proxy request head, binds it to a live lease by its bearer token, refuses
//! non-public and obfuscated destinations, and asks the [`EgressDecisionPort`] (the egress
//! policy owner) whether a destination is admitted. It also keeps the registry of open tunnels
//! so revoking a lease, switching account or retiring an engine generation tears down every
//! tunnel it admitted. Socket I/O and DNS belong to the caller that owns the listener.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Mutex, MutexGuard, PoisonError};

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration, PackageId};
use codepuppy_contracts::primitives::{LeaseId, Redacted, Sha256Digest};

use crate::crypto::{SecretSource, constant_time_eq, decode_base64, mint_token};

/// Largest accepted request head, including the terminating blank line.
pub const MAX_REQUEST_HEAD_BYTES: usize = 16 * 1024;

const LONGEST_NAME: usize = 253;
const LONGEST_LABEL: usize = 63;

/// Host part of a proxy destination after normalisation.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EgressHost {
    /// A lower-case DNS name; resolved by the dialer, never by the fenced process.
    Name(String),
    Ipv4(Ipv4Addr),
    Ipv6(Ipv6Addr),
}

impl EgressHost {
    /// True for literals outside the public internet and for names that always mean this
    /// machine (`localhost`, `*.localhost`).
    pub fn is_non_public(&self) -> bool {
        match self {
            Self::Name(name) => name == "localhost" || name.ends_with(".localhost"),
            Self::Ipv4(address) => is_non_public_ip(IpAddr::V4(*address)),
            Self::Ipv6(address) => is_non_public_ip(IpAddr::V6(*address)),
        }
    }
}

/// A normalised `host:port` destination.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EgressTarget {
    pub host: EgressHost,
    pub port: u16,
}

impl EgressTarget {
    /// The authority form (`host:port`, `[v6]:port`).
    pub fn authority(&self) -> String {
        match &self.host {
            EgressHost::Name(name) => format!("{name}:{}", self.port),
            EgressHost::Ipv4(address) => format!("{address}:{}", self.port),
            EgressHost::Ipv6(address) => format!("[{address}]:{}", self.port),
        }
    }
}

/// Whether an IP address lies outside the public internet. 198.18.0.0/15 and 2001:2::/48 are
/// treated as public: transparent proxies answer DNS with these benchmark-range fake IPs.
pub fn is_non_public_ip(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            a == 0
                || a == 10
                || a == 127
                || (a == 100 && (64..=127).contains(&b))
                || (a == 169 && b == 254)
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && b == 168)
                || a >= 224
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_non_public_ip(IpAddr::V4(v4));
            }
            let segments = v6.segments();
            if segments[0] == 0x0064 && segments[1] == 0xff9b && segments[2..6] == [0; 4] {
                let [.., high, low] = segments;
                let embedded = Ipv4Addr::from((u32::from(high) << 16) | u32::from(low));
                return is_non_public_ip(IpAddr::V4(embedded));
            }
            v6.is_unspecified()
                || v6.is_loopback()
                || segments[..6] == [0; 6]
                || (segments[0] & 0xfe00) == 0xfc00
                || (segments[0] & 0xffc0) == 0xfe80
                || (segments[0] & 0xffc0) == 0xfec0
                || (segments[0] & 0xff00) == 0xff00
                || (segments[0] == 0x2001 && segments[1] == 0x0db8)
        }
    }
}

/// Failure to read a proxy request head. Nothing about the request is trusted afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProxyParseError {
    #[error("the request head exceeds {MAX_REQUEST_HEAD_BYTES} bytes")]
    HeadTooLarge,
    #[error("the request head is not complete")]
    Incomplete,
    #[error("the request line is malformed")]
    MalformedRequestLine,
    #[error("only HTTP/1.0 and HTTP/1.1 are served")]
    UnsupportedVersion,
    #[error("a header line is malformed")]
    MalformedHeader,
    #[error("the request carries more than one proxy credential")]
    DuplicateCredential,
    #[error("the proxy credential is malformed")]
    MalformedCredential,
    #[error("the destination is not host:port")]
    BadAuthority,
    #[error("an origin-form target is not a proxy request")]
    OriginForm,
    #[error("only CONNECT tunnels and absolute http targets are served")]
    UnsupportedScheme,
    #[error("the destination is a non-canonical IP literal")]
    ObfuscatedIpLiteral,
}

/// How the request reaches its destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyRequestForm {
    /// `CONNECT host:port`: an opaque tunnel.
    Connect,
    /// An absolute `http://` target forwarded in clear (only to a bound loopback endpoint).
    AbsoluteHttp { method: String, path_and_query: String },
}

/// A parsed proxy request head.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyRequestHead {
    pub form: ProxyRequestForm,
    pub target: EgressTarget,
    /// The bearer from `Proxy-Authorization` (`Bearer <token>`, or the password of `Basic`).
    pub credential: Option<Redacted<String>>,
    /// Bytes consumed by the head, including the terminating blank line.
    pub head_length: usize,
}

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn parse_port(text: &str) -> Option<u16> {
    if text.is_empty() || text.len() > 5 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<u16>().ok().filter(|port| *port > 0)
}

/// WHATWG treats a host whose last label is a number as an IPv4 address in any of its legacy
/// forms (`127.1`, `0x7f.1`, `2130706433`, octal parts).
fn looks_numeric(label: &str) -> bool {
    let hex = label.strip_prefix("0x").or_else(|| label.strip_prefix("0X"));
    match hex {
        Some(digits) => digits.bytes().all(|byte| byte.is_ascii_hexdigit()),
        None => !label.is_empty() && label.bytes().all(|byte| byte.is_ascii_digit()),
    }
}

fn valid_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= LONGEST_LABEL
        && bytes.iter().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
        && bytes.first() != Some(&b'-')
        && bytes.last() != Some(&b'-')
}

/// Normalises a host: bracketed IPv6, canonical dotted IPv4 or a DNS name. Any other numeric
/// spelling is refused instead of being guessed.
pub fn parse_host(text: &str) -> Result<EgressHost, ProxyParseError> {
    if let Some(inner) = text.strip_prefix('[') {
        let literal = inner.strip_suffix(']').ok_or(ProxyParseError::BadAuthority)?;
        let address: Ipv6Addr = literal.parse().map_err(|_| ProxyParseError::BadAuthority)?;
        return Ok(match address.to_ipv4_mapped() {
            Some(v4) => EgressHost::Ipv4(v4),
            None => EgressHost::Ipv6(address),
        });
    }
    let lower = text.to_ascii_lowercase();
    if lower.is_empty() || lower.len() > LONGEST_NAME {
        return Err(ProxyParseError::BadAuthority);
    }
    let last = lower.rsplit('.').next().unwrap_or_default();
    if looks_numeric(last) {
        return match lower.parse::<Ipv4Addr>() {
            Ok(address) if address.to_string() == lower => Ok(EgressHost::Ipv4(address)),
            _ => Err(ProxyParseError::ObfuscatedIpLiteral),
        };
    }
    if lower.split('.').all(valid_label) { Ok(EgressHost::Name(lower)) } else { Err(ProxyParseError::BadAuthority) }
}

/// Parses `host:port` with a mandatory port (RFC 9110 authority form).
pub fn parse_authority(text: &str) -> Result<EgressTarget, ProxyParseError> {
    if text.is_empty() || text.bytes().any(|byte| byte.is_ascii_whitespace() || b"/?#@\\".contains(&byte)) {
        return Err(ProxyParseError::BadAuthority);
    }
    let (host, port) = if text.starts_with('[') {
        let close = text.find(']').ok_or(ProxyParseError::BadAuthority)?;
        let port =
            text.get(close + 1..).and_then(|rest| rest.strip_prefix(':')).ok_or(ProxyParseError::BadAuthority)?;
        (text.get(..=close).unwrap_or_default(), port)
    } else {
        text.rsplit_once(':').ok_or(ProxyParseError::BadAuthority)?
    };
    let port = parse_port(port).ok_or(ProxyParseError::BadAuthority)?;
    Ok(EgressTarget { host: parse_host(host)?, port })
}

fn parse_credential(value: &str) -> Result<Redacted<String>, ProxyParseError> {
    let (scheme, rest) = value.split_once(' ').ok_or(ProxyParseError::MalformedCredential)?;
    let rest = rest.trim_matches(' ');
    let token = if scheme.eq_ignore_ascii_case("bearer") {
        rest.to_owned()
    } else if scheme.eq_ignore_ascii_case("basic") {
        let decoded = decode_base64(rest).ok_or(ProxyParseError::MalformedCredential)?;
        let pair = String::from_utf8(decoded).map_err(|_| ProxyParseError::MalformedCredential)?;
        let (user, password) = pair.split_once(':').ok_or(ProxyParseError::MalformedCredential)?;
        if password.is_empty() { user.to_owned() } else { password.to_owned() }
    } else {
        return Err(ProxyParseError::MalformedCredential);
    };
    if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(ProxyParseError::MalformedCredential);
    }
    Ok(Redacted::new(token))
}

fn parse_absolute_http(target: &str) -> Result<(EgressTarget, String), ProxyParseError> {
    let scheme_end = target.find("://").ok_or(ProxyParseError::UnsupportedScheme)?;
    let scheme = target.get(..scheme_end).unwrap_or_default();
    if !scheme.eq_ignore_ascii_case("http") {
        return Err(ProxyParseError::UnsupportedScheme);
    }
    let rest = target.get(scheme_end + 3..).unwrap_or_default();
    if rest.contains('#') {
        return Err(ProxyParseError::BadAuthority);
    }
    let split = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(split);
    if authority.is_empty() || authority.contains('@') {
        return Err(ProxyParseError::BadAuthority);
    }
    let target = if authority.ends_with(']') || !authority.contains(':') {
        let host = authority;
        EgressTarget { host: parse_host(host)?, port: 80 }
    } else {
        parse_authority(authority)?
    };
    let path_and_query = if tail.is_empty() {
        String::from("/")
    } else if tail.starts_with('?') {
        format!("/{tail}")
    } else {
        tail.to_owned()
    };
    Ok((target, path_and_query))
}

/// Parses a proxy request head from the start of `bytes`. Bare CR or LF, folded headers,
/// duplicated credentials and anything that is not a proxy target are refused.
pub fn parse_request_head(bytes: &[u8]) -> Result<ProxyRequestHead, ProxyParseError> {
    let window = bytes.get(..bytes.len().min(MAX_REQUEST_HEAD_BYTES)).unwrap_or_default();
    let Some(end) = window.windows(4).position(|quad| quad == b"\r\n\r\n") else {
        return Err(if bytes.len() >= MAX_REQUEST_HEAD_BYTES {
            ProxyParseError::HeadTooLarge
        } else {
            ProxyParseError::Incomplete
        });
    };
    let head =
        std::str::from_utf8(window.get(..end).unwrap_or_default()).map_err(|_| ProxyParseError::MalformedHeader)?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    if request_line.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(ProxyParseError::MalformedRequestLine);
    }
    let parts: Vec<&str> = request_line.split(' ').collect();
    let [method, target, version] = parts.as_slice() else {
        return Err(ProxyParseError::MalformedRequestLine);
    };
    if method.is_empty() || !method.bytes().all(|byte| byte.is_ascii_uppercase()) || target.is_empty() {
        return Err(ProxyParseError::MalformedRequestLine);
    }
    if *version != "HTTP/1.1" && *version != "HTTP/1.0" {
        return Err(ProxyParseError::UnsupportedVersion);
    }

    let mut credential = None;
    for line in lines {
        if line.starts_with([' ', '\t']) || line.bytes().any(|byte| byte.is_ascii_control() && byte != b'\t') {
            return Err(ProxyParseError::MalformedHeader);
        }
        let (name, value) = line.split_once(':').ok_or(ProxyParseError::MalformedHeader)?;
        if name.is_empty() || !name.bytes().all(is_token_byte) {
            return Err(ProxyParseError::MalformedHeader);
        }
        if name.eq_ignore_ascii_case("proxy-authorization") {
            if credential.is_some() {
                return Err(ProxyParseError::DuplicateCredential);
            }
            credential = Some(parse_credential(value.trim_matches([' ', '\t']))?);
        }
    }

    let (form, destination) = if *method == "CONNECT" {
        (ProxyRequestForm::Connect, parse_authority(target)?)
    } else if target.starts_with('/') {
        return Err(ProxyParseError::OriginForm);
    } else {
        let (destination, path_and_query) = parse_absolute_http(target)?;
        (ProxyRequestForm::AbsoluteHttp { method: (*method).to_owned(), path_and_query }, destination)
    };
    Ok(ProxyRequestHead { form, target: destination, credential, head_length: end + 4 })
}

/// The identity a lease was minted under; a change of either part retires the lease.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProxyFence {
    pub account_epoch: AccountEpoch,
    pub engine_generation: EngineGeneration,
}

/// Loopback host of a plugin MCP endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoopbackHost {
    Localhost,
    Ipv4,
    Ipv6,
}

impl LoopbackHost {
    fn matches(self, host: &EgressHost) -> bool {
        match (self, host) {
            (Self::Localhost, EgressHost::Name(name)) => name == "localhost",
            (Self::Ipv4, EgressHost::Ipv4(address)) => *address == Ipv4Addr::LOCALHOST,
            (Self::Ipv6, EgressHost::Ipv6(address)) => *address == Ipv6Addr::LOCALHOST,
            _ => false,
        }
    }
}

/// The declared loopback endpoint of a plugin MCP server: the only place its lease reaches.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LoopbackEndpoint {
    pub secure: bool,
    pub host: LoopbackHost,
    pub port: u16,
    pub path: String,
}

impl LoopbackEndpoint {
    /// Parses `http(s)://localhost|127.0.0.1|[::1][:port]/path`; query and fragment are not
    /// part of the endpoint identity.
    pub fn parse(url: &str) -> Result<Self, ProxyBindError> {
        let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err(ProxyBindError::NotLoopback);
        };
        let rest = rest.split(['?', '#']).next().unwrap_or_default();
        let split = rest.find('/').unwrap_or(rest.len());
        let (authority, path) = rest.split_at(split);
        if authority.contains('@') {
            return Err(ProxyBindError::NotLoopback);
        }
        let default_port = if secure { 443 } else { 80 };
        let target = if authority.ends_with(']') || !authority.contains(':') {
            EgressTarget { host: parse_host(authority).map_err(|_| ProxyBindError::NotLoopback)?, port: default_port }
        } else {
            parse_authority(authority).map_err(|_| ProxyBindError::NotLoopback)?
        };
        let host = [LoopbackHost::Localhost, LoopbackHost::Ipv4, LoopbackHost::Ipv6]
            .into_iter()
            .find(|candidate| candidate.matches(&target.host))
            .ok_or(ProxyBindError::NotLoopback)?;
        let path = if path.is_empty() { String::from("/") } else { path.to_owned() };
        Ok(Self { secure, host, port: target.port, path })
    }

    fn admits_forward(&self, target: &EgressTarget, path_and_query: &str) -> bool {
        let path = path_and_query.split('?').next().unwrap_or_default();
        !self.secure && self.host.matches(&target.host) && self.port == target.port && self.path == path
    }

    fn admits_tunnel(&self, target: &EgressTarget) -> bool {
        self.secure && self.host.matches(&target.host) && self.port == target.port
    }
}

/// One plugin MCP server: a package entry.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PluginMcpConnector {
    pub package: PackageId,
    pub entry: String,
}

/// What a lease may reach.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeaseScope {
    /// The engine generation's egress: every destination goes through the egress policy.
    Engine,
    /// A plugin MCP server's private lease: only its declared loopback endpoint.
    PluginMcp { connector: PluginMcpConnector, endpoint: LoopbackEndpoint, definition_digest: Sha256Digest },
}

/// A minted lease. The token is shown once and travels only to the process it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MintedLease {
    pub lease: LeaseId,
    pub token: Redacted<String>,
}

impl MintedLease {
    /// The `Proxy-Authorization` header value for this lease.
    pub fn proxy_authorization(&self) -> Redacted<String> {
        Redacted::new(format!("Bearer {}", self.token.expose_secret()))
    }
}

/// Result of binding a plugin MCP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginMcpBinding {
    pub minted: MintedLease,
    /// False when the existing binding was returned unchanged (no second instance).
    pub fresh: bool,
    /// Tunnels of the superseded binding that must be torn down now.
    pub teardown: Vec<TunnelId>,
}

/// Identifier of an open tunnel or forwarded stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TunnelId(u64);

impl TunnelId {
    pub const fn get(&self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProxyBindError {
    #[error("the lease identity is not the current account epoch and engine generation")]
    StaleFence,
    #[error("the endpoint is not an http(s) loopback URL without credentials")]
    NotLoopback,
    #[error("the connector entry is empty or contains a control character")]
    InvalidEntry,
    #[error("the lease is no longer live")]
    LeaseNotLive,
    #[error("the operating system secret source failed")]
    SecretSource,
}

/// Context the egress policy sees for one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EgressRequestContext {
    pub lease: LeaseId,
    pub fence: ProxyFence,
}

/// Why the egress policy refused a destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EgressDenyReason {
    Unregistered,
    Undeclared,
    UserDenied,
}

/// The egress policy's answer for one destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EgressDecision {
    Allow,
    Deny { reason: EgressDenyReason },
    NeedsApproval { host: String, port: u16 },
}

/// The egress policy owner (`codepuppy-permissions`).
pub trait EgressDecisionPort: Send + Sync {
    fn decide(&self, context: &EgressRequestContext, target: &EgressTarget) -> EgressDecision;
}

/// Why the gate refused a request. `status` is the HTTP status the proxy answers with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateRefusal {
    Malformed(ProxyParseError),
    MethodNotConnect,
    ProxyAuthRequired,
    InvalidProxyCredential,
    NonPublicDestination,
    OutsideBinding,
    Policy(EgressDenyReason),
}

impl GateRefusal {
    pub const fn status(&self) -> u16 {
        match self {
            Self::Malformed(ProxyParseError::HeadTooLarge) => 431,
            Self::Malformed(ProxyParseError::ObfuscatedIpLiteral) => 403,
            Self::Malformed(_) => 400,
            Self::MethodNotConnect => 405,
            Self::ProxyAuthRequired | Self::InvalidProxyCredential => 407,
            Self::NonPublicDestination | Self::OutsideBinding | Self::Policy(_) => 403,
        }
    }
}

/// The gate's verdict for one request head.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateVerdict {
    /// Open a CONNECT tunnel to `target` and register it with [`EgressProxyHost::open_tunnel`].
    Tunnel {
        lease: LeaseId,
        target: EgressTarget,
    },
    /// Forward the clear request to the lease's own loopback MCP endpoint.
    ForwardPluginMcp {
        lease: LeaseId,
        target: EgressTarget,
    },
    /// Hold the connection until the user decides on this destination.
    AwaitApproval {
        lease: LeaseId,
        host: String,
        port: u16,
    },
    Refuse(GateRefusal),
}

#[derive(Clone, Debug)]
struct LeaseRecord {
    fence: ProxyFence,
    token: Redacted<String>,
    scope: LeaseScope,
}

#[derive(Clone, Debug)]
struct TunnelRecord {
    lease: LeaseId,
    target: EgressTarget,
}

#[derive(Debug)]
struct HostState {
    fence: ProxyFence,
    next_lease: u64,
    next_tunnel: u64,
    leases: BTreeMap<LeaseId, LeaseRecord>,
    tunnels: BTreeMap<TunnelId, TunnelRecord>,
}

impl HostState {
    fn mint(&mut self, secrets: &dyn SecretSource, scope: LeaseScope) -> Result<MintedLease, ProxyBindError> {
        let token = mint_token(secrets).map_err(|_| ProxyBindError::SecretSource)?;
        self.next_lease = self.next_lease.saturating_add(1);
        let lease = LeaseId::new(self.next_lease);
        self.leases.insert(lease, LeaseRecord { fence: self.fence, token: token.clone(), scope });
        Ok(MintedLease { lease, token })
    }

    /// Removes the leases matching `retire` and returns every tunnel they admitted.
    fn revoke_where(&mut self, retire: impl Fn(LeaseId, &LeaseRecord) -> bool) -> Vec<TunnelId> {
        let retired: Vec<LeaseId> =
            self.leases.iter().filter(|(lease, record)| retire(**lease, record)).map(|(lease, _)| *lease).collect();
        for lease in &retired {
            self.leases.remove(lease);
        }
        let teardown: Vec<TunnelId> = self
            .tunnels
            .iter()
            .filter(|(_, tunnel)| retired.contains(&tunnel.lease))
            .map(|(tunnel, _)| *tunnel)
            .collect();
        for tunnel in &teardown {
            self.tunnels.remove(tunnel);
        }
        teardown
    }

    /// Finds the lease of `token`, comparing against every live lease without an early exit.
    fn lease_of(&self, token: &str) -> Option<(LeaseId, LeaseRecord)> {
        let mut found = None;
        for (lease, record) in &self.leases {
            if constant_time_eq(record.token.expose_secret().as_bytes(), token.as_bytes()) {
                found = Some((*lease, record.clone()));
            }
        }
        found
    }
}

fn lock(state: &Mutex<HostState>) -> MutexGuard<'_, HostState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lease, gate and tunnel registry of the loopback egress proxy.
pub struct EgressProxyHost {
    secrets: Box<dyn SecretSource>,
    state: Mutex<HostState>,
}

impl std::fmt::Debug for EgressProxyHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = lock(&self.state);
        f.debug_struct("EgressProxyHost")
            .field("fence", &state.fence)
            .field("leases", &state.leases.len())
            .field("tunnels", &state.tunnels.len())
            .finish()
    }
}

impl EgressProxyHost {
    pub fn new(secrets: Box<dyn SecretSource>, fence: ProxyFence) -> Self {
        Self {
            secrets,
            state: Mutex::new(HostState {
                fence,
                next_lease: 0,
                next_tunnel: 0,
                leases: BTreeMap::new(),
                tunnels: BTreeMap::new(),
            }),
        }
    }

    pub fn current_fence(&self) -> ProxyFence {
        lock(&self.state).fence
    }

    /// Mints an engine egress lease under the current fence.
    pub fn mint_engine_lease(&self, fence: ProxyFence) -> Result<MintedLease, ProxyBindError> {
        let mut state = lock(&self.state);
        if state.fence != fence {
            return Err(ProxyBindError::StaleFence);
        }
        state.mint(self.secrets.as_ref(), LeaseScope::Engine)
    }

    /// Binds one plugin MCP server to its private lease. Binding the same connector, endpoint
    /// and definition again returns the existing lease, so a connector never runs twice; any
    /// change supersedes the old lease and hands back its tunnels for teardown.
    pub fn bind_plugin_mcp(
        &self,
        fence: ProxyFence,
        connector: PluginMcpConnector,
        endpoint: LoopbackEndpoint,
        definition_digest: Sha256Digest,
    ) -> Result<PluginMcpBinding, ProxyBindError> {
        if connector.entry.is_empty() || connector.entry.chars().any(char::is_control) {
            return Err(ProxyBindError::InvalidEntry);
        }
        let mut state = lock(&self.state);
        if state.fence != fence {
            return Err(ProxyBindError::StaleFence);
        }
        let existing = state.leases.iter().find_map(|(lease, record)| match &record.scope {
            LeaseScope::PluginMcp { connector: bound, endpoint: bound_endpoint, definition_digest: bound_digest }
                if *bound == connector =>
            {
                Some((*lease, record.token.clone(), *bound_endpoint == endpoint && *bound_digest == definition_digest))
            }
            _ => None,
        });
        if let Some((lease, token, unchanged)) = existing
            && unchanged
        {
            return Ok(PluginMcpBinding { minted: MintedLease { lease, token }, fresh: false, teardown: Vec::new() });
        }
        let teardown = state.revoke_where(
            |_, record| matches!(&record.scope, LeaseScope::PluginMcp { connector: bound, .. } if *bound == connector),
        );
        let minted =
            state.mint(self.secrets.as_ref(), LeaseScope::PluginMcp { connector, endpoint, definition_digest })?;
        Ok(PluginMcpBinding { minted, fresh: true, teardown })
    }

    /// Parses `head` and decides it. See [`Self::authorize`].
    pub fn admit(&self, head: &[u8], decisions: &dyn EgressDecisionPort) -> GateVerdict {
        match parse_request_head(head) {
            Ok(parsed) => self.authorize(&parsed, decisions),
            Err(error) => GateVerdict::Refuse(GateRefusal::Malformed(error)),
        }
    }

    /// Decides one parsed request: binds it to a live lease, keeps plugin MCP leases on their
    /// own endpoint, refuses clear forwarding and non-public destinations for engine leases,
    /// and asks the egress policy about the rest.
    pub fn authorize(&self, head: &ProxyRequestHead, decisions: &dyn EgressDecisionPort) -> GateVerdict {
        let Some(credential) = &head.credential else {
            return GateVerdict::Refuse(GateRefusal::ProxyAuthRequired);
        };
        let found = {
            let state = lock(&self.state);
            state.lease_of(credential.expose_secret()).filter(|(_, record)| record.fence == state.fence)
        };
        let Some((lease, record)) = found else {
            return GateVerdict::Refuse(GateRefusal::InvalidProxyCredential);
        };
        let target = head.target.clone();
        match (&record.scope, &head.form) {
            (LeaseScope::PluginMcp { endpoint, .. }, ProxyRequestForm::AbsoluteHttp { path_and_query, .. }) => {
                if endpoint.admits_forward(&target, path_and_query) {
                    GateVerdict::ForwardPluginMcp { lease, target }
                } else {
                    GateVerdict::Refuse(GateRefusal::OutsideBinding)
                }
            }
            (LeaseScope::PluginMcp { endpoint, .. }, ProxyRequestForm::Connect) => {
                if endpoint.admits_tunnel(&target) {
                    GateVerdict::Tunnel { lease, target }
                } else {
                    GateVerdict::Refuse(GateRefusal::OutsideBinding)
                }
            }
            (LeaseScope::Engine, ProxyRequestForm::AbsoluteHttp { .. }) => {
                GateVerdict::Refuse(GateRefusal::MethodNotConnect)
            }
            (LeaseScope::Engine, ProxyRequestForm::Connect) => {
                if target.host.is_non_public() {
                    return GateVerdict::Refuse(GateRefusal::NonPublicDestination);
                }
                let context = EgressRequestContext { lease, fence: record.fence };
                match decisions.decide(&context, &target) {
                    EgressDecision::Allow => GateVerdict::Tunnel { lease, target },
                    EgressDecision::Deny { reason } => GateVerdict::Refuse(GateRefusal::Policy(reason)),
                    EgressDecision::NeedsApproval { host, port } => GateVerdict::AwaitApproval { lease, host, port },
                }
            }
        }
    }

    /// Registers an open tunnel; refused once its lease is no longer live.
    pub fn open_tunnel(&self, lease: LeaseId, target: &EgressTarget) -> Result<TunnelId, ProxyBindError> {
        let mut state = lock(&self.state);
        let live = state.leases.get(&lease).is_some_and(|record| record.fence == state.fence);
        if !live {
            return Err(ProxyBindError::LeaseNotLive);
        }
        state.next_tunnel = state.next_tunnel.saturating_add(1);
        let tunnel = TunnelId(state.next_tunnel);
        state.tunnels.insert(tunnel, TunnelRecord { lease, target: target.clone() });
        Ok(tunnel)
    }

    /// Forgets a tunnel that closed by itself. Returns whether it was still registered.
    pub fn close_tunnel(&self, tunnel: TunnelId) -> bool {
        lock(&self.state).tunnels.remove(&tunnel).is_some()
    }

    /// Whether the I/O pump of `tunnel` may keep copying bytes.
    pub fn tunnel_live(&self, tunnel: TunnelId) -> bool {
        lock(&self.state).tunnels.contains_key(&tunnel)
    }

    /// Every registered tunnel, for diagnostics.
    pub fn live_tunnels(&self) -> Vec<(TunnelId, LeaseId, EgressTarget)> {
        lock(&self.state)
            .tunnels
            .iter()
            .map(|(tunnel, record)| (*tunnel, record.lease, record.target.clone()))
            .collect()
    }

    /// Revokes one lease; the returned tunnels must be torn down now.
    pub fn revoke_lease(&self, lease: LeaseId) -> Vec<TunnelId> {
        lock(&self.state).revoke_where(|candidate, _| candidate == lease)
    }

    /// Revokes every plugin MCP lease of `package` (all entries when `entry` is `None`), as on
    /// package disable or uninstall.
    pub fn revoke_connector(&self, package: &PackageId, entry: Option<&str>) -> Vec<TunnelId> {
        lock(&self.state).revoke_where(|_, record| match &record.scope {
            LeaseScope::PluginMcp { connector, .. } => {
                connector.package == *package && entry.is_none_or(|entry| connector.entry == entry)
            }
            LeaseScope::Engine => false,
        })
    }

    /// Moves to a new account epoch or engine generation: every lease minted under another
    /// fence is revoked atomically and its tunnels are returned for teardown.
    pub fn advance_fence(&self, fence: ProxyFence) -> Vec<TunnelId> {
        let mut state = lock(&self.state);
        state.fence = fence;
        state.revoke_where(|_, record| record.fence != fence)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io;
    use std::sync::atomic::{AtomicU8, Ordering};

    use super::*;
    use crate::crypto::encode_base64;

    #[derive(Default)]
    struct CountingSecrets(AtomicU8);

    impl SecretSource for CountingSecrets {
        fn fill(&self, out: &mut [u8]) -> io::Result<()> {
            let seed = self.0.fetch_add(1, Ordering::SeqCst);
            for (index, slot) in out.iter_mut().enumerate() {
                *slot = seed.wrapping_add(u8::try_from(index % 251).unwrap());
            }
            Ok(())
        }
    }

    struct Policy(EgressDecision);

    impl EgressDecisionPort for Policy {
        fn decide(&self, _context: &EgressRequestContext, _target: &EgressTarget) -> EgressDecision {
            self.0.clone()
        }
    }

    struct Unreachable;

    impl EgressDecisionPort for Unreachable {
        fn decide(&self, _context: &EgressRequestContext, target: &EgressTarget) -> EgressDecision {
            panic!("the policy must not be asked about {}", target.authority())
        }
    }

    fn fence(epoch: u64, generation: u64) -> ProxyFence {
        ProxyFence { account_epoch: AccountEpoch::new(epoch), engine_generation: EngineGeneration::new(generation) }
    }

    fn host() -> EgressProxyHost {
        EgressProxyHost::new(Box::new(CountingSecrets::default()), fence(1, 1))
    }

    fn connect(authority: &str, token: &str) -> Vec<u8> {
        format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Authorization: Bearer {token}\r\n\r\n")
            .into_bytes()
    }

    fn name(text: &str) -> EgressHost {
        EgressHost::Name(String::from(text))
    }

    #[test]
    fn connect_heads_parse_into_a_normalised_target_and_bearer() {
        let head = parse_request_head(&connect("Example.COM:443", "tok")).unwrap();
        assert_eq!(head.form, ProxyRequestForm::Connect);
        assert_eq!(head.target, EgressTarget { host: name("example.com"), port: 443 });
        assert_eq!(head.credential.unwrap().expose_secret(), "tok");
        let v6 = parse_request_head(b"CONNECT [2606:4700::1111]:443 HTTP/1.1\r\n\r\ntrailing").unwrap();
        assert_eq!(v6.target.authority(), "[2606:4700::1111]:443");
        assert_eq!(v6.head_length, "CONNECT [2606:4700::1111]:443 HTTP/1.1\r\n\r\n".len());
        assert_eq!(v6.credential, None);
        let basic = encode_base64(b"cp:secret-token");
        let head = format!("CONNECT a.dev:443 HTTP/1.1\r\nproxy-authorization: Basic {basic}\r\n\r\n");
        assert_eq!(parse_request_head(head.as_bytes()).unwrap().credential.unwrap().expose_secret(), "secret-token");
    }

    #[test]
    fn malformed_and_ambiguous_heads_are_refused() {
        let cases: [(&[u8], ProxyParseError); 12] = [
            (b"CONNECT example.com HTTP/1.1\r\n\r\n", ProxyParseError::BadAuthority),
            (b"CONNECT example.com:0 HTTP/1.1\r\n\r\n", ProxyParseError::BadAuthority),
            (b"CONNECT example.com:65536 HTTP/1.1\r\n\r\n", ProxyParseError::BadAuthority),
            (b"CONNECT user@example.com:443 HTTP/1.1\r\n\r\n", ProxyParseError::BadAuthority),
            (b"CONNECT ex_ample.com:443 HTTP/1.1\r\n\r\n", ProxyParseError::BadAuthority),
            (b"CONNECT example.com:443 HTTP/2\r\n\r\n", ProxyParseError::UnsupportedVersion),
            (b"CONNECT  example.com:443 HTTP/1.1\r\n\r\n", ProxyParseError::MalformedRequestLine),
            (b"CONNECT example.com:443 HTTP/1.1\r\nX: a\nInjected: b\r\n\r\n", ProxyParseError::MalformedHeader),
            (b"CONNECT example.com:443 HTTP/1.1\r\n folded\r\n\r\n", ProxyParseError::MalformedHeader),
            (
                b"CONNECT example.com:443 HTTP/1.1\r\nProxy-Authorization: Bearer a\r\nProxy-Authorization: Bearer b\r\n\r\n",
                ProxyParseError::DuplicateCredential,
            ),
            (b"GET /index.html HTTP/1.1\r\n\r\n", ProxyParseError::OriginForm),
            (b"GET https://example.com/ HTTP/1.1\r\n\r\n", ProxyParseError::UnsupportedScheme),
        ];
        for (head, expected) in cases {
            assert_eq!(parse_request_head(head), Err(expected), "{}", String::from_utf8_lossy(head));
        }
        assert_eq!(parse_request_head(b"CONNECT example.com:443 HTTP/1.1\r\n"), Err(ProxyParseError::Incomplete));
        let huge = vec![b'a'; MAX_REQUEST_HEAD_BYTES + 1];
        assert_eq!(parse_request_head(&huge), Err(ProxyParseError::HeadTooLarge));
        let bad_credential = b"CONNECT a.dev:443 HTTP/1.1\r\nProxy-Authorization: Digest x\r\n\r\n";
        assert_eq!(parse_request_head(bad_credential), Err(ProxyParseError::MalformedCredential));
    }

    #[test]
    fn absolute_http_targets_keep_their_path_and_default_port() {
        let head = parse_request_head(b"POST http://localhost:8123/mcp?x=1 HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!(
            head.form,
            ProxyRequestForm::AbsoluteHttp { method: String::from("POST"), path_and_query: String::from("/mcp?x=1") }
        );
        assert_eq!(head.target, EgressTarget { host: name("localhost"), port: 8123 });
        let bare = parse_request_head(b"GET http://example.com HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!(bare.target.port, 80);
    }

    #[test]
    fn obfuscated_ip_literals_are_refused_and_canonical_ones_are_typed() {
        for obfuscated in [
            "127.1",
            "0x7f.0.0.1",
            "0x7f000001",
            "2130706433",
            "0251.0376.0251.0376",
            "169.254.43518",
            "10.1",
            "1.2.3.04",
        ] {
            assert_eq!(parse_host(obfuscated), Err(ProxyParseError::ObfuscatedIpLiteral), "{obfuscated}");
        }
        assert_eq!(parse_host("169.254.169.254").unwrap(), EgressHost::Ipv4(Ipv4Addr::new(169, 254, 169, 254)));
        assert_eq!(
            parse_host("[::ffff:169.254.169.254]").unwrap(),
            EgressHost::Ipv4(Ipv4Addr::new(169, 254, 169, 254))
        );
        assert_eq!(parse_host("1password.com").unwrap(), name("1password.com"));
        let refused = host().admit(&connect("2852039166:80", "x"), &Unreachable);
        assert_eq!(refused, GateVerdict::Refuse(GateRefusal::Malformed(ProxyParseError::ObfuscatedIpLiteral)));
        assert_eq!(GateRefusal::Malformed(ProxyParseError::ObfuscatedIpLiteral).status(), 403);
    }

    #[test]
    fn non_public_destinations_are_classified_like_the_desktop_baseline() {
        for address in [
            "0.1.2.3",
            "10.0.0.1",
            "127.0.0.1",
            "100.64.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.168.1.1",
            "224.0.0.1",
            "255.255.255.255",
        ] {
            assert!(is_non_public_ip(address.parse().unwrap()), "{address}");
        }
        for address in [
            "::",
            "::1",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "2001:db8::1",
        ] {
            assert!(is_non_public_ip(address.parse().unwrap()), "{address}");
        }
        for address in
            ["1.1.1.1", "8.8.8.8", "198.18.7.205", "100.128.0.1", "2606:4700::1111", "2001:2::1", "64:ff9b::808:808"]
        {
            assert!(!is_non_public_ip(address.parse().unwrap()), "{address}");
        }
        assert!(name("localhost").is_non_public());
        assert!(name("db.localhost").is_non_public());
        assert!(!name("localhost.example.com").is_non_public());
    }

    #[test]
    fn the_gate_binds_requests_to_live_leases_and_refuses_metadata_without_asking_policy() {
        let proxy = host();
        let lease = proxy.mint_engine_lease(fence(1, 1)).unwrap();
        let token = lease.token.expose_secret().clone();
        assert_eq!(lease.proxy_authorization().expose_secret(), &format!("Bearer {token}"));

        assert_eq!(
            proxy.admit(b"CONNECT example.com:443 HTTP/1.1\r\n\r\n", &Unreachable),
            GateVerdict::Refuse(GateRefusal::ProxyAuthRequired)
        );
        let mut wrong = token.clone();
        wrong.pop();
        for bad in [wrong.clone(), format!("{wrong}0"), format!("{token}0"), String::from("x")] {
            if bad == token {
                continue;
            }
            assert_eq!(
                proxy.admit(&connect("example.com:443", &bad), &Unreachable),
                GateVerdict::Refuse(GateRefusal::InvalidProxyCredential)
            );
        }
        for metadata in ["169.254.169.254:80", "[fe80::1]:443", "localhost:8080", "127.0.0.1:22"] {
            assert_eq!(
                proxy.admit(&connect(metadata, &token), &Unreachable),
                GateVerdict::Refuse(GateRefusal::NonPublicDestination),
                "{metadata}"
            );
        }
        assert_eq!(
            proxy.admit(
                format!("GET http://example.com/ HTTP/1.1\r\nProxy-Authorization: Bearer {token}\r\n\r\n").as_bytes(),
                &Unreachable
            ),
            GateVerdict::Refuse(GateRefusal::MethodNotConnect)
        );
        let target = EgressTarget { host: name("example.com"), port: 443 };
        assert_eq!(
            proxy.admit(&connect("example.com:443", &token), &Policy(EgressDecision::Allow)),
            GateVerdict::Tunnel { lease: lease.lease, target: target.clone() }
        );
        assert_eq!(
            proxy.admit(
                &connect("example.com:443", &token),
                &Policy(EgressDecision::Deny { reason: EgressDenyReason::Unregistered })
            ),
            GateVerdict::Refuse(GateRefusal::Policy(EgressDenyReason::Unregistered))
        );
        assert_eq!(
            proxy.admit(
                &connect("example.com:443", &token),
                &Policy(EgressDecision::NeedsApproval { host: String::from("example.com"), port: 443 })
            ),
            GateVerdict::AwaitApproval { lease: lease.lease, host: String::from("example.com"), port: 443 }
        );
        assert_eq!(GateRefusal::InvalidProxyCredential.status(), 407);
        assert_eq!(GateRefusal::MethodNotConnect.status(), 405);
    }

    #[test]
    fn revoking_a_lease_tears_down_exactly_its_tunnels_immediately() {
        let proxy = host();
        let first = proxy.mint_engine_lease(fence(1, 1)).unwrap();
        let second = proxy.mint_engine_lease(fence(1, 1)).unwrap();
        let target = EgressTarget { host: name("example.com"), port: 443 };
        let a = proxy.open_tunnel(first.lease, &target).unwrap();
        let b = proxy.open_tunnel(first.lease, &EgressTarget { host: name("api.example.com"), port: 443 }).unwrap();
        let c = proxy.open_tunnel(second.lease, &target).unwrap();

        assert_eq!(proxy.revoke_lease(first.lease), vec![a, b]);
        assert!(!proxy.tunnel_live(a) && !proxy.tunnel_live(b) && proxy.tunnel_live(c));
        assert_eq!(proxy.live_tunnels(), vec![(c, second.lease, target.clone())]);
        assert_eq!(proxy.open_tunnel(first.lease, &target), Err(ProxyBindError::LeaseNotLive));
        assert_eq!(
            proxy.admit(&connect("example.com:443", first.token.expose_secret()), &Unreachable),
            GateVerdict::Refuse(GateRefusal::InvalidProxyCredential)
        );
        assert!(proxy.revoke_lease(first.lease).is_empty(), "revocation is idempotent");
        assert!(proxy.close_tunnel(c));
        assert!(!proxy.close_tunnel(c));
    }

    #[test]
    fn an_account_switch_or_generation_retirement_revokes_every_older_lease_atomically() {
        let proxy = host();
        let engine = proxy.mint_engine_lease(fence(1, 1)).unwrap();
        let endpoint = LoopbackEndpoint::parse("http://127.0.0.1:8123/mcp").unwrap();
        let connector = PluginMcpConnector { package: PackageId::new("pkg").unwrap(), entry: String::from("srv") };
        let plugin =
            proxy.bind_plugin_mcp(fence(1, 1), connector, endpoint, Sha256Digest::from_bytes([1; 32])).unwrap();
        let target = EgressTarget { host: name("example.com"), port: 443 };
        let t1 = proxy.open_tunnel(engine.lease, &target).unwrap();
        let t2 = proxy.open_tunnel(plugin.minted.lease, &target).unwrap();

        assert_eq!(proxy.mint_engine_lease(fence(2, 1)), Err(ProxyBindError::StaleFence));
        assert_eq!(proxy.advance_fence(fence(2, 1)), vec![t1, t2]);
        assert!(proxy.live_tunnels().is_empty());
        assert_eq!(proxy.mint_engine_lease(fence(1, 1)), Err(ProxyBindError::StaleFence));
        assert_eq!(
            proxy.admit(&connect("example.com:443", engine.token.expose_secret()), &Unreachable),
            GateVerdict::Refuse(GateRefusal::InvalidProxyCredential)
        );
        let fresh = proxy.mint_engine_lease(fence(2, 1)).unwrap();
        let t3 = proxy.open_tunnel(fresh.lease, &target).unwrap();
        assert_eq!(proxy.advance_fence(fence(2, 2)), vec![t3], "a generation retirement tears down too");
    }

    #[test]
    fn plugin_mcp_leases_are_single_instance_and_reach_only_their_endpoint() {
        let proxy = host();
        let connector = PluginMcpConnector { package: PackageId::new("pkg").unwrap(), entry: String::from("srv") };
        let endpoint = LoopbackEndpoint::parse("http://localhost:8123/mcp").unwrap();
        let digest = Sha256Digest::from_bytes([7; 32]);
        let first = proxy.bind_plugin_mcp(fence(1, 1), connector.clone(), endpoint.clone(), digest).unwrap();
        let again = proxy.bind_plugin_mcp(fence(1, 1), connector.clone(), endpoint.clone(), digest).unwrap();
        assert!(first.fresh && !again.fresh);
        assert_eq!(first.minted, again.minted, "no second instance or second bearer");

        let token = first.minted.token.expose_secret().clone();
        let forward =
            format!("POST http://localhost:8123/mcp?session=1 HTTP/1.1\r\nProxy-Authorization: Bearer {token}\r\n\r\n");
        assert_eq!(
            proxy.admit(forward.as_bytes(), &Unreachable),
            GateVerdict::ForwardPluginMcp {
                lease: first.minted.lease,
                target: EgressTarget { host: name("localhost"), port: 8123 }
            }
        );
        for outside in [
            format!("POST http://localhost:8124/mcp HTTP/1.1\r\nProxy-Authorization: Bearer {token}\r\n\r\n"),
            format!("POST http://localhost:8123/admin HTTP/1.1\r\nProxy-Authorization: Bearer {token}\r\n\r\n"),
            format!("POST http://127.0.0.1:8123/mcp HTTP/1.1\r\nProxy-Authorization: Bearer {token}\r\n\r\n"),
            String::from_utf8(connect("example.com:443", &token)).unwrap(),
        ] {
            assert_eq!(
                proxy.admit(outside.as_bytes(), &Unreachable),
                GateVerdict::Refuse(GateRefusal::OutsideBinding),
                "{outside}"
            );
        }

        let tunnel =
            proxy.open_tunnel(first.minted.lease, &EgressTarget { host: name("localhost"), port: 8123 }).unwrap();
        let changed =
            proxy.bind_plugin_mcp(fence(1, 1), connector.clone(), endpoint, Sha256Digest::from_bytes([8; 32])).unwrap();
        assert!(changed.fresh);
        assert_eq!(changed.teardown, vec![tunnel]);
        assert_ne!(changed.minted.token, first.minted.token);
        assert_eq!(
            proxy.admit(forward.as_bytes(), &Unreachable),
            GateVerdict::Refuse(GateRefusal::InvalidProxyCredential),
            "the superseded bearer is dead"
        );

        let secure = LoopbackEndpoint::parse("https://[::1]:9443/mcp").unwrap();
        let other = PluginMcpConnector { package: PackageId::new("pkg").unwrap(), entry: String::from("other") };
        let tls = proxy.bind_plugin_mcp(fence(1, 1), other, secure, digest).unwrap();
        assert_eq!(
            proxy.admit(&connect("[::1]:9443", tls.minted.token.expose_secret()), &Unreachable),
            GateVerdict::Tunnel {
                lease: tls.minted.lease,
                target: EgressTarget { host: EgressHost::Ipv6(Ipv6Addr::LOCALHOST), port: 9443 }
            }
        );
        let t = proxy.open_tunnel(changed.minted.lease, &EgressTarget { host: name("localhost"), port: 8123 }).unwrap();
        let u = proxy
            .open_tunnel(tls.minted.lease, &EgressTarget { host: EgressHost::Ipv6(Ipv6Addr::LOCALHOST), port: 9443 })
            .unwrap();
        assert_eq!(
            proxy.revoke_connector(&PackageId::new("pkg").unwrap(), None),
            vec![t, u],
            "uninstall revokes every entry"
        );
        assert!(proxy.live_tunnels().is_empty());
    }

    #[test]
    fn plugin_bindings_refuse_non_loopback_endpoints_stale_fences_and_bad_entries() {
        for bad in [
            "http://example.com/mcp",
            "http://user@localhost/mcp",
            "ftp://localhost/x",
            "http://127.0.0.2/x",
            "http://localhost.evil.com/x",
        ] {
            assert_eq!(LoopbackEndpoint::parse(bad), Err(ProxyBindError::NotLoopback), "{bad}");
        }
        let endpoint = LoopbackEndpoint::parse("http://127.0.0.1/mcp?x#y").unwrap();
        assert_eq!(
            endpoint,
            LoopbackEndpoint { secure: false, host: LoopbackHost::Ipv4, port: 80, path: String::from("/mcp") }
        );
        let proxy = host();
        let connector = PluginMcpConnector { package: PackageId::new("pkg").unwrap(), entry: String::from("srv") };
        assert_eq!(
            proxy.bind_plugin_mcp(fence(1, 0), connector, endpoint.clone(), Sha256Digest::from_bytes([0; 32])),
            Err(ProxyBindError::StaleFence)
        );
        let empty = PluginMcpConnector { package: PackageId::new("pkg").unwrap(), entry: String::new() };
        assert_eq!(
            proxy.bind_plugin_mcp(fence(1, 1), empty, endpoint, Sha256Digest::from_bytes([0; 32])),
            Err(ProxyBindError::InvalidEntry)
        );
    }

    #[test]
    fn debug_output_never_shows_a_token() {
        let proxy = host();
        let lease = proxy.mint_engine_lease(fence(1, 1)).unwrap();
        let shown = format!("{proxy:?} {lease:?}");
        assert!(!shown.contains(lease.token.expose_secret().as_str()), "{shown}");
    }
}
