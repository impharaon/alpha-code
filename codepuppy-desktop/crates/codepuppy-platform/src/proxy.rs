//! Loopback egress proxy host (`egress-proxy-host` writer) and the per-instance plugin MCP
//! bearer leases (`local-connector-reach`).
//!
//! The fence lets fenced processes reach the network only through this proxy. This module
//! parses each proxy request head, binds it to a live lease by its bearer token, reads legacy
//! IPv4 spellings as the address they name, refuses non-public destinations, and asks the [`EgressDecisionPort`] (the egress
//! policy owner) whether a destination is admitted. It also keeps the registry of open tunnels
//! with their sockets, so revoking a lease, switching account or retiring an engine generation
//! closes every tunnel it admitted at once.
//!
//! [`LoopbackEgressServer`] serves one [`EgressProxyHost`] on a port of `127.0.0.1`: it reads the
//! request head, holds the connection while the user decides, dials through an [`EgressDialer`]
//! and copies the bytes of the tunnel. DNS happens in the dialer, and only for a destination that
//! is admitted already.

mod names;
mod narrow;
#[cfg(target_os = "macos")]
mod tls;
mod upstream;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{AccountEpoch, EngineGeneration, PackageId};
use codepuppy_contracts::primitives::{LeaseId, Redacted, Sha256Digest};
use codepuppy_permissions::is_public_name;

use crate::crypto::{SecretSource, constant_time_eq, decode_base64, mint_token};
use crate::package_managers::{PROCESS_REQUEST, PackageManagers};
pub use names::{Names, Way};
use names::{is_set_aside, resolve};
pub use narrow::NarrowProxy;
pub use upstream::UserProxyDialer;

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
            Self::Name(_) => self.is_this_computer(),
            Self::Ipv4(address) => is_non_public_ip(IpAddr::V4(*address)),
            Self::Ipv6(address) => is_non_public_ip(IpAddr::V6(*address)),
        }
    }

    /// Whether this always means the computer the program runs on (`isLoopbackHost`).
    pub fn is_this_computer(&self) -> bool {
        match self {
            Self::Name(name) => name == "localhost" || name.ends_with(".localhost"),
            Self::Ipv4(address) => is_this_computer((*address).into()),
            Self::Ipv6(address) => is_this_computer((*address).into()),
        }
    }
}

/// Whether `address` leads to the computer the program runs on, in every network.
fn is_this_computer(address: IpAddr) -> bool {
    let address = address.to_canonical();
    address.is_loopback() || address.is_unspecified()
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

/// The desktop baseline's literal IPv4 check (`isNonPublicV4Literal`).
fn is_non_public_v4_literal(v4: Ipv4Addr) -> bool {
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

/// IANA special-purpose IPv4 rules of the desktop baseline (`egressAddressRules` in
/// `network-egress-grants.ts`): `(network, prefix length, denied)`. Longest prefix wins.
const IPV4_RULES: [(u32, u8, bool); 27] = [
    (0x00000000, 8, true),   // 0.0.0.0/8
    (0x00000000, 32, true),  // 0.0.0.0/32
    (0x0a000000, 8, true),   // 10.0.0.0/8
    (0x64400000, 10, true),  // 100.64.0.0/10
    (0x7f000000, 8, true),   // 127.0.0.0/8
    (0xa9fe0000, 16, true),  // 169.254.0.0/16
    (0xac100000, 12, true),  // 172.16.0.0/12
    (0xc0000000, 24, true),  // 192.0.0.0/24
    (0xc0000000, 29, true),  // 192.0.0.0/29
    (0xc0000008, 32, true),  // 192.0.0.8/32
    (0xc0000009, 32, false), // 192.0.0.9/32
    (0xc000000a, 32, false), // 192.0.0.10/32
    (0xc00000aa, 32, true),  // 192.0.0.170/32
    (0xc00000ab, 32, true),  // 192.0.0.171/32
    (0xc0000200, 24, true),  // 192.0.2.0/24
    (0xc01fc400, 24, false), // 192.31.196.0/24
    (0xc034c100, 24, false), // 192.52.193.0/24
    (0xc0586300, 24, false), // 192.88.99.0/24
    (0xc0586302, 32, true),  // 192.88.99.2/32
    (0xc0a80000, 16, true),  // 192.168.0.0/16
    (0xc0af3000, 24, false), // 192.175.48.0/24
    (0xc6120000, 15, true),  // 198.18.0.0/15
    (0xc6336400, 24, true),  // 198.51.100.0/24
    (0xcb007100, 24, true),  // 203.0.113.0/24
    (0xf0000000, 4, true),   // 240.0.0.0/4
    (0xffffffff, 32, true),  // 255.255.255.255/32
    (0xe0000000, 4, true),   // 224.0.0.0/4
];

/// IANA special-purpose IPv6 rules of the desktop baseline, as for [`IPV4_RULES`].
const IPV6_RULES: [(u128, u8, bool); 28] = [
    (0x00000000000000000000000000000001, 128, true),  // ::1/128
    (0x00000000000000000000000000000000, 128, true),  // ::/128
    (0x00000000000000000000ffff00000000, 96, true),   // ::ffff:0:0/96
    (0x0064ff9b000000000000000000000000, 96, false),  // 64:ff9b::/96
    (0x0064ff9b000100000000000000000000, 48, true),   // 64:ff9b:1::/48
    (0x01000000000000000000000000000000, 64, true),   // 100::/64
    (0x01000000000000010000000000000000, 64, true),   // 100:0:0:1::/64
    (0x20010000000000000000000000000000, 23, true),   // 2001::/23
    (0x20010000000000000000000000000000, 32, false),  // 2001::/32
    (0x20010001000000000000000000000001, 128, false), // 2001:1::1/128
    (0x20010001000000000000000000000002, 128, false), // 2001:1::2/128
    (0x20010001000000000000000000000003, 128, false), // 2001:1::3/128
    (0x20010002000000000000000000000000, 48, true),   // 2001:2::/48
    (0x20010003000000000000000000000000, 32, false),  // 2001:3::/32
    (0x20010004011200000000000000000000, 48, false),  // 2001:4:112::/48
    (0x20010010000000000000000000000000, 28, false),  // 2001:10::/28
    (0x20010020000000000000000000000000, 28, false),  // 2001:20::/28
    (0x20010030000000000000000000000000, 28, false),  // 2001:30::/28
    (0x20010db8000000000000000000000000, 32, true),   // 2001:db8::/32
    (0x20020000000000000000000000000000, 16, false),  // 2002::/16
    (0x2620004f800000000000000000000000, 48, false),  // 2620:4f:8000::/48
    (0x3fff0000000000000000000000000000, 20, true),   // 3fff::/20
    (0x5f000000000000000000000000000000, 16, true),   // 5f00::/16
    (0xfc000000000000000000000000000000, 7, true),    // fc00::/7
    (0xfe800000000000000000000000000000, 10, true),   // fe80::/10
    (0x00000000000000000000000000000000, 3, true),    // ::/3
    (0x40000000000000000000000000000000, 2, true),    // 4000::/2
    (0x80000000000000000000000000000000, 1, true),    // 8000::/1
];

/// Whether the longest matching rule denies `value`; no rule means public.
fn longest_prefix_denies<T>(rules: &[(T, u8, bool)], value: T, bits: u32) -> bool
where
    T: Copy + PartialEq + std::ops::Shr<u32, Output = T>,
{
    rules
        .iter()
        .filter(|(network, length, _)| {
            let shift = bits - u32::from(*length);
            // A /0 rule matches everything; `x >> bits` would overflow.
            shift == bits || (value >> shift) == (*network >> shift)
        })
        .max_by_key(|(_, length, _)| *length)
        .is_some_and(|(_, _, denied)| *denied)
}

/// Whether an IP address lies outside the public internet: IPv4-mapped IPv6 is read as its IPv4
/// address, then the literal IPv4 check and the IANA special-purpose table (longest prefix,
/// globally reachable exceptions included) decide. Which of them a proxy made up for a name is no
/// matter of the address ([`Names`]).
pub fn is_non_public_ip(address: IpAddr) -> bool {
    let address = match address {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    };
    match address {
        IpAddr::V4(v4) => is_non_public_v4_literal(v4) || longest_prefix_denies(&IPV4_RULES, u32::from(v4), 32),
        IpAddr::V6(v6) => longest_prefix_denies(&IPV6_RULES, u128::from(v6), 128),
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
    /// A numeric host that names no IPv4 address in any spelling the desktop baseline reads.
    #[error("the destination is a numeric host that is no IPv4 address")]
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

/// One part of a legacy IPv4 host: `0x` hexadecimal, leading-zero octal or decimal.
fn legacy_ipv4_part(part: &str) -> Option<u64> {
    if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
        return if hex.is_empty() { Some(0) } else { u64::from_str_radix(hex, 16).ok() };
    }
    if part.len() > 1
        && let Some(octal) = part.strip_prefix('0')
    {
        return u64::from_str_radix(octal, 8).ok();
    }
    if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

/// The WHATWG URL IPv4 parser the desktop baseline relies on (`new URL(...).hostname`): one to
/// four parts, every part but the last one byte, the last part filling the remaining bytes.
fn parse_legacy_ipv4(host: &str) -> Option<Ipv4Addr> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let numbers: Vec<u64> = parts.iter().map(|part| legacy_ipv4_part(part)).collect::<Option<_>>()?;
    let (last, leading) = numbers.split_last()?;
    if leading.iter().any(|number| *number > 255) {
        return None;
    }
    let remaining_bits = 8 * (5 - u32::try_from(numbers.len()).ok()?);
    if *last >= (1u64 << remaining_bits) {
        return None;
    }
    let mut address = *last;
    for (index, number) in leading.iter().enumerate() {
        address += number << (8 * (3 - u32::try_from(index).ok()?));
    }
    u32::try_from(address).ok().map(Ipv4Addr::from)
}

fn valid_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= LONGEST_LABEL
        && bytes.iter().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
        && bytes.first() != Some(&b'-')
        && bytes.last() != Some(&b'-')
}

/// Normalises a host: bracketed IPv6, an IPv4 address in any spelling the WHATWG URL parser
/// reads (always returned canonical), or a DNS name. A numeric host that names no address is
/// refused instead of being guessed.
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
        // The desktop baseline canonicalises legacy spellings (`127.1`, `0x7f.1`, `2130706433`)
        // to the address they name and then decides on that address; it never guesses beyond it.
        return parse_legacy_ipv4(&lower).map(EgressHost::Ipv4).ok_or(ProxyParseError::ObfuscatedIpLiteral);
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
    /// It speaks in an event stream, whose first event names the path it is written to, on the same port.
    pub is_event_stream: bool,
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
        Ok(Self { secure, host, port: target.port, path, is_event_stream: false })
    }

    fn admits_forward(&self, target: &EgressTarget, method: &str, path_and_query: &str) -> bool {
        let path = path_and_query.split('?').next().unwrap_or_default();
        let is_meant = self.path == path || self.is_event_stream && method == "POST";
        !self.secure && self.host.matches(&target.host) && self.port == target.port && is_meant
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
    /// Tunnels of the superseded binding; their sockets are closed.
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

// ── the variables of a process that leaves through a proxy ───────────────────────────────────

/// The variables programs read their proxy from.
pub const PROXY_VARIABLES: [&str; 6] =
    ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"];
/// The variables that name what is reached without one.
pub const NO_PROXY_VARIABLES: [&str; 2] = ["NO_PROXY", "no_proxy"];
/// This computer itself, which is never proxied.
pub const LOOPBACK_HOSTS: &str = "127.0.0.1,localhost,::1";
/// The proxy knows a caller by the credential alone.
pub(crate) const PROXY_USER: &str = "cp";

/// The variables that send a process and everything it starts through the loopback proxy on `port`
/// and nowhere else. Every client that reads them shows `credential` as Basic.
pub fn proxy_variables(port: u16, credential: Option<&Redacted<String>>) -> Vec<(&'static str, String)> {
    let address = proxy_address("127.0.0.1", port, credential);
    let proxied = PROXY_VARIABLES.iter().map(|name| (*name, address.expose_secret().clone()));
    proxied.chain(NO_PROXY_VARIABLES.iter().map(|name| (*name, LOOPBACK_HOSTS.to_owned()))).collect()
}

/// The proxy at `host`, as those variables name it.
pub fn proxy_address(host: &str, port: u16, credential: Option<&Redacted<String>>) -> Redacted<String> {
    let shown = credential.map_or_else(String::new, |token| format!("{PROXY_USER}:{}@", token.expose_secret()));
    Redacted::new(format!("http://{shown}{host}:{port}"))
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
    /// Nobody decided before the approval deadline.
    ApprovalTimeout,
    /// The user could not be asked.
    ApprovalUnavailable,
}

/// The egress policy's answer for one destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EgressDecision {
    /// The user or the product set this destination up.
    Allow,
    /// The user allowed this destination on a card, once or for good: as [`DialScope::Approved`] says.
    Approved,
    /// Nobody authorised this destination; a policy that lets any public address through does. Only
    /// addresses that resolve public are dialled.
    AllowPublic,
    Deny {
        reason: EgressDenyReason,
    },
    NeedsApproval {
        host: String,
        port: u16,
    },
}

/// The egress policy owner (`codepuppy-permissions`). Called on the threads of the connections.
pub trait EgressDecisionPort: Send + Sync {
    /// The policy as one connection alone asks it, from its request to its end, where what it was told has to be kept
    /// with it.
    fn of_one(&self) -> Option<Arc<dyn EgressDecisionPort>> {
        None
    }

    /// Decides without waiting. Also asked again about a tunnel that is about to open or is open.
    fn decide(&self, context: &EgressRequestContext, target: &EgressTarget) -> EgressDecision;

    /// Asks the user about a destination [`Self::decide`] holds back and returns the decision. It may
    /// block this connection until its own deadline and ends once `waiting` turns false: nobody waits
    /// for the answer any more. An answer that never came is a refusal.
    fn await_decision(
        &self,
        _context: &EgressRequestContext,
        _target: &EgressTarget,
        _waiting: &dyn Fn() -> bool,
    ) -> EgressDecision {
        EgressDecision::Deny { reason: EgressDenyReason::Unregistered }
    }

    /// `target` is let through without anybody being asked ([`DialScope::PublicOnly`]), to an end that is seen from
    /// here or not. Called once, before anything goes there. The number, if there is one, names the connection for
    /// [`Self::dialled`].
    fn let_through(&self, _target: &EgressTarget, _end: FarEnd) -> Option<u64> {
        None
    }

    /// What became of a connection that was let through.
    fn dialled(&self, _connection: u64, _result: Result<(), DialFailure>) {}

    /// A connection of an engine is refused for where `target` leads, whoever allowed it:
    /// [`DialFailure::NonPublic`] or [`DialFailure::ThisComputer`]. Called before its client hears of it.
    fn leads_astray(&self, _context: &EgressRequestContext, _target: &EgressTarget, _failure: DialFailure) {}
}

/// Whether the policy still admits what was admitted as `scope`. A destination whose own
/// authorisation ended is not carried on under the public one: it may have been dialled privately.
fn still_admits(
    decisions: &dyn EgressDecisionPort,
    context: &EgressRequestContext,
    target: &EgressTarget,
    scope: DialScope,
) -> bool {
    match scope {
        DialScope::OwnLoopback => true,
        DialScope::Authorized => decisions.decide(context, target) == EgressDecision::Allow,
        DialScope::Approved => {
            matches!(decisions.decide(context, target), EgressDecision::Allow | EgressDecision::Approved)
        }
        DialScope::PublicOnly => {
            let decision = decisions.decide(context, target);
            matches!(decision, EgressDecision::Allow | EgressDecision::Approved | EgressDecision::AllowPublic)
        }
    }
}

/// What became of one connection of a lease that is watched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EgressOutcome {
    Refused,
    /// The user let it through just now.
    Granted,
    /// Nobody had to be asked.
    NotAsked,
}

