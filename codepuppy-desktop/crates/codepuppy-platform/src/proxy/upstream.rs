//! How a policy proxy goes on from here: through the proxy of the user where they have set one up, and
//! directly where they have not, as the released client does (`dialEgressUpstream`).

use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{
    DialFailure, DialScope, DirectDialer, EgressDialer, EgressHost, EgressTarget, MAX_REQUEST_HEAD_BYTES, connect_any,
    is_fake_ip, is_own_port, names_of_the_system, resolve, timed_out,
};
use crate::crypto::encode_base64;
use crate::network::user_proxy::{ProxyKind, ProxyLogin, ProxyServer, Route, UserRoutes};

/// Reaches a destination the way the user has set up on this computer. A proxy that is set up and does not
/// answer is not gone around.
pub struct UserProxyDialer {
    routes: Arc<UserRoutes>,
    direct: DirectDialer,
}

impl Default for UserProxyDialer {
    fn default() -> Self {
        Self { routes: UserRoutes::of_this_computer(), direct: DirectDialer::default() }
    }
}

impl EgressDialer for UserProxyDialer {
    fn dial(&self, target: &EgressTarget, scope: DialScope, within: Duration) -> Result<TcpStream, DialFailure> {
        if scope == DialScope::OwnLoopback {
            return self.direct.dial(target, scope, within);
        }
        if target.host.is_this_computer() {
            return Err(DialFailure::NonPublic);
        }
        let deadline = Instant::now() + within;
        let left = || deadline.saturating_duration_since(Instant::now());
        // Whoever owns the name chooses its addresses: the proxy gets those that were looked at.
        let looked_at = match scope {
            DialScope::PublicOnly => Some(self.direct.addresses_of(target, scope, left())?),
            DialScope::Approved { .. } => match self.direct.addresses_of(target, scope, left() / 3) {
                Ok(addresses) => Some(addresses),
                // Only a proxy may know it.
                Err(DialFailure::Unresolved | DialFailure::TimedOut) => None,
                Err(failure) => return Err(failure),
            },
            DialScope::OwnLoopback | DialScope::Authorized => None,
        };
        // The user allowed the name itself, and a proxy of theirs may be there because it is not found here, or
        // found wrong.
        let is_by_name = matches!(scope, DialScope::Approved { .. });
        let routes = self.routes.to(target, left());
        let mut failure = DialFailure::ProxyUnreachable;
        for (index, route) in routes.iter().enumerate() {
            let share = left() / u32::try_from(routes.len() - index).unwrap_or(u32::MAX);
            let until = Instant::now() + share;
            let reached = match (route, &looked_at) {
                (Route::Direct, None) => self.direct.dial(target, scope, share),
                (Route::Direct, Some(addresses)) => connect_any(addresses, until),
                (Route::Through(server), None) if is_by_name && server.kind == ProxyKind::Socks4 => {
                    // That one is told addresses alone.
                    Err(DialFailure::Unresolved)
                }
                (Route::Through(server), _) => {
                    let pinned = looked_at.as_deref().filter(|_| !is_by_name || server.kind == ProxyKind::Socks4);
                    through(server, target, pinned, until)
                }
            };
            match reached {
                Ok(stream) => return Ok(stream),
                Err(failed) => failure = failed,
            }
        }
        Err(failure)
    }
}

/// Has `server` connect to `target`, at one of the addresses that were `looked_at` if any were. Where all of
/// them stand for a name that a proxy knows, the proxy gets the name.
fn through(
    server: &ProxyServer,
    target: &EgressTarget,
    looked_at: Option<&[SocketAddr]>,
    until: Instant,
) -> Result<TcpStream, DialFailure> {
    let real = |address: &&SocketAddr| server.kind == ProxyKind::Socks4 || !is_fake_ip(address.ip());
    let at = |address: &SocketAddr| {
        let host = match address.ip() {
            IpAddr::V4(address) => EgressHost::Ipv4(address),
            IpAddr::V6(address) => EgressHost::Ipv6(address),
        };
        EgressTarget { host, port: target.port }
    };
    let mut asked: Vec<_> = looked_at.unwrap_or_default().iter().filter(real).map(at).collect();
    if asked.is_empty() {
        asked.push(target.clone());
    }
    let mut failure = DialFailure::ProxyUnreachable;
    for target in asked {
        let stream = reach(server, until)?;
        match ask(&stream, server, &target, until) {
            Ok(()) => {
                let unlimited = stream.set_read_timeout(None).and_then(|()| stream.set_write_timeout(None));
                return unlimited.map(|()| stream).map_err(|_| DialFailure::ProxyUnreachable);
            }
            Err(failed) => failure = failed,
        }
    }
    Err(failure)
}

