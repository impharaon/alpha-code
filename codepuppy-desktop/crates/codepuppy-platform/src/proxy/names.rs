//! What this computer knows about names: where one leads, who gave it its address, and whether that address is one
//! a proxy made up to carry the connection by the name (the "fake IP" of Clash, Surge and routers that run them).

use std::collections::BTreeSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use super::{DialFailure, LONGEST_NAME, is_this_computer};
use crate::subprocess::{ToolRun, run};
use crate::{HostTarget, host_target};

/// A label nobody uses.
const NOBODY: &str = "nobody-has-this-name";
/// Domains of IANA, for examples: nobody else says where a name below them leads (RFC 2606).
const OF_NOBODY: [&str; 2] = ["example.com", "example.org"];
/// How long names nobody has are waited for: what is not known by then says nothing.
const NOBODY_WITHIN: Duration = Duration::from_secs(1);
/// Tells the way to an address on macOS, in a few milliseconds.
const ROUTE_TOOL: &str = "/sbin/route";
const ROUTE_WITHIN: Duration = Duration::from_secs(1);
const ROUTE_CAP: usize = 16 * 1024;
/// The devices of macOS that hand what they are given to a program: a proxy, or a VPN.
const TUNNELS: [&str; 5] = ["utun", "ipsec", "ppp", "tun", "tap"];
const HOSTS_FILE: &str = if cfg!(windows) { r"C:\Windows\System32\drivers\etc\hosts" } else { "/etc/hosts" };

/// What takes that which this computer sends to an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// A program, through a device of its own: a proxy, or a VPN.
    Tunnel,
    /// The network beside this computer, where the address is.
    Beside,
    /// A router of that network, which passes it on.
    Router,
    /// Nothing does.
    Nowhere,
    /// This system is not asked, or did not say.
    Unknown,
}

/// What this computer knows about names and the ways to addresses. Nothing of it is kept: the user changes networks.
#[derive(Clone, Copy, Debug)]
pub struct Names {
    /// Looks up the addresses of a name.
    pub find: fn(&str, u16) -> io::Result<Vec<SocketAddr>>,
    /// Whether the user gave a name its address themselves.
    pub is_of_the_user: fn(&str) -> bool,
    /// The address of this computer that what goes to another one leaves from; `None` without a way there.
    pub leaves_from: fn(IpAddr) -> Option<IpAddr>,
    /// The way to an address, as it is now.
    pub way_to: fn(IpAddr) -> Way,
}

impl Default for Names {
    fn default() -> Self {
        Self {
            find: |name, port| (name, port).to_socket_addrs().map(Iterator::collect),
            is_of_the_user: |name| std::fs::read_to_string(HOSTS_FILE).is_ok_and(|hosts| is_in_hosts(&hosts, name)),
            leaves_from,
            way_to,
        }
    }
}

impl Names {
    /// Whether `address` is this computer: in every network, or as one of its network devices has it now. What goes
    /// there comes from the same address, or never leaves.
    pub(super) fn leads_here(&self, address: IpAddr) -> bool {
        let address = address.to_canonical();
        let stays = |from: IpAddr| from == address || is_this_computer(from);
        is_this_computer(address) || (self.leaves_from)(address).is_some_and(stays)
    }

    /// Whether `name` may be reached at `set_aside`, the [addresses for measuring](is_set_aside) it leads to now: a
    /// proxy makes its own up from them, and then carries the connection by the name. Where it ends nobody here sees.
    /// The addresses alone say nothing: servers may have them too. So the connection has to leave through the device of
    /// a program, or a router has to be the proxy, which only names that nobody has can show. What they say against it
    /// counts always.
    pub(super) fn are_made_up(&self, name: &str, set_aside: &BTreeSet<IpAddr>, port: u16, until: Instant) -> bool {
        let said = self.names_of_nobody_say(name, set_aside, port, until);
        let ways: Vec<_> = set_aside.iter().map(|address| (self.way_to)(*address)).collect();
        let is_carried =
            || ways.iter().any(|way| matches!(way, Way::Tunnel | Way::Unknown)) && !ways.contains(&Way::Router);
        !ways.contains(&Way::Beside) && said.unwrap_or_else(is_carried)
    }

