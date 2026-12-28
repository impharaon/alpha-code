//! The proxy the user sends the traffic of this computer through: what leaves the fence of an engine goes
//! that way, and so does what the policy proxies let through, as every other program the user starts does
//! (`network-egress-upstream.ts`).

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv6Addr};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::primitives::Redacted;

use super::percent_decode;
use super::proxy_script::ProxyScripts;
use crate::proxy::{EgressHost, EgressTarget};
use crate::subprocess::{ToolRun, run};
use crate::{HostTarget, host_target, user_variable};

/// Tells the settings of the network that are in force on macOS.
const SETTINGS_TOOL: &str = "/usr/sbin/scutil";
/// It answers in a few milliseconds.
const SETTINGS_WITHIN: Duration = Duration::from_secs(1);
const SETTINGS_CAP: usize = 64 * 1024;
/// How long what it said is used: a program that opens many connections at once asks for each.
const SETTINGS_KEPT: Duration = Duration::from_secs(1);
/// How soon it is asked again when it did not say it.
const SETTINGS_AGAIN: Duration = Duration::from_millis(50);
/// Where a network that only says "find the proxy yourself" keeps its script.
const DISCOVERED_SCRIPT: &str = "http://wpad/wpad.dat";
/// What a script is asked about for a program that can be told one proxy only.
const USUAL_HOSTS: [&str; 2] = ["registry.npmjs.org", "github.com"];
/// What asks for that proxy goes on without one after this.
const USUAL_WITHIN: Duration = Duration::from_secs(2);
const HTTPS_PORT: u16 = 443;

static THIS_COMPUTER: LazyLock<Arc<UserRoutes>> = LazyLock::new(Arc::default);

/// The proxy of the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserProxy {
    /// Its address, which may hold a name and a password.
    pub url: Redacted<String>,
    /// The hosts that are reached without it, each as `NO_PROXY` names it.
    pub bypass: Vec<String>,
}

/// The proxy the variables of the user name, as a terminal of theirs has them; without any, the one
/// the user set up in macOS, or the one the script of their network names. `None` when there is none, or
/// SOCKS alone, which programs do not agree about. It may take a moment.
pub fn user_proxy() -> Result<Option<UserProxy>, ProxyUnread> {
    if let Some(proxy) = of_variables(variable) {
        return Ok(Some(proxy));
    }
    let (tell, told) = mpsc::sync_channel(1);
    // Nobody listens any more after that.
    let ask = move || tell.send(THIS_COMPUTER.for_programs()).ok();
    thread::Builder::new().name("user-proxy".into()).spawn(ask).map_err(|_| ProxyUnread)?;
    told.recv_timeout(USUAL_WITHIN).unwrap_or(Ok(None))
}

/// macOS did not say which proxy is set up, and has not since this application was opened. That is not to have none:
/// the user would be connected past the one they have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the network settings of this computer could not be read")]
pub struct ProxyUnread;

fn variable(name: &str) -> Option<String> {
    user_variable(name)?.into_string().ok()
}

/// One address serves both kinds of connections: that of the encrypted ones, which nearly all are.
fn of_variables(read: impl Fn(&str) -> Option<String>) -> Option<UserProxy> {
    let set = |name: &str| read(name).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty());
    let either = |upper: &str| set(upper).or_else(|| set(&upper.to_ascii_lowercase()));
    let url = ["HTTPS_PROXY", "ALL_PROXY", "HTTP_PROXY"].into_iter().find_map(either)?;
    let bypass = either("NO_PROXY").unwrap_or_default();
    let bypass = bypass.split([',', ' ']).filter(|host| !host.is_empty()).map(str::to_owned).collect();
    Some(UserProxy { url: Redacted::new(url), bypass })
}

/// What macOS prints of its settings, `None` when it does not; nothing on another system.
fn print_settings() -> Option<String> {
    if host_target() != HostTarget::MacOs {
        return Some(String::new());
    }
    let tool = ToolRun {
        program: Path::new(SETTINGS_TOOL),
        args: vec!["--proxy".into()],
        stdin: Vec::new(),
        timeout: SETTINGS_WITHIN,
        stdout_cap: SETTINGS_CAP,
    };
    let output = run(tool).ok().filter(|output| output.status.success() && !output.truncated)?;
    String::from_utf8(output.stdout).ok()
}