/// A connection to `server` itself, which must not be one of our own: it would ask us again.
fn reach(server: &ProxyServer, until: Instant) -> Result<TcpStream, DialFailure> {
    let left = until.saturating_duration_since(Instant::now());
    let unreachable = |failure| match failure {
        DialFailure::TimedOut => DialFailure::TimedOut,
        _ => DialFailure::ProxyUnreachable,
    };
    let addresses = resolve(names_of_the_system, &server.host, server.port, left).map_err(unreachable)?;
    if is_own_port(server.port) && addresses.iter().any(|address| address.ip().is_loopback()) {
        return Err(DialFailure::ProxyLoop);
    }
    connect_any(&addresses, until).map_err(unreachable)
}

fn ask(stream: &TcpStream, server: &ProxyServer, target: &EgressTarget, until: Instant) -> Result<(), DialFailure> {
    let (link, login) = (Link { stream, until }, server.login.as_ref());
    match server.kind {
        ProxyKind::Http => ask_http(&link, login, target),
        ProxyKind::Https => Err(DialFailure::ProxyUnsupported),
        ProxyKind::Socks4 => ask_socks4(&link, login, target),
        ProxyKind::Socks5 => ask_socks5(&link, login, target),
    }
}

/// `CONNECT` of RFC 9110, section 9.3.6, with the login as Basic. What comes after the answer's head is the
/// destination's.
fn ask_http(link: &Link<'_>, login: Option<&ProxyLogin>, target: &EgressTarget) -> Result<(), DialFailure> {
    let authority = target.authority();
    let shown = login.map(|ProxyLogin { name, password }| {
        let both = format!("{}:{}", name.expose_secret(), password.expose_secret());
        format!("Proxy-Authorization: Basic {}\r\n", encode_base64(both.as_bytes()))
    });
    let shown = shown.unwrap_or_default();
    link.send(format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n{shown}\r\n").as_bytes())?;
    let head = link.head()?;
    let status = head.split(|byte| *byte == b' ').nth(1).unwrap_or_default();
    match status.get(..3) {
        Some(b"200") => Ok(()),
        Some(b"407") => Err(DialFailure::ProxyLogin),
        _ => Err(DialFailure::ProxyRefused),
    }
}

/// SOCKS 4, which knows addresses of IPv4 alone: a name is looked up here. Of a login it has the name.
fn ask_socks4(link: &Link<'_>, login: Option<&ProxyLogin>, target: &EgressTarget) -> Result<(), DialFailure> {
    let address = match &target.host {
        EgressHost::Ipv4(address) => *address,
        EgressHost::Ipv6(_) => return Err(DialFailure::ProxyRefused),
        EgressHost::Name(name) => {
            let found = resolve(names_of_the_system, name, target.port, link.left()?)?;
            let v4 = |address: &SocketAddr| match address.ip() {
                IpAddr::V4(address) => Some(address),
                IpAddr::V6(_) => None,
            };
            found.iter().find_map(v4).ok_or(DialFailure::ProxyRefused)?
        }
    };
    let [high, low] = target.port.to_be_bytes();
    let [a, b, c, d] = address.octets();
    let name = login.map(|login| login.name.expose_secret().replace('\0', "")).unwrap_or_default();
    link.send(&[&[4, 1, high, low, a, b, c, d][..], name.as_bytes(), &[0]].concat())?;
    match link.receive::<8>()? {
        [0, 90, ..] => Ok(()),
        [0, 93, ..] => Err(DialFailure::ProxyLogin),
        _ => Err(DialFailure::ProxyRefused),
    }
}

/// SOCKS 5 (RFC 1928), with a name and a password where the proxy wants them (RFC 1929). The proxy looks the name
/// of the destination up.
fn ask_socks5(link: &Link<'_>, login: Option<&ProxyLogin>, target: &EgressTarget) -> Result<(), DialFailure> {
    link.send(if login.is_some() { &[5, 2, 0, 2] } else { &[5, 1, 0] })?;
    match (link.receive()?, login) {
        ([5, 0], _) => {}
        ([5, 2], Some(login)) => {
            let mut shown = vec![1];
            for text in [&login.name, &login.password] {
                let text = text.expose_secret();
                shown.push(u8::try_from(text.len()).map_err(|_| DialFailure::ProxyLogin)?);
                shown.extend(text.as_bytes());
            }
            link.send(&shown)?;
            let [_, refused] = link.receive()?;
            if refused != 0 {
                return Err(DialFailure::ProxyLogin);
            }
        }
        _ => return Err(DialFailure::ProxyLogin),
    }
    let mut request = vec![5, 1, 0];
    match &target.host {
        EgressHost::Ipv4(address) => request.extend([&[1][..], &address.octets()].concat()),
        EgressHost::Ipv6(address) => request.extend([&[4][..], &address.octets()].concat()),
        EgressHost::Name(name) => {
            request.extend([3, u8::try_from(name.len()).map_err(|_| DialFailure::ProxyRefused)?]);
            request.extend(name.as_bytes());
        }
    }
    request.extend(target.port.to_be_bytes());
    link.send(&request)?;
    let [version, reply, _, kind] = link.receive()?;
    if (version, reply) != (5, 0) {
        return Err(DialFailure::ProxyRefused);
    }
    // Where the proxy goes out from, which nobody needs.
    match kind {
        1 => link.receive::<6>().map(drop),
        4 => link.receive::<18>().map(drop),
        3 => {
            let [length] = link.receive()?;
            (0..usize::from(length) + 2).try_for_each(|_| link.receive::<1>().map(drop))
        }
        _ => Err(DialFailure::ProxyRefused),
    }
}

/// The connection to a proxy while it is asked, until `until`.
struct Link<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl Link<'_> {
    fn left(&self) -> Result<Duration, DialFailure> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(DialFailure::TimedOut) } else { Ok(left) }
    }

    fn send(&self, bytes: &[u8]) -> Result<(), DialFailure> {
        self.stream.set_write_timeout(Some(self.left()?)).map_err(said)?;
        (&mut &*self.stream).write_all(bytes).map_err(said)
    }

    fn receive<const COUNT: usize>(&self) -> Result<[u8; COUNT], DialFailure> {
        let mut bytes = [0; COUNT];
        let mut rest = bytes.as_mut_slice();
        while !rest.is_empty() {
            self.stream.set_read_timeout(Some(self.left()?)).map_err(said)?;
            let count = (&mut &*self.stream).read(rest).map_err(said)?;
            if count == 0 {
                return Err(DialFailure::ProxyRefused);
            }
            rest = rest.split_at_mut(count).1;
        }
        Ok(bytes)
    }

    /// The head of an HTTP answer and not a byte more.
    fn head(&self) -> Result<Vec<u8>, DialFailure> {
        let (mut head, mut seen) = (Vec::new(), [0; 1024]);
        while head.len() < MAX_REQUEST_HEAD_BYTES {
            self.stream.set_read_timeout(Some(self.left()?)).map_err(said)?;
            let count = self.stream.peek(&mut seen).map_err(said)?;
            if count == 0 {
                break;
            }
            let before = head.len();
            head.extend_from_slice(&seen[..count]);
            let end = head.windows(4).position(|bytes| bytes == b"\r\n\r\n").map(|at| at + 4);
            head.truncate(end.unwrap_or(head.len()));
            // They have arrived, so none of them is waited for.
            (&mut &*self.stream).read_exact(&mut seen[..head.len() - before]).map_err(said)?;
            if end.is_some() {
                return Ok(head);
            }
        }
        Err(DialFailure::ProxyRefused)
    }
}