    /// What two names that nobody has say about it: one the owner of `name` has no say about, and one below `name`,
    /// which a proxy leaves out where it leaves out `name`. `None` where they say nothing: a proxy may make addresses
    /// up only for the names it was told of.
    fn names_of_nobody_say(&self, name: &str, set_aside: &BTreeSet<IpAddr>, port: u16, until: Instant) -> Option<bool> {
        let ways = |addresses: &BTreeSet<IpAddr>| -> BTreeSet<_> {
            addresses.iter().map(|address| (address.is_ipv4(), (self.leaves_from)(*address))).collect()
        };
        let is_below =
            |domain: &&str| name.strip_suffix(*domain).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'));
        let elsewhere = OF_NOBODY.into_iter().find(|domain| !is_below(domain))?;
        // Two labels below: what a proxy leaves out of the names one label below need not hold for `name`.
        let others = [format!("{NOBODY}.{elsewhere}"), format!("{NOBODY}.{NOBODY}.{name}")];
        let asked = others.map(|other| (other.len() <= LONGEST_NAME).then(|| look_up(*self, &other, port)).flatten());
        let until = until.min(Instant::now() + NOBODY_WITHIN);
        let [elsewhere, below] = asked.map(|asked| {
            let found = asked?.recv_timeout(until.saturating_duration_since(Instant::now())).ok()?;
            Some(found.iter().map(|address| address.ip().to_canonical()).collect::<BTreeSet<_>>())
        });
        // An address of its own is what a name gets from a proxy, so one that two names have is a server's.
        let is_shared =
            |found: &Option<BTreeSet<IpAddr>>| found.as_ref().is_some_and(|found| !found.is_disjoint(set_aside));
        if is_shared(&elsewhere) || is_shared(&below) {
            return Some(false);
        }
        let is_made_up =
            |found: &BTreeSet<_>| !found.is_empty() && found.iter().all(|address: &IpAddr| is_set_aside(*address));
        // A proxy makes addresses up for whatever it is asked. It carries what goes its way, and not what it left out.
        let elsewhere = elsewhere.filter(is_made_up)?;
        let (its_way, way) = (ways(&elsewhere), ways(set_aside));
        if !its_way.is_superset(&way) {
            return Some(false);
        }
        let below = below?;
        if !is_made_up(&below) || !ways(&below).is_superset(&way) {
            return Some(false);
        }
        elsewhere.is_disjoint(&below).then_some(true)
    }
}

/// Whether `address` is one of those set aside for measuring networks, which no server of the internet has (RFC
/// 2544, RFC 5180). Proxies make theirs up from them.
pub(super) fn is_set_aside(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => matches!(address.octets(), [198, 18 | 19, _, _]),
        IpAddr::V6(address) => matches!(address.segments(), [0x2001, 0x0002, 0x0000, ..]),
    }
}

/// The system chooses the way when a socket is told where to; nothing is sent for that.
fn leaves_from(address: IpAddr) -> Option<IpAddr> {
    const DISCARD: u16 = 9;
    let any: IpAddr = if address.is_ipv4() { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() };
    let socket = UdpSocket::bind((any, 0)).ok()?;
    socket.connect((address, DISCARD)).ok()?;
    socket.local_addr().ok().map(|own| own.ip())
}

/// The way macOS says it would take.
fn way_to(address: IpAddr) -> Way {
    if host_target() != HostTarget::MacOs {
        return Way::Unknown;
    }
    let family = if address.is_ipv4() { "-inet" } else { "-inet6" };
    let tool = ToolRun {
        program: Path::new(ROUTE_TOOL),
        args: vec!["-n".into(), "get".into(), family.into(), address.to_string().into()],
        stdin: Vec::new(),
        timeout: ROUTE_WITHIN,
        stdout_cap: ROUTE_CAP,
    };
    let said = run(tool).ok().filter(|output| output.status.success() && !output.truncated);
    said.and_then(|output| String::from_utf8(output.stdout).ok()).map_or(Way::Unknown, |said| way_of(&said))
}