/// Hears of every connection a lease asked for, on the thread of that connection.
pub type EgressWitness = Arc<dyn Fn(&EgressTarget, EgressOutcome) + Send + Sync>;

/// Which addresses an admitted destination may be dialled at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DialScope {
    /// The plugin MCP server's own endpoint: this machine, without DNS.
    OwnLoopback,
    /// The user or the product set this host up, wherever it is (a service of the user in their own
    /// network, a company host behind a VPN), except on this machine.
    Authorized,
    /// The user allowed this host on a card, wherever it is (a company host behind a VPN). Only to this machine a
    /// name does not lead that somebody else may own: whoever does decides about its addresses. One the user gave
    /// its address themselves leads here too.
    Approved,
    /// Every address the name resolves to is public, and only those are dialled.
    PublicOnly,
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
    /// The lease ended while the connection was being decided or dialled.
    LeaseRevoked,
}

impl GateRefusal {
    pub const fn status(&self) -> u16 {
        match self {
            Self::Malformed(ProxyParseError::HeadTooLarge) => 431,
            Self::Malformed(ProxyParseError::ObfuscatedIpLiteral) => 403,
            Self::Malformed(_) => 400,
            Self::MethodNotConnect => 405,
            Self::ProxyAuthRequired | Self::InvalidProxyCredential => 407,
            Self::NonPublicDestination | Self::OutsideBinding | Self::Policy(_) | Self::LeaseRevoked => 403,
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
        scope: DialScope,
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

#[derive(Clone)]
struct LeaseRecord {
    fence: ProxyFence,
    token: Redacted<String>,
    scope: LeaseScope,
    witness: Option<EgressWitness>,
}

impl std::fmt::Debug for LeaseRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeaseRecord").field("fence", &self.fence).field("scope", &self.scope).finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct TunnelRecord {
    lease: LeaseId,
    target: EgressTarget,
    scope: DialScope,
    /// Handles of the sockets that carry the tunnel; empty when its bytes are copied elsewhere.
    sockets: Vec<TcpStream>,
}

/// Ends both directions of every socket; a thread blocked on one of them returns at once. A socket
/// that is closed already has nothing left to end.
fn close_sockets(sockets: &[TcpStream]) {
    for socket in sockets {
        socket.shutdown(Shutdown::Both).ok();
    }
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
        self.leases.insert(lease, LeaseRecord { fence: self.fence, token: token.clone(), scope, witness: None });
        Ok(MintedLease { lease, token })
    }

    /// Removes the leases matching `retire`, closes the sockets of every tunnel they admitted and
    /// returns those tunnels.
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
            self.close(*tunnel);
        }
        teardown
    }

    /// Forgets a tunnel and closes its sockets. Returns whether it was still registered.
    fn close(&mut self, tunnel: TunnelId) -> bool {
        let Some(record) = self.tunnels.remove(&tunnel) else { return false };
        close_sockets(&record.sockets);
        true
    }

    /// The fence of `lease`, while it is live.
    fn live_fence(&self, lease: LeaseId) -> Option<ProxyFence> {
        self.leases.get(&lease).map(|record| record.fence).filter(|fence| *fence == self.fence)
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
    /// Its port is the only one a fence leaves open, so the package managers of the engines are reached there too.
    package_managers: PackageManagers,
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
            package_managers: PackageManagers::default(),
        }
    }

    /// The package managers the shells of the engines may have run outside their fence.
    pub const fn package_managers(&self) -> &PackageManagers {
        &self.package_managers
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

    /// [`Self::mint_engine_lease`] for one process of the engine whose connections are told apart from all others:
    /// `witness` hears what became of each. It ends with [`Self::revoke_lease`] or with the engine.
    pub fn mint_watched_lease(&self, fence: ProxyFence, witness: EgressWitness) -> Result<MintedLease, ProxyBindError> {
        let mut state = lock(&self.state);
        if state.fence != fence {
            return Err(ProxyBindError::StaleFence);
        }
        let minted = state.mint(self.secrets.as_ref(), LeaseScope::Engine)?;
        if let Some(record) = state.leases.get_mut(&minted.lease) {
            record.witness = Some(witness);
        }
        Ok(minted)
    }

    /// Who hears what becomes of the request `head`.
    fn witness_of(&self, head: &ProxyRequestHead) -> Option<EgressWitness> {
        let credential = head.credential.as_ref().filter(|_| head.form == ProxyRequestForm::Connect)?;
        lock(&self.state).lease_of(credential.expose_secret())?.1.witness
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
    /// own endpoint, refuses clear forwarding and this computer for engine leases, and asks the
    /// egress policy about the rest. Outside the public internet only what is allowed by itself is
    /// reached, such as a service the user set up there; nobody is asked about anything else.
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
            (LeaseScope::PluginMcp { endpoint, .. }, ProxyRequestForm::AbsoluteHttp { method, path_and_query }) => {
                if endpoint.admits_forward(&target, method, path_and_query) {
                    GateVerdict::ForwardPluginMcp { lease, target }
                } else {
                    GateVerdict::Refuse(GateRefusal::OutsideBinding)
                }
            }
            (LeaseScope::PluginMcp { endpoint, .. }, ProxyRequestForm::Connect) => {
                if endpoint.admits_tunnel(&target) {
                    GateVerdict::Tunnel { lease, target, scope: DialScope::OwnLoopback }
                } else {
                    GateVerdict::Refuse(GateRefusal::OutsideBinding)
                }
            }
            (LeaseScope::Engine, ProxyRequestForm::AbsoluteHttp { .. }) => {
                GateVerdict::Refuse(GateRefusal::MethodNotConnect)
            }
            (LeaseScope::Engine, ProxyRequestForm::Connect) => {
                let context = EgressRequestContext { lease, fence: record.fence };
                let astray = |failure| {
                    decisions.leads_astray(&context, &target, failure);
                    GateVerdict::Refuse(GateRefusal::NonPublicDestination)
                };
                if target.host.is_this_computer() {
                    return astray(DialFailure::ThisComputer);
                }
                let decision = decisions.decide(&context, &target);
                let is_named = matches!(decision, EgressDecision::Allow | EgressDecision::Approved);
                if target.host.is_non_public() && !is_named {
                    return astray(DialFailure::NonPublic);
                }
                Self::decided(lease, target, decision)
            }
        }
    }

    /// What a policy decision means for the connection of an engine lease.
    fn decided(lease: LeaseId, target: EgressTarget, decision: EgressDecision) -> GateVerdict {
        match decision {
            EgressDecision::Allow => GateVerdict::Tunnel { lease, target, scope: DialScope::Authorized },
            EgressDecision::Approved => GateVerdict::Tunnel { lease, target, scope: DialScope::Approved },
            EgressDecision::AllowPublic => GateVerdict::Tunnel { lease, target, scope: DialScope::PublicOnly },
            EgressDecision::Deny { reason } => GateVerdict::Refuse(GateRefusal::Policy(reason)),
            EgressDecision::NeedsApproval { host, port } => GateVerdict::AwaitApproval { lease, host, port },
        }
    }

    /// Registers an open tunnel; refused once its lease is no longer live.
    pub fn open_tunnel(&self, lease: LeaseId, target: &EgressTarget) -> Result<TunnelId, ProxyBindError> {
        self.open_tunnel_over(lease, target, DialScope::Authorized, Vec::new())
    }

    /// [`Self::open_tunnel`] for a tunnel carried by `sockets`: they are closed at the moment the
    /// tunnel is revoked.
    pub fn open_tunnel_over(
        &self,
        lease: LeaseId,
        target: &EgressTarget,
        scope: DialScope,
        sockets: Vec<TcpStream>,
    ) -> Result<TunnelId, ProxyBindError> {
        let mut state = lock(&self.state);
        if state.live_fence(lease).is_none() {
            return Err(ProxyBindError::LeaseNotLive);
        }
        state.next_tunnel = state.next_tunnel.saturating_add(1);
        let tunnel = TunnelId(state.next_tunnel);
        state.tunnels.insert(tunnel, TunnelRecord { lease, target: target.clone(), scope, sockets });
        Ok(tunnel)
    }

    /// Ends one tunnel. Returns whether it was still registered.
    pub fn close_tunnel(&self, tunnel: TunnelId) -> bool {
        lock(&self.state).close(tunnel)
    }

    /// Asks the policy again about every open tunnel of an engine lease and closes those it no longer
    /// admits, as after a site was removed. Returns the closed tunnels.
    pub fn close_refused(&self, decisions: &dyn EgressDecisionPort) -> Vec<TunnelId> {
        let open: Vec<(TunnelId, EgressRequestContext, EgressTarget, DialScope)> = {
            let state = lock(&self.state);
            let context = |lease: LeaseId| {
                let record = state.leases.get(&lease).filter(|record| record.scope == LeaseScope::Engine)?;
                Some(EgressRequestContext { lease, fence: record.fence })
            };
            let tunnels = state.tunnels.iter();
            tunnels
                .filter_map(|(id, tunnel)| Some((*id, context(tunnel.lease)?, tunnel.target.clone(), tunnel.scope)))
                .collect()
        };
        // The policy is asked without the lock: it may hold its own while it calls the proxy.
        let refused: Vec<TunnelId> = open
            .into_iter()
            .filter(|(_, context, target, scope)| !still_admits(decisions, context, target, *scope))
            .map(|(tunnel, ..)| tunnel)
            .collect();
        let mut state = lock(&self.state);
        refused.into_iter().filter(|tunnel| state.close(*tunnel)).collect()
    }

    /// The fence of `lease`, while it is live.
    fn live_fence(&self, lease: LeaseId) -> Option<ProxyFence> {
        lock(&self.state).live_fence(lease)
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

    /// Revokes one lease and closes its tunnels, which are returned.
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
    /// fence is revoked atomically and its tunnels are closed and returned.
    pub fn advance_fence(&self, fence: ProxyFence) -> Vec<TunnelId> {
        let mut state = lock(&self.state);
        state.fence = fence;
        state.revoke_where(|_, record| record.fence != fence)
    }
}

// ── the loopback server ────────────────────────────────────────────────────────────────────

const PROXY_AGENT: &str = "codepuppy-egress-policy";
const ESTABLISHED: &[u8] = b"HTTP/1.1 200 Connection Established\r\nProxy-Agent: codepuppy-egress-policy\r\n\r\n";
/// Largest response head of a plugin MCP server.
const MAX_RESPONSE_HEAD_BYTES: usize = 64 * 1024;
const COPY_BUFFER_BYTES: usize = 16 * 1024;
/// How long a refused connection stays open so its reader receives the refusal.
const FAREWELL: Duration = Duration::from_secs(1);
/// How long one address of several may take before the next one is tried.
const QUICK_CONNECT: Duration = Duration::from_millis(300);
/// The pause after a failed accept (no free file handles), so it is not retried in a busy loop.
const ACCEPT_RETRY: Duration = Duration::from_millis(50);
/// How long whoever drops a server waits for its port at most. It takes no time unless this process cannot
/// open a socket, and what is accepted after that is closed without an answer.
const PORT_FREE_WITHIN: Duration = Duration::from_secs(5);
/// Headers of a forwarded request that belong to the proxy or to this one connection.
const PROXY_HEADERS: [&str; 7] = [
    "host",
    "connection",
    "keep-alive",
    "upgrade",
    "proxy-authorization",
    "proxy-connection",
    "codepuppy-mcp-sse-endpoint",
];

