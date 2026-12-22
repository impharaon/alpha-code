//! The connections of real processes on this computer, as the operating system lists them. Each test
//! binary uses part of it.
#![allow(dead_code, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::net::{Shutdown, TcpStream};
use std::process::Command;

use codepuppy_engine::ManagedEngineProcess;

/// The connections between this process and the server on `port`: a descriptor of each socket. The
/// client holds a socket by more than one, so they are told apart by their two addresses.
pub fn connections_to(port: u16) -> BTreeMap<String, String> {
    let own = std::process::id().to_string();
    let listed = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-a", "-p", &own, &format!("-iTCP@127.0.0.1:{port}"), "-sTCP:ESTABLISHED", "-Ffn"])
        .output()
        .unwrap();
    let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
    let mut lines = listed.lines();
    let mut found = BTreeMap::new();
    while let Some(line) = lines.next() {
        if let Some(descriptor) = line.strip_prefix('f') {
            found.insert(lines.next().unwrap().to_owned(), descriptor.to_owned());
        }
    }
    found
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

/// Where the processes of the group `leader` leads are connected to now.
pub fn peers_of(leader: u32) -> Vec<String> {
    let listed =
        Command::new("/usr/sbin/lsof").args(["-nP", "-a", "-g", &leader.to_string(), "-i", "-Fn"]).output().unwrap();
    let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
    listed.lines().filter_map(|line| line.split_once("->")).map(|(_, peer)| peer.to_owned()).collect()
}

pub fn port_of(process: &ManagedEngineProcess) -> u16 {
    let connection = process.connection().unwrap();
    connection.identity().key.endpoint.as_str().rsplit(':').next().unwrap().parse().unwrap()
}