// ── the way to one destination ───────────────────────────────────────────────────────────────

/// One way from this computer to a destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    Direct,
    Through(ProxyServer),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProxyKind {
    Http,
    /// Spoken to over TLS.
    Https,
    Socks4,
    Socks5,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProxyServer {
    pub kind: ProxyKind,
    /// A name or an address, that of IPv6 without its brackets.
    pub host: String,
    pub port: u16,
    pub login: Option<ProxyLogin>,
}

/// What the user signs in to a proxy with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProxyLogin {
    pub name: Redacted<String>,
    pub password: Redacted<String>,
}

impl ProxyLogin {
    /// `name:password` as an address holds it, or the name alone.
    fn of(written: &str) -> Self {
        let (name, password) = written.split_once(':').unwrap_or((written, ""));
        let read = |text: &str| Redacted::new(percent_decode(text).unwrap_or_else(|| text.to_owned()));
        Self { name: read(name), password: read(password) }
    }
}

impl ProxyServer {
    /// The server at `place`, which is `host:port` or `host`. One nobody can reach is not left out: a name with
    /// a space in it, or the port 0.
    fn at(kind: ProxyKind, place: &str) -> Option<Self> {
        let (host, port) = match place.strip_prefix('[') {
            Some(rest) => {
                let (address, port) = rest.split_once(']')?;
                address.parse::<Ipv6Addr>().ok()?;
                (address, port)
            }
            None => {
                let (host, port) = place.split_at(place.find(':').unwrap_or(place.len()));
                let is_name = !host.is_empty() && !host.contains(['/', '@', ']']);
                (is_name.then_some(host)?, port)
            }
        };
        let port = match (port, kind) {
            ("", ProxyKind::Http) => 80,
            ("", ProxyKind::Https) => HTTPS_PORT,
            ("", ProxyKind::Socks4 | ProxyKind::Socks5) => 1080,
            (port, _) => port.strip_prefix(':')?.parse().ok()?,
        };
        Some(Self { kind, host: host.to_owned(), port, login: None })
    }

    /// The server a variable names, as the programs of the user read it: with the name and the password in its
    /// address, whatever is in them, and without the path nobody asks a proxy for.
    pub(crate) fn of_url(url: &str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://").unwrap_or(("http", url));
        let (login, place) = rest.rsplit_once('@').map_or((None, rest), |(login, place)| (Some(login), place));
        let place = place.split(['/', '?', '#']).next().unwrap_or_default();
        let kind = match scheme.to_ascii_lowercase().as_str() {
            "http" => ProxyKind::Http,
            "https" => ProxyKind::Https,
            "socks4" => ProxyKind::Socks4,
            // The proxy looks the names up either way.
            "socks" | "socks5" | "socks5h" => ProxyKind::Socks5,
            _ => return None,
        };
        Some(Self { login: login.map(ProxyLogin::of), ..Self::at(kind, place)? })
    }

    /// Its address for a program that speaks HTTP with it. The settings it is from hold no login.
    fn url(&self) -> Option<String> {
        let scheme = match self.kind {
            ProxyKind::Http => "http",
            ProxyKind::Https => "https",
            ProxyKind::Socks4 | ProxyKind::Socks5 => return None,
        };
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        Some(format!("{scheme}://{host}:{}", self.port))
    }
}

/// What a script returned, in the words the browser engine takes and `HTTP`, which others take as well. Those it
/// does not know are passed over; where nothing is left, the destination is reached directly.
pub(super) fn routes_of_script(said: &str) -> Vec<Route> {
    let route = |entry: &str| {
        let (word, place) = entry.trim().split_once(' ').unwrap_or((entry.trim(), ""));
        let kind = match word.to_ascii_uppercase().as_str() {
            "DIRECT" => return Some(Route::Direct),
            "PROXY" | "HTTP" => ProxyKind::Http,
            "HTTPS" => ProxyKind::Https,
            "SOCKS" | "SOCKS4" => ProxyKind::Socks4,
            "SOCKS5" => ProxyKind::Socks5,
            _ => return None,
        };
        ProxyServer::at(kind, place.trim()).map(Route::Through)
    };
    let routes: Vec<_> = said.split(';').filter_map(route).collect();
    if routes.is_empty() { vec![Route::Direct] } else { routes }
}

