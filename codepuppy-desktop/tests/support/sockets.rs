//! The connections of real processes on this computer, as the operating system lists them. Each test
//! binary uses part of it.
//!
//! A look that failed is an error here and never "no connections": `lsof` ends with 1 for both when it is
//! asked for connections only, so it is asked for every open file, of which each living process has some.
#![allow(dead_code, clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::net::{Shutdown, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

use codepuppy_engine::ManagedEngineProcess;

/// One end of a connection, held by a process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Socket {
    pub process: u32,
    pub descriptor: String,
    /// `TCP` or `UDP`.
    pub protocol: String,
    /// `127.0.0.1:50001`, this end first.
    pub ends: [String; 2],
    /// `ESTABLISHED`, as the system names it. Only TCP has states.
    pub state: Option<String>,
}

impl Socket {
    pub fn is_established(&self) -> bool {
        self.state.as_deref() == Some("ESTABLISHED")
    }
}

/// The internet sockets with two ends in `listed`, which is what `lsof -FpftPnT` said about `asked`.
pub fn sockets_in(succeeded: bool, listed: &str, asked: &[u32]) -> Result<Vec<Socket>, String> {
    if !succeeded {
        return Err(format!("lsof failed for {asked:?}"));
    }
    let mut answered = BTreeSet::new();
    let mut found: Vec<Socket> = Vec::new();
    let (mut process, mut descriptor, mut protocol, mut connected) = (None, "", None, false);
    for line in listed.lines() {
        let unread = || format!("lsof said {line:?}");
        let (field, value) = line.split_at_checked(1).ok_or_else(unread)?;
        match field {
            "p" => {
                process = Some(value.parse::<u32>().map_err(|_| unread())?);
                answered.extend(process);
            }
            "f" => (descriptor, protocol, connected) = (value, None, false),
            // Only an internet socket has one.
            "P" => protocol = Some(value),
            "n" => {
                if let (Some(protocol), Some((own, peer))) = (protocol, value.split_once("->")) {
                    found.push(Socket {
                        process: process.ok_or_else(unread)?,
                        descriptor: descriptor.to_owned(),
                        protocol: protocol.to_owned(),
                        ends: [own.to_owned(), peer.to_owned()],
                        state: None,
                    });
                    connected = true;
                }
            }
            // It comes after the name of the same file.
            "T" if connected => {
                if let (Some(state), Some(socket)) = (value.strip_prefix("ST="), found.last_mut()) {
                    socket.state = Some(state.to_owned());
                }
            }
            _ => {}
        }
    }
    if let Some(unknown) = found.iter().find(|socket| socket.protocol == "TCP" && socket.state.is_none()) {
        return Err(format!("lsof names no state of {unknown:?}"));
    }
    match asked.iter().find(|process| !answered.contains(*process)) {
        Some(process) => Err(format!("lsof says nothing about the process {process}")),
        None => Ok(found),
    }
}

fn look(whose: &[&str], asked: &[u32]) -> Result<Vec<Socket>, String> {
    let listed = Command::new("/usr/sbin/lsof").arg("-nP").args(whose).arg("-FpftPnT").output();
    let listed = listed.map_err(|error| format!("lsof did not start: {error}"))?;
    sockets_in(listed.status.success(), &String::from_utf8_lossy(&listed.stdout), asked)
}

/// Every socket of `processes` that has another end. An error when one of the processes is gone.
pub fn sockets_of(processes: &[u32]) -> Result<Vec<Socket>, String> {
    let named = processes.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    look(&["-p", &named], processes)
}

/// The connections between this process and the server on `port`: a descriptor of each socket. The
/// client holds a socket by more than one, so they are told apart by their two addresses.
pub fn connections_to(port: u16) -> BTreeMap<[String; 2], String> {
    let server = format!("127.0.0.1:{port}");
    let sockets = sockets_of(&[std::process::id()]).unwrap();
    let ours = |one: &Socket| one.is_established() && one.ends[1] == server;
    sockets.into_iter().filter(ours).map(|one| (one.ends, one.descriptor)).collect()
}

