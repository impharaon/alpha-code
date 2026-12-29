//! A played Docker Engine on a socket of the test: what the connectors ask of it, and a program in place of each
//! container. Its answers are those of version 1.44 of the interface (`packages/ui-mac/src/main/
//! container-connectors.test.ts` plays the same, held to a real one by `container-connectors.docker.test.ts`).
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

/// What a container does with one line it reads.
pub enum Does {
    Writes(String),
    Complains(String),
    Ends(i64),
}

/// The program in every container: what it is told of its own start, then what it reads.
pub type Program = dyn Fn(&Value, &str) -> Vec<Does> + Send + Sync;

#[derive(Clone, Debug)]
pub struct Container {
    pub body: Value,
    pub is_running: bool,
    /// Once it ended.
    pub code: Option<i64>,
}

#[derive(Default)]
pub struct State {
    /// Every request but those for `/_ping`, by method and path.
    pub log: Vec<String>,
    /// How often it was asked for that.
    pub pings: u32,
    /// `repository@digest`.
    pub images: BTreeSet<String>,
    pub containers: BTreeMap<String, Container>,
    /// With what it was made of.
    pub networks: BTreeMap<String, Value>,
    /// What an image that is fetched ends with instead of being there.
    pub fetch_fails: Option<String>,
    /// Docker says nothing to requests whose path holds this until it is taken away.
    pub holds: Option<&'static str>,
    /// Nothing is taken away: it says that it could not.
    pub keeps_all: bool,
    /// It starts and does not serve yet.
    pub is_starting: bool,
    ended: bool,
    /// The next one that asks once it ended is let in and hears nothing more, not even that nobody is there: macOS loses a
    /// connection that way that is made in the moment the other side stops listening.
    loses_one: bool,
    /// Who was lost. They wait for as long as this is kept.
    pub lost: Vec<UnixStream>,
    /// How much was made so far.
    pub count: u32,
    /// Where the containers that run are attached to.
    attached: Vec<UnixStream>,
}

pub struct PlayedDocker {
    pub socket: PathBuf,
    shared: Arc<(Mutex<State>, Condvar)>,
}

fn lock(shared: &(Mutex<State>, Condvar)) -> MutexGuard<'_, State> {
    shared.0.lock().unwrap_or_else(PoisonError::into_inner)
}

impl PlayedDocker {
    /// Listens at `socket`, whose folder is there.
    pub fn at(socket: &Path, program: impl Fn(&Value, &str) -> Vec<Does> + Send + Sync + 'static) -> Self {
        fs::remove_file(socket).ok();
        let listener = UnixListener::bind(socket).unwrap();
        let shared: Arc<(Mutex<State>, Condvar)> = Arc::default();
        let (known, program): (_, Arc<Program>) = (Arc::clone(&shared), Arc::new(program));
        thread::spawn(move || {
            for stream in listener.incoming().map_while(Result::ok) {
                let mut state = lock(&known);
                if state.ended {
                    if !std::mem::take(&mut state.loses_one) {
                        return;
                    }
                    state.lost.push(stream);
                    known.1.notify_all();
                    continue;
                }
                drop(state);
                let (known, program) = (Arc::clone(&known), Arc::clone(&program));
                thread::spawn(move || serve(stream, &known, &*program));
            }
        });
        Self { socket: socket.to_owned(), shared }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.shared)
    }

    /// Changes what it knows, and lets go what waited for that.
    pub fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state());
        self.shared.1.notify_all();
    }

    /// Waits until `is_so`.
    pub fn until(&self, what: &str, is_so: impl Fn(&State) -> bool) {
        let state = self.state();
        let waited = self.shared.1.wait_timeout_while(state, Duration::from_secs(20), |state| !is_so(state)).unwrap();
        assert!(!waited.1.timed_out(), "{what}: {:?}", waited.0.log);
    }

    pub fn is_empty(&self) -> bool {
        let state = self.state();
        state.containers.is_empty() && state.networks.is_empty()
    }
}

impl PlayedDocker {
    /// The user quits it: what runs ends. The one they open later at the same place still has it all.
    pub fn quits(self) -> State {
        self.ends(false)
    }

    /// The same, and whoever asks it first after that is [lost](State::lost).
    pub fn quits_and_loses_one(self) -> State {
        self.ends(true)
    }

    fn ends(self, loses_one: bool) -> State {
        let mut state = {
            let mut shared = self.state();
            let state = std::mem::take(&mut *shared);
            // Whoever hears that something ended gets no answer from it any more.
            (shared.ended, shared.loses_one) = (true, loses_one);
            state
        };
        for stream in state.attached.drain(..) {
            hang_up(&stream);
        }
        state.containers.values_mut().for_each(|container| container.is_running = false);
        if loses_one {
            self.until("somebody asks what became of it", |state| !state.lost.is_empty());
            state.lost = std::mem::take(&mut self.state().lost);
        }
        state
    }
}