/// This computer and the wire it hangs on are no proxy's to reach, whatever is set up.
fn is_near(host: &EgressHost) -> bool {
    match host {
        EgressHost::Name(name) => name == "localhost" || name.ends_with(".localhost"),
        EgressHost::Ipv4(address) => address.is_loopback() || address.is_link_local(),
        EgressHost::Ipv6(address) => address.is_loopback() || address.is_unicast_link_local(),
    }
}

/// How a list names hosts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Naming {
    /// `NO_PROXY`: a domain with everything in it.
    Domains,
    /// The settings of macOS: a host, or a pattern with `*`.
    Patterns,
}

/// Whether `rule` of what is reached without a proxy names `target`.
fn excepts(rule: &str, naming: Naming, target: &EgressTarget) -> bool {
    let rule = rule.trim().to_ascii_lowercase();
    let (host, address) = match &target.host {
        EgressHost::Name(name) => (name.clone(), None),
        EgressHost::Ipv4(address) => (address.to_string(), Some(IpAddr::V4(*address))),
        EgressHost::Ipv6(address) => (address.to_string(), Some(IpAddr::V6(*address))),
    };
    if rule == "<local>" {
        return address.is_none() && !host.contains('.');
    }
    let as_address = |text: &str| text.trim_matches(['[', ']']).parse::<IpAddr>().ok();
    if let Some((network, length)) = rule.split_once('/') {
        let both = address.zip(as_address(network));
        return both
            .is_some_and(|(address, network)| length.parse().is_ok_and(|length| lies_in(address, network, length)));
    }
    if let Some(named) = as_address(&rule) {
        return address == Some(named);
    }
    let (pattern, port) = rule.split_once(':').map_or((rule.as_str(), None), |(host, port)| (host, Some(port)));
    if pattern.is_empty() || port.is_some_and(|port| port.parse() != Ok(target.port)) {
        return false;
    }
    let below = |domain: &str| host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.'));
    match (naming, pattern.strip_prefix('.')) {
        (Naming::Patterns, None) => fits(pattern, &host),
        (Naming::Patterns, Some(domain)) => below(domain),
        (Naming::Domains, _) => {
            let domain = pattern.trim_start_matches(['*', '.']);
            domain.is_empty() || host == domain || below(domain)
        }
    }
}

/// Whether the first `length` bits of both addresses are the same.
fn lies_in(address: IpAddr, network: IpAddr, length: u32) -> bool {
    let (apart, bits) = match (address, network) {
        (IpAddr::V4(address), IpAddr::V4(network)) => (u128::from(u32::from(address) ^ u32::from(network)), 32),
        (IpAddr::V6(address), IpAddr::V6(network)) => (u128::from(address) ^ u128::from(network), 128),
        _ => return false,
    };
    length <= bits && apart.checked_shr(bits - length).unwrap_or(0) == 0
}

/// Whether `name` is what `pattern` says, in which `*` stands for anything.
fn fits(pattern: &str, name: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else { return pattern == name };
    let Some(mut left) = name.strip_prefix(start) else { return false };
    let (between, end) = rest.rsplit_once('*').unwrap_or(("", rest));
    for part in between.split('*') {
        let Some((_, after)) = left.split_once(part) else { return false };
        left = after;
    }
    left.ends_with(end)
}

/// The settings of the network in force on macOS.
#[derive(Debug, Default, PartialEq, Eq)]
struct Settings {
    /// Where the scripts are that name a proxy for each address, in the order they are looked for.
    scripts: Vec<String>,
    http: Option<ProxyServer>,
    https: Option<ProxyServer>,
    socks: Option<ProxyServer>,
    exceptions: Vec<String>,
}