/// Breaks every connection between this process and the server on `port`, as a network that fails
/// does. Opening a descriptor by its path gives a second one of the same socket.
pub fn break_connections_to(port: u16) -> usize {
    let connections = connections_to(port);
    for descriptor in connections.values() {
        let same = std::fs::OpenOptions::new().read(true).write(true).open(format!("/dev/fd/{descriptor}")).unwrap();
        let socket = TcpStream::from(std::os::fd::OwnedFd::from(same));
        assert_eq!(socket.peer_addr().unwrap().port(), port);
        socket.shutdown(Shutdown::Both).unwrap();
    }
    connections.len()
}

/// Where the processes of the group `leader` leads are connected to now, or try to be.
pub fn peers_of(leader: u32) -> Vec<String> {
    let sockets = look(&["-g", &leader.to_string()], &[leader]).unwrap();
    sockets.into_iter().map(|one| one.ends[1].clone()).collect()
}

pub fn port_of(process: &ManagedEngineProcess) -> u16 {
    let connection = process.connection().unwrap();
    connection.identity().key.endpoint.as_str().rsplit(':').next().unwrap().parse().unwrap()
}

// ── connections that are gone ───────────────────────────────────────────────────────────────

/// Every connection the server on one port accepted, the ones that ended included. The system lists a
/// closed connection of this computer for twice its segment lifetime, and each has a client port of its
/// own, so looks that are less than that apart miss none.
#[derive(Debug)]
pub struct Accepted {
    port: u16,
    kept: Duration,
    looked: Instant,
    clients: BTreeSet<u16>,
}

/// The client ports of the connections to `port` in `listed`, which is what `netstat -an -p tcp` said.
/// Both ends are on this computer, and either of them may be the one that is listed.
pub fn clients_in(succeeded: bool, listed: &str, port: u16) -> Result<BTreeSet<u16>, String> {
    let mut lines = listed.lines().skip_while(|line| !line.starts_with("Proto "));
    if !succeeded || lines.next().is_none() {
        return Err(String::from("netstat listed nothing"));
    }
    let mut found = BTreeSet::new();
    for line in lines {
        let words: Vec<&str> = line.split_whitespace().collect();
        let [_, _, _, own, peer, state] = words[..] else {
            return Err(format!("netstat said {line:?}"));
        };
        let local = |address: &str| address.strip_prefix("127.0.0.1.").and_then(|port| port.parse::<u16>().ok());
        match (local(own), local(peer), state) {
            // Asked for and not accepted yet, or by nobody.
            (_, _, "SYN_SENT" | "LISTEN") => {}
            (Some(own), Some(peer), _) if own == port => drop(found.insert(peer)),
            (Some(own), Some(peer), _) if peer == port => drop(found.insert(own)),
            _ => {}
        }
    }
    Ok(found)
}

impl Accepted {
    /// Begins to follow `port`, whose server was not there before `since`.
    pub fn by(port: u16, since: Instant) -> Self {
        let lifetime = Command::new("/usr/sbin/sysctl").args(["-n", "net.inet.tcp.msl"]).output().unwrap();
        let millis = String::from_utf8_lossy(&lifetime.stdout).trim().parse::<u64>().unwrap();
        Self { port, kept: Duration::from_millis(2 * millis), looked: since, clients: BTreeSet::new() }
    }

    /// Adds what is there now and what ended since the last look.
    pub fn look(&mut self) -> Result<u64, String> {
        let begun = Instant::now();
        let listed = Command::new("/usr/sbin/netstat").args(["-an", "-p", "tcp"]).output();
        let listed = listed.map_err(|error| format!("netstat did not start: {error}"))?;
        let clients = clients_in(listed.status.success(), &String::from_utf8_lossy(&listed.stdout), self.port)?;
        let since = self.looked.elapsed();
        if since >= self.kept {
            return Err(format!("nobody looked for {since:?}, and a connection is listed for {:?}", self.kept));
        }
        self.looked = begun;
        self.clients.extend(clients);
        Ok(u64::try_from(self.clients.len()).unwrap())
    }
}
