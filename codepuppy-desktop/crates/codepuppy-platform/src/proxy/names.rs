//! What this computer knows about names: where one leads, who gave it its address, and whether that address is one
//! a proxy made up to carry the connection by the name (the "fake IP" of Clash, Surge and routers that run them).

use std::collections::BTreeSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::{DialFailure, LONGEST_NAME, is_this_computer};

/// A label nobody uses.
const NOBODY: &str = "nobody-has-this-name";
/// Domains of IANA, for examples: nobody else says where a name below them leads (RFC 2606).
const OF_NOBODY: [&str; 2] = ["example.com", "example.org"];
const HOSTS_FILE: &str = if cfg!(windows) { r"C:\Windows\System32\drivers\etc\hosts" } else { "/etc/hosts" };

/// What this computer knows about names and the ways to addresses. Nothing of it is kept: the user changes networks.
#[derive(Clone, Copy, Debug)]
pub struct Names {
    /// Looks up the addresses of a name.
    pub find: fn(&str, u16) -> io::Result<Vec<SocketAddr>>,
    /// Whether the user gave a name its address themselves.
    pub is_of_the_user: fn(&str) -> bool,
    /// The address of this computer that what goes to another one leaves from; `None` without a way there.
    pub leaves_from: fn(IpAddr) -> Option<IpAddr>,
}

impl Default for Names {
    fn default() -> Self {
        Self {
            find: |name, port| (name, port).to_socket_addrs().map(Iterator::collect),
            is_of_the_user: |name| std::fs::read_to_string(HOSTS_FILE).is_ok_and(|hosts| is_in_hosts(&hosts, name)),
            leaves_from,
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

    /// Whether `made_up`, to which `name` leads now, was made up for that name, so that whoever did carries the
    /// connection by it. That such addresses are [set aside](is_set_aside) says nothing: servers may have them too.
    /// So two names that nobody has are looked up as well: one the owner of `name` has no say about, and one below
    /// `name`, which a proxy leaves out where it leaves out `name`. Both have to lead to such addresses of their
    /// own, by the same way.
    pub(super) fn are_made_up(&self, name: &str, made_up: &BTreeSet<IpAddr>, port: u16, until: Instant) -> bool {
        let ways = |addresses: &BTreeSet<IpAddr>| -> BTreeSet<_> {
            addresses.iter().map(|address| (address.is_ipv4(), (self.leaves_from)(*address))).collect()
        };
        let is_below =
            |domain: &str| name.strip_suffix(domain).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'));
        let of_nobody = OF_NOBODY.into_iter().find(|domain| !is_below(domain));
        let (way, mut seen) = (ways(made_up), made_up.clone());
        of_nobody.into_iter().chain([name]).all(|domain| {
            let other = format!("{NOBODY}.{domain}");
            let left = until.saturating_duration_since(Instant::now());
            let found = if other.len() <= LONGEST_NAME { resolve(*self, &other, port, left).ok() } else { None };
            let found = found.unwrap_or_default().iter().map(|address| address.ip().to_canonical()).collect();
            let is_like_it = ways(&found).is_superset(&way) && found.iter().all(|address| is_set_aside(*address));
            let is_its_own = is_like_it && seen.is_disjoint(&found);
            seen.extend(found);
            is_its_own
        })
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

/// Whether `hosts` gives `name` an address: each line has one, and then the names it stands for.
fn is_in_hosts(hosts: &str, name: &str) -> bool {
    let lines = hosts.lines().map(|line| line.split('#').next().unwrap_or_default());
    lines.flat_map(|line| line.split_whitespace().skip(1)).any(|known| known.eq_ignore_ascii_case(name))
}

/// Looks `name` up on a thread of its own: the system resolver has no deadline.
pub(super) fn resolve(names: Names, name: &str, port: u16, within: Duration) -> Result<Vec<SocketAddr>, DialFailure> {
    let (answer, answered) = mpsc::sync_channel(1);
    let name = name.to_owned();
    let lookup = move || {
        // Nobody listens any more once the deadline has passed.
        answer.send((names.find)(&name, port).unwrap_or_default()).ok();
    };
    thread::Builder::new().name("egress-resolve".into()).spawn(lookup).map_err(|_| DialFailure::Unresolved)?;
    match answered.recv_timeout(within) {
        Ok(found) if !found.is_empty() => Ok(found),
        Ok(_) | Err(_) => Err(DialFailure::Unresolved),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(super) mod test_networks {
    use super::*;

    fn leads_to(address: impl Into<IpAddr>, port: u16) -> io::Result<Vec<SocketAddr>> {
        Ok(vec![(address.into(), port).into()])
    }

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
        Some(if is_beside { Ipv4Addr::new(192, 168, 1, 7) } else { Ipv4Addr::new(198, 18, 0, 1) }.into())
    }

    pub(crate) fn names(find: fn(&str, u16) -> io::Result<Vec<SocketAddr>>) -> Names {
        Names { find, is_of_the_user: |_| false, leaves_from: by_two_ways }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::test_networks::*;
    use super::*;

    const LONG: Duration = Duration::from_secs(10);

    #[test]
    fn an_address_is_made_up_for_a_name_only_where_every_name_gets_one_of_its_own_by_the_same_way() {
        let are_made_up = |names: Names, name: &str| {
            let found = (names.find)(name, 443).unwrap();
            let found = found.iter().map(|address| address.ip().to_canonical()).collect();
            names.are_made_up(name, &found, 443, Instant::now() + LONG)
        };
        let proxy = names(by_a_proxy);
        for name in ["www.example.net", "six.example.net", "example.com", "www.example.com", "example.org"] {
            assert!(are_made_up(proxy, name), "{name}");
        }
        assert!(!are_made_up(proxy, "bench.lab.example.net"), "the proxy leaves this one out");
        for name in ["bench.lab.example.net", "wild.example.net"] {
            assert!(!are_made_up(names(of_a_laboratory), name), "{name} is a server, whatever its owner answers");
        }
        assert!(!are_made_up(names(of_a_portal), "www.example.net"), "one address for all names stands for none");
        // The proxy has ended, or the user is in another network: what was made up is carried nowhere.
        let by_another_way = |address| {
            let is_the_server = address == IpAddr::from(OF_A_SERVER);
            if is_the_server { Some([10, 9, 0, 2].into()) } else { by_two_ways(address) }
        };
        let elsewhere = Names { leaves_from: by_another_way, ..proxy };
        let at_the_server = BTreeSet::from([IpAddr::from(OF_A_SERVER)]);
        assert!(proxy.are_made_up("www.example.net", &at_the_server, 443, Instant::now() + LONG));
        assert!(!elsewhere.are_made_up("www.example.net", &at_the_server, 443, Instant::now() + LONG));
        assert!(!proxy.are_made_up("www.example.net", &at_the_server, 443, Instant::now()), "nobody said so in time");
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