impl Settings {
    /// What `scutil --proxy` prints: one `name : value` in a line, the exceptions numbered from 0, and what
    /// counts for one interface alone in a dictionary of its own.
    fn of(printed: &str) -> Self {
        let (mut settings, mut exceptions) = (BTreeMap::new(), Vec::new());
        let mut within: Vec<&str> = Vec::new();
        for line in printed.lines().map(str::trim) {
            let (name, value) = line.split_once(" : ").unwrap_or(("", line));
            match within.as_slice() {
                _ if line == "}" => drop(within.pop()),
                _ if line.ends_with('{') => within.push(name),
                [_] => drop(settings.insert(name, value)),
                [_, "ExceptionsList"] => exceptions.push(value.to_owned()),
                _ => {}
            }
        }
        let is_on = |name: &str| settings.get(name) == Some(&"1");
        let server = |of: &str, kind| {
            let place = |part: &str| settings.get(format!("{of}{part}").as_str()).copied();
            let host = place("Proxy").filter(|_| is_on(&format!("{of}Enable")))?;
            let host = if host.contains(':') { format!("[{host}]") } else { host.to_owned() };
            ProxyServer::at(kind, &format!("{host}:{}", place("Port")?))
        };
        if is_on("ExcludeSimpleHostnames") {
            exceptions.push(String::from("<local>"));
        }
        let discovered = is_on("ProxyAutoDiscoveryEnable").then_some(DISCOVERED_SCRIPT);
        let named = settings.get("ProxyAutoConfigURLString").filter(|_| is_on("ProxyAutoConfigEnable"));
        Self {
            scripts: discovered.into_iter().chain(named.copied()).map(str::to_owned).collect(),
            http: server("HTTP", ProxyKind::Http),
            https: server("HTTPS", ProxyKind::Http),
            socks: server("SOCKS", ProxyKind::Socks5),
            exceptions,
        }
    }

    /// The hosts that are reached without the proxy, as `NO_PROXY` names them: a domain with everything in it
    /// as `.local`, and no word for every plain name.
    fn bypass(&self) -> Vec<String> {
        let named = self.exceptions.iter().filter(|host| *host != "<local>");
        named.map(|host| host.trim_start_matches('*').to_owned()).filter(|host| !host.is_empty()).collect()
    }
}

/// The address of `target` as a script is asked about it.
fn address(target: &EgressTarget) -> String {
    let authority = target.authority();
    format!("https://{}/", authority.strip_suffix(":443").unwrap_or(&authority))
}

/// The ways of the user into the network.
#[derive(Default)]
pub(crate) struct UserRoutes {
    /// Says the settings that count whatever is set up on this computer, as `scutil --proxy` prints them. For tests.
    played: Option<Box<dyn Fn() -> Option<String> + Send + Sync>>,
    /// What is set up on this computer, as it was read last.
    printed: Mutex<Option<(Instant, String)>>,
    scripts: ProxyScripts,
}

impl UserRoutes {
    pub(crate) fn of_this_computer() -> Arc<Self> {
        Arc::clone(&THIS_COMPUTER)
    }

    #[cfg(test)]
    pub(crate) fn fixed(printed: String) -> Arc<Self> {
        Self::played(move || Some(printed.clone()))
    }

