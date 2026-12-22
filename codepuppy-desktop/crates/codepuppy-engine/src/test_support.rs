//! A scripted HTTP server on loopback for the module tests: it records every request it receives
//! and answers what the test's handler says.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::Value;

/// One received request.
#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub method: String,
    /// Path and query as sent.
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }

    /// `METHOD /path?query`.
    pub fn line(&self) -> String {
        format!("{} {}", self.method, self.target)
    }
}

pub(crate) enum Reply {
    Json(u16, Value),
    /// Bytes written as they are, then the connection closes.
    Raw(Vec<u8>),
    /// The connection closes without an answer.
    Drop,
    /// No answer until the client gives up.
    Hang,
    /// An event stream that ends when the sender is dropped.
    Events(Receiver<String>),
}

/// The engine's error body.
pub(crate) fn error(status: u16, tag: &str) -> Reply {
    Reply::Json(status, serde_json::json!({ "_tag": tag, "message": "said by the engine" }))
}

pub(crate) struct LoopbackServer {
    pub port: u16,
    log: Arc<Mutex<Vec<Request>>>,
    stopping: Arc<AtomicBool>,
}

fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut words = line.split_whitespace();
    let (method, target) = (words.next()?.to_owned(), words.next()?.to_owned());
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        match line.trim_end().split_once(": ") {
            Some((name, value)) => headers.push((name.to_owned(), value.to_owned())),
            None => break,
        }
    }
    let mut request = Request { method, target, headers, body: Vec::new() };
    let length = request.header("content-length").map_or(0, |value| value.parse().unwrap());
    request.body = vec![0; length];
    reader.read_exact(&mut request.body).ok()?;
    Some(request)
}

fn answer(mut stream: &TcpStream, reply: Reply, stopping: &AtomicBool) {
    match reply {
        Reply::Json(status, body) => {
            let body = if status == 204 { String::new() } else { body.to_string() };
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(format!("{head}{body}").as_bytes());
        }
        Reply::Raw(bytes) => {
            let _ = stream.write_all(&bytes);
        }
        Reply::Drop => {}
        Reply::Hang => {
            stream.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
            while !stopping.load(Ordering::SeqCst) && !matches!((&mut stream).read(&mut [0]), Ok(0)) {}
        }
        Reply::Events(events) => {
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
            let _ = stream.write_all(head.as_bytes());
            while let Ok(event) = events.recv() {
                let chunk = format!("{:x}\r\n{event}\r\n", event.len());
                if stream.write_all(chunk.as_bytes()).is_err() {
                    return;
                }
            }
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

impl LoopbackServer {
    pub fn start(handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (log, stopping) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
        let (requests, stop, handler) = (Arc::clone(&log), Arc::clone(&stopping), Arc::new(handler));
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let (requests, stop, handler) = (Arc::clone(&requests), Arc::clone(&stop), Arc::clone(&handler));
                thread::spawn(move || {
                    let Some(request) = read_request(&stream) else { return };
                    requests.lock().unwrap().push(request.clone());
                    answer(&stream, handler(&request), &stop);
                });
            }
        });
        Self { port, log, stopping }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn requests(&self) -> Vec<Request> {
        self.log.lock().unwrap().clone()
    }

    /// The request lines received so far.
    pub fn lines(&self) -> Vec<String> {
        self.requests().iter().map(Request::line).collect()
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        // Wakes the accept loop.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

/// Polls until `check` holds; panics after a generous deadline.
pub(crate) fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if check() {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("never happened: {what}");
}