/// Why an admitted destination was not reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DialFailure {
    #[error("the name does not resolve")]
    Unresolved,
    #[error("the destination is not a public address")]
    NonPublic,
    #[error("the destination is this computer")]
    ThisComputer,
    #[error("the connection was refused or the host is unreachable")]
    Unreachable,
    #[error("the connection timed out")]
    TimedOut,
    #[error("the network proxy set up on this computer does not answer")]
    ProxyUnreachable,
    #[error("the network proxy set up on this computer did not let the connection through")]
    ProxyRefused,
    #[error("the network proxy set up on this computer asks for a login")]
    ProxyLogin,
    #[error("the network proxy set up on this computer shows a certificate that is not trusted here")]
    ProxyUntrusted,
    #[error("the network proxy set up on this computer is an HTTPS one, which is not supported")]
    ProxyUnsupported,
    #[error("the network proxy set up on this computer leads back to this app")]
    ProxyLoop,
}

impl DialFailure {
    /// The HTTP status the proxy answers with; clients drop the body, so the layers differ here.
    pub const fn status(&self) -> u16 {
        match self {
            Self::NonPublic | Self::ThisComputer => 403,
            Self::Unresolved => 503,
            Self::Unreachable
            | Self::ProxyUnreachable
            | Self::ProxyRefused
            | Self::ProxyLogin
            | Self::ProxyUntrusted
            | Self::ProxyUnsupported
            | Self::ProxyLoop => 502,
            Self::TimedOut => 504,
        }
    }
}

/// Whether it is known from here where a connection ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FarEnd {
    /// At an address that was looked at.
    Seen,
    /// Where a proxy carries it by its name: it made the address up, and says nothing else.
    Unseen,
}

impl FarEnd {
    /// Of a connection to one of `addresses`, which may be reached.
    pub fn of(addresses: &[SocketAddr]) -> Self {
        let is_made_up = |address: &SocketAddr| is_set_aside(address.ip().to_canonical());
        if addresses.iter().any(is_made_up) { Self::Unseen } else { Self::Seen }
    }
}

/// Connects to an admitted destination.
pub trait EgressDialer: Send + Sync {
    /// Connects within `within`, to no address `scope` excludes.
    fn dial(&self, target: &EgressTarget, scope: DialScope, within: Duration) -> Result<TcpStream, DialFailure>;

    /// The same for a destination nobody was asked about ([`DialScope::PublicOnly`]). `let_through` hears once that it
    /// may be reached, before anything goes there.
    fn dial_unasked(
        &self,
        target: &EgressTarget,
        within: Duration,
        let_through: &dyn Fn(FarEnd),
    ) -> Result<TcpStream, DialFailure> {
        let_through(FarEnd::Seen);
        self.dial(target, DialScope::PublicOnly, within)
    }
}

/// Looks names up and connects directly.
#[derive(Clone, Copy, Debug, Default)]
pub struct DirectDialer {
    pub names: Names,
}

impl EgressDialer for DirectDialer {
    fn dial(&self, target: &EgressTarget, scope: DialScope, within: Duration) -> Result<TcpStream, DialFailure> {
        let deadline = Instant::now() + within;
        connect_any(&self.addresses_of(target, scope, within)?, deadline)
    }

    fn dial_unasked(
        &self,
        target: &EgressTarget,
        within: Duration,
        let_through: &dyn Fn(FarEnd),
    ) -> Result<TcpStream, DialFailure> {
        let deadline = Instant::now() + within;
        let addresses = self.addresses_of(target, DialScope::PublicOnly, within)?;
        let_through(FarEnd::of(&addresses));
        connect_any(&addresses, deadline)
    }
}

impl DirectDialer {
    /// Where `target` is, if `scope` lets all of it be reached.
    pub fn addresses_of(
        &self,
        target: &EgressTarget,
        scope: DialScope,
        within: Duration,
    ) -> Result<Vec<SocketAddr>, DialFailure> {
        let until = Instant::now() + within;
        let addresses = match &target.host {
            EgressHost::Ipv4(address) => vec![SocketAddr::from((*address, target.port))],
            EgressHost::Ipv6(address) => vec![SocketAddr::from((*address, target.port))],
            EgressHost::Name(name) if name == "localhost" => {
                vec![(Ipv6Addr::LOCALHOST, target.port).into(), (Ipv4Addr::LOCALHOST, target.port).into()]
            }
            EgressHost::Name(name) => resolve(self.names, name, target.port, within)?,
        };
        let found = addresses.iter().map(|address| address.ip().to_canonical()).collect();
        self.may_reach(target, scope, &found, until).map(|()| addresses)
    }

    /// Whether `scope` covers all of `addresses`, to which `target` leads: the owner of a name chooses which of them
    /// answers, so one that is not covered refuses them all.
    fn may_reach(
        &self,
        target: &EgressTarget,
        scope: DialScope,
        addresses: &BTreeSet<IpAddr>,
        until: Instant,
    ) -> Result<(), DialFailure> {
        let (host, addresses) = (&target.host, addresses.iter().copied());
        let or = |may: bool, failure| if may { Ok(()) } else { Err(failure) };
        if scope == DialScope::OwnLoopback {
            return or(addresses.clone().all(|address| address.is_loopback()), DialFailure::NonPublic);
        }
        or(!host.is_this_computer(), DialFailure::ThisComputer)?;
        if scope == DialScope::Authorized {
            return Ok(());
        }
        let leads_here = addresses.clone().any(|address| self.names.leads_here(address));
        let is_theirs = |name: &str| !is_public_name(name) || (self.names.is_of_the_user)(name);
        let may_lead_here = || matches!(host, EgressHost::Name(name) if is_theirs(name));
        or(!leads_here || may_lead_here(), DialFailure::ThisComputer)?;
        if scope == DialScope::Approved {
            return Ok(());
        }
        let (set_aside, others): (BTreeSet<_>, BTreeSet<_>) = addresses.partition(|address| is_set_aside(*address));
        let are_made_up = |name: &str| self.names.are_made_up(name, &set_aside, target.port, until);
        let is_public = !leads_here && !host.is_non_public() && !others.into_iter().any(is_non_public_ip);
        let is_covered = || set_aside.is_empty() || matches!(host, EgressHost::Name(name) if are_made_up(name));
        or(is_public && is_covered(), DialFailure::NonPublic)
    }
}

/// Connects to the first address that answers. Every address gets a short try, so a family without a
/// route does not hold up the other; those that were only slow then share the time that is left.
fn connect_any(addresses: &[SocketAddr], deadline: Instant) -> Result<TcpStream, DialFailure> {
    let mut candidates = addresses.to_vec();
    let mut short = candidates.len() > 1;
    let mut failure = DialFailure::Unreachable;
    while !candidates.is_empty() {
        let mut slow = Vec::new();
        for (index, address) in candidates.iter().enumerate() {
            let left = deadline.saturating_duration_since(Instant::now());
            let share = left / u32::try_from(candidates.len() - index).unwrap_or(u32::MAX);
            let wait = if short { left.min(QUICK_CONNECT) } else { share };
            if wait.is_zero() {
                return Err(DialFailure::TimedOut);
            }
            match TcpStream::connect_timeout(address, wait) {
                Ok(stream) => return Ok(stream),
                Err(error) if timed_out(&error) => {
                    failure = DialFailure::TimedOut;
                    slow.push(*address);
                }
                Err(_) => {}
            }
        }
        candidates = if short { slow } else { Vec::new() };
        short = false;
    }
    Err(failure)
}

fn timed_out(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

/// The deadlines of the server. A tunnel that has answered once may stay idle for as long as its ends
/// like; revoking it closes it at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EgressServerLimits {
    /// Until the request head is complete.
    pub head: Duration,
    /// Until the destination is connected, its DNS answer included. The user's decision is not.
    pub dial: Duration,
    /// Until the destination sends its first byte after the client began a TLS handshake.
    pub tls_silence: Duration,
}

impl Default for EgressServerLimits {
    fn default() -> Self {
        Self { head: Duration::from_secs(60), dial: Duration::from_secs(10), tls_silence: Duration::from_secs(15) }
    }
}

/// The connections of one server.
#[derive(Default)]
struct OpenConnections {
    /// False once the port is released.
    listening: bool,
    stopping: bool,
    next: u64,
    sockets: BTreeMap<u64, Vec<TcpStream>>,
}

/// The ports this process serves policy proxies on.
static OWN_PORTS: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());

fn lock_ports() -> MutexGuard<'static, BTreeSet<u16>> {
    OWN_PORTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether one of our own proxies listens on `port` of this computer.
fn is_own_port(port: u16) -> bool {
    lock_ports().contains(&port)
}

struct ServerState {
    proxy: Arc<EgressProxyHost>,
    decisions: Arc<dyn EgressDecisionPort>,
    dialer: Arc<dyn EgressDialer>,
    limits: EgressServerLimits,
    open: Mutex<OpenConnections>,
    /// A connection or the listener ended.
    ended: Condvar,
}

/// Serves an [`EgressProxyHost`] on a port of `127.0.0.1`. Dropping it stops it, and the port is free by then.
pub struct LoopbackEgressServer {
    port: u16,
    state: Arc<ServerState>,
}

impl std::fmt::Debug for LoopbackEgressServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let open = self.state.open();
        f.debug_struct("LoopbackEgressServer")
            .field("port", &self.port)
            .field("listening", &open.listening)
            .field("connections", &open.sockets.len())
            .finish()
    }
}

impl LoopbackEgressServer {
    /// Binds a free port of `127.0.0.1` and accepts connections from now on.
    pub fn start(
        proxy: Arc<EgressProxyHost>,
        decisions: Arc<dyn EgressDecisionPort>,
        dialer: Arc<dyn EgressDialer>,
        limits: EgressServerLimits,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        lock_ports().insert(port);
        let open = Mutex::new(OpenConnections { listening: true, ..OpenConnections::default() });
        let state = Arc::new(ServerState { proxy, decisions, dialer, limits, open, ended: Condvar::new() });
        let accepting = Arc::clone(&state);
        thread::Builder::new().name("egress-accept".into()).spawn(move || accepting.accept(listener))?;
        Ok(Self { port, state })
    }

    pub const fn port(&self) -> u16 {
        self.port
    }

    /// Releases the port and closes every connection. Returns whether all of it ended within `within`;
    /// what has not (a connection attempt under way) ends by itself at its own deadline and carries
    /// nothing.
    pub fn stop(&self, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        if !self.release_port(deadline) {
            return false;
        }
        let mut open = self.state.open();
        while !open.sockets.is_empty() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            open = self.state.ended.wait_timeout(open, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        true
    }

    /// Closes every connection and waits until the listener has gone. Whether it has by `deadline`.
    fn release_port(&self, deadline: Instant) -> bool {
        let mut open = self.state.open();
        open.stopping = true;
        open.sockets.values().for_each(|sockets| close_sockets(sockets));
        while open.listening {
            drop(open);
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            // Wakes the blocked accept. It fails when the listener has gone already, and when this process
            // cannot open another socket right now.
            let port = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
            TcpStream::connect_timeout(&port, left.min(FAREWELL)).ok();
            open = self.state.open();
            if open.listening {
                let again = left.min(ACCEPT_RETRY);
                open = self.state.ended.wait_timeout(open, again).unwrap_or_else(PoisonError::into_inner).0;
            }
        }
        true
    }
}

impl Drop for LoopbackEgressServer {
    fn drop(&mut self) {
        self.release_port(Instant::now() + PORT_FREE_WITHIN);
    }
}

/// One accepted connection: its sockets are closed when the server stops, and its end is noted.
struct Connection {
    state: Arc<ServerState>,
    id: u64,
    decisions: Arc<dyn EgressDecisionPort>,
}

impl Connection {
    /// Lets the server close `socket`. False when it is stopping.
    fn hold(&self, socket: &TcpStream) -> bool {
        let Ok(handle) = socket.try_clone() else { return false };
        let mut open = self.state.open();
        if open.stopping {
            return false;
        }
        open.sockets.entry(self.id).or_default().push(handle);
        true
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.state.open().sockets.remove(&self.id);
        self.state.ended.notify_all();
    }
}

/// A registered tunnel, ended with the connection that carries it.
struct OpenTunnel<'a> {
    proxy: &'a EgressProxyHost,
    tunnel: TunnelId,
}

impl Drop for OpenTunnel<'_> {
    fn drop(&mut self) {
        self.proxy.close_tunnel(self.tunnel);
    }
}