/// Puts Docker into the folder of `applications`. It is there then, whether it runs or not.
pub fn installed_in(applications: &Path) {
    let contents = applications.join("Docker.app/Contents");
    std::fs::create_dir_all(&contents).unwrap();
    let entry = "<key>CFBundleIdentifier</key><string>com.docker.docker</string>";
    let plist = format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>{entry}</dict></plist>");
    std::fs::write(contents.join("Info.plist"), plist).unwrap();
}

impl Drop for PlayedDocker {
    fn drop(&mut self) {
        self.change(|state| state.ended = true);
        // Ends the wait for the next connection.
        UnixStream::connect(&self.socket).ok();
        fs::remove_file(&self.socket).ok();
    }
}

fn unescaped(text: &str) -> String {
    let (mut bytes, mut rest) = (Vec::new(), text.bytes());
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let hex = [rest.next().unwrap(), rest.next().unwrap()];
            bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).unwrap(), 16).unwrap());
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).unwrap()
}

fn reply(stream: &mut UnixStream, status: u16, body: &str) {
    let head = format!("HTTP/1.1 {status} Played\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(format!("{head}{body}").as_bytes()).ok();
}

/// Answers in parts, as Docker does while an image is on its way.
fn reply_in_parts(stream: &mut UnixStream, parts: &[String]) {
    let mut whole = String::from("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
    for part in parts.iter().map(|part| format!("{part}\r\n")).chain([String::new()]) {
        whole.push_str(&format!("{:x}\r\n{part}\r\n", part.len()));
    }
    stream.write_all(whole.as_bytes()).ok();
}

fn serve(mut stream: UnixStream, shared: &(Mutex<State>, Condvar), program: &Program) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut first, mut length) = (String::new(), 0);
    if reader.read_line(&mut first).unwrap_or(0) == 0 {
        return;
    }
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let body: Value = if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).unwrap() };
    let mut words = first.split_whitespace();
    let (method, target) = (words.next().unwrap(), words.next().unwrap());
    let target = target.strip_prefix("/v1.44").expect("the version this is written for");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let query: BTreeMap<_, _> = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (name, unescaped(value)))
        .collect();
    let parts: Vec<_> = path.split('/').skip(1).map(unescaped).collect();
    let parts: Vec<_> = parts.iter().map(String::as_str).collect();

    let mut state = lock(shared);
    if path == "/_ping" {
        state.pings += 1;
    } else {
        state.log.push(format!("{method} {}", unescaped(path)));
    }
    shared.1.notify_all();
    state = shared.1.wait_while(state, |state| state.holds.is_some_and(|holds| path.contains(holds))).unwrap();
    let next_id = |state: &mut State, what: &str| {
        state.count += 1;
        format!("{what}{}", state.count)
    };
    let is_labelled = |of: &Value| {
        let filters: Value = serde_json::from_str(&query["filters"]).unwrap();
        let wanted = filters["label"][0].as_str().unwrap().to_owned();
        let labels = of["Labels"].as_object().unwrap();
        match wanted.split_once('=') {
            Some((name, value)) => labels.get(name).is_some_and(|label| label == value),
            None => labels.contains_key(&wanted),
        }
    };
    let (status, answer) = match (method, parts.as_slice()) {
        ("GET", ["_ping"]) if state.is_starting => (500, json!({ "message": "starting" }).to_string()),
        ("GET", ["_ping"]) => (200, "OK".to_owned()),
        ("GET", ["images", name, "json"]) => {
            if state.images.contains(*name) {
                (200, "{}".to_owned())
            } else {
                (404, "{\"message\":\"none\"}".to_owned())
            }
        }
        ("POST", ["images", "create"]) => {
            let going = json!({ "status": "Pulling fs layer" }).to_string();
            let end = match state.fetch_fails.clone() {
                Some(why) => json!({ "errorDetail": { "message": why }, "error": why }),
                None => {
                    state.images.insert(format!("{}@{}", query["fromImage"], query["tag"]));
                    json!({ "status": "Download complete" })
                }
            };
            drop(state);
            return reply_in_parts(&mut stream, &[going, end.to_string()]);
        }
        ("POST", ["networks", "create"]) => {
            let id = next_id(&mut state, "network");
            state.networks.insert(id.clone(), body);
            (201, json!({ "Id": id }).to_string())
        }
        ("GET", ["networks"]) => {
            let listed = state.networks.iter().filter(|(_, network)| is_labelled(network));
            let listed = listed.map(|(id, network)| json!({ "Id": id, "Labels": network["Labels"] }));
            (200, json!(listed.collect::<Vec<_>>()).to_string())
        }
        ("POST", ["networks", name, "connect"]) => {
            let found = state.networks.values_mut().find(|network| network["Name"] == **name);
            found.map_or((404, "{}".to_owned()), |network| {
                network["Joined"] = body;
                (200, String::new())
            })
        }
        ("DELETE", _) if state.keeps_all => (500, json!({ "message": "device is busy" }).to_string()),
        ("DELETE", ["networks", id]) => (if state.networks.remove(*id).is_some() { 204 } else { 404 }, String::new()),
        ("POST", ["containers", "create"]) => {
            let id = next_id(&mut state, "container");
            state.containers.insert(id.clone(), Container { body, is_running: false, code: None });
            (201, json!({ "Id": id }).to_string())
        }
        ("GET", ["containers", "json"]) => {
            let listed = state.containers.iter().filter(|(_, container)| is_labelled(&container.body));
            let listed = listed.map(|(id, container)| json!({ "Id": id, "Labels": container.body["Labels"] }));
            (200, json!(listed.collect::<Vec<_>>()).to_string())
        }
        ("DELETE", ["containers", id]) => {
            (if state.containers.remove(*id).is_some() { 204 } else { 404 }, String::new())
        }
        ("POST", ["containers", id, asked]) if state.containers.contains_key(*id) => match *asked {
            "start" => {
                state.containers.get_mut(*id).unwrap().is_running = true;
                (204, String::new())
            }
            "wait" => {
                let runs = |state: &mut State| state.containers.get(*id).is_some_and(|known| known.code.is_none());
                state = shared.1.wait_while(state, runs).unwrap();
                match state.containers.get(*id) {
                    Some(container) => (200, json!({ "StatusCode": container.code }).to_string()),
                    None => (404, "{}".to_owned()),
                }
            }
            "attach" => {
                stream.write_all(b"HTTP/1.1 101 UPGRADED\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\n").unwrap();
                let (of, body) = ((*id).to_owned(), state.containers[*id].body.clone());
                state.attached.push(stream.try_clone().unwrap());
                drop(state);
                return play(stream, reader, shared, &of, &body, program);
            }
            _ => (404, "{}".to_owned()),
        },
        _ => (404, json!({ "message": "no such thing" }).to_string()),
    };
    drop(state);
    shared.1.notify_all();
    reply(&mut stream, status, &answer);
}

