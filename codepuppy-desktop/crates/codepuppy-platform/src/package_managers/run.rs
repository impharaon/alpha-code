//! The connection of one helper: it shows what it was granted, its program is started, and what goes in and comes
//! out passes as one line of JSON each. The program ends with the connection.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::process::{ChildStdin, ExitStatus};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, Scope};
use std::time::Duration;

use codepuppy_contracts::primitives::{Redacted, Sha256Digest};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Engine, Granted, Launch, NodeState, PackageStop, PlannedCommand};
use crate::crypto::{decode_base64, encode_base64, sha256};
use crate::network::UserProxy;
use crate::process::{EndState, ManagedChild, ProcessSpec, TrackedGroup};
use crate::proxy::{Chunk, close_with, head_end, read_some, write_all};

/// How long a package manager, and everything it started, has to end once it is asked to.
pub(super) const GRACE: Duration = Duration::from_secs(3);
/// Between two looks whether a program that says nothing more has ended.
const LOOK_EVERY: Duration = Duration::from_millis(20);
/// How long a helper that was told the end may take to leave.
const FAREWELL: Duration = Duration::from_secs(1);
const BUFFER: usize = 16 * 1024;

/// A refusal in the words the helper knows, with its status.
type Refused = (u16, &'static str);
const UNAUTHORIZED: Refused = (401, "unauthorized");
const INACTIVE: Refused = (409, "inactive-execution");
const CONSUMED: Refused = (409, "node-consumed");
const ANOTHER_NODE: Refused = (403, "node-mismatch");
const INVALID: Refused = (400, "invalid-request");

/// Serves the request that begins with `received`. `granted` finds what an authorization stands for by its digest.
pub(super) fn serve(
    client: &TcpStream,
    received: &[u8],
    granted: impl FnOnce(Sha256Digest) -> Option<(Arc<Engine>, Granted)>,
) {
    let (head, early) = received.split_at(head_end(received).unwrap_or(received.len()));
    let head = String::from_utf8_lossy(head);
    let token = header(&head, "authorization").and_then(|shown| shown.strip_prefix("Bearer "));
    let served = match token.and_then(|token| granted(sha256(token.as_bytes()))) {
        Some((engine, granted)) => {
            let is_ours = header(&head, "content-type") == Some("application/x-ndjson")
                && header(&head, "transfer-encoding").is_some_and(|coding| coding.eq_ignore_ascii_case("chunked"));
            engine.serve(client, Frames::new(client, early), is_ours, &granted)
        }
        None => Err(UNAUTHORIZED),
    };
    if let Err((status, error)) = served {
        let text = match status {
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            _ => "Conflict",
        };
        let body = json!({ "error": error }).to_string();
        let length = body.len();
        let head = "Content-Type: application/json\r\nConnection: close";
        close_with(
            client,
            format!("HTTP/1.1 {status} {text}\r\n{head}\r\nContent-Length: {length}\r\n\r\n{body}").as_bytes(),
        );
    }
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    let mut fields = head.lines().skip(1).filter_map(|line| line.split_once(':'));
    fields.find(|(field, _)| field.eq_ignore_ascii_case(name)).map(|(_, value)| value.trim())
}

// ── what the helper sends ───────────────────────────────────────────────────────────────────

/// The first line: which command this is about.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    #[serde(rename = "executionID")]
    execution: String,
    #[serde(rename = "nodeID")]
    node: String,
}

/// Every other line.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
enum Input {
    Stdin {
        #[serde(rename = "dataBase64")]
        data: String,
    },
    StdinEof {},
}

/// Bytes for the program, `None` for the end of them; an error for a line that is neither.
fn input(line: &[u8]) -> Result<Option<Vec<u8>>, ()> {
    match serde_json::from_slice(line) {
        Ok(Input::Stdin { data }) if data.is_empty() => Ok(Some(Vec::new())),
        Ok(Input::Stdin { data }) => decode_base64(&data).map(Some).ok_or(()),
        Ok(Input::StdinEof {}) => Ok(None),
        Err(_) => Err(()),
    }
}