impl ServerState {
    fn open(&self) -> MutexGuard<'_, OpenConnections> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn accept(self: Arc<Self>, listener: TcpListener) {
        for client in listener.incoming() {
            if self.open().stopping {
                break;
            }
            match client {
                Ok(client) => self.begin(client),
                Err(_) => thread::sleep(ACCEPT_RETRY),
            }
        }
        // Forgotten first: once it is free, the port may be another program's.
        if let Ok(address) = listener.local_addr() {
            lock_ports().remove(&address.port());
        }
        drop(listener);
        self.open().listening = false;
        self.ended.notify_all();
    }

    /// Serves `client` on a thread of its own. Without one the connection closes.
    fn begin(self: &Arc<Self>, client: TcpStream) {
        let id = {
            let mut open = self.open();
            open.next = open.next.saturating_add(1);
            let id = open.next;
            open.sockets.insert(id, Vec::new());
            id
        };
        let decisions = self.decisions.of_one().unwrap_or_else(|| Arc::clone(&self.decisions));
        let connection = Connection { state: Arc::clone(self), id, decisions };
        if !connection.hold(&client) {
            return;
        }
        let serve = move || connection.state.serve(&connection, &client);
        thread::Builder::new().name("egress-connection".into()).spawn(serve).ok();
    }

    fn serve(&self, connection: &Connection, client: &TcpStream) {
        client.set_nodelay(true).ok();
        let mut received = Vec::new();
        let deadline = Instant::now() + self.limits.head;
        read_head(client, &mut received, MAX_REQUEST_HEAD_BYTES, Some(deadline)).ok();
        if received.is_empty() {
            return;
        }
        if received.starts_with(PROCESS_REQUEST) {
            return self.proxy.package_managers.serve(client, &received);
        }
        let head = match parse_request_head(&received) {
            Ok(head) => head,
            Err(error) => return refuse(client, "the request", GateRefusal::Malformed(error)),
        };
        let (raw_head, early) = received.split_at(head.head_length);
        let witness = self.proxy.witness_of(&head);
        let mut verdict = self.proxy.authorize(&head, connection.decisions.as_ref());
        let mut let_through = EgressOutcome::NotAsked;
        if let GateVerdict::AwaitApproval { lease, .. } = verdict {
            verdict = self.await_approval(connection, client, lease, &head.target);
            let_through = EgressOutcome::Granted;
        }
        if let Some(witness) = witness {
            let is_open = matches!(verdict, GateVerdict::Tunnel { .. });
            witness(&head.target, if is_open { let_through } else { EgressOutcome::Refused });
        }
        match verdict {
            GateVerdict::Tunnel { lease, target, scope } => {
                self.tunnel(connection, client, (lease, &target, scope), early);
            }
            GateVerdict::ForwardPluginMcp { lease, target } => {
                self.forward(connection, client, (lease, &target), &head.form, raw_head, early);
            }
            // Asked and still undecided.
            GateVerdict::AwaitApproval { .. } => {
                let refusal = GateRefusal::Policy(EgressDenyReason::ApprovalUnavailable);
                refuse(client, &head.target.authority(), refusal);
            }
            GateVerdict::Refuse(refusal) => refuse(client, &head.target.authority(), refusal),
        }
    }

    /// Holds the connection while the user decides about `target`.
    fn await_approval(
        &self,
        connection: &Connection,
        client: &TcpStream,
        lease: LeaseId,
        target: &EgressTarget,
    ) -> GateVerdict {
        let Some(fence) = self.proxy.live_fence(lease) else {
            return GateVerdict::Refuse(GateRefusal::LeaseRevoked);
        };
        let waiting = || !self.open().stopping && self.proxy.live_fence(lease).is_some() && still_open(client);
        let context = EgressRequestContext { lease, fence };
        let decision = connection.decisions.await_decision(&context, target, &waiting);
        EgressProxyHost::decided(lease, target.clone(), decision)
    }

    /// Dials the destination and registers the connection under its lease.
    fn dial(
        &self,
        connection: &Connection,
        client: &TcpStream,
        lease: LeaseId,
        target: &EgressTarget,
        scope: DialScope,
    ) -> Result<(TcpStream, OpenTunnel<'_>), DialRefusal> {
        let noted = Cell::new(None);
        let upstream = match scope {
            DialScope::PublicOnly => self.dialer.dial_unasked(target, self.limits.dial, &|end| {
                noted.set(connection.decisions.let_through(target, end));
            }),
            _ => self.dialer.dial(target, scope, self.limits.dial),
        };
        if let Some(number) = noted.get() {
            connection.decisions.dialled(number, upstream.as_ref().map(drop).map_err(|failure| *failure));
        }
        let upstream = upstream.map_err(DialRefusal::Dial)?;
        upstream.set_nodelay(true).ok();
        let sockets = client.try_clone().and_then(|client| Ok(vec![client, upstream.try_clone()?]));
        let sockets = sockets.map_err(|_| DialRefusal::Dial(DialFailure::Unreachable))?;
        let tunnel = self.proxy.open_tunnel_over(lease, target, scope, sockets).map_err(|_| DialRefusal::Revoked)?;
        let tunnel = OpenTunnel { proxy: &self.proxy, tunnel };
        if connection.hold(&upstream) { Ok((upstream, tunnel)) } else { Err(DialRefusal::Revoked) }
    }

    fn tunnel(
        &self,
        connection: &Connection,
        client: &TcpStream,
        (lease, target, scope): (LeaseId, &EgressTarget, DialScope),
        early: &[u8],
    ) {
        let authority = target.authority();
        // Nothing is looked up for a lease that ended while the user decided.
        let Some(fence) = self.proxy.live_fence(lease) else {
            return refuse(client, &authority, GateRefusal::LeaseRevoked);
        };
        let context = EgressRequestContext { lease, fence };
        let (upstream, _tunnel) = match self.dial(connection, client, lease, target, scope) {
            Ok(dialled) => dialled,
            Err(DialRefusal::Revoked) => return refuse(client, &authority, GateRefusal::LeaseRevoked),
            Err(DialRefusal::Dial(failure)) => {
                let is_astray = matches!(failure, DialFailure::NonPublic | DialFailure::ThisComputer);
                if is_astray && scope != DialScope::OwnLoopback {
                    connection.decisions.leads_astray(&context, target, failure);
                }
                return refuse_dial(client, &authority, failure, "");
            }
        };
        // What admitted the destination may have ended while it was dialled. The tunnel is registered,
        // so whatever ends after this check closes it.
        if !still_admits(connection.decisions.as_ref(), &context, target, scope) {
            return refuse(client, &authority, GateRefusal::LeaseRevoked);
        }
        if write_all(client, ESTABLISHED).is_ok() {
            relay(client, &upstream, early, self.limits.tls_silence);
        }
    }

    /// Forwards one clear request to the plugin MCP server that owns the lease, and its response.
    fn forward(
        &self,
        connection: &Connection,
        client: &TcpStream,
        (lease, target): (LeaseId, &EgressTarget),
        form: &ProxyRequestForm,
        raw_head: &[u8],
        early: &[u8],
    ) {
        let authority = target.authority();
        let ProxyRequestForm::AbsoluteHttp { method, path_and_query } = form else {
            return refuse(client, &authority, GateRefusal::MethodNotConnect);
        };
        let (request, body) = match forwarded_request(raw_head, method, path_and_query, target) {
            Ok(request) => request,
            Err(error) => return refuse(client, &authority, GateRefusal::Malformed(error)),
        };
        match self.dial(connection, client, lease, target, DialScope::OwnLoopback) {
            Ok((upstream, _tunnel)) => {
                if !exchange(client, &upstream, &request, early, body) {
                    refuse_dial(client, &authority, DialFailure::Unreachable, PLUGIN_UNAVAILABLE);
                }
            }
            Err(DialRefusal::Revoked) => refuse(client, &authority, GateRefusal::LeaseRevoked),
            Err(DialRefusal::Dial(failure)) => refuse_dial(client, &authority, failure, PLUGIN_UNAVAILABLE),
        }
    }
}

/// Why a connection was not registered.
enum DialRefusal {
    Dial(DialFailure),
    /// The lease ended meanwhile, or the server stops.
    Revoked,
}

pub(crate) fn read_some(mut stream: &TcpStream, buffer: &mut [u8]) -> io::Result<usize> {
    loop {
        match stream.read(buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            other => return other,
        }
    }
}

pub(crate) fn write_all(mut stream: &TcpStream, bytes: &[u8]) -> io::Result<()> {
    stream.write_all(bytes)
}

/// Copies until `from` ends.
fn copy(from: &TcpStream, to: &TcpStream) -> io::Result<()> {
    let mut buffer = [0u8; COPY_BUFFER_BYTES];
    loop {
        match read_some(from, &mut buffer)? {
            0 => return Ok(()),
            count => write_all(to, buffer.get(..count).unwrap_or_default())?,
        }
    }
}

pub(crate) fn head_end(received: &[u8]) -> Option<usize> {
    received.windows(4).position(|quad| quad == b"\r\n\r\n").map(|at| at + 4)
}

/// Reads until `received` holds a complete head, has reached `limit` or the peer has finished.
fn read_head(stream: &TcpStream, received: &mut Vec<u8>, limit: usize, deadline: Option<Instant>) -> io::Result<()> {
    let mut buffer = [0u8; 4096];
    while head_end(received).is_none() && received.len() < limit {
        if let Some(deadline) = deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            stream.set_read_timeout(Some(left))?;
        }
        match read_some(stream, &mut buffer) {
            Ok(0) => break,
            Ok(count) => received.extend_from_slice(buffer.get(..count).unwrap_or_default()),
            Err(error) if timed_out(&error) => break,
            Err(error) => return Err(error),
        }
    }
    stream.set_read_timeout(None)
}

/// Whether the peer of an idle connection is still there.
fn still_open(stream: &TcpStream) -> bool {
    let waiting = stream.set_read_timeout(Some(Duration::from_millis(1))).and_then(|()| stream.peek(&mut [0u8; 1]));
    let open = match waiting {
        Ok(count) => count > 0,
        Err(error) => timed_out(&error) || error.kind() == io::ErrorKind::Interrupted,
    };
    open && stream.set_read_timeout(None).is_ok()
}

/// Answers a connection that gets no tunnel and closes it once the peer has read the answer.
fn answer(client: &TcpStream, status: u16, body: &str) {
    let text = match status {
        400 => "Bad Request",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        407 => "Proxy Authentication Required",
        431 => "Request Header Fields Too Large",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    };
    let extra = match status {
        405 => "Allow: CONNECT\r\n",
        // A web view gives its credential only once it is asked, and knows no other way than Basic.
        407 => "Proxy-Authenticate: Bearer\r\nProxy-Authenticate: Basic realm=\"codepuppy\"\r\n",
        _ => "",
    };
    let response = format!(
        "HTTP/1.1 {status} {text}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nProxy-Agent: {PROXY_AGENT}\r\n{extra}\r\n{body}",
        body.len()
    );
    close_with(client, response.as_bytes());
}

/// Sends `response` as the last bytes of the connection.
pub(crate) fn close_with(client: &TcpStream, response: &[u8]) {
    let deadline = Instant::now() + FAREWELL;
    let sent = client.set_write_timeout(Some(FAREWELL)).and_then(|()| write_all(client, response));
    if sent.and_then(|()| client.shutdown(Shutdown::Write)).is_err() {
        return;
    }
    // Closing a socket with unread bytes resets it, which can cost the peer the answer.
    let mut rest = [0u8; COPY_BUFFER_BYTES];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || client.set_read_timeout(Some(left)).is_err() {
            return;
        }
        if !matches!(read_some(client, &mut rest), Ok(count) if count > 0) {
            return;
        }
    }
}

/// The line the clients and the conversation read a refusal from (`egressDenialLine`).
fn denial_line(authority: &str, reason: &str, why: &str) -> String {
    format!("alpha egress policy: {authority} denied (reason={reason}) — {why}\n")
}

const PLUGIN_UNAVAILABLE: &str = "Plugin MCP service-unavailable: ";
/// What a model does with a refusal that a retry does not change.
const NEXT_STEP: &str = " — do not retry this request unchanged; Code Puppy's own cloud services are reached through the cloud_* tools, not from inside the engine — for any other host, tell the user which host was blocked";

/// Where the user can let a site through that no tier lets through by itself.
const ASK_FOR_IT: &str = "the destination is not a public address, and without the user's permission only those are reached — the user can allow this site: in the permission mode 请求审批 (Ask approval) the app asks them about it, and what they always allow is then listed in the settings under 联网站点 (Network sites)";

fn refuse(client: &TcpStream, authority: &str, refusal: GateRefusal) {
    let (reason, why, next) = match refusal {
        GateRefusal::Malformed(error) => ("bad-authority", error.to_string(), ""),
        GateRefusal::MethodNotConnect => {
            ("method-not-connect", String::from("this proxy only serves CONNECT tunnels"), "")
        }
        other => {
            let (why, next) = match other {
                GateRefusal::Policy(EgressDenyReason::ApprovalTimeout) => {
                    ("the connection failed because nobody decided before the approval deadline; approve and retry", "")
                }
                GateRefusal::Policy(EgressDenyReason::ApprovalUnavailable) => (
                    "the connection failed because conversation approval is unavailable; retry when a conversation can receive it",
                    "",
                ),
                GateRefusal::Policy(EgressDenyReason::UserDenied) => ("the user denied this connection", NEXT_STEP),
                GateRefusal::NonPublicDestination => ("the destination is not a public address", NEXT_STEP),
                GateRefusal::OutsideBinding => ("this lease reaches only its own plugin MCP endpoint", NEXT_STEP),
                GateRefusal::LeaseRevoked => ("the authorisation of this connection has ended", NEXT_STEP),
                GateRefusal::ProxyAuthRequired | GateRefusal::InvalidProxyCredential => {
                    ("the request carries no live lease of this app", NEXT_STEP)
                }
                _ => (
                    "blocked by this app's local egress policy — the destination is neither a registered app endpoint nor one of the built-in model providers this machine holds a key for",
                    NEXT_STEP,
                ),
            };
            ("unregistered", why.to_owned(), next)
        }
    };
    answer(client, refusal.status(), &denial_line(authority, reason, &format!("{why}{next}")));
}