    #[cfg(test)]
    pub(crate) fn played(says: impl Fn() -> Option<String> + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self { played: Some(Box::new(says)), ..Self::default() })
    }

    /// The ways to `target` as the user has set them up now, in the order they are tried: with the variables
    /// a terminal of theirs has, else with the settings of macOS.
    pub(crate) fn to(&self, target: &EgressTarget, within: Duration) -> Result<Vec<Route>, ProxyUnread> {
        if is_near(&target.host) {
            return Ok(vec![Route::Direct]);
        }
        if let Some(proxy) = of_variables(variable).filter(|_| self.played.is_none()) {
            return Ok(vec![way_past(&proxy, target)]);
        }
        let until = Instant::now() + within;
        let settings = self.settings(within)?;
        Ok(self.set_up(&settings, target, until.saturating_duration_since(Instant::now())))
    }

    /// What `settings` say: a script of the network, or else the proxy for encrypted connections, SOCKS where
    /// there is none, and no proxy at all.
    fn set_up(&self, settings: &Settings, target: &EgressTarget, within: Duration) -> Vec<Route> {
        if settings.exceptions.iter().any(|rule| excepts(rule, Naming::Patterns, target)) {
            return vec![Route::Direct];
        }
        let is_scripted = !settings.scripts.is_empty();
        let said = is_scripted.then(|| self.scripts.ask(&settings.scripts, &address(target), within)).flatten();
        said.unwrap_or_else(|| {
            let server = settings.https.clone().or_else(|| settings.socks.clone());
            vec![server.map_or(Route::Direct, Route::Through)]
        })
    }

    /// The one proxy a program can be told.
    fn for_programs(&self) -> Result<Option<UserProxy>, ProxyUnread> {
        let settings = self.settings(SETTINGS_WITHIN)?;
        let scripted = USUAL_HOSTS.iter().filter(|_| !settings.scripts.is_empty()).flat_map(|host| {
            let host = EgressHost::Name((*host).to_owned());
            self.set_up(&settings, &EgressTarget { host, port: HTTPS_PORT }, USUAL_WITHIN)
        });
        let scripted = scripted.filter_map(|route| match route {
            Route::Through(server) => server.url(),
            Route::Direct => None,
        });
        let set_up = [&settings.https, &settings.http].into_iter().flatten().filter_map(ProxyServer::url);
        let url = if settings.scripts.is_empty() { set_up.into_iter().next() } else { scripted.into_iter().next() };
        Ok(url.map(|url| UserProxy { url: Redacted::new(url), bypass: settings.bypass() }))
    }

    /// Those in force now. As long as macOS never said any it is asked again, for as long as `within`.
    fn settings(&self, within: Duration) -> Result<Settings, ProxyUnread> {
        let until = Instant::now() + within;
        loop {
            if let Some(printed) = self.said() {
                return Ok(Settings::of(&printed));
            }
            if Instant::now() + SETTINGS_AGAIN >= until {
                return Err(ProxyUnread);
            }
            thread::sleep(SETTINGS_AGAIN);
        }
    }

    fn said(&self) -> Option<String> {
        let mut printed = self.printed.lock().unwrap_or_else(PoisonError::into_inner);
        if printed.as_ref().is_none_or(|(at, _)| at.elapsed() >= SETTINGS_KEPT) {
            // Where macOS does not say it this time, what it said before is as good as it gets.
            let now = self.played.as_ref().map_or_else(print_settings, |says| says());
            *printed = now.map(|now| (Instant::now(), now)).or_else(|| printed.take());
        }
        printed.as_ref().map(|(_, printed)| printed.clone())
    }
}