/// The lines of a request, whose body comes in chunks.
struct Frames<'a> {
    client: &'a TcpStream,
    body: Chunk,
    lines: Vec<u8>,
    is_broken: bool,
}

enum Next {
    Line(Vec<u8>),
    /// The request is over.
    End,
    /// It is not made as a request is.
    Broken,
    /// The helper has gone.
    Closed,
}

impl<'a> Frames<'a> {
    fn new(client: &'a TcpStream, early: &[u8]) -> Self {
        let mut frames =
            Self { client, body: Chunk::Size { value: 0, digits: 0 }, lines: Vec::new(), is_broken: false };
        frames.take(early);
        frames
    }

    fn take(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.body = match self.body {
                Chunk::Done => return,
                Chunk::Data { left } => {
                    self.lines.push(*byte);
                    if left > 1 { Chunk::Data { left: left - 1 } } else { Chunk::DataCr }
                }
                other => match other.next(*byte) {
                    Some(next) => next,
                    None => {
                        self.is_broken = true;
                        return;
                    }
                },
            };
        }
    }

    fn next(&mut self) -> Next {
        let mut buffer = [0_u8; BUFFER];
        loop {
            if let Some(end) = self.lines.iter().position(|byte| *byte == b'\n') {
                let mut line: Vec<_> = self.lines.drain(..=end).collect();
                line.pop();
                return Next::Line(line);
            }
            match self.body {
                _ if self.is_broken => return Next::Broken,
                Chunk::Done if self.lines.is_empty() => return Next::End,
                Chunk::Done => return Next::Broken,
                _ => {}
            }
            match read_some(self.client, &mut buffer) {
                Ok(count) if count > 0 => self.take(buffer.get(..count).unwrap_or_default()),
                _ => return Next::Closed,
            }
        }
    }

    /// Whether every line that has arrived is one.
    fn is_sound(&self) -> bool {
        let mut has_ended = false;
        let mut lines = self.lines.split_inclusive(|byte| *byte == b'\n').filter_map(|line| line.strip_suffix(b"\n"));
        lines.all(|line| {
            let data = if has_ended { Err(()) } else { input(line) };
            has_ended = matches!(data, Ok(None));
            data.is_ok()
        })
    }

    /// Returns once the helper has gone.
    fn until_closed(&self) {
        let mut rest = [0_u8; BUFFER];
        while matches!(read_some(self.client, &mut rest), Ok(count) if count > 0) {}
    }
}

// ── what it is told ─────────────────────────────────────────────────────────────────────────

/// The answer to the helper, in lines of their own. Nobody waits for one that has gone.
struct Answer<'a> {
    client: &'a TcpStream,
    told: Mutex<Told>,
}

#[derive(Default)]
struct Told {
    /// Of the next piece of output.
    sequence: u64,
    is_over: bool,
}

impl Answer<'_> {
    fn told(&self) -> MutexGuard<'_, Told> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `false` when the helper has gone.
    fn write(&self, frame: &Value) -> bool {
        let frame = frame.to_string();
        let chunk = format!("{:x}\r\n{frame}\n\r\n", frame.len() + 1);
        write_all(self.client, chunk.as_bytes()).is_ok()
    }

    fn output(&self, kind: &str, bytes: &[u8]) -> bool {
        let mut told = self.told();
        let sequence = told.sequence;
        told.sequence += 1;
        told.is_over || self.write(&json!({ "type": kind, "seq": sequence, "dataBase64": encode_base64(bytes) }))
    }

    /// The last line. What else is said after it is not told.
    fn end(&self, frame: &Value) {
        self.end_with(|_| frame.clone());
    }

    /// Ends the answer without saying how the program did, because of a line that is none.
    fn refuse(&self) {
        let text = encode_base64(b"package-manager: invalid-request\n");
        self.end_with(|sequence| json!({ "type": "stderr", "seq": sequence, "dataBase64": text }));
    }

    fn end_with(&self, frame: impl FnOnce(u64) -> Value) {
        let mut told = self.told();
        if !std::mem::replace(&mut told.is_over, true) {
            let _ = self.write(&frame(told.sequence)) && write_all(self.client, b"0\r\n\r\n").is_ok();
            self.client.shutdown(Shutdown::Write).ok();
        }
    }
}

