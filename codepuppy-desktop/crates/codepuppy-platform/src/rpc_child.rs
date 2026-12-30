//! A program of this application that is asked over its standard streams, a line of JSON-RPC for each message, as a
//! local server of the Model Context Protocol is. It ends with whoever holds it.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::ChildStdin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::process::{End, ManagedChild, ProcessSpec, StopOutcome};

/// The revision of the protocol it is spoken to in.
const PROTOCOL: &str = "2025-06-18";
/// How often whoever asked is looked for while an answer is on its way.
const LOOKS_EVERY: Duration = Duration::from_millis(50);
/// What a program that does not know a method of ours answers, and what we answer one that asks us.
const UNKNOWN_METHOD: i64 = -32601;

/// Why a program gave no answer.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum RpcFailure {
    #[error("the program could not be started: {0}")]
    NotStarted(io::ErrorKind),
    #[error("the program ended")]
    Ended,
    #[error("the program took too long to answer")]
    TimedOut,
    #[error("nobody waits for the answer any more")]
    Abandoned,
    #[error("the program refused: {0}")]
    Refused(Value),
}

/// The answers that are waited for; `None` once the program says nothing any more.
type Waiting = Arc<Mutex<Option<HashMap<u64, SyncSender<Value>>>>>;

pub struct RpcChild {
    child: Mutex<ManagedChild>,
    input: Arc<Mutex<ChildStdin>>,
    waiting: Waiting,
    /// Until it was seen to have come.
    end: Mutex<Option<End>>,
    next: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn write(input: &Mutex<ChildStdin>, message: &Value) -> io::Result<()> {
    let mut input = lock(input);
    input.write_all(format!("{message}\n").as_bytes())?;
    input.flush()
}

/// Takes what `child` says on neither stream that is still its own, so that it never waits for a reader.
pub fn let_it_talk(child: &mut ManagedChild) {
    fn drain(mut from: impl Read + Send + 'static) {
        thread::spawn(move || io::copy(&mut from, &mut io::sink()).ok());
    }
    if let Some(output) = child.take_stdout() {
        drain(output);
    }
    if let Some(errors) = child.take_stderr() {
        drain(errors);
    }
}

impl RpcChild {
    /// Starts `spec` as a server that is called `client`'s, and waits for its greeting.
    pub fn start(spec: &ProcessSpec, client: &str, within: Duration) -> Result<Self, RpcFailure> {
        let failed = |error: io::Error| RpcFailure::NotStarted(error.kind());
        let end = End::new().map_err(failed)?;
        let mut child = ManagedChild::spawn(spec).map_err(failed)?;
        let (Some(input), Some(output)) = (child.take_stdin(), child.take_stdout()) else {
            return Err(RpcFailure::Ended);
        };
        let_it_talk(&mut child);
        let (input, waiting) = (Arc::new(Mutex::new(input)), Waiting::new(Mutex::new(Some(HashMap::new()))));
        let (answers, back, output) = (Arc::clone(&waiting), Arc::clone(&input), end.of(output));
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
                hear(message, &answers, &back);
            }
            // Whoever still waits learns it from its closed end.
            lock(&answers).take();
        });
        let (child, end) = (Mutex::new(child), Mutex::new(Some(end)));
        let started = Self { child, input, waiting, end, next: AtomicU64::new(1) };
        let greeting = json!({
            "protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": { "name": client, "version": "1.0.0" },
        });
        started.call("initialize", &greeting, within, &|| true)?;
        started.tell("notifications/initialized", &json!({})).map_err(|_| RpcFailure::Ended)?;
        Ok(started)
    }

    fn tell(&self, method: &str, params: &Value) -> io::Result<()> {
        write(&self.input, &json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    /// Asks for `method`. It is given up when it takes longer than `within`, or as soon as `goes_on` says no; the
    /// program is told so.
    pub fn call(
        &self,
        method: &str,
        params: &Value,
        within: Duration,
        goes_on: &dyn Fn() -> bool,
    ) -> Result<Value, RpcFailure> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (answers, answer) = sync_channel(1);
        lock(&self.waiting).as_mut().ok_or(RpcFailure::Ended)?.insert(id, answers);
        let asked = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let deadline = Instant::now() + within;
        let ended = write(&self.input, &asked).map_err(|_| RpcFailure::Ended).and_then(|()| {
            loop {
                match answer.recv_timeout(LOOKS_EVERY) {
                    Ok(answer) => return Ok(answer),
                    Err(RecvTimeoutError::Disconnected) => return Err(RpcFailure::Ended),
                    Err(RecvTimeoutError::Timeout) if !goes_on() => return Err(RpcFailure::Abandoned),
                    Err(RecvTimeoutError::Timeout) if Instant::now() >= deadline => return Err(RpcFailure::TimedOut),
                    Err(RecvTimeoutError::Timeout) => self.looks_after_it(),
                }
            }
        });
        if matches!(ended, Err(RpcFailure::Abandoned | RpcFailure::TimedOut)) {
            self.tell("notifications/cancelled", &json!({ "requestId": id })).ok();
        }
        if let Some(waiting) = lock(&self.waiting).as_mut() {
            waiting.remove(&id);
        }
        let mut answer = ended?;
        match answer.get_mut("error").map(Value::take) {
            Some(refusal) => Err(RpcFailure::Refused(refusal)),
            None => Ok(answer["result"].take()),
        }
    }

    /// Has who reads what it says told of its end: others may hold its pipe, which does not close then.
    fn looks_after_it(&self) {
        let has_ended = |mut child: MutexGuard<'_, ManagedChild>| matches!(child.try_leader_status(), Ok(Some(_)));
        // Whoever has it is just ending it.
        if self.child.try_lock().is_ok_and(has_ended) {
            lock(&self.end).take();
        }
    }

    /// Whether it can still be asked.
    pub fn answers(&self) -> bool {
        self.looks_after_it();
        lock(&self.waiting).is_some()
    }

    /// Ends it, by force once `grace` is over.
    pub fn stop(&self, grace: Duration) -> StopOutcome {
        lock(&self.child).stop(grace)
    }
}