/// What a connection to a proxy that broke while it was asked says about it.
#[allow(clippy::needless_pass_by_value)]
fn said(error: io::Error) -> DialFailure {
    if timed_out(&error) { DialFailure::TimedOut } else { DialFailure::ProxyRefused }
}

#[cfg(test)]
impl UserProxyDialer {
    /// With the settings `scutil --proxy` prints as `printed`, whatever is set up on this computer.
    pub(super) fn fixed(printed: &str) -> Self {
        Self::finding(printed, names_of_the_system)
    }

    /// The same, where `names` says what addresses a name has.
    pub(super) fn finding(printed: &str, names: super::Names) -> Self {
        Self { routes: UserRoutes::fixed(printed.to_owned()), direct: DirectDialer { names } }
    }
}

/// Proxies a user may have set up, for the tests of this one.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(super) mod test_proxies {
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    /// The destination's first words, which arrive together with the answer of the proxy.
    pub(crate) const GREETING: &[u8; 13] = b"220 hello\r\n\r\n";
    pub(crate) const LET_THROUGH: &[u8] = b"HTTP/1.1 200 OK\r\nVia: corp\r\n\r\n";
    pub(crate) const SOCKS5_THROUGH: &[u8] = &[5, 0, 0, 3, 3, b'n', b'y', b'c', 0, 9];
    pub(crate) const SOCKS4_THROUGH: &[u8] = &[0, 90, 0, 0, 0, 0, 0, 0];

    /// Notes what it is asked for, says `answer` to all of it, greets as the destination and then says after
    /// whatever it hears.
    pub(crate) struct UserProxyServer {
        pub(crate) port: u16,
        pub(crate) asked: mpsc::Receiver<String>,
    }

    impl UserProxyServer {
        pub(crate) fn start(kind: ProxyKind, answer: &'static [u8]) -> Self {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let (ask, asked) = mpsc::channel();
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let Some(asked) = request(&stream, kind) else { continue };
                    ask.send(asked).ok();
                    let mut heard = [0; 64];
                    if (&stream).write_all(&[answer, GREETING].concat()).is_err() {
                        continue;
                    }
                    while let Ok(count @ 1..) = (&stream).read(&mut heard) {
                        (&stream).write_all(&heard[..count]).ok();
                    }
                }
            });
            Self { port, asked }
        }

        /// The settings that name it as the proxy for encrypted connections.
        pub(crate) fn settings(&self) -> String {
            settings("HTTPS", self.port)
        }
    }

    pub(crate) fn settings(of: &str, port: u16) -> String {
        format!("<dictionary> {{\n  {of}Enable : 1\n  {of}Port : {port}\n  {of}Proxy : 127.0.0.1\n}}\n")
    }

    /// What a client asks a proxy of `kind` for, up to where it waits for the answer.
    fn request(stream: &TcpStream, kind: ProxyKind) -> Option<String> {
        let link = Link { stream, until: Instant::now() + Duration::from_secs(10) };
        let port = |bytes: [u8; 2]| u16::from_be_bytes(bytes);
        match kind {
            ProxyKind::Http | ProxyKind::Https => {
                let head = String::from_utf8(link.head().ok()?).unwrap();
                Some(head.trim_end().replace("\r\n", " | "))
            }
            ProxyKind::Socks4 => {
                let [4, 1, high, low, a, b, c, d, 0] = link.receive().ok()? else { panic!("no request of SOCKS 4") };
                Some(format!("{}:{}", Ipv4Addr::new(a, b, c, d), port([high, low])))
            }
            ProxyKind::Socks5 => {
                assert_eq!(link.receive().ok()?, [5, 1, 0]);
                link.send(&[5, 0]).ok()?;
                let [5, 1, 0, kind] = link.receive().ok()? else { panic!("no request of SOCKS 5") };
                let host = match kind {
                    1 => IpAddr::from(link.receive::<4>().ok()?).to_string(),
                    4 => IpAddr::from(link.receive::<16>().ok()?).to_string(),
                    _ => {
                        let [length] = link.receive().ok()?;
                        let name = (0..length).map(|_| link.receive::<1>().map(|[byte]| char::from(byte)));
                        name.collect::<Result<String, _>>().ok()?
                    }
                };
                Some(format!("{host}:{}", port(link.receive().ok()?)))
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener};

    use super::test_proxies::*;
    use super::*;
    use crate::network::test_server::{Reply, TestServer};
    use crate::proxy::parse_host;

    const LONG: Duration = Duration::from_secs(10);

    fn target(host: &str) -> EgressTarget {
        EgressTarget { host: parse_host(host).unwrap(), port: 443 }
    }

    /// Whether the connection begins with the greeting and carries bytes both ways.
    fn carries(stream: &TcpStream) -> bool {
        let link = Link { stream, until: Instant::now() + LONG };
        link.receive().unwrap() == *GREETING && link.send(b"ping").is_ok() && link.receive() == Ok(*b"ping")
    }

    fn at(kind: ProxyKind, port: u16) -> ProxyServer {
        ProxyServer { kind, host: String::from("127.0.0.1"), port, login: None }
    }

    #[test]
    fn every_kind_of_proxy_is_asked_for_the_destination_in_its_own_words() {
        let until = || Instant::now() + LONG;
        let addresses = |all: &[&str]| all.iter().map(|text| text.parse().unwrap()).collect::<Vec<SocketAddr>>();
        let real = addresses(&["198.18.0.9:443", "1.1.1.1:443"]);
        let fake = addresses(&["198.18.0.9:443", "[2001:2::1]:443"]);
        let http = UserProxyServer::start(ProxyKind::Http, LET_THROUGH);
        let socks5 = UserProxyServer::start(ProxyKind::Socks5, SOCKS5_THROUGH);
        let socks4 = UserProxyServer::start(ProxyKind::Socks4, SOCKS4_THROUGH);
        for (proxy, kind, looked_at, asked) in [
            (&http, ProxyKind::Http, None, "CONNECT git.invalid:443 HTTP/1.1 | Host: git.invalid:443"),
            (&http, ProxyKind::Http, Some(&real), "CONNECT 1.1.1.1:443 HTTP/1.1 | Host: 1.1.1.1:443"),
            (&http, ProxyKind::Http, Some(&fake), "CONNECT git.invalid:443 HTTP/1.1 | Host: git.invalid:443"),
            (&socks5, ProxyKind::Socks5, None, "git.invalid:443"),
            (&socks5, ProxyKind::Socks5, Some(&real), "1.1.1.1:443"),
            (&socks5, ProxyKind::Socks5, Some(&fake), "git.invalid:443"),
            (&socks4, ProxyKind::Socks4, Some(&fake), "198.18.0.9:443"),
        ] {
            let looked_at = looked_at.map(Vec::as_slice);
            let stream = through(&at(kind, proxy.port), &target("git.invalid"), looked_at, until()).unwrap();
            assert_eq!(proxy.asked.recv_timeout(LONG).unwrap(), asked);
            assert!(carries(&stream), "{asked}");
        }
        let v6 = through(&at(ProxyKind::Socks5, socks5.port), &target("[2606:4700::1]"), None, until()).unwrap();
        assert!(carries(&v6));
        assert_eq!(socks5.asked.recv_timeout(LONG).unwrap(), "2606:4700::1:443");
    }

    /// `me:p@ss word` as Basic, and as a proxy of SOCKS 5 is told it (RFC 1929).
    #[test]
    fn a_name_and_a_password_in_the_address_of_a_proxy_open_it() {
        let server = |url: String| ProxyServer::of_url(&url).expect("it is understood");
        let until = || Instant::now() + LONG;
        let http = UserProxyServer::start(ProxyKind::Http, LET_THROUGH);
        let known = server(format!("http://me:p%40ss%20word@127.0.0.1:{}/", http.port));
        assert!(carries(&through(&known, &target("git.invalid"), None, until()).unwrap()));
        let asked = http.asked.recv_timeout(LONG).unwrap();
        assert!(asked.ends_with(" | Proxy-Authorization: Basic bWU6cEBzcyB3b3Jk"), "{asked}");

        // It lets in whoever says the name and the password, and hears nothing else of a program without them.
        let socks5 = |login: bool| {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let served = std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                let link = Link { stream: &stream, until: Instant::now() + LONG };
                let [5, count] = link.receive().unwrap() else { panic!("no greeting of SOCKS 5") };
                let ways: Vec<_> = (0..count).map(|_| link.receive::<1>().unwrap()[0]).collect();
                if !login {
                    link.send(&[5, 255]).unwrap();
                    return (ways, String::new());
                }
                link.send(&[5, 2]).unwrap();
                let text = || {
                    let [length] = link.receive().unwrap();
                    (0..length).map(|_| char::from(link.receive::<1>().unwrap()[0])).collect::<String>()
                };
                assert_eq!(link.receive().unwrap(), [1]);
                let said = format!("{}:{}", text(), text());
                link.send(&[1, 0]).unwrap();
                assert_eq!(link.receive().unwrap(), [5, 1, 0, 1, 8, 8, 8, 8, 1, 187]);
                link.send(&[&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0][..], GREETING].concat()).unwrap();
                link.send(&link.receive::<4>().unwrap()).unwrap();
                (ways, said)
            });
            (port, served)
        };
        let (port, served) = socks5(true);
        let known = server(format!("socks5h://me:p%40ss%20word@127.0.0.1:{port}"));
        assert!(carries(&through(&known, &target("8.8.8.8"), None, until()).unwrap()));
        assert_eq!(served.join().unwrap(), (vec![0, 2], String::from("me:p@ss word")));
        let (port, served) = socks5(false);
        let unknown = server(format!("socks5://127.0.0.1:{port}"));
        let refused = through(&unknown, &target("8.8.8.8"), None, until()).unwrap_err();
        assert_eq!((refused, served.join().unwrap().0), (DialFailure::ProxyLogin, vec![0]));
    }

    #[test]
    fn what_is_set_up_decides_the_way_and_this_computer_needs_none() {
        let proxy = UserProxyServer::start(ProxyKind::Http, LET_THROUGH);
        let dialer = UserProxyDialer::fixed(&proxy.settings());
        let dial = |host: &str, scope| dialer.dial(&target(host), scope, LONG);
        assert!(carries(&dial("git.invalid", DialScope::Authorized).unwrap()));
        assert!(carries(&dial("8.8.8.8", DialScope::PublicOnly).unwrap()));
        assert_eq!(proxy.asked.iter().take(2).filter(|asked| asked.contains("8.8.8.8:443")).count(), 1);
        // What the user set up in their own network is asked for as everything else, and nothing beside it.
        assert!(carries(&dial("10.0.0.8", DialScope::Authorized).unwrap()));
        assert_eq!(proxy.asked.iter().take(1).filter(|asked| asked.contains("10.0.0.8:443")).count(), 1);
        for (host, scope) in [("10.0.0.8", DialScope::PublicOnly), ("127.0.0.1", DialScope::Authorized)] {
            assert_eq!(dial(host, scope).unwrap_err(), DialFailure::NonPublic, "{host}");
        }
        assert_eq!(dial("no-such-name.invalid", DialScope::PublicOnly).unwrap_err(), DialFailure::Unresolved);
        let own = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let own_port = own.local_addr().unwrap().port();
        let own = EgressTarget { host: parse_host("127.0.0.1").unwrap(), port: own_port };
        assert!(dialer.dial(&own, DialScope::OwnLoopback, LONG).is_ok());
        assert!(proxy.asked.try_recv().is_err());
    }

    #[test]
    fn what_the_user_allowed_reaches_a_proxy_by_name_unless_it_leads_where_nobody_was_asked() {
        fn names(name: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
            let address = match name {
                "site.invalid" => Ipv4Addr::new(8, 8, 8, 8),
                "office.invalid" => Ipv4Addr::new(10, 0, 0, 8),
                "rebound.invalid" => Ipv4Addr::LOCALHOST,
                _ => return Err(io::ErrorKind::NotFound.into()),
            };
            Ok(vec![(address, port).into()])
        }
        let [once, there] = [false, true].map(|in_local_network| DialScope::Approved { in_local_network });
        let proxy = UserProxyServer::start(ProxyKind::Http, LET_THROUGH);
        let dialer = UserProxyDialer::finding(&proxy.settings(), names);
        for (host, scope) in [("site.invalid", once), ("known-to-the-proxy.invalid", once), ("office.invalid", there)] {
            assert!(carries(&dialer.dial(&target(host), scope, LONG).unwrap()));
            let asked = proxy.asked.recv_timeout(LONG).unwrap();
            assert!(asked.starts_with(&format!("CONNECT {host}:443 ")), "{asked}");
        }
        for (host, scope, failure) in [
            ("office.invalid", once, DialFailure::LocalNetwork),
            ("rebound.invalid", once, DialFailure::NonPublic),
            ("rebound.invalid", there, DialFailure::NonPublic),
        ] {
            assert_eq!(dialer.dial(&target(host), scope, LONG).unwrap_err(), failure, "{host}");
        }
        assert!(proxy.asked.try_recv().is_err());

        // SOCKS 4 is told addresses alone.
        let proxy = UserProxyServer::start(ProxyKind::Socks4, SOCKS4_THROUGH);
        let script = format!("function FindProxyForURL() {{ return 'SOCKS 127.0.0.1:{}' }}", proxy.port);
        let served = TestServer::start(vec![Reply::Status(200, script.leak())]);
        let settings = format!(
            "<dictionary> {{
  ProxyAutoConfigEnable : 1
  ProxyAutoConfigURLString : {}/x.pac
}}
",
            served.base()
        );
        let dialer = UserProxyDialer::finding(&settings, names);
        assert!(carries(&dialer.dial(&target("site.invalid"), once, LONG).unwrap()));
        assert_eq!(proxy.asked.recv_timeout(LONG).unwrap(), "8.8.8.8:443");
        assert_eq!(dialer.dial(&target("elsewhere.invalid"), once, LONG).unwrap_err(), DialFailure::Unresolved);
    }

    #[test]
    fn a_proxy_that_is_set_up_and_does_not_let_through_is_named_and_not_gone_around() {
        let free = || TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        let dial = |settings: &str, within| {
            UserProxyDialer::fixed(settings).dial(&target("git.invalid"), DialScope::Authorized, within).unwrap_err()
        };
        assert_eq!(dial(&settings("HTTPS", free()), LONG), DialFailure::ProxyUnreachable);
        for (answer, failure) in [
            (
                &b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic\r\n\r\n"[..],
                DialFailure::ProxyLogin,
            ),
            (b"HTTP/1.1 403 No\r\n\r\n", DialFailure::ProxyRefused),
            (b"SSH-2.0-OpenSSH\r\n\r\n", DialFailure::ProxyRefused),
        ] {
            let proxy = UserProxyServer::start(ProxyKind::Http, answer);
            assert_eq!(dial(&proxy.settings(), LONG), failure);
        }
        for (answer, failure) in [
            (&[5, 2, 0, 1, 0, 0, 0, 0, 0, 0][..], DialFailure::ProxyRefused),
            (&[4, 0, 0, 1], DialFailure::ProxyRefused),
        ] {
            let proxy = UserProxyServer::start(ProxyKind::Socks5, answer);
            assert_eq!(dial(&settings("SOCKS", proxy.port), LONG), failure);
        }
        let silent = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let began = Instant::now();
        let silence = settings("HTTPS", silent.local_addr().unwrap().port());
        assert_eq!(dial(&silence, Duration::from_millis(300)), DialFailure::TimedOut);
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn the_next_way_of_a_script_is_tried_when_one_is_closed() {
        let closed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
        let open = UserProxyServer::start(ProxyKind::Socks4, SOCKS4_THROUGH);
        let script = format!(
            "function FindProxyForURL() {{ return 'PROXY 127.0.0.1:{closed}; HTTPS 127.0.0.1:{0}; SOCKS 127.0.0.1:{0}' }}",
            open.port
        );
        let server = TestServer::start(vec![Reply::Status(200, script.leak())]);
        let settings = format!(
            "<dictionary> {{\n  ProxyAutoConfigEnable : 1\n  ProxyAutoConfigURLString : {}/x.pac\n}}\n",
            server.base()
        );
        let stream = UserProxyDialer::fixed(&settings).dial(&target("8.8.8.8"), DialScope::PublicOnly, LONG).unwrap();
        assert!(carries(&stream));
        assert_eq!(open.asked.recv_timeout(LONG).unwrap(), "8.8.8.8:443");
    }
}