fn refuse_dial(client: &TcpStream, authority: &str, failure: DialFailure, prefix: &str) {
    let refused = match failure {
        DialFailure::NonPublic => Some(ASK_FOR_IT),
        DialFailure::ThisComputer => Some("the destination is this computer, where no permission for a site leads"),
        _ => None,
    };
    if let Some(why) = refused {
        let line = denial_line(authority, "unregistered", &format!("{why}{NEXT_STEP}"));
        return answer(client, failure.status(), &line);
    }
    let layer = if failure == DialFailure::Unresolved { "dns" } else { "tcp" };
    let code = if prefix.is_empty() { String::new() } else { format!("[codepuppy:{layer}] {prefix}") };
    let why = format!("registered destination could not be reached ({failure})");
    answer(client, failure.status(), &format!("{code}{}", denial_line(authority, "dial-failed", &why)));
}

/// When the client began a TLS handshake, read from the first two bytes it sent.
#[derive(Default)]
struct HandshakeWatch {
    first: [u8; 2],
    seen: usize,
    began: Option<Instant>,
}

impl HandshakeWatch {
    fn observe(&mut self, bytes: &[u8]) {
        for byte in bytes {
            let Some(slot) = self.first.get_mut(self.seen) else { break };
            *slot = *byte;
            self.seen += 1;
        }
        if self.seen == self.first.len() && self.first == [0x16, 0x03] {
            self.began.get_or_insert_with(Instant::now);
        }
    }
}

fn watched(watch: &Mutex<HandshakeWatch>) -> MutexGuard<'_, HandshakeWatch> {
    watch.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Copies the bytes of a tunnel until the destination ends it, either side fails or it is closed.
fn relay(client: &TcpStream, upstream: &TcpStream, early: &[u8], tls_silence: Duration) {
    let both = |client: &TcpStream, upstream: &TcpStream| {
        client.shutdown(Shutdown::Both).ok();
        upstream.shutdown(Shutdown::Both).ok();
    };
    let watch = Mutex::new(HandshakeWatch::default());
    thread::scope(|scope| {
        let upward = || {
            // A client that has finished sending still receives the rest.
            let sent = copy_upward(client, upstream, early, &watch).and_then(|()| upstream.shutdown(Shutdown::Write));
            if sent.is_err() {
                both(client, upstream);
            }
        };
        if thread::Builder::new().name("egress-upward".into()).spawn_scoped(scope, upward).is_ok() {
            // However the tunnel ended, both of its sockets close below.
            copy_downward(client, upstream, &watch, tls_silence).ok();
        }
        both(client, upstream);
    });
}

fn copy_upward(
    client: &TcpStream,
    upstream: &TcpStream,
    early: &[u8],
    watch: &Mutex<HandshakeWatch>,
) -> io::Result<()> {
    let mut buffer = [0u8; COPY_BUFFER_BYTES];
    watched(watch).observe(early);
    write_all(upstream, early)?;
    loop {
        let count = read_some(client, &mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        let bytes = buffer.get(..count).unwrap_or_default();
        watched(watch).observe(bytes);
        write_all(upstream, bytes)?;
    }
}

/// Copies towards the client. A destination that stays silent for `silence` after a TLS handshake
/// began is given up: behind a transparent proxy a connection opens even when nobody is there.
fn copy_downward(
    client: &TcpStream,
    upstream: &TcpStream,
    watch: &Mutex<HandshakeWatch>,
    silence: Duration,
) -> io::Result<()> {
    let mut buffer = [0u8; COPY_BUFFER_BYTES];
    let mut wait = (!silence.is_zero()).then_some(silence);
    loop {
        upstream.set_read_timeout(wait)?;
        match read_some(upstream, &mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => {
                write_all(client, buffer.get(..count).unwrap_or_default())?;
                break;
            }
            Err(error) if timed_out(&error) => {
                let silent = watched(watch).began.map_or(Duration::ZERO, |began| began.elapsed());
                if silent >= silence {
                    return Err(error);
                }
                wait = Some(silence - silent);
            }
            Err(error) => return Err(error),
        }
    }
    upstream.set_read_timeout(None)?;
    copy(upstream, client)
}

/// What is still to come of a forwarded request's body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestBody {
    Sized(u64),
    Chunked(Chunk),
}

/// Where a chunked body is (RFC 9112 §7.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Chunk {
    Size { value: u64, digits: u8 },
    Extension { value: u64 },
    SizeEnd { value: u64 },
    Data { left: u64 },
    DataCr,
    DataLf,
    Trailer { empty: bool },
    TrailerEnd { last: bool },
    Done,
}

impl RequestBody {
    /// How many of `bytes` belong to this request, or `None` when its framing is broken. What follows
    /// the request is never forwarded: it has not passed the gate.
    fn take(&mut self, bytes: &[u8]) -> Option<usize> {
        let mut taken = 0;
        while let Some(byte) = bytes.get(taken) {
            let available = u64::try_from(bytes.len() - taken).unwrap_or(u64::MAX);
            let run = match self {
                Self::Sized(0) | Self::Chunked(Chunk::Done) => return Some(taken),
                Self::Sized(left) | Self::Chunked(Chunk::Data { left }) if *left > 0 => {
                    let run = available.min(*left);
                    *left -= run;
                    run
                }
                Self::Sized(_) => return Some(taken),
                Self::Chunked(chunk) => {
                    *chunk = chunk.next(*byte)?;
                    1
                }
            };
            taken += usize::try_from(run).ok()?;
            if matches!(self, Self::Chunked(Chunk::Data { left: 0 })) {
                *self = Self::Chunked(Chunk::DataCr);
            }
        }
        Some(taken)
    }
}

impl Chunk {
    pub(crate) fn next(self, byte: u8) -> Option<Self> {
        Some(match (self, byte) {
            (Self::Size { value, digits }, _) if byte.is_ascii_hexdigit() && digits < 16 => {
                let digit = char::from(byte).to_digit(16)?;
                Self::Size { value: value << 4 | u64::from(digit), digits: digits + 1 }
            }
            (Self::Size { digits: 0, .. }, _) => return None,
            (Self::Size { value, .. } | Self::Extension { value }, b'\r') => Self::SizeEnd { value },
            (Self::Size { value, .. }, b';' | b' ' | b'\t') => Self::Extension { value },
            (Self::Extension { value }, _) if byte != b'\n' => Self::Extension { value },
            (Self::SizeEnd { value: 0 }, b'\n') => Self::Trailer { empty: true },
            (Self::SizeEnd { value }, b'\n') => Self::Data { left: value },
            (Self::DataCr, b'\r') => Self::DataLf,
            (Self::DataLf, b'\n') => Self::Size { value: 0, digits: 0 },
            (Self::Trailer { empty }, b'\r') => Self::TrailerEnd { last: empty },
            (Self::Trailer { .. }, _) if byte != b'\n' => Self::Trailer { empty: false },
            (Self::TrailerEnd { last: true }, b'\n') => Self::Done,
            (Self::TrailerEnd { last: false }, b'\n') => Self::Trailer { empty: true },
            _ => return None,
        })
    }
}