/// Tells the helper what the program says.
fn pass_on(output: Option<impl Read>, kind: &str, answer: &Answer<'_>, run: &Run) {
    let Some(mut output) = output else { return };
    let mut buffer = [0_u8; BUFFER];
    loop {
        match output.read(&mut buffer) {
            Ok(0) => return,
            Ok(count) => {
                let said = buffer.get(..count).unwrap_or_default();
                if run.stopped().is_none() && !answer.output(kind, said) {
                    run.stop(PackageStop::Cancelled);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// Gives the program what the helper sends, until that has gone.
fn take_input(mut frames: Frames<'_>, mut stdin: Option<ChildStdin>, answer: &Answer<'_>, run: &Run) {
    let mut has_ended = false;
    loop {
        let is_sound = match frames.next() {
            Next::Line(line) => match input(&line) {
                Ok(Some(bytes)) if !has_ended => {
                    // It may close its input before all of it is there.
                    if stdin.as_mut().is_some_and(|stdin| stdin.write_all(&bytes).is_err()) {
                        stdin = None;
                    }
                    true
                }
                Ok(None) if !has_ended => {
                    (stdin, has_ended) = (None, true);
                    true
                }
                _ => false,
            },
            Next::End => break,
            Next::Broken => false,
            Next::Closed => return,
        };
        if !is_sound {
            answer.refuse();
            run.stop(PackageStop::Cancelled);
            break;
        }
    }
    drop(stdin);
    frames.until_closed();
}

/// Does `work` beside the thread that stays with the program; `false` when there is no thread for it.
fn begin<'scope>(scope: &'scope Scope<'scope, '_>, work: impl FnOnce() + Send + 'scope) -> bool {
    thread::Builder::new().name("package-manager".into()).spawn_scoped(scope, work).is_ok()
}

/// The exit code of a program, or the name of the signal that ended it.
#[cfg(unix)]
fn how_it_ended(status: ExitStatus) -> (Option<i32>, Option<String>) {
    /// Those of macOS, from the first one.
    const SIGNALS: [&str; 31] = [
        "HUP", "INT", "QUIT", "ILL", "TRAP", "ABRT", "EMT", "FPE", "KILL", "BUS", "SEGV", "SYS", "PIPE", "ALRM",
        "TERM", "URG", "STOP", "TSTP", "CONT", "CHLD", "TTIN", "TTOU", "IO", "XCPU", "XFSZ", "VTALRM", "PROF", "WINCH",
        "INFO", "USR1", "USR2",
    ];
    let signal = std::os::unix::process::ExitStatusExt::signal(&status);
    let name = signal.and_then(|signal| SIGNALS.get(usize::try_from(signal).ok()?.checked_sub(1)?));
    (status.code(), name.map(|name| format!("SIG{name}")))
}

#[cfg(not(unix))]
fn how_it_ended(status: ExitStatus) -> (Option<i32>, Option<String>) {
    (status.code(), None)
}

// ── the program ─────────────────────────────────────────────────────────────────────────────

/// How a program goes.
#[derive(Default)]
pub(super) struct Run {
    state: Mutex<RunState>,
    changed: Condvar,
}

#[derive(Default)]
struct RunState {
    stopped: Option<PackageStop>,
    /// How many of its two outputs have ended.
    silent: usize,
    /// The helper has gone.
    is_alone: bool,
}

impl Run {
    fn state(&self) -> MutexGuard<'_, RunState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&self, change: impl FnOnce(&mut RunState)) {
        change(&mut self.state());
        self.changed.notify_all();
    }

    pub fn stop(&self, reason: PackageStop) {
        self.note(|state| {
            state.stopped.get_or_insert(reason);
        });
    }

    fn stopped(&self) -> Option<PackageStop> {
        self.state().stopped
    }

    /// Waits until the helper has gone, `limit` at most.
    fn wait_alone(&self, limit: Duration) {
        let waiting = self.changed.wait_timeout_while(self.state(), limit, |state| !state.is_alone);
        drop(waiting.unwrap_or_else(PoisonError::into_inner));
    }

    /// Stays with `child` until it and everything it started have ended: by themselves once nothing is left to say, or
    /// because they are told to. The reason of the latter, else how it ended.
    fn supervise(&self, child: &mut ManagedChild) -> Result<Option<ExitStatus>, PackageStop> {
        const OUTPUTS: usize = 2;
        let mut state = self.state();
        loop {
            if let Some(reason) = state.stopped {
                drop(state);
                child.stop_tree(GRACE);
                return Err(reason);
            }
            if state.silent < OUTPUTS {
                state = self.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            drop(state);
            match child.finished(GRACE) {
                Ok(None) => {
                    let looked = self.changed.wait_timeout(self.state(), LOOK_EVERY);
                    state = looked.unwrap_or_else(PoisonError::into_inner).0;
                }
                Ok(status) => return Ok(status),
                Err(_) => return Ok(None),
            }
        }
    }
}

/// Counts an output as ended, also when nobody could read it.
struct Silent<'a>(&'a Run);

impl Drop for Silent<'_> {
    fn drop(&mut self) {
        self.0.note(|state| state.silent += 1);
    }
}

/// Notes that nobody listens any more.
struct Alone<'a>(&'a Run);

impl Drop for Alone<'_> {
    fn drop(&mut self) {
        self.0.note(|state| state.is_alone = true);
    }
}