/// Runs the program of one container at the connection that is attached to it. It ends with code 0 when nothing
/// more comes, and with 137 when it is taken away.
fn play(
    mut stream: UnixStream,
    mut reader: BufReader<UnixStream>,
    shared: &(Mutex<State>, Condvar),
    id: &str,
    body: &Value,
    program: &Program,
) {
    // What it says is torn as it comes: a line of it in two parts.
    let mut frame = |kind: u8, bytes: &[u8]| {
        for part in bytes.chunks(bytes.len().div_ceil(2).max(1)) {
            let length = u32::try_from(part.len()).unwrap().to_be_bytes();
            stream.write_all(&[&[kind, 0, 0, 0], &length[..], part].concat()).ok();
        }
    };
    let mut code = 0;
    // What it says before anybody asks.
    let mut line = String::new();
    'reads: loop {
        for does in program(body, line.trim_end()) {
            match does {
                Does::Writes(text) => frame(1, format!("{text}\n").as_bytes()),
                Does::Complains(text) => frame(2, format!("{text}\n").as_bytes()),
                Does::Ends(with) => {
                    code = with;
                    break 'reads;
                }
            }
        }
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
    }
    if let Some(container) = lock(shared).containers.get_mut(id) {
        (container.is_running, container.code) = (false, Some(code));
    }
    shared.1.notify_all();
    hang_up(&stream);
}

/// Ends both halves one by one: macOS refuses to end them together once the other side ended its own.
fn hang_up(stream: &UnixStream) {
    for half in [std::net::Shutdown::Write, std::net::Shutdown::Read] {
        stream.shutdown(half).ok();
    }
}

/// A connector that has one tool, `ask_day`, which answers with the day. `state` is asked before each line.
pub fn calendar(_: &Value, line: &str) -> Vec<Does> {
    let Ok(asked) = serde_json::from_str::<Value>(line) else { return Vec::new() };
    let Some(id) = asked.get("id") else { return Vec::new() };
    let result = match asked["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": asked["params"]["protocolVersion"], "capabilities": { "tools": {} },
            "serverInfo": { "name": "calendar", "version": "1.0.0" },
        }),
        Some("tools/list") => json!({ "tools": [{
            "name": "ask_day", "description": "Tells the day", "inputSchema": { "type": "object", "properties": {} },
        }] }),
        Some("tools/call") => json!({ "content": [{ "type": "text", "text": "Thursday" }] }),
        _ => {
            let refused = json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "unknown" } });
            return vec![Does::Writes(refused.to_string())];
        }
    };
    vec![Does::Writes(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string())]
}