/// The request as the plugin MCP server receives it: its own path, without the headers of the proxy,
/// and one request for the connection. A body whose end two headers state differently is refused.
fn forwarded_request(
    raw_head: &[u8],
    method: &str,
    path_and_query: &str,
    target: &EgressTarget,
) -> Result<(Vec<u8>, RequestBody), ProxyParseError> {
    let head = std::str::from_utf8(raw_head).map_err(|_| ProxyParseError::MalformedHeader)?;
    let host = target.authority();
    let host = if target.port == 80 { host.strip_suffix(":80").unwrap_or(&host) } else { &host };
    let mut request = format!("{method} {path_and_query} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    let (mut length, mut chunked) = (None, false);
    for line in head.split("\r\n").skip(1).filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').ok_or(ProxyParseError::MalformedHeader)?;
        let value = value.trim_matches([' ', '\t']);
        if PROXY_HEADERS.iter().any(|own| name.eq_ignore_ascii_case(own)) {
            continue;
        }
        if name.eq_ignore_ascii_case("content-length") {
            let digits = value.bytes().all(|byte| byte.is_ascii_digit());
            let stated = value.parse::<u64>().ok().filter(|_| digits && length.is_none());
            length = Some(stated.ok_or(ProxyParseError::MalformedHeader)?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.eq_ignore_ascii_case("chunked") {
                return Err(ProxyParseError::MalformedHeader);
            }
            chunked = true;
        }
        request.push_str(line);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    let body = match (length, chunked) {
        (Some(_), true) => return Err(ProxyParseError::MalformedHeader),
        (_, true) => RequestBody::Chunked(Chunk::Size { value: 0, digits: 0 }),
        (length, false) => RequestBody::Sized(length.unwrap_or(0)),
    };
    Ok((request.into_bytes(), body))
}

/// Carries one request to a plugin MCP server and its response back. False when it never answered.
fn exchange(client: &TcpStream, upstream: &TcpStream, request: &[u8], early: &[u8], body: RequestBody) -> bool {
    if write_all(upstream, request).is_err() {
        return false;
    }
    thread::scope(|scope| {
        let upward = || {
            copy_body(client, upstream, early, body);
            // The client has gone: nobody waits for the response.
            upstream.shutdown(Shutdown::Both).ok();
        };
        let sending = thread::Builder::new().name("egress-upward".into()).spawn_scoped(scope, upward);
        let answered = sending.is_ok() && copy_response(client, upstream);
        upstream.shutdown(Shutdown::Both).ok();
        // Ends the wait for the client's end. What it was sent is delivered all the same.
        client.shutdown(if answered { Shutdown::Both } else { Shutdown::Read }).ok();
        answered
    })
}

/// Forwards the body and then waits until the client leaves or the exchange is over.
fn copy_body(client: &TcpStream, upstream: &TcpStream, early: &[u8], mut body: RequestBody) {
    let mut accepting = true;
    let mut forward = |bytes: &[u8]| {
        let Some(own) = body.take(bytes) else { return false };
        // A server may answer and stop reading before it has the whole body; its answer still counts.
        accepting = accepting && write_all(upstream, bytes.get(..own).unwrap_or_default()).is_ok();
        true
    };
    let mut buffer = [0u8; COPY_BUFFER_BYTES];
    let mut sound = forward(early);
    while sound {
        match read_some(client, &mut buffer) {
            Ok(count) if count > 0 => sound = forward(buffer.get(..count).unwrap_or_default()),
            _ => return,
        }
    }
}

/// Copies the response, whose head tells the client that this connection serves no second request.
fn copy_response(client: &TcpStream, upstream: &TcpStream) -> bool {
    let mut received = Vec::new();
    loop {
        if read_head(upstream, &mut received, MAX_RESPONSE_HEAD_BYTES, None).is_err() {
            return false;
        }
        let Some(end) = head_end(&received) else { return false };
        let head = received.get(..end).unwrap_or_default();
        // `100 Continue` and its kind precede the response and say nothing about the connection.
        let interim = head.get(9) == Some(&b'1');
        let Some(head) = (if interim { Some(head.to_vec()) } else { closing_head(head) }) else { return false };
        received.drain(..end);
        if write_all(client, &head).is_err() {
            return true;
        }
        if !interim {
            break;
        }
    }
    if write_all(client, &received).is_ok() {
        // The response ends with the connection, whichever side ends it.
        copy(upstream, client).ok();
    }
    true
}

/// A response head that closes the connection after it; `None` when `head` is no HTTP/1 response.
fn closing_head(head: &[u8]) -> Option<Vec<u8>> {
    let mut lines = head.split(|byte| *byte == b'\n').map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let status = lines.next().filter(|line| line.starts_with(b"HTTP/1.") && line.len() >= 12)?;
    let mut closing = [status, b"\r\n"].concat();
    for line in lines.filter(|line| !line.is_empty()) {
        let name = line.split(|byte| *byte == b':').next().unwrap_or_default();
        if ["connection", "keep-alive", "proxy-connection"].iter().any(|own| name.eq_ignore_ascii_case(own.as_bytes()))
        {
            continue;
        }
        closing.extend_from_slice(line);
        closing.extend_from_slice(b"\r\n");
    }
    closing.extend_from_slice(b"Connection: close\r\n\r\n");
    Some(closing)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io;
    use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
    use std::sync::mpsc;

    use super::*;
    use crate::crypto::encode_base64;
    use crate::network::test_server::until_closed;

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
    fn legacy_ipv4_spellings_read_as_the_address_they_name() {
        for (spelling, canonical) in [
            ("127.1", Ipv4Addr::new(127, 0, 0, 1)),
            ("0x7f.0.0.1", Ipv4Addr::new(127, 0, 0, 1)),
            ("0x7f000001", Ipv4Addr::new(127, 0, 0, 1)),
            ("2130706433", Ipv4Addr::new(127, 0, 0, 1)),
            ("0251.0376.0251.0376", Ipv4Addr::new(169, 254, 169, 254)),
            ("169.254.43518", Ipv4Addr::new(169, 254, 169, 254)),
            ("10.1", Ipv4Addr::new(10, 0, 0, 1)),
            ("1.2.3.04", Ipv4Addr::new(1, 2, 3, 4)),
            ("0x08080808", Ipv4Addr::new(8, 8, 8, 8)),
            ("0x", Ipv4Addr::new(0, 0, 0, 0)),
        ] {
            assert_eq!(parse_host(spelling), Ok(EgressHost::Ipv4(canonical)), "{spelling}");
        }
        for not_an_address in ["1.2.3.4.5", "256.1.1.1", "1.2.3.256", "08.1.1.1", "4294967296"] {
            assert_eq!(parse_host(not_an_address), Err(ProxyParseError::ObfuscatedIpLiteral), "{not_an_address}");
        }
        assert_eq!(parse_host("169.254.169.254").unwrap(), EgressHost::Ipv4(Ipv4Addr::new(169, 254, 169, 254)));
        assert_eq!(
            parse_host("[::ffff:169.254.169.254]").unwrap(),
            EgressHost::Ipv4(Ipv4Addr::new(169, 254, 169, 254))
        );
        assert_eq!(parse_host("1password.com").unwrap(), name("1password.com"));
        // A last label that is no number in any base makes the host a name (WHATWG ends-in-a-number).
        assert_eq!(parse_host("1.0x1g").unwrap(), name("1.0x1g"));
        // A legacy spelling of the metadata address is refused as the address it names.
        let refused = host().admit(&connect("2852039166:80", "x"), &Unreachable);
        assert_eq!(refused, GateVerdict::Refuse(GateRefusal::InvalidProxyCredential));
        let proxy = host();
        let token = proxy.mint_engine_lease(fence(1, 1)).unwrap().token.expose_secret().clone();
        assert_eq!(
            proxy.admit(&connect("2852039166:80", &token), &Policy(EgressDecision::AllowPublic)),
            GateVerdict::Refuse(GateRefusal::NonPublicDestination)
        );
        assert_eq!(
            proxy.admit(&connect("256.1.1.1:80", &token), &Unreachable),
            GateVerdict::Refuse(GateRefusal::Malformed(ProxyParseError::ObfuscatedIpLiteral))
        );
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
            "192.0.0.8",
            "192.0.2.1",
            "198.51.100.7",
            "203.0.113.9",
            "240.0.0.1",
            "192.88.99.2",
            "198.18.7.205",
            "198.19.0.1",
        ] {
            assert!(is_non_public_ip(address.parse().unwrap()), "{address}");
        }
        for address in [
            "::",
            "::1",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "::ffff:10.0.0.1",
            "2001:db8::1",
            "2001:100::1",
            "100::1",
            "3fff::1",
            "5f00::1",
            "4000::1",
            "8000::1",
            "64:ff9b:1::1",
            "2001:2::1",
        ] {
            assert!(is_non_public_ip(address.parse().unwrap()), "{address}");
        }
        // Public, including the registry's globally reachable exceptions and NAT64 (`64:ff9b::/96`
        // is globally reachable in the baseline table).
        for address in [
            "1.1.1.1",
            "8.8.8.8",
            "100.128.0.1",
            "192.0.0.9",
            "192.0.0.10",
            "192.31.196.1",
            "192.88.99.1",
            "2606:4700::1111",
            "2001::1",
            "2001:20::1",
            "2002::1",
            "64:ff9b::808:808",
            "64:ff9b::a9fe:a9fe",
        ] {
            assert!(!is_non_public_ip(address.parse().unwrap()), "{address}");
        }
        assert!(name("localhost").is_non_public());
        assert!(name("db.localhost").is_non_public());
        assert!(!name("localhost.example.com").is_non_public());
    }

    #[test]
    fn the_gate_binds_requests_to_live_leases_and_never_leads_to_this_computer() {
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
        let local =
            ["localhost:8080", "db.localhost:1", "127.0.0.1:22", "127.1:22", "0.0.0.0:80", "[::1]:443", "[::]:1"];
        for own in local.into_iter().chain(["[::ffff:127.0.0.1]:22"]) {
            assert_eq!(
                proxy.admit(&connect(own, &token), &Unreachable),
                GateVerdict::Refuse(GateRefusal::NonPublicDestination),
                "{own}"
            );
        }
        // In the network of the user only what they set up is reached. Nobody is asked about the rest.
        for private in ["192.168.1.50:8443", "100.80.1.2:443", "10.1:443", "169.254.169.254:80", "[fd7a:115c::1]:443"] {
            let target = parse_request_head(&connect(private, &token)).unwrap().target;
            let ask = EgressDecision::NeedsApproval { host: String::from("x"), port: 1 };
            let unknown = EgressDecision::Deny { reason: EgressDenyReason::Unregistered };
            for (decision, verdict) in [
                (
                    EgressDecision::Allow,
                    GateVerdict::Tunnel { lease: lease.lease, target, scope: DialScope::Authorized },
                ),
                (EgressDecision::AllowPublic, GateVerdict::Refuse(GateRefusal::NonPublicDestination)),
                (ask, GateVerdict::Refuse(GateRefusal::NonPublicDestination)),
                (unknown, GateVerdict::Refuse(GateRefusal::NonPublicDestination)),
            ] {
                let said = proxy.admit(&connect(private, &token), &Policy(decision.clone()));
                assert_eq!(said, verdict, "{private} {decision:?}");
            }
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
            GateVerdict::Tunnel { lease: lease.lease, target: target.clone(), scope: DialScope::Authorized }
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

        // One that speaks in an event stream is written to where the stream says, on its port and nowhere else.
        let stream = PluginMcpConnector { package: PackageId::new("pkg").unwrap(), entry: String::from("stream") };
        let speaks = LoopbackEndpoint::parse("http://localhost:8125/sse").unwrap();
        let speaks = LoopbackEndpoint { is_event_stream: true, ..speaks };
        let bound = proxy.bind_plugin_mcp(fence(1, 1), stream, speaks, digest).unwrap();
        let token = bound.minted.token.expose_secret().clone();
        for (asked, is_let) in [
            ("GET http://localhost:8125/sse", true),
            ("POST http://localhost:8125/messages?session=1", true),
            ("GET http://localhost:8125/messages", false),
            ("POST http://localhost:8126/messages", false),
        ] {
            let head = format!("{asked} HTTP/1.1\r\nProxy-Authorization: Bearer {token}\r\n\r\n");
            let verdict = proxy.admit(head.as_bytes(), &Unreachable);
            assert_eq!(matches!(verdict, GateVerdict::ForwardPluginMcp { .. }), is_let, "{asked}: {verdict:?}");
        }

        let secure = LoopbackEndpoint::parse("https://[::1]:9443/mcp").unwrap();
        let other = PluginMcpConnector { package: PackageId::new("pkg").unwrap(), entry: String::from("other") };
        let tls = proxy.bind_plugin_mcp(fence(1, 1), other, secure, digest).unwrap();
        assert_eq!(
            proxy.admit(&connect("[::1]:9443", tls.minted.token.expose_secret()), &Unreachable),
            GateVerdict::Tunnel {
                lease: tls.minted.lease,
                target: EgressTarget { host: EgressHost::Ipv6(Ipv6Addr::LOCALHOST), port: 9443 },
                scope: DialScope::OwnLoopback,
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
            LoopbackEndpoint {
                secure: false,
                host: LoopbackHost::Ipv4,
                port: 80,
                path: String::from("/mcp"),
                is_event_stream: false,
            }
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

    const LONG: Duration = Duration::from_secs(10);
    /// Nothing is expected to arrive: long enough for a loopback answer, short enough to wait for.
    const NOTHING: Duration = Duration::from_millis(150);

    /// Dials a loopback server of the test for every name, and notes what it was asked for.
    struct ToTestServer {
        port: u16,
        dialled: Mutex<Vec<(String, DialScope)>>,
        fails: Option<DialFailure>,
    }

    impl EgressDialer for ToTestServer {
        fn dial(&self, target: &EgressTarget, scope: DialScope, within: Duration) -> Result<TcpStream, DialFailure> {
            self.dialled.lock().unwrap().push((target.authority(), scope));
            match self.fails {
                Some(failure) => Err(failure),
                None => connect_any(&[(Ipv4Addr::LOCALHOST, self.port).into()], Instant::now() + within),
            }
        }
    }

    /// Holds every destination back until the test answers.
    struct Asking {
        answers: Mutex<mpsc::Receiver<EgressDecision>>,
        allowed: Mutex<bool>,
        asked: mpsc::Sender<String>,
        abandoned: mpsc::Sender<()>,
    }

    impl EgressDecisionPort for Asking {
        fn decide(&self, _context: &EgressRequestContext, target: &EgressTarget) -> EgressDecision {
            if *self.allowed.lock().unwrap() {
                return EgressDecision::Allow;
            }
            EgressDecision::NeedsApproval { host: target.authority(), port: target.port }
        }

        fn await_decision(
            &self,
            _context: &EgressRequestContext,
            target: &EgressTarget,
            waiting: &dyn Fn() -> bool,
        ) -> EgressDecision {
            self.asked.send(target.authority()).unwrap();
            let answers = self.answers.lock().unwrap();
            while waiting() {
                if let Ok(decision) = answers.recv_timeout(Duration::from_millis(5)) {
                    *self.allowed.lock().unwrap() = decision == EgressDecision::Allow;
                    return decision;
                }
            }
            self.abandoned.send(()).unwrap();
            EgressDecision::Deny { reason: EgressDenyReason::ApprovalUnavailable }
        }
    }

    /// A served proxy, its engine bearer and the server every admitted name reaches.
    struct Served {
        proxy: Arc<EgressProxyHost>,
        server: LoopbackEgressServer,
        dialer: Arc<ToTestServer>,
        upstream: TcpListener,
        lease: MintedLease,
    }

    impl Served {
        fn with(
            decisions: Arc<dyn EgressDecisionPort>,
            fails: Option<DialFailure>,
            limits: EgressServerLimits,
        ) -> Self {
            let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = upstream.local_addr().unwrap().port();
            let proxy = Arc::new(host());
            let lease = proxy.mint_engine_lease(fence(1, 1)).unwrap();
            let dialer = Arc::new(ToTestServer { port, dialled: Mutex::default(), fails });
            let dial = Arc::clone(&dialer) as Arc<dyn EgressDialer>;
            let server = LoopbackEgressServer::start(Arc::clone(&proxy), decisions, dial, limits).unwrap();
            Self { proxy, server, dialer, upstream, lease }
        }

        fn deciding(decision: EgressDecision) -> Self {
            Self::with(Arc::new(Policy(decision)), None, EgressServerLimits::default())
        }

        fn send(&self, bytes: &[u8]) -> TcpStream {
            let client = TcpStream::connect(("127.0.0.1", self.server.port())).unwrap();
            client.set_read_timeout(Some(LONG)).unwrap();
            write_all(&client, bytes).unwrap();
            client
        }

        fn connect(&self, authority: &str) -> TcpStream {
            self.send(&connect(authority, self.lease.token.expose_secret()))
        }

        /// An open tunnel: the client's end and the destination's.
        fn tunnel(&self, authority: &str) -> (TcpStream, TcpStream) {
            let client = self.connect(authority);
            assert_eq!(read_exactly(&client, ESTABLISHED.len()), ESTABLISHED);
            let (far, _) = self.upstream.accept().unwrap();
            far.set_read_timeout(Some(LONG)).unwrap();
            (client, far)
        }

        fn dialled(&self) -> Vec<(String, DialScope)> {
            self.dialer.dialled.lock().unwrap().clone()
        }
    }

    fn read_exactly(mut stream: &TcpStream, count: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; count];
        stream.read_exact(&mut bytes).unwrap();
        bytes
    }

    fn read_to_end(mut stream: &TcpStream) -> String {
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    /// Whether the peer closed `stream`; a reset is as closed as an end.
    fn closed_within(stream: &TcpStream, limit: Duration) -> bool {
        stream.set_read_timeout(Some(limit)).unwrap();
        match read_some(stream, &mut [0u8; 64]) {
            Ok(count) => count == 0,
            Err(error) => !timed_out(&error),
        }
    }

    #[test]
    fn a_served_tunnel_carries_bytes_both_ways_after_the_gate_admitted_it() {
        let served = Served::deciding(EgressDecision::Allow);
        let mut request = connect("Example.com:443", served.lease.token.expose_secret());
        request.extend_from_slice(b"early");
        let client = served.send(&request);
        assert_eq!(read_exactly(&client, ESTABLISHED.len()), ESTABLISHED);
        let (far, _) = served.upstream.accept().unwrap();
        assert_eq!(read_exactly(&far, 5), b"early", "what follows the head belongs to the tunnel");
        write_all(&client, b" and later").unwrap();
        assert_eq!(read_exactly(&far, 10), b" and later");
        // A client that has finished sending still receives the rest.
        client.shutdown(Shutdown::Write).unwrap();
        assert_eq!(read_to_end(&far), "");
        write_all(&far, b"the answer").unwrap();
        drop(far);
        assert_eq!(read_to_end(&client), "the answer");
        assert_eq!(served.dialled(), vec![(String::from("example.com:443"), DialScope::Authorized)]);
        assert!(served.server.stop(LONG));
        assert!(served.proxy.live_tunnels().is_empty(), "a tunnel that ended is forgotten");
    }

    /// The start of a connector is told whether its own connections got through, and nobody else's.
    #[test]
    fn a_watched_lease_hears_what_became_of_each_of_its_connections() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let watched = |served: &Served| {
            let heard = Arc::clone(&heard);
            let hears = move |target: &EgressTarget, outcome| heard.lock().unwrap().push((target.authority(), outcome));
            served.proxy.mint_watched_lease(fence(1, 1), Arc::new(hears)).unwrap()
        };
        let connects = |served: &Served, lease: &MintedLease| {
            let client = served.send(&connect("example.com:443", lease.token.expose_secret()));
            read_exactly(&client, 12)
        };
        let known = Served::deciding(EgressDecision::Allow);
        let own = watched(&known);
        assert_eq!(connects(&known, &known.lease), b"HTTP/1.1 200");
        assert_eq!(*heard.lock().unwrap(), [], "another process of the engine");
        assert_eq!(connects(&known, &own), b"HTTP/1.1 200");
        let refusing = Served::deciding(EgressDecision::Deny { reason: EgressDenyReason::UserDenied });
        assert_eq!(connects(&refusing, &watched(&refusing)), b"HTTP/1.1 403");
        let (answer, answers) = mpsc::channel();
        let (asked, _question) = mpsc::channel();
        let (abandoned, _gone) = mpsc::channel();
        let asking = Asking { answers: Mutex::new(answers), allowed: Mutex::new(false), asked, abandoned };
        let asking = Served::with(Arc::new(asking), None, EgressServerLimits::default());
        answer.send(EgressDecision::Allow).unwrap();
        assert_eq!(connects(&asking, &watched(&asking)), b"HTTP/1.1 200");
        let of = |outcome| (String::from("example.com:443"), outcome);
        let became = [EgressOutcome::NotAsked, EgressOutcome::Refused, EgressOutcome::Granted].map(of);
        assert_eq!(*heard.lock().unwrap(), became);
        // Its end is the end of what it opened.
        known.proxy.revoke_lease(own.lease);
        assert_eq!(connects(&known, &own), b"HTTP/1.1 407");
        assert_eq!(heard.lock().unwrap().len(), 3);
    }

    #[test]
    fn the_port_is_free_when_the_server_was_dropped_whatever_still_arrives() {
        for round in 0..50 {
            let served = Served::deciding(EgressDecision::Allow);
            let state = Arc::clone(&served.server.state);
            // The thread that accepts has these to begin before it looks whether it ends.
            let arrives: Vec<_> = (0..16).map(|_| served.send(b"")).collect();
            drop(served);
            assert!(!state.open().listening, "round {round}: the listener is still there");
            drop(arrives);
        }
    }

    #[test]
    fn a_served_refusal_names_its_reason_and_dials_nothing() {
        let served = Served::deciding(EgressDecision::Allow);
        for (request, status) in [
            (b"CONNECT example.com:443 HTTP/1.1\r\n\r\n".to_vec(), 407),
            (connect("example.com:443", "wrong"), 407),
            (connect("example.com", served.lease.token.expose_secret()), 400),
            (vec![b'a'; MAX_REQUEST_HEAD_BYTES + 1], 431),
        ] {
            let answer = read_to_end(&served.send(&request));
            assert!(answer.starts_with(&format!("HTTP/1.1 {status} ")), "{answer}");
        }
        // Not even what is allowed by itself leads to this computer, and what lets everything through not into the
        // network of the user.
        let by_mode = Served::deciding(EgressDecision::AllowPublic);
        for (served, hosts) in [
            (&served, ["127.0.0.1:80", "127.1:80", "localhost:443", "[::1]:443"]),
            (&by_mode, ["127.0.0.1:80", "10.0.0.1:443", "[fd00::1]:443", "169.254.169.254:80"]),
        ] {
            for private in hosts {
                let answer = read_to_end(&served.connect(private));
                assert!(answer.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{private}: {answer}");
                assert!(answer.contains("denied (reason=unregistered) — the destination is not a public address"));
            }
            assert!(served.dialled().is_empty());
        }
        let token = served.lease.token.expose_secret();
        // The body of a refused request is read, so the client receives the answer and no reset.
        let clear = format!(
            "POST http://example.com/ HTTP/1.1\r\nProxy-Authorization: Bearer {token}\r\nContent-Length: 4\r\n\r\nbody"
        );
        let answer = read_to_end(&served.send(clear.as_bytes()));
        assert!(answer.starts_with("HTTP/1.1 405 ") && answer.contains("\r\nAllow: CONNECT\r\n"), "{answer}");
        assert!(!answer.contains(token.as_str()));

        let denying = Served::deciding(EgressDecision::Deny { reason: EgressDenyReason::UserDenied });
        let answer = read_to_end(&denying.connect("example.com:443"));
        let line =
            "alpha egress policy: example.com:443 denied (reason=unregistered) — the user denied this connection";
        assert!(answer.starts_with("HTTP/1.1 403 ") && answer.contains(line), "{answer}");
        assert!(served.dialled().is_empty() && denying.dialled().is_empty(), "no refused name reaches the dialer");
    }

    #[test]
    fn advancing_the_fence_closes_an_open_tunnel_at_once() {
        let served = Served::deciding(EgressDecision::Allow);
        let (client, far) = served.tunnel("example.com:443");
        assert!(!closed_within(&client, NOTHING), "an idle tunnel stays open");

        assert_eq!(served.proxy.advance_fence(fence(2, 1)).len(), 1);
        assert!(closed_within(&client, LONG) && closed_within(&far, LONG));
        assert!(read_to_end(&served.connect("example.com:443")).starts_with("HTTP/1.1 407 "), "its bearer is dead");
    }

    #[test]
    fn revoking_a_lease_closes_its_tunnel_and_leaves_the_others() {
        let served = Served::deciding(EgressDecision::Allow);
        let (kept, _far) = served.tunnel("example.com:443");
        let other = served.proxy.mint_engine_lease(fence(1, 1)).unwrap();
        let client = served.send(&connect("api.example.com:443", other.token.expose_secret()));
        assert_eq!(read_exactly(&client, ESTABLISHED.len()), ESTABLISHED);

        assert_eq!(served.proxy.revoke_lease(other.lease).len(), 1);
        assert!(closed_within(&client, LONG));
        assert!(!closed_within(&kept, NOTHING));
    }

    #[test]
    fn a_destination_the_policy_no_longer_admits_loses_its_open_tunnel() {
        struct Except(Mutex<Option<&'static str>>);
        impl EgressDecisionPort for Except {
            fn decide(&self, _context: &EgressRequestContext, target: &EgressTarget) -> EgressDecision {
                match *self.0.lock().unwrap() {
                    // Public destinations in general, no longer this one by name.
                    Some(refused) if target.host == name(refused) => EgressDecision::AllowPublic,
                    _ => EgressDecision::Allow,
                }
            }
        }
        let policy = Arc::new(Except(Mutex::new(None)));
        let served = Served::with(Arc::clone(&policy) as _, None, EgressServerLimits::default());
        let (removed, _a) = served.tunnel("removed.example.com:443");
        let (kept, _b) = served.tunnel("kept.example.com:443");
        assert!(served.proxy.close_refused(policy.as_ref()).is_empty());

        *policy.0.lock().unwrap() = Some("removed.example.com");
        assert_eq!(served.proxy.close_refused(policy.as_ref()).len(), 1);
        assert!(closed_within(&removed, LONG));
        assert!(!closed_within(&kept, NOTHING));
    }

    fn asking() -> (Arc<Asking>, mpsc::Sender<EgressDecision>, mpsc::Receiver<String>, mpsc::Receiver<()>) {
        let (answer, answers) = mpsc::channel();
        let (asked, was_asked) = mpsc::channel();
        let (abandoned, was_abandoned) = mpsc::channel();
        let port = Asking { answers: Mutex::new(answers), allowed: Mutex::new(false), asked, abandoned };
        (Arc::new(port), answer, was_asked, was_abandoned)
    }

    #[test]
    fn a_held_connection_opens_only_after_the_user_allowed_it() {
        let (port, answer, was_asked, _abandoned) = asking();
        // The dial budget does not run while the user decides.
        let limits = EgressServerLimits { dial: LONG, ..EgressServerLimits::default() };
        let served = Served::with(port, None, limits);
        let client = served.connect("example.com:443");
        assert_eq!(was_asked.recv_timeout(LONG).unwrap(), "example.com:443");
        assert!(served.dialled().is_empty(), "no lookup and no connection before the answer");
        answer.send(EgressDecision::Deny { reason: EgressDenyReason::ApprovalTimeout }).unwrap();
        let refused = read_to_end(&client);
        assert!(refused.starts_with("HTTP/1.1 403 ") && refused.contains("before the approval deadline"), "{refused}");
        assert!(served.dialled().is_empty(), "an unanswered question is a refusal");

        let client = served.connect("example.com:443");
        was_asked.recv_timeout(LONG).unwrap();
        answer.send(EgressDecision::Allow).unwrap();
        assert_eq!(read_exactly(&client, ESTABLISHED.len()), ESTABLISHED);
        assert_eq!(served.dialled().len(), 1);
    }

    /// Two connections are on their way at once. What the policy told the one is kept with that one.
    #[test]
    fn a_connection_asks_a_policy_of_its_own_from_its_request_to_its_end() {
        type Said = mpsc::Sender<(usize, &'static str)>;
        struct Each(AtomicUsize, Said);
        struct One(usize, Said);

        impl One {
            fn says(&self, what: &'static str) {
                self.1.send((self.0, what)).unwrap();
            }
        }

        impl EgressDecisionPort for Each {
            fn of_one(&self) -> Option<Arc<dyn EgressDecisionPort>> {
                Some(Arc::new(One(self.0.fetch_add(1, Ordering::SeqCst), self.1.clone())))
            }

            fn decide(&self, _: &EgressRequestContext, target: &EgressTarget) -> EgressDecision {
                panic!("{} is asked about without its connection", target.authority())
            }
        }

        impl EgressDecisionPort for One {
            fn decide(&self, _: &EgressRequestContext, target: &EgressTarget) -> EgressDecision {
                self.says("decide");
                if target.port == 443 {
                    return EgressDecision::AllowPublic;
                }
                EgressDecision::NeedsApproval { host: target.authority(), port: target.port }
            }

            fn await_decision(
                &self,
                _: &EgressRequestContext,
                _: &EgressTarget,
                _: &dyn Fn() -> bool,
            ) -> EgressDecision {
                self.says("await");
                EgressDecision::AllowPublic
            }

            fn let_through(&self, _: &EgressTarget, _: FarEnd) -> Option<u64> {
                self.says("let through");
                Some(1)
            }

            fn dialled(&self, _: u64, _: Result<(), DialFailure>) {
                self.says("dialled");
            }

            fn leads_astray(&self, _: &EgressRequestContext, _: &EgressTarget, _: DialFailure) {
                self.says("astray");
            }
        }

        let (said, heard) = mpsc::channel();
        let policy = Arc::new(Each(AtomicUsize::new(0), said));
        let served = Served::with(policy, Some(DialFailure::NonPublic), EgressServerLimits::default());
        for (number, (port, ought)) in [
            (443, vec!["decide", "let through", "dialled", "astray"]),
            (80, vec!["decide", "await", "let through", "dialled", "astray"]),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(read_to_end(&served.connect(&format!("example.com:{port}"))).starts_with("HTTP/1.1 403 "));
            assert_eq!(
                heard.try_iter().collect::<Vec<_>>(),
                ought.into_iter().map(|what| (number, what)).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn a_held_connection_stops_waiting_when_its_lease_or_its_client_goes() {
        let (port, answer, was_asked, was_abandoned) = asking();
        let served = Served::with(port, None, EgressServerLimits::default());
        let client = served.connect("example.com:443");
        was_asked.recv_timeout(LONG).unwrap();
        drop(client);
        was_abandoned.recv_timeout(LONG).unwrap();

        let client = served.connect("example.com:443");
        was_asked.recv_timeout(LONG).unwrap();
        served.proxy.advance_fence(fence(2, 1));
        was_abandoned.recv_timeout(LONG).unwrap();
        // An answer that comes too late opens nothing.
        answer.send(EgressDecision::Allow).unwrap();
        assert!(read_to_end(&client).starts_with("HTTP/1.1 403 "));
        assert!(served.dialled().is_empty());
    }

    #[test]
    fn a_failed_dial_answers_with_the_status_of_its_layer() {
        for (failure, status) in [
            (DialFailure::Unresolved, 503),
            (DialFailure::Unreachable, 502),
            (DialFailure::TimedOut, 504),
            (DialFailure::NonPublic, 403),
            (DialFailure::ThisComputer, 403),
        ] {
            let policy = Arc::new(Policy(EgressDecision::AllowPublic));
            let served = Served::with(policy, Some(failure), EgressServerLimits::default());
            let answer = read_to_end(&served.connect("example.com:443"));
            assert!(answer.starts_with(&format!("HTTP/1.1 {status} ")), "{answer}");
            assert_eq!(answer.contains("reason=dial-failed"), status != 403, "{answer}");
            assert_eq!(served.dialled(), vec![(String::from("example.com:443"), DialScope::PublicOnly)]);
        }
    }

    /// Serves the engine of `lease` with the proxy of the user the settings `printed` name.
    fn behind_the_proxy_of_the_user(printed: &str) -> (LoopbackEgressServer, MintedLease) {
        let proxy = Arc::new(host());
        let lease = proxy.mint_engine_lease(fence(1, 1)).unwrap();
        let decisions: Arc<dyn EgressDecisionPort> = Arc::new(Policy(EgressDecision::Allow));
        let dialer = Arc::new(UserProxyDialer::fixed(printed));
        (LoopbackEgressServer::start(proxy, decisions, dialer, EgressServerLimits::default()).unwrap(), lease)
    }

    #[test]
    fn what_the_gate_admitted_goes_on_through_the_proxy_of_the_user() {
        use crate::network::user_proxy::ProxyKind;
        use upstream::test_proxies::{GREETING, LET_THROUGH, UserProxyServer, settings};

        let user = UserProxyServer::start(ProxyKind::Http, LET_THROUGH);
        let (server, lease) = behind_the_proxy_of_the_user(&user.settings());
        let connected = |server: &LoopbackEgressServer, lease: &MintedLease| {
            let client = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
            client.set_read_timeout(Some(LONG)).unwrap();
            write_all(&client, &connect("model.invalid:443", lease.token.expose_secret())).unwrap();
            client
        };
        let client = connected(&server, &lease);
        assert_eq!(read_exactly(&client, ESTABLISHED.len()), ESTABLISHED);
        assert_eq!(read_exactly(&client, GREETING.len()), GREETING);
        write_all(&client, b"ping").unwrap();
        assert_eq!(read_exactly(&client, 4), b"ping");
        let asked = user.asked.recv_timeout(LONG).unwrap();
        assert!(asked.starts_with("CONNECT model.invalid:443 "), "it finds the name, not this computer: {asked}");
        assert!(!asked.contains(lease.token.expose_secret()), "what lets the engine through stays here");

        // The user may have set up one of our own proxies, by hand or by a program that copied it.
        let (looped, lease) = behind_the_proxy_of_the_user(&settings("HTTPS", server.port()));
        let refusal = read_to_end(&connected(&looped, &lease));
        assert!(refusal.starts_with("HTTP/1.1 502 ") && refusal.contains("leads back to this app"), "{refusal}");
        assert!(server.stop(LONG));
        let refusal = read_to_end(&connected(&looped, &lease));
        assert!(refusal.starts_with("HTTP/1.1 502 ") && refusal.contains("does not answer"), "{refusal}");
    }

    #[test]
    fn a_destination_silent_after_a_tls_handshake_began_is_given_up() {
        let limits = EgressServerLimits { tls_silence: Duration::from_millis(100), ..EgressServerLimits::default() };
        let served = Served::with(Arc::new(Policy(EgressDecision::Allow)), None, limits);
        let (silent, _far) = served.tunnel("example.com:443");
        // Split over two writes, as a stream may be.
        write_all(&silent, &[0x16]).unwrap();
        write_all(&silent, &[0x03, 0x01]).unwrap();
        assert!(closed_within(&silent, LONG));

        let (answered, far) = served.tunnel("example.com:443");
        write_all(&answered, &[0x16, 0x03, 0x01]).unwrap();
        write_all(&far, &[0x15]).unwrap();
        assert_eq!(read_exactly(&answered, 1), [0x15]);
        assert!(!closed_within(&answered, NOTHING * 2), "a destination that has answered may be idle");
        let (plain, _far) = served.tunnel("example.com:443");
        write_all(&plain, b"SSH").unwrap();
        assert!(!closed_within(&plain, NOTHING * 2), "other protocols may wait for their peer");
    }

    #[test]
    fn a_request_head_that_never_completes_is_given_up() {
        let limits = EgressServerLimits { head: Duration::from_millis(100), ..EgressServerLimits::default() };
        let served = Served::with(Arc::new(Policy(EgressDecision::Allow)), None, limits);
        assert!(read_to_end(&served.send(b"CONNECT example.com:443 HTTP/1.1\r\n")).starts_with("HTTP/1.1 400 "));
        assert_eq!(read_to_end(&served.send(b"")), "");
    }

    #[test]
    fn stopping_closes_every_connection_and_releases_the_port() {
        let (port, _answer, was_asked, _abandoned) = asking();
        let served = Served::with(Arc::clone(&port) as _, None, EgressServerLimits::default());
        let held = served.connect("held.example.com:443");
        was_asked.recv_timeout(LONG).unwrap();
        *port.allowed.lock().unwrap() = true;
        let (client, far) = served.tunnel("example.com:443");

        let began = Instant::now();
        assert!(served.server.stop(LONG), "{:?}", served.server);
        assert!(began.elapsed() < LONG);
        assert!(closed_within(&client, LONG) && closed_within(&far, LONG) && closed_within(&held, LONG));
        until_closed(served.server.port());
        TcpListener::bind(("127.0.0.1", served.server.port())).expect("the port is free again");
        assert!(served.server.stop(Duration::ZERO), "stopping twice changes nothing");
    }

    /// A proxy with one bound plugin MCP server, which the test plays at the returned listener.
    fn served_plugin() -> (Served, TcpListener, String) {
        let served = Served::deciding(EgressDecision::Deny { reason: EgressDenyReason::Unregistered });
        let plugin = served.upstream.try_clone().unwrap();
        let port = plugin.local_addr().unwrap().port();
        let connector = PluginMcpConnector { package: PackageId::new("pkg").unwrap(), entry: String::from("srv") };
        let endpoint = LoopbackEndpoint::parse(&format!("http://127.0.0.1:{port}/mcp")).unwrap();
        let digest = Sha256Digest::from_bytes([1; 32]);
        let binding = served.proxy.bind_plugin_mcp(fence(1, 1), connector, endpoint, digest).unwrap();
        let head = format!(
            "POST http://127.0.0.1:{port}/mcp?s=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nProxy-Authorization: Bearer {}\r\nProxy-Connection: keep-alive\r\nConnection: keep-alive\r\nAuthorization: Bearer plugin-own\r\n",
            binding.minted.token.expose_secret()
        );
        (served, plugin, head)
    }

    #[test]
    fn a_plugin_request_reaches_its_server_without_the_proxy_headers_and_alone() {
        let (served, plugin, head) = served_plugin();
        let port = plugin.local_addr().unwrap().port();
        // A second request on the connection has not passed the gate, so it is never forwarded.
        let smuggled = format!("{head}Content-Length: 4\r\n\r\nbodyPOST /admin HTTP/1.1\r\n\r\n");
        let client = served.send(smuggled.as_bytes());
        let (far, _) = plugin.accept().unwrap();
        far.set_read_timeout(Some(LONG)).unwrap();
        let expected = format!(
            "POST /mcp?s=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nAuthorization: Bearer plugin-own\r\nContent-Length: 4\r\n\r\nbody"
        );
        assert_eq!(String::from_utf8(read_exactly(&far, expected.len())).unwrap(), expected);
        assert!(!closed_within(&far, NOTHING), "nothing else arrives while the answer is awaited");
        write_all(&far, b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nConnection: keep-alive\r\nX-A: 1\r\n\r\nda")
            .unwrap();
        write_all(&far, b"ta").unwrap();
        drop(far);
        assert_eq!(
            read_to_end(&client),
            "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nX-A: 1\r\nConnection: close\r\n\r\ndata"
        );
    }

    #[test]
    fn a_plugin_stream_ends_with_its_client_and_with_its_binding() {
        let (served, plugin, head) = served_plugin();
        let open = || {
            let client = served.send(format!("{head}\r\n").as_bytes());
            let (far, _) = plugin.accept().unwrap();
            far.set_read_timeout(Some(LONG)).unwrap();
            assert!(!read_exactly(&far, 32).is_empty());
            write_all(&far, b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n").unwrap();
            assert!(!read_exactly(&client, 32).is_empty());
            (client, far)
        };
        let ended = |far: &TcpStream| {
            let mut rest = [0u8; 1024];
            while matches!(read_some(far, &mut rest), Ok(count) if count > 0) {}
        };
        let (client, far) = open();
        drop(client);
        ended(&far);
        let (_client, far) = open();
        assert_eq!(served.proxy.revoke_connector(&PackageId::new("pkg").unwrap(), None).len(), 1);
        ended(&far);
    }

    #[test]
    fn an_absent_plugin_server_and_broken_framing_are_answered() {
        let (served, plugin, head) = served_plugin();
        let both = format!("{head}Content-Length: 4\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n");
        assert!(read_to_end(&served.send(both.as_bytes())).starts_with("HTTP/1.1 400 "));
        assert!(served.dialled().is_empty());
        let client = served.send(format!("{head}\r\n").as_bytes());
        drop(plugin.accept().unwrap());
        let answer = read_to_end(&client);
        assert!(answer.starts_with("HTTP/1.1 502 "), "{answer}");
        assert!(answer.contains("[codepuppy:tcp] Plugin MCP service-unavailable: alpha egress policy: "), "{answer}");
    }

    #[test]
    fn a_request_body_ends_where_its_framing_says() {
        let chunked = b"4;x=1\r\nbody\r\n0a\r\n0123456789\r\n0\r\nTrailer: 1\r\n\r\nPOST /admin";
        let end = chunked.len() - b"POST /admin".len();
        // However the stream is cut, the same bytes belong to the request.
        for cut in 0..chunked.len() {
            let mut body = RequestBody::Chunked(Chunk::Size { value: 0, digits: 0 });
            let (first, second) = chunked.split_at(cut);
            assert_eq!(body.take(first).unwrap() + body.take(second).unwrap(), end, "cut at {cut}");
        }
        let mut sized = RequestBody::Sized(4);
        assert_eq!((sized.take(b"bo"), sized.take(b"dy+more"), sized.take(b"x")), (Some(2), Some(2), Some(0)));
        for broken in [&b"\r\n"[..], b"zz\r\n", b"4\nbody", b"4\r\nbodyX", b"11111111111111111\r\n"] {
            assert_eq!(RequestBody::Chunked(Chunk::Size { value: 0, digits: 0 }).take(broken), None, "{broken:?}");
        }
    }

    #[test]
    fn the_dial_scope_decides_which_resolved_addresses_are_reached() {
        use names::test_networks::{by_a_proxy, by_two_ways, names};

        const PUBLIC: &[&str] = &["1.1.1.1", "2606:4700::1111"];
        const PRIVATE: &[&str] = &["10.0.0.8"];
        const MIXED: &[&str] = &["1.1.1.1", "10.0.0.8"];
        const LOOPBACK: &[&str] = &["127.0.0.1", "::1"];
        const SPECIAL: &[&str] = &["198.18.7.205"];
        const SITE: &str = "git.example.com";
        let own = Names { is_of_the_user: |name| name == "one.example.com", ..names(by_a_proxy) };
        assert_eq!(by_two_ways([10, 0, 0, 8].into()), Some([192, 168, 1, 7].into()));
        let reaches = |host: &str, scope, list: &[&str]| {
            let (target, until) = (EgressTarget { host: parse_host(host).unwrap(), port: 443 }, Instant::now() + LONG);
            let addresses = list.iter().map(|address| address.parse::<IpAddr>().unwrap().to_canonical()).collect();
            DirectDialer { names: own }.may_reach(&target, scope, &addresses, until).is_ok()
        };
        let (allowed, by_mode, set_up) = (DialScope::Approved, DialScope::PublicOnly, DialScope::Authorized);
        for scope in [allowed, by_mode, set_up] {
            assert!(reaches(SITE, scope, PUBLIC) && reaches(SITE, scope, SPECIAL), "{scope:?}");
        }
        for list in [PRIVATE, MIXED] {
            assert!(!reaches(SITE, by_mode, list), "a policy pass reaches public addresses only: {list:?}");
            assert!(reaches(SITE, allowed, list) && reaches(SITE, set_up, list), "a company host may be private");
        }
        // Whoever owns the name says that it is here. The user says it of their own names, and of what they set up.
        let mapped = "::ffff:127.0.0.1";
        for here in [LOOPBACK, &["1.1.1.1", "0.0.0.0"], &[mapped], &["192.168.1.7"], &["198.18.0.1"]] {
            assert!(!reaches(SITE, by_mode, here) && !reaches(SITE, allowed, here), "{here:?}");
            for theirs in ["one.example.com", "app.test", "mac.local", "api.internal", "nas"] {
                assert!(reaches(theirs, allowed, here) && !reaches(theirs, by_mode, here), "{theirs} {here:?}");
            }
            assert!(reaches(SITE, set_up, here), "{here:?}");
        }
        for scope in [allowed, by_mode, set_up] {
            assert!(!reaches("localhost", scope, LOOPBACK) && !reaches("app.localhost", scope, LOOPBACK), "{scope:?}");
        }
        assert!(
            reaches("10.0.0.8", set_up, PRIVATE) && !reaches("10.0.0.8", by_mode, PRIVATE),
            "nor need it have a name"
        );
        assert!(!reaches("198.18.7.205", by_mode, SPECIAL), "this one stands for no name");
        assert!(reaches("localhost", DialScope::OwnLoopback, LOOPBACK));
        assert!(!reaches("localhost", DialScope::OwnLoopback, PUBLIC));
    }

    #[test]
    fn the_direct_dialer_tries_the_next_address_when_one_refuses() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let target = EgressTarget { host: name("localhost"), port };
        let dialer = DirectDialer::default();
        // `localhost` is dialled at ::1 first, where nobody listens.
        assert!(dialer.dial(&target, DialScope::OwnLoopback, LONG).is_ok());
        assert_eq!(dialer.dial(&target, DialScope::Authorized, LONG).unwrap_err(), DialFailure::ThisComputer);
        drop(listener);
        until_closed(port);
        let gone = dialer.dial(&target, DialScope::OwnLoopback, LONG);
        assert_eq!(gone.unwrap_err(), DialFailure::Unreachable);
    }
}