/// Something that was told to end and is not known to have.
pub(super) enum Left {
    Shell(TrackedGroup),
    Program(ManagedChild),
}

impl Left {
    fn end(&mut self) -> EndState {
        match self {
            Self::Shell(shell) => shell.end(GRACE),
            Self::Program(program) => {
                program.stop_tree(GRACE);
                program.end_state()
            }
        }
    }
}

/// One process of `Ledger::running`.
struct Running<'a>(&'a Engine);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.ledger().running -= 1;
        self.0.changed.notify_all();
    }
}

/// Told this proxy a program reaches nobody, as those in the fence do while that of the user is not known: with none it
/// would leave past it.
fn nobody() -> UserProxy {
    UserProxy { url: Redacted::new("http://127.0.0.1:1".to_owned()), bypass: Vec::new() }
}

impl Engine {
    /// Tells `left`, which `Ledger::running` counts, to end, off this thread. What does not is kept to be told again.
    pub(super) fn end(self: &Arc<Self>, mut left: Left) {
        let engine = Arc::clone(self);
        thread::spawn(move || {
            let _running = Running(&engine);
            let state = left.end();
            if state != EndState::Ended {
                engine.ledger().left.push((left, state));
            }
        });
    }

    /// Runs what `granted` stands for, once.
    fn serve(
        &self,
        client: &TcpStream,
        mut frames: Frames<'_>,
        is_ours: bool,
        granted: &Granted,
    ) -> Result<(), Refused> {
        let run = Arc::new(Run::default());
        let command = self.request(granted, &run)?;
        let served = match frames.next() {
            Next::Line(line) if is_ours => match serde_json::from_slice(&line) {
                Ok(Named { execution, node }) if execution == granted.execution && node == granted.node => {
                    if frames.is_sound() { Ok(()) } else { Err(INVALID) }
                }
                Ok(Named { .. }) => Err(ANOTHER_NODE),
                Err(_) => Err(INVALID),
            },
            _ => Err(INVALID),
        };
        let served = served.and_then(|()| if run.stopped().is_some() { Err(INACTIVE) } else { Ok(()) });
        if served.is_ok() {
            let proxy = (self.setup.user_proxy)();
            let told = proxy.clone().unwrap_or_else(|_| Some(nobody()));
            let launch = self.launch(&command, told.as_ref());
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nCache-Control: no-store\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n";
            write_all(client, head.as_bytes()).ok();
            let answer = Answer { client, told: Mutex::default() };
            match launch {
                Some(launch) => {
                    if let Err(unread) = proxy {
                        answer.output("stderr", format!("{unread}\n").as_bytes());
                    }
                    self.run(&run, &answer, frames, launch, &command);
                }
                None => answer.end(&json!({ "type": "fenced" })),
            }
        }
        if let Some(execution) = self.ledger().executions.get_mut(&granted.execution)
            && let Some(node) = execution.nodes.get_mut(&granted.node)
        {
            node.state = NodeState::Over;
        }
        served
    }