/// The way in what `route get` printed: a device, and a gateway where the address is not on the network of the device.
fn way_of(printed: &str) -> Way {
    let line = |name: &str| {
        let lines = printed.lines().filter_map(|line| line.split_once(':'));
        lines.filter(|(key, _)| key.trim() == name).map(|(_, value)| value.trim()).next()
    };
    match line("interface") {
        None => Way::Nowhere,
        Some(device) if TUNNELS.contains(&device.trim_end_matches(|digit: char| digit.is_ascii_digit())) => Way::Tunnel,
        Some(_) if line("gateway").is_some() => Way::Router,
        Some(_) => Way::Beside,
    }
}

/// Whether `hosts` gives `name` an address: each line has one, and then the names it stands for.
fn is_in_hosts(hosts: &str, name: &str) -> bool {
    let lines = hosts.lines().map(|line| line.split('#').next().unwrap_or_default());
    lines.flat_map(|line| line.split_whitespace().skip(1)).any(|known| known.eq_ignore_ascii_case(name))
}

/// Looks `name` up on a thread of its own: the system resolver has no deadline. A name that leads nowhere has no
/// addresses.
fn look_up(names: Names, name: &str, port: u16) -> Option<Receiver<Vec<SocketAddr>>> {
    let (answer, answered) = mpsc::sync_channel(1);
    let name = name.to_owned();
    let lookup = move || {
        // Nobody listens any more once the deadline has passed.
        answer.send((names.find)(&name, port).unwrap_or_default()).ok();
    };
    thread::Builder::new().name("egress-resolve".into()).spawn(lookup).ok().map(|_| answered)
}