/// The way to `target` with the proxy the variables name. What is no address of a proxy names none, as in the
/// released client, whose browser engine answers `DIRECT` for it (`resolveEgressRoutes` over Electron 42.3.3).
fn way_past(proxy: &UserProxy, target: &EgressTarget) -> Route {
    let mut excepted = proxy.bypass.iter().map(String::as_str).chain(["<local>"]);
    if excepted.any(|rule| excepts(rule, Naming::Domains, target)) {
        return Route::Direct;
    }
    ProxyServer::of_url(proxy.url.expose_secret()).map_or(Route::Direct, Route::Through)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::network::test_server::{Reply, TestServer};

    /// `scutil --proxy` of macOS 26.3.1 on 2026-12-24, with the proxy of the system settings switched on.
    const PRINTED: &str = "<dictionary> {
  ExceptionsList : <array> {
    0 : 127.0.0.1
    1 : 192.168.0.0/16
    2 : 10.0.0.0/8
    3 : 172.16.0.0/12
    4 : localhost
    5 : *.local
    6 : *.crashlytics.com
    7 : <local>
  }
  FTPPassive : 1
  HTTPEnable : 1
  HTTPPort : 7897
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7897
  HTTPSProxy : 127.0.0.1
  ProxyAutoConfigEnable : 0
  SOCKSEnable : 1
  SOCKSPort : 7897
  SOCKSProxy : 127.0.0.1
}
";

    fn shown(proxy: Option<UserProxy>) -> Option<(String, Vec<String>)> {
        proxy.map(|proxy| (proxy.url.expose_secret().clone(), proxy.bypass))
    }

    fn target(host: &str, port: u16) -> EgressTarget {
        EgressTarget { host: crate::proxy::parse_host(host).unwrap(), port }
    }

    fn through(kind: ProxyKind, host: &str, port: u16) -> Route {
        Route::Through(ProxyServer { kind, host: host.to_owned(), port, login: None })
    }

    /// Where the settings `printed` lead to `host`.
    fn way(printed: &str, host: &str) -> Vec<Route> {
        UserRoutes::fixed(printed.to_owned()).to(&target(host, 443), Duration::from_secs(10)).unwrap()
    }

    #[test]
    fn the_settings_of_macos_name_the_proxy_and_what_is_reached_without_it() {
        let bypass =
            ["127.0.0.1", "192.168.0.0/16", "10.0.0.0/8", "172.16.0.0/12", "localhost", ".local", ".crashlytics.com"];
        let bypass = bypass.map(str::to_owned).to_vec();
        let of_settings = |printed: &str| UserRoutes::fixed(printed.to_owned()).for_programs().unwrap();
        assert_eq!(shown(of_settings(PRINTED)), Some((String::from("http://127.0.0.1:7897"), bypass.clone())));
        let switched_off =
            PRINTED.replace("HTTPSEnable : 1", "HTTPSEnable : 0").replace("HTTPPort : 7897", "HTTPPort : 8080");
        assert_eq!(shown(of_settings(&switched_off)), Some((String::from("http://127.0.0.1:8080"), bypass)));
        assert_eq!(of_settings(&switched_off.replace("HTTPEnable : 1", "HTTPEnable : 0")), None, "SOCKS alone");
        assert_eq!(of_settings("<dictionary> {\n}\n"), None);
    }

    /// Each answer is the one the browser engine of the released client gave with these settings.
    #[test]
    fn the_settings_of_macos_lead_where_the_released_client_goes() {
        let proxied = [through(ProxyKind::Http, "127.0.0.1", 7897)];
        for host in ["api.example.com", "crashlytics.com", "198.18.0.4", "11.0.0.1"] {
            assert_eq!(way(PRINTED, host), proxied, "{host}");
        }
        let near = ["127.0.0.1", "127.9.9.9", "localhost", "sub.localhost", "[::1]", "169.254.1.1", "[fe80::1]"];
        let excepted = ["x.local", "a.crashlytics.com", "plain", "10.1.2.3", "192.168.1.4", "172.20.0.1"];
        for host in near.into_iter().chain(excepted) {
            assert_eq!(way(PRINTED, host), [Route::Direct], "{host}");
        }
        let without_https = PRINTED.replace("HTTPSEnable : 1", "HTTPSEnable : 0");
        assert_eq!(way(&without_https, "api.example.com"), [through(ProxyKind::Socks5, "127.0.0.1", 7897)]);
        let plain_only = without_https.replace("SOCKSEnable : 1", "SOCKSEnable : 0");
        assert_eq!(way(&plain_only, "api.example.com"), [Route::Direct], "that proxy is for unencrypted ones");
    }

    #[test]
    fn an_exception_is_a_host_a_pattern_a_network_or_a_domain() {
        let named = |rule: &str, host: &str| excepts(rule, Naming::Patterns, &target(host, 443));
        for (rule, host) in [
            ("Git.Example.com", "git.example.com"),
            ("*.example.com", "a.b.example.com"),
            (".example.com", "a.example.com"),
            ("192.168.*", "192.168.7.1"),
            ("*corp*", "git.corp.example"),
            ("*", "8.8.8.8"),
            ("example.com:443", "example.com"),
            ("fd00::/8", "[fd12::1]"),
            ("[2606:4700::1]", "[2606:4700::1]"),
        ] {
            assert!(named(rule, host), "{rule} {host}");
        }
        for (rule, host) in [
            ("example.com", "a.example.com"),
            ("*.example.com", "example.com"),
            ("example.com:8443", "example.com"),
            ("10.0.0.0/8", "11.0.0.1"),
            ("10.0.0.0/8", "ten.example.com"),
            ("10.0.0.0/99", "10.0.0.1"),
            ("0.0.0.0/0", "[2606:4700::1]"),
            ("<local>", "[2606:4700::1]"),
            ("", "example.com"),
        ] {
            assert!(!named(rule, host), "{rule} {host}");
        }
        let without = |rule: &str, host: &str| excepts(rule, Naming::Domains, &target(host, 443));
        for rule in ["example.com", ".example.com", "*.example.com", "*"] {
            assert!(without(rule, "example.com") && without(rule, "a.example.com"), "{rule}");
        }
        assert!(!without("example.com", "notexample.com"));
    }

    /// The answers of a script and the addresses of variables the browser engine of the released client was
    /// given, and what it made of them.
    #[test]
    fn a_script_and_a_variable_say_what_they_said_to_the_released_client() {
        let http = |host: &str, port| through(ProxyKind::Http, host, port);
        for (said, routes) in [
            ("DIRECT", vec![Route::Direct]),
            ("PROXY a.test:8080; DIRECT", vec![http("a.test", 8080), Route::Direct]),
            ("HTTPS a.test:8443", vec![through(ProxyKind::Https, "a.test", 8443)]),
            ("SOCKS a.test:1080", vec![through(ProxyKind::Socks4, "a.test", 1080)]),
            (
                "SOCKS5 a.test; SOCKS4 b.test:1081",
                vec![through(ProxyKind::Socks5, "a.test", 1080), through(ProxyKind::Socks4, "b.test", 1081)],
            ),
            ("PROXY [::1]:99", vec![http("::1", 99)]),
            ("PROXY a.test", vec![http("a.test", 80)]),
            ("nonsense; PROXY b.test:1", vec![http("b.test", 1)]),
            ("proxy a.test:1;socks5 b.test:2", vec![http("a.test", 1), through(ProxyKind::Socks5, "b.test", 2)]),
            ("PROXY  a.test:3 ;", vec![http("a.test", 3)]),
            ("QUIC a.test:3; DIRECT", vec![Route::Direct]),
            ("HTTP a.test:8080", vec![http("a.test", 8080)]),
            ("PROXY a.test:0", vec![http("a.test", 0)]),
        ] {
            assert_eq!(routes_of_script(said), routes, "{said}");
        }
        for said in ["", "nonsense", "null", "PROXY a.test:70000", "PROXY u:p@a.test:1"] {
            assert_eq!(routes_of_script(said), [Route::Direct], "{said}");
        }
        for url in ["p.test:1", "http://p.test:1"] {
            assert_eq!(past(url), http("p.test", 1));
        }
        assert_eq!(past("socks5://p.test:1"), through(ProxyKind::Socks5, "p.test", 1));
        assert_eq!(past("socks4://p.test:1"), through(ProxyKind::Socks4, "p.test", 1));
        // Nobody can have such a name or such a port: the proxy is not reached, and is not gone around.
        assert_eq!(past("a b:80"), http("a b", 80));
        assert_eq!(past("p.test:0"), http("p.test", 0));
        for url in ["nonsense://p.test:1", "http://p.test:70000", "http://p.test:abc", "http://:80", "direct://"] {
            assert_eq!(past(url), Route::Direct, "{url}");
        }
    }

    fn past(url: &str) -> Route {
        let proxy = UserProxy { url: Redacted::new(url.to_owned()), bypass: Vec::new() };
        way_past(&proxy, &target("a.example.com", 443))
    }

    /// The browser engine of the released client passed these over and went directly, past the proxy the user
    /// had set up. Every other program of the user understands them.
    #[test]
    fn a_proxy_is_understood_however_its_address_is_written() {
        for (url, kind, host) in [
            ("http://p.test:1/", ProxyKind::Http, "p.test"),
            ("p.test:1/", ProxyKind::Http, "p.test"),
            ("socks5h://p.test:1", ProxyKind::Socks5, "p.test"),
            ("SOCKS5H://p.test:1/", ProxyKind::Socks5, "p.test"),
            ("http://u:w@p.test:1", ProxyKind::Http, "p.test"),
            ("u:w@p.test:1", ProxyKind::Http, "p.test"),
            ("https://u@[::1]:1/", ProxyKind::Https, "::1"),
            ("http://u:a/b#c@p.test:1/", ProxyKind::Http, "p.test"),
        ] {
            let Route::Through(server) = past(url) else { panic!("{url} is gone around") };
            assert_eq!((server.kind, server.host.as_str(), server.port), (kind, host, 1), "{url}");
            assert!(!format!("{server:?}").contains("a/b"), "{server:?}");
        }
    }

    #[test]
    fn a_script_of_the_network_decides_for_each_address() {
        const SCRIPT: &str = "function FindProxyForURL(url, host) {
            if (typeof ObjC !== 'undefined' || typeof Application !== 'undefined') return 'PROXY open.test:1';
            if (host == 'broken.example.com') throw 'x';
            if (dnsDomainIs(host, '.corp.example')) return 'DIRECT';
            if (shExpMatch(url, 'https://port.example.com:8443/*')) return 'PROXY p.test:2; SOCKS5 [::1]:3; DIRECT';
            return 'HTTPS p.test:1;' + Array(40).join('nonsense, ') + ';PROXY q.test';
        }";
        let settings = |port: u16| {
            format!(
                "<dictionary> {{\n  ProxyAutoConfigEnable : 1\n  ProxyAutoConfigURLString : \
                 http://127.0.0.1:{port}/proxy.pac\n  SOCKSEnable : 1\n  SOCKSPort : 9\n  SOCKSProxy : s.test\n}}\n"
            )
        };
        let within = Duration::from_secs(10);
        let server = TestServer::start(vec![Reply::Status(200, SCRIPT)]);
        let routes = UserRoutes::fixed(settings(server.port));
        let to = |host: &str, port| routes.to(&target(host, port), within).unwrap();
        let usual = [through(ProxyKind::Https, "p.test", 1), through(ProxyKind::Http, "q.test", 80)];
        assert_eq!(to("api.example.com", 443), usual, "all it says, and nothing of this computer is in its reach");
        assert_eq!(to("api.example.com", 443), usual);
        assert_eq!(to("git.corp.example", 443), [Route::Direct]);
        assert_eq!(to("broken.example.com", 443), [Route::Direct]);
        let at_port = [through(ProxyKind::Http, "p.test", 2), through(ProxyKind::Socks5, "::1", 3), Route::Direct];
        assert_eq!(to("port.example.com", 8443), at_port);
        assert_eq!(routes.for_programs().unwrap().unwrap().url.expose_secret(), "https://p.test:1");
        let fetched = server.drain();
        let fetched: Vec<_> = fetched.iter().map(|request| request.request_line()).collect();
        assert_eq!(fetched, ["GET /proxy.pac HTTP/1.1"]);

        // One that is not to be had, or is none, leaves what is set up beside it.
        let manual = [through(ProxyKind::Socks5, "s.test", 9)];
        for reply in [Reply::Status(404, SCRIPT), Reply::Status(200, "function {"), Reply::Close] {
            let server = TestServer::start(vec![reply]);
            let to = UserRoutes::fixed(settings(server.port)).to(&target("api.example.com", 443), within).unwrap();
            assert_eq!(to, manual);
        }
    }

    /// Nobody waits for more than the next answer of macOS: that it did not say it once is not remembered. Without a
    /// proxy the way is then the direct one, in the same request or else in the next.
    #[test]
    fn settings_that_could_not_be_read_once_are_read_again_at_once() {
        const NO_PROXY: &str = "<dictionary> {\n  HTTPEnable : 0\n  HTTPSEnable : 0\n  SOCKSEnable : 0\n}\n";
        let failing_first = || {
            let asked = std::sync::atomic::AtomicUsize::new(0);
            let says =
                move || (asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0).then(|| NO_PROXY.to_owned());
            UserRoutes::played(says)
        };
        let to = |routes: &UserRoutes, within| routes.to(&target("api.example.com", 443), within);
        let in_the_same = to(&failing_first(), Duration::from_secs(10));
        let routes = failing_first();
        let gave_up = to(&routes, Duration::ZERO);
        let in_the_next = to(&routes, Duration::ZERO);
        let direct = || Ok(vec![Route::Direct]);
        assert_eq!((in_the_same, gave_up, in_the_next), (direct(), Err(ProxyUnread), direct()));
    }

    #[test]
    fn a_proxy_of_the_variables_comes_before_that_of_the_settings() {
        let of = |set: &[(&str, &str)]| {
            shown(of_variables(|name| {
                set.iter().find(|(known, _)| *known == name).map(|(_, value)| (*value).to_owned())
            }))
        };
        let proxy =
            |url: &str, bypass: &[&str]| Some((url.to_owned(), bypass.iter().map(|host| (*host).to_owned()).collect()));
        let clash = [("http_proxy", "http://h:1"), ("https_proxy", "http://s:2"), ("all_proxy", "socks5://a:3")];
        assert_eq!(of(&clash), proxy("http://s:2", &[]));
        assert_eq!(
            of(&[("HTTP_PROXY", "http://h:1"), ("no_proxy", "intranet.example, .corp")]),
            proxy("http://h:1", &["intranet.example", ".corp"])
        );
        assert_eq!(of(&[("HTTPS_PROXY", " "), ("NO_PROXY", "x")]), None);
    }
}