/// Gives an answer to whoever waits for it. The program may ask back: whether we are there, and what no client of
/// ours offers.
fn hear(mut message: Value, waiting: &Waiting, back: &Mutex<ChildStdin>) {
    let id = message["id"].take();
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        let waits = id.as_u64().and_then(|id| lock(waiting).as_mut()?.remove(&id));
        if let Some(waits) = waits {
            waits.send(message).ok();
        }
        return;
    };
    if !id.is_null() {
        let answer = match method {
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            _ => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": UNKNOWN_METHOD, "message": "Method not found" } })
            }
        };
        write(back, &answer).ok();
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::process::Left;

    /// A server in the shell: it greets, asks back whether we are there before it answers `echo`, refuses `no`, is
    /// silent about `wait` and ends at `end`. It writes what it hears into the file it is given.
    const SERVER: &str = r#"
        while read -r line; do
            printf '%s\n' "$line" >> "$1"
            id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
            case "$line" in
                *'"method":"initialize"'*) echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{\"serverInfo\":{}}}" ;;
                *'"method":"echo"'*)
                    echo 'no message at all'
                    echo '{"jsonrpc":"2.0","id":"back","method":"ping"}'
                    echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":{\"said\":\"yes\"}}" ;;
                *'"method":"no"'*) echo "{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{\"code\":7}}" ;;
                *'"method":"end"'*) exit 0 ;;
            esac
        done
    "#;

    const SOON: Duration = Duration::from_secs(10);

    #[test]
    fn a_program_is_asked_line_by_line_and_never_waited_for_in_vain() {
        let heard = std::env::temp_dir().join(format!("cp-rpc-{}", std::process::id()));
        std::fs::remove_file(&heard).ok();
        let spec = ProcessSpec::new("/bin/sh", "/").arg("-c").arg(SERVER).arg("server").arg(&heard);
        let spec = spec.inherit_env(&["PATH"]);
        let server = RpcChild::start(&spec, "a test", SOON).unwrap();
        let asks = |method: &str| server.call(method, &json!({}), SOON, &|| true);
        assert_eq!(asks("echo"), Ok(json!({ "said": "yes" })));
        assert_eq!(asks("no"), Err(RpcFailure::Refused(json!({ "code": 7 }))));
        assert_eq!(server.call("wait", &json!({}), Duration::ZERO, &|| true), Err(RpcFailure::TimedOut));
        assert_eq!(server.call("wait", &json!({}), SOON, &|| false), Err(RpcFailure::Abandoned));
        assert!(server.answers());
        assert_eq!(asks("end"), Err(RpcFailure::Ended));
        assert_eq!((server.answers(), asks("echo")), (false, Err(RpcFailure::Ended)));
        let heard_all = std::fs::read_to_string(&heard).unwrap();
        std::fs::remove_file(&heard).unwrap();
        let count = |what: &str| heard_all.lines().filter(|line| line.contains(what)).count();
        assert_eq!((count("notifications/initialized"), count("notifications/cancelled")), (1, 2), "{heard_all}");
        assert_eq!(count(r#""id":"back""#), 1, "{heard_all}");
        // Its output is closed before anybody can learn that it has ended.
        while lock(&server.child).try_leader_status().unwrap().is_none() {
            thread::yield_now();
        }
        assert!(matches!(server.stop(SOON), StopOutcome::AlreadyExited(_)));
        let nowhere = RpcChild::start(&ProcessSpec::new("/nonexistent/server", "/"), "a test", SOON);
        assert_eq!(nowhere.err(), Some(RpcFailure::NotStarted(io::ErrorKind::NotFound)));
    }

    /// Its pipe does not close, and nobody waits for that.
    #[test]
    fn a_program_that_ended_is_known_to_have_though_somebody_holds_its_pipe() {
        let left = Left::new("server");
        let server = format!("{}\n{SERVER}", left.silent(":"));
        let spec = ProcessSpec::new("/bin/sh", "/").arg("-c").arg(server).arg("server").arg("/dev/null");
        let server = RpcChild::start(&spec.inherit_env(&["PATH"]), "a test", SOON).unwrap();
        assert_eq!(server.call("echo", &json!({}), SOON, &|| true), Ok(json!({ "said": "yes" })));
        assert_eq!(server.call("end", &json!({}), SOON, &|| true), Err(RpcFailure::Ended));
        assert!(!server.answers());
    }
}