/// The addresses of `name`, found within `within`.
pub(super) fn resolve(names: Names, name: &str, port: u16, within: Duration) -> Result<Vec<SocketAddr>, DialFailure> {
    let found = look_up(names, name, port).and_then(|answered| answered.recv_timeout(within).ok());
    found.filter(|found| !found.is_empty()).ok_or(DialFailure::Unresolved)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(super) mod test_networks {
    use super::*;

    fn leads_to(address: impl Into<IpAddr>, port: u16) -> io::Result<Vec<SocketAddr>> {
        Ok(vec![(address.into(), port).into()])
    }

    /// This computer in its network.
    const HERE: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 7));
    /// Set aside for measuring, and a server of a laboratory that measures.
    pub(crate) const OF_A_SERVER: Ipv4Addr = Ipv4Addr::new(198, 18, 200, 1);

    /// A proxy answers with an address of its own for each name, of both kinds for the ones it is asked for beside
    /// the one that counts. It leaves out what is in `corp.example.net` and in `lab.example.net`.
    pub(crate) fn by_a_proxy(name: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        let [high, low] =
            name.bytes().fold(7_u16, |sum, byte| sum.wrapping_mul(31).wrapping_add(byte.into())).to_be_bytes();
        let (v4, v6) =
            (Ipv4Addr::new(198, 18, high, low), Ipv6Addr::new(0x2001, 2, 0, 0, 0, 0, high.into(), low.into()));
        match name {
            "git.corp.example.net" => leads_to(Ipv4Addr::new(10, 0, 0, 8), port),
            "bench.lab.example.net" => leads_to(OF_A_SERVER, port),
            _ if name.ends_with(".corp.example.net") || name.ends_with(".lab.example.net") => {
                Err(io::ErrorKind::NotFound.into())
            }
            _ if name.starts_with("six.") => leads_to(v6, port),
            _ if name.starts_with(NOBODY) => Ok(vec![(v6, port).into(), (v4, port).into()]),
            _ => leads_to(v4, port),
        }
    }

    /// The same, but only for the names it was told of.
    pub(crate) fn by_its_list(name: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        match name {
            "www.example.net" | "six.example.net" => by_a_proxy(name, port),
            _ => of_a_laboratory(name, port),
        }
    }

    /// No proxy: names lead to servers, or nowhere. The owner of `wild.example.net` has one for whatever is below.
    pub(crate) fn of_a_laboratory(name: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        match name {
            "bench.lab.example.net" => leads_to(OF_A_SERVER, port),
            "wild.example.net" => leads_to(Ipv4Addr::new(198, 18, 5, 1), port),
            _ if name.ends_with(".wild.example.net") => leads_to(Ipv4Addr::new(198, 18, 5, 2), port),
            _ => Err(io::ErrorKind::NotFound.into()),
        }
    }

    /// A network that shows one page of its own under every name until somebody signs in.
    pub(crate) fn of_a_portal(_: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        leads_to(Ipv4Addr::new(198, 18, 0, 1), port)
    }

    /// The device of the proxy takes everything but the networks beside this computer.
    pub(crate) fn by_two_ways(address: IpAddr) -> Option<IpAddr> {
        let is_beside = matches!(address, IpAddr::V4(address) if address.is_private());
        Some(if is_beside { HERE } else { Ipv4Addr::new(198, 18, 0, 1).into() })
    }

    /// The proxy has its device on this computer.
    pub(crate) fn names(find: fn(&str, u16) -> io::Result<Vec<SocketAddr>>) -> Names {
        let way_to = |address| if by_two_ways(address) == by_two_ways(HERE) { Way::Router } else { Way::Tunnel };
        Names { find, is_of_the_user: |_| false, leaves_from: by_two_ways, way_to }
    }

    /// Everything leaves for the network this computer is in.
    pub(crate) fn names_by_a_router(find: fn(&str, u16) -> io::Result<Vec<SocketAddr>>) -> Names {
        Names { leaves_from: |_| Some(HERE), way_to: |_| Way::Router, ..names(find) }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::test_networks::*;
    use super::*;

    const LONG: Duration = Duration::from_secs(10);

    /// The cases `fakeAuto`, `fakeOpaque`, `special` and `expiredMapping` of the acceptance matrix.
    #[test]
    fn a_name_is_reached_at_an_address_a_proxy_made_up_as_long_as_the_proxy_carries_it() {
        let within = |names: Names, name: &str, within| {
            let found = (names.find)(name, 443).unwrap();
            let found = found.iter().map(|address| address.ip().to_canonical()).collect();
            names.are_made_up(name, &found, 443, Instant::now() + within)
        };
        let are_made_up = |names, name| within(names, name, LONG);
        let (proxy, listed) = (names(by_a_proxy), names(by_its_list));
        for name in ["www.example.net", "six.example.net", "example.com", "www.example.com", "example.org"] {
            assert!(are_made_up(proxy, name), "{name}");
            assert!(are_made_up(names_by_a_router(by_a_proxy), name), "{name}, and the router runs the proxy");
        }
        for name in ["www.example.net", "six.example.net"] {
            assert!(are_made_up(listed, name), "{name}: the proxy was told of it, and carries it");
        }
        assert!(!are_made_up(proxy, "bench.lab.example.net"), "the proxy leaves this one out");
        for name in ["bench.lab.example.net", "wild.example.net"] {
            assert!(!are_made_up(names_by_a_router(of_a_laboratory), name), "{name} is a server");
        }
        for portal in [names(of_a_portal), names_by_a_router(of_a_portal)] {
            assert!(!are_made_up(portal, "www.example.net"), "one address for all names stands for none");
        }
        // The proxy has ended, or the user is in another network: what was made up is carried nowhere.
        assert!(!are_made_up(names_by_a_router(by_its_list), "www.example.net"));
        for find in [by_a_proxy, by_its_list] {
            let beside = Names { way_to: |_| Way::Beside, ..names(find) };
            assert!(!are_made_up(beside, "www.example.net"), "somebody beside this computer has that address");
        }
        let by_another_way = |address| {
            let is_the_server = address == IpAddr::from(OF_A_SERVER);
            if is_the_server { Some([10, 9, 0, 2].into()) } else { by_two_ways(address) }
        };
        let elsewhere = Names { leaves_from: by_another_way, ..proxy };
        let at_the_server = BTreeSet::from([IpAddr::from(OF_A_SERVER)]);
        assert!(proxy.are_made_up("www.example.net", &at_the_server, 443, Instant::now() + LONG));
        assert!(!elsewhere.are_made_up("www.example.net", &at_the_server, 443, Instant::now() + LONG));
        // What names nobody has say comes too late: the way is all there is.
        assert!(within(proxy, "www.example.net", Duration::ZERO));
        assert!(!within(names_by_a_router(by_a_proxy), "www.example.net", Duration::ZERO));
    }

    /// What `route` prints on macOS 26.3, with a proxy that has a device of its own.
    #[test]
    fn the_way_to_an_address_is_read_from_what_the_system_prints() {
        const REST: &str = "\n recvpipe  sendpipe  ssthresh  rtt,msec    rttvar  hopcount      mtu     expire\n";
        const TUNNEL: &str = "   route to: 198.18.0.65\ndestination: default\n       mask: default\n  interface: utun4\n      flags: <UP,DONE,CLONING,STATIC,GLOBAL>";
        const BESIDE: &str = "   route to: 192.168.1.9\ndestination: 192.168.1.9\n  interface: en0\n      flags: <UP,HOST,DONE,LLINFO,WASCLONED,IFSCOPE,IFREF>";
        const ROUTER: &str = "   route to: 1.1.1.1\ndestination: default\n       mask: default\n    gateway: 192.168.1.1\n  interface: en0\n      flags: <UP,GATEWAY,DONE,STATIC,PRCLONING,IFSCOPE,GLOBAL>";
        for (printed, way) in [(TUNNEL, Way::Tunnel), (BESIDE, Way::Beside), (ROUTER, Way::Router)] {
            assert_eq!(way_of(&format!("{printed}{REST}")), way, "{printed}");
        }
        assert_eq!(way_of(&TUNNEL.replace("utun4", "ipsec0")), Way::Tunnel, "a VPN of the system");
        assert_eq!(way_of(""), Way::Nowhere, "`route` says `not in table` elsewhere");
        let here = way_to(Ipv4Addr::LOCALHOST.into());
        assert_eq!(here, if host_target() == HostTarget::MacOs { Way::Beside } else { Way::Unknown });
    }

    #[test]
    fn this_computer_is_known_by_its_devices_and_the_names_of_its_user_by_their_file() {
        let here = Names::default();
        for address in ["127.0.0.1", "127.9.9.9", "::1", "0.0.0.0", "::", "::ffff:127.0.0.1"] {
            assert!(here.leads_here(address.parse().unwrap()), "{address}");
        }
        // The way to the internet and the way to a network beside this computer may leave from two devices.
        for elsewhere in [Ipv4Addr::new(192, 0, 2, 1), Ipv4Addr::new(10, 255, 255, 1)].map(IpAddr::from) {
            assert!(!here.leads_here(elsewhere), "{elsewhere}");
            if let Some(own) = (here.leaves_from)(elsewhere) {
                assert!(here.leads_here(own), "{own}");
            }
        }

        const HOSTS: &str =
            "127.0.0.1 localhost\n127.0.0.1\tone.example.com Dev.example.com # mine\n#::1 off.example.com";
        for (name, is_there) in
            [("one.example.com", true), ("dev.example.com", true), ("off.example.com", false), ("mine", false)]
        {
            assert_eq!(is_in_hosts(HOSTS, name), is_there, "{name}");
        }
    }
}
