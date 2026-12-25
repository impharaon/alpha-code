//! A scripted HTTP server on `127.0.0.1:0` for the network adapters' tests: each accepted
//! connection reads one request and answers with the next scripted behaviour.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// What the server does with one connection.
#[derive(Clone, Debug)]
pub(crate) enum Reply {
    /// Sends these exact bytes, then closes.
    Raw(Vec<u8>),
    /// A response with `Content-Length`.
    Status(u16, &'static str),
    /// Reads the request and never answers until the client gives up.
    Hang,
    /// Reads the request and closes without a response.
    Close,
}

impl Reply {
    pub(crate) fn json(status: u16, body: &'static str) -> Self {
        Self::Status(status, body)
    }
}

/// One request as received.
#[derive(Clone, Debug)]
pub(crate) struct Received {
    pub head: String,
    pub body: Vec<u8>,
}

impl Received {
    pub(crate) fn request_line(&self) -> &str {
        self.head.lines().next().unwrap_or_default()
    }

    pub(crate) fn header(&self, name: &str) -> Option<String> {
        self.head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim().eq_ignore_ascii_case(name).then(|| value.trim().to_owned())
        })
    }
}

pub(crate) struct TestServer {
    pub port: u16,
    stopping: Arc<AtomicBool>,
    received: Receiver<Received>,
    handle: Option<JoinHandle<()>>,
}

impl TestServer {
    pub(crate) fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("address").port();
        let (sender, received) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopping);
        let handle = thread::spawn(move || {
            for reply in replies {
                let Ok((mut stream, _)) = listener.accept() else { return };
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let request = read_request(&mut stream);
                let _ = sender.send(request);
                match reply {
                    Reply::Raw(bytes) => {
                        let _ = stream.write_all(&bytes);
                    }
                    Reply::Status(status, body) => {
                        let head = format!(
                            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(body.as_bytes());
                    }
                    Reply::Hang => {
                        // Hold the socket until the client closes it.
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let mut sink = [0u8; 64];
                        let _ = stream.read(&mut sink);
                    }
                    Reply::Close => {}
                }
            }
        });
        Self { port, stopping, received, handle: Some(handle) }
    }

    pub(crate) fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub(crate) fn next_request(&self) -> Received {
        self.received.recv_timeout(Duration::from_secs(10)).expect("a request reached the server")
    }

    /// The requests received so far, without waiting.
    pub(crate) fn drain(&self) -> Vec<Received> {
        self.received.try_iter().collect()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.stopping.store(true, Ordering::SeqCst);
            // Unblock a pending accept so the thread ends.
            let _ = TcpStream::connect(("127.0.0.1", self.port));
            let _ = handle.join();
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Received {
    // What is not HTTP (a TLS greeting) never ends as a request: it is answered after this wait.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
            let length = head
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.trim().eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            while bytes.len() < end + 4 + length {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => bytes.extend_from_slice(&chunk[..read]),
                }
            }
            let body = bytes.get(end + 4..).unwrap_or_default().to_vec();
            return Received { head, body };
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return Received { head: String::from_utf8_lossy(&bytes).into_owned(), body: Vec::new() },
            Ok(read) => bytes.extend_from_slice(&chunk[..read]),
        }
    }
}

/// A loopback port nothing listens on.
pub(crate) fn closed_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().expect("address").port();
    drop(listener);
    until_closed(port);
    port
}

/// Waits until `port` refuses, after its listener was closed. A program that another case is just starting has a
/// copy of the listener until it runs: the port takes connections for that long, and nobody serves them.
#[track_caller]
pub(crate) fn until_closed(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(Instant::now() < deadline, "port {port} still takes connections");
        thread::sleep(Duration::from_millis(1));
    }
}