    /// Takes the command of `granted` for `run`, which is told when it has to end.
    fn request(&self, granted: &Granted, run: &Arc<Run>) -> Result<PlannedCommand, Refused> {
        let mut ledger = self.ledger();
        let execution = ledger.executions.get_mut(&granted.execution).ok_or(INACTIVE)?;
        let node = execution.nodes.get_mut(&granted.node).ok_or(CONSUMED)?;
        if !matches!(node.state, NodeState::Claimed) {
            return Err(CONSUMED);
        }
        node.state = NodeState::Requested(Arc::clone(run));
        Ok(node.command.clone())
    }

    /// Counts one more process, unless this engine is not served any more.
    fn begin(&self) -> Option<Running<'_>> {
        let mut ledger = self.ledger();
        ledger.is_open.then(|| {
            ledger.running += 1;
            Running(self)
        })
    }

    fn run(&self, run: &Run, answer: &Answer<'_>, frames: Frames<'_>, launch: Launch, command: &PlannedCommand) {
        let client = answer.client;
        let stopped = |reason: PackageStop| json!({ "type": "stopped", "reason": reason });
        let Launch { executable, args, variables } = launch;
        let spec = args.into_iter().fold(ProcessSpec::new(&executable, &command.cwd), ProcessSpec::arg);
        let spec = variables.into_iter().fold(spec, |spec, (name, value)| spec.env(name, value));
        // Whoever closes this engine waits for what was counted before, and stops it.
        let running = self.begin();
        if running.is_none() || run.stopped().is_some() {
            let reason = run.stopped().unwrap_or(PackageStop::EngineDisconnected);
            return answer.end(&stopped(reason));
        }
        let mut child = match ManagedChild::spawn(&spec) {
            Ok(child) => child,
            Err(error) => {
                let (code, name) = match error.kind() {
                    io::ErrorKind::NotFound => (127, String::from("ENOENT")),
                    io::ErrorKind::PermissionDenied => (126, String::from("EACCES")),
                    _ => (126, error.to_string()),
                };
                answer.output("stdout", &[]);
                answer.output("stderr", format!("spawn {} {name}\n", executable.display()).as_bytes());
                return answer.end(&json!({ "type": "exit", "exitCode": code, "signal": null }));
            }
        };
        // Before this the helper reads nothing of what the command was given.
        answer.output("stdout", &[]);
        let (stdin, stdout, stderr) = (child.take_stdin(), child.take_stdout(), child.take_stderr());
        thread::scope(|scope| {
            let (silent_out, silent_err, alone) = (Silent(run), Silent(run), Alone(run));
            let outputs = begin(scope, move || {
                let _silent = silent_out;
                pass_on(stdout, "stdout", answer, run);
            }) && begin(scope, move || {
                let _silent = silent_err;
                pass_on(stderr, "stderr", answer, run);
            });
            let is_served = outputs
                && begin(scope, move || {
                    let _alone = alone;
                    take_input(frames, stdin, answer, run);
                    run.stop(PackageStop::Cancelled);
                });
            if !is_served {
                run.stop(PackageStop::Cancelled);
            }
            let ended = run.supervise(&mut child);
            let state = child.end_state();
            if state != EndState::Ended {
                self.ledger().left.push((Left::Program(child), state));
            }
            // It ended or is kept as what did not, whether or not the helper hears it.
            drop(running);
            answer.end(&match ended {
                Ok(status) => {
                    let (code, signal) = status.map_or((None, None), how_it_ended);
                    let code = code.or(if signal.is_some() { None } else { Some(126) });
                    json!({ "type": "exit", "exitCode": code, "signal": signal })
                }
                Err(reason) => stopped(reason),
            });
            // Closing a socket with unread bytes resets it, which can cost the helper the answer.
            run.wait_alone(FAREWELL);
            client.shutdown(Shutdown::Both).ok();
        });
    }
}
