//! Terminal sessions as the host and a PTY backend share them (ADR-059: opening a terminal takes its
//! PTY), and the backend of this system. A session runs under one generation of one terminal lease,
//! its output is read as ordered chunks, and releasing it ends the processes it started.
//!
//! [`SystemPtySupervisor`] calls no unsafe API. On macOS the system's own `script` allocates the
//! terminal and copies it to pipes; on Windows a session is a command runner over pipes, without the
//! line editing and resizing of a console. No other system has a backend.
//!
//! What a session runs can leave its shell's process group, so a macOS session is ended through the
//! process table: every process on its terminal and every descendant is told that the terminal closed,
//! and whichever of those same processes still runs once the grace has passed is killed. A process
//! that detached from both before the release is out of reach, as it is in every terminal.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ChildStdin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, ResourceLease};

use crate::fence::{CompiledSeatbeltProfile, SeatbeltCommand};
use crate::process::{ManagedChild, ProcessSpec, StopOutcome};
use crate::subprocess::{ToolRun, run, windows_system_tool};
use crate::{HostTarget, host_target};

/// Size of a terminal in character cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PtySize {
    pub columns: u16,
    pub rows: u16,
}

/// What a terminal session runs.
#[derive(Clone, PartialEq, Eq)]
pub struct PtySessionSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub working_dir: PathBuf,
    /// The whole environment of the session; nothing of the parent's passes unless named here.
    pub env: Vec<(OsString, OsString)>,
    pub size: PtySize,
}

impl std::fmt::Debug for PtySessionSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Arguments and values may be secrets; only the argument count and variable names are shown.
        let names: Vec<_> = self.env.iter().map(|(name, _)| name).collect();
        f.debug_struct("PtySessionSpec")
            .field("program", &self.program)
            .field("args", &self.args.len())
            .field("working_dir", &self.working_dir)
            .field("env", &names)
            .field("size", &self.size)
            .finish()
    }
}

/// Names the session of one lease generation, so a stale handle never reaches the session of a later
/// holder of the same lease.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PtySessionHandle {
    pub lease: LeaseId,
    pub generation: LeaseGeneration,
}

impl From<&ResourceLease> for PtySessionHandle {
    fn from(lease: &ResourceLease) -> Self {
        Self { lease: lease.lease_id, generation: lease.generation }
    }
}

/// Bytes a session wrote to its terminal. Chunks of one session count up from 0 without a gap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PtyOutputChunk {
    pub sequence: u64,
    pub bytes: Vec<u8>,
}

/// Why a terminal operation did not take place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PtyError {
    #[error("the terminal could not be started: {0}")]
    Spawn(io::ErrorKind),
    #[error("no terminal runs under this lease generation")]
    UnknownSession,
    #[error("the terminal could not be read, written or resized: {0}")]
    Io(io::ErrorKind),
}

/// Runs terminal sessions and owns their processes. One session never affects another's.
pub trait PtySupervisor: Send + Sync {
    /// Starts `spec` under `lease`.
    fn open(&self, lease: &ResourceLease, spec: &PtySessionSpec) -> Result<PtySessionHandle, PtyError>;

    /// Hands `input` to the session as typed.
    fn write(&self, session: PtySessionHandle, input: &[u8]) -> Result<(), PtyError>;

    /// Refused with [`io::ErrorKind::WouldBlock`] while the terminal is still being set up, which is over before
    /// the program writes anything.
    fn resize(&self, session: PtySessionHandle, size: PtySize) -> Result<(), PtyError>;

    /// Whether the terminal of `session` is set up by now, and takes a size.
    fn takes_size(&self, _session: PtySessionHandle) -> bool {
        true
    }

    /// `wake` is called from now on whenever a session has output nobody took yet, takes a size, or ended: on
    /// any thread, and once for however much comes before it is taken. One that never calls it is asked now
    /// and then.
    fn wake_on_output(&self, _wake: Arc<dyn Fn() + Send + Sync>) {}

    /// Whether what runs in `session` is fenced in.
    fn is_fenced(&self, _session: PtySessionHandle) -> bool {
        false
    }

    /// The output since the last call, in order; empty when there is none. Never waits for more.
    fn take_output(&self, session: PtySessionHandle) -> Result<Vec<PtyOutputChunk>, PtyError>;

    /// Takes the session away and returns at once: `session` names nothing afterwards. Every process
    /// it started is told that its terminal closed and is ended forcibly once `grace` has passed, off
    /// the calling thread, which may be the one that draws.
    fn release(&self, session: PtySessionHandle, grace: Duration) -> Result<(), PtyError>;

    /// Ends every session, those still starting or ending included. Waits until `deadline` at most and
    /// returns how many may still have a process running then. Nothing opens while the ones it met end;
    /// what is opened later is a session like any other, as after a data clear.
    fn shutdown(&self, deadline: Instant) -> usize;
}

/// Output of one session kept until it is taken. A session that writes more waits, as it does on a
/// terminal that does not scroll; nothing it wrote is dropped.
const OUTPUT_BUFFER_BYTES: usize = 256 * 1024;
/// Input of one session accepted and not yet read by it.
const INPUT_BUFFER_BYTES: usize = 1024 * 1024;
const READ_CHUNK_BYTES: usize = 16 * 1024;
/// Deadline of one run of a system tool.
const TOOL_TIMEOUT: Duration = Duration::from_secs(5);
const PROCESS_TABLE_BYTES: usize = 8 * 1024 * 1024;
/// How long killed processes are waited for before a session counts as still running.
const KILL_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest a session of an ending application may take to end by itself.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(1);
/// How long dropping the supervisor waits for its sessions.
const DROP_TIMEOUT: Duration = Duration::from_secs(3);

/// What [`BOOT`] writes when it is done with the terminal. Nothing before the program writes one of its own.
const UP: u8 = 0;

/// Sets the size of the new terminal and says so with [`UP`], then becomes the program: `rows columns program args…`. An
/// application started in the background of a shell ignores interrupts, and all it starts would too:
/// the interrupt key would do nothing. Of the system's shells only zsh can undo that.
const BOOT: &str = r#"trap - HUP INT QUIT TERM TSTP TTIN TTOU; unset SCRIPT OLDPWD
/bin/stty rows "$1" cols "$2" 2>/dev/null; shift 2; printf '\0'; exec "$@""#;

/// What a session in one directory runs under.
#[derive(Clone, Default)]
pub struct SessionTerms {
    /// `None` says that no fence of this system applies; it is the caller's decision and never a
    /// fallback of the supervisor.
    pub fence: Option<CompiledSeatbeltProfile>,
    /// Variables beside those of the session's own spec: its way to the network, whose values are
    /// secrets.
    pub env: Vec<(OsString, OsString)>,
}

/// Decides the terms of a session in this directory, anew for every session: the folders the user
/// granted may have changed since the last one.
pub type SessionFence = dyn Fn(&Path) -> Result<SessionTerms, PtyError> + Send + Sync;

/// The user's interactive shell in `working_dir`. The desktop's environment may hold credentials of
/// its own, so only what a shell needs passes; the user's profile sets the rest.
pub fn interactive_shell(working_dir: &Path, size: PtySize) -> PtySessionSpec {
    shell_of(host_target(), working_dir, size, |name| std::env::var_os(name))
}

/// [`interactive_shell`] of `target`, where `variable` reads the desktop's own environment.
fn shell_of(
    target: HostTarget,
    working_dir: &Path,
    size: PtySize,
    variable: impl Fn(&str) -> Option<OsString>,
) -> PtySessionSpec {
    let (program, args, names) = if target == HostTarget::Windows {
        // The user's own proxy is among them: nothing fences this shell, so it leaves the way they set up.
        const NAMES: &[&str] = &[
            "ALLUSERSPROFILE",
            "ALL_PROXY",
            "APPDATA",
            "COMPUTERNAME",
            "COMSPEC",
            "HOMEDRIVE",
            "HOMEPATH",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "LOCALAPPDATA",
            "NO_PROXY",
            "NUMBER_OF_PROCESSORS",
            "OS",
            "PATH",
            "PATHEXT",
            "PROCESSOR_ARCHITECTURE",
            "PROGRAMDATA",
            "PROGRAMFILES",
            "PROGRAMFILES(X86)",
            "PUBLIC",
            "SYSTEMDRIVE",
            "SYSTEMROOT",
            "TEMP",
            "TMP",
            "USERDOMAIN",
            "USERNAME",
            "USERPROFILE",
            "WINDIR",
        ];
        (windows_system_tool("cmd.exe"), Vec::new(), NAMES)
    } else {
        const NAMES: &[&str] = &[
            "HOME",
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
            "LOGNAME",
            "PATH",
            "SHELL",
            "SSH_AUTH_SOCK",
            "TMPDIR",
            "USER",
            "ZDOTDIR",
        ];
        let chosen = variable("SHELL").map(PathBuf::from).filter(|shell| shell.is_absolute());
        let shell = chosen.filter(|shell| shell.is_file()).unwrap_or_else(|| PathBuf::from("/bin/zsh"));
        (shell, vec![OsString::from("-l")], NAMES)
    };
    let mut env: Vec<(OsString, OsString)> =
        names.iter().filter_map(|name| variable(name).map(|value| (OsString::from(name), value))).collect();
    // The page draws the screen of an xterm; a command runner over pipes has none.
    let terminal = if target == HostTarget::Windows { "dumb" } else { "xterm-256color" };
    env.push((OsString::from("TERM"), OsString::from(terminal)));
    // An application started from the Finder has no locale; a shell without one garbles other scripts.
    let localized = ["LANG", "LC_ALL", "LC_CTYPE"];
    if target != HostTarget::Windows && !env.iter().any(|(name, _)| localized.iter().any(|known| name == known)) {
        env.push((OsString::from("LC_CTYPE"), OsString::from("UTF-8")));
    }
    PtySessionSpec { program, args, working_dir: working_dir.to_path_buf(), env, size }
}

/// Gives `copy`, which is about to take the place of `original`, the permissions of that file: a script
/// a terminal can run stays one after its text is saved. A file nobody may write is refused, as opening
/// it to write would be.
pub fn keep_permissions(original: &Path, copy: &Path) -> io::Result<()> {
    let permissions = std::fs::metadata(original)?.permissions();
    if permissions.readonly() {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    std::fs::set_permissions(copy, permissions)
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every change below is made whole before its guard drops.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a session wrote and nobody took yet.
#[derive(Default)]
struct OutputState {
    chunks: VecDeque<Vec<u8>>,
    bytes: usize,
    next: u64,
    /// Pipes that are still read.
    open: usize,
    /// Nobody takes the output any more: it is read and dropped, so the session can end.
    abandoned: bool,
    /// The terminal is set up: from now on its size is the one it is told.
    is_up: bool,
}

/// Who is told that there is output, once somebody wants to know.
type OnOutput = OnceLock<Arc<dyn Fn() + Send + Sync>>;

#[derive(Default)]
struct Output {
    state: Mutex<OutputState>,
    room: Condvar,
    heard: Arc<OnOutput>,
}

impl Output {
    fn tell(&self) {
        if let Some(wake) = self.heard.get() {
            wake();
        }
    }

    fn push(&self, bytes: &[u8]) {
        let mut state = locked(&self.state);
        while state.bytes >= OUTPUT_BUFFER_BYTES && !state.abandoned {
            state = self.room.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        if state.abandoned {
            return;
        }
        let is_first = state.chunks.is_empty();
        state.bytes += bytes.len();
        state.chunks.push_back(bytes.to_vec());
        drop(state);
        if is_first {
            self.tell();
        }
    }

    /// The chunks nobody took yet; `None` once there are none and no more can come.
    fn take(&self) -> Option<Vec<PtyOutputChunk>> {
        let mut state = locked(&self.state);
        if state.chunks.is_empty() && state.open == 0 {
            return None;
        }
        state.bytes = 0;
        let first = state.next;
        let chunks: Vec<PtyOutputChunk> =
            (first..).zip(state.chunks.drain(..)).map(|(sequence, bytes)| PtyOutputChunk { sequence, bytes }).collect();
        state.next += chunks.len() as u64;
        drop(state);
        self.room.notify_all();
        Some(chunks)
    }

    fn abandon(&self) {
        let mut state = locked(&self.state);
        state.abandoned = true;
        state.chunks.clear();
        drop(state);
        self.room.notify_all();
    }

    /// `read` without the first [`UP`], after which the terminal is set up.
    fn without_up<'a>(&self, read: &'a [u8]) -> [&'a [u8]; 2] {
        let mut state = locked(&self.state);
        let up = read.iter().position(|byte| *byte == UP).filter(|_| !state.is_up);
        state.is_up |= up.is_some();
        drop(state);
        if up.is_some() {
            // The program may never write anything, and its size waits for this.
            self.tell();
        }
        up.map_or([read, &[]], |up| [&read[..up], &read[up + 1..]])
    }

    /// Reads `pipe` to its end on its own thread.
    fn follow(self: &Arc<Self>, mut pipe: impl Read + Send + 'static) -> io::Result<()> {
        locked(&self.state).open += 1;
        let output = Arc::clone(self);
        let reader = move || {
            let mut chunk = vec![0u8; READ_CHUNK_BYTES];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => {
                        let parts = output.without_up(&chunk[..read]);
                        parts.into_iter().filter(|part| !part.is_empty()).for_each(|part| output.push(part));
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            locked(&output.state).open -= 1;
            output.tell();
        };
        thread::Builder::new().name(String::from("terminal-output")).spawn(reader).map(drop)
    }
}

/// The way of typed bytes to a session. A session that does not read holds only its own writer.
struct Input {
    queue: Sender<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
}

impl Input {
    fn start(pipe: ChildStdin) -> io::Result<Self> {
        let (queue, typed) = channel::<Vec<u8>>();
        let waiting = Arc::new(AtomicUsize::new(0));
        let left = Arc::clone(&waiting);
        let writer = move || Self::pass_on(pipe, &typed, &left);
        thread::Builder::new().name(String::from("terminal-input")).spawn(writer)?;
        Ok(Self { queue, waiting })
    }

    fn pass_on(mut pipe: ChildStdin, typed: &Receiver<Vec<u8>>, waiting: &AtomicUsize) {
        while let Ok(bytes) = typed.recv() {
            if pipe.write_all(&bytes).and_then(|()| pipe.flush()).is_err() {
                return;
            }
            waiting.fetch_sub(bytes.len(), Ordering::AcqRel);
        }
    }

    fn send(&self, bytes: &[u8]) -> Result<(), PtyError> {
        let accepted = self.waiting.try_update(Ordering::AcqRel, Ordering::Acquire, |waiting| {
            waiting.checked_add(bytes.len()).filter(|total| *total <= INPUT_BUFFER_BYTES)
        });
        accepted.map_err(|_| PtyError::Io(io::ErrorKind::WouldBlock))?;
        // The writer ends with the session.
        self.queue.send(bytes.to_vec()).map_err(|_| PtyError::UnknownSession)
    }
}

/// One running session.
struct Session {
    child: ManagedChild,
    input: Input,
    output: Arc<Output>,
    is_fenced: bool,
}

impl Session {
    fn start(
        spec: &PtySessionSpec,
        fence: Option<&CompiledSeatbeltProfile>,
        heard: &Arc<OnOutput>,
    ) -> io::Result<Self> {
        // `script` would start and report a missing program only as text on the terminal.
        if !std::fs::metadata(&spec.program)?.is_file() {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        Self::over(ManagedChild::spawn(&command_of(spec, fence)?)?, fence.is_some(), heard)
    }

    /// The session that `child` runs.
    fn over(mut child: ManagedChild, is_fenced: bool, heard: &Arc<OnOutput>) -> io::Result<Self> {
        let output = Arc::new(Output { heard: Arc::clone(heard), ..Output::default() });
        if let Some(pipe) = child.take_stdout() {
            output.follow(pipe)?;
        }
        if let Some(pipe) = child.take_stderr() {
            output.follow(pipe)?;
        }
        let pipe = child.take_stdin().ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        Ok(Self { child, input: Input::start(pipe)?, output, is_fenced })
    }

    /// Ends every process of the session; `false` when one may still run. `kill_at` is asked each
    /// time: an ending application waits for less.
    fn end(mut self, kill_at: impl Fn() -> Instant) -> bool {
        self.output.abandon();
        if host_target() == HostTarget::Windows {
            let grace = kill_at().saturating_duration_since(Instant::now());
            return self.child.stop(grace) != StopOutcome::Unreaped;
        }
        let ended = end_terminal(self.child.pid(), kill_at);
        // Nothing is left on the terminal, or nothing more can be done about it.
        (self.child.stop(Duration::ZERO) != StopOutcome::Unreaped) && ended
    }
}

/// The command that runs `program` on a new terminal of macOS.
fn on_a_terminal(program: PathBuf, args: Vec<OsString>, size: PtySize) -> (PathBuf, Vec<OsString>) {
    let boot = ["-q", "/dev/null", "/bin/zsh", "-f", "-c", BOOT, "zsh"].map(OsString::from);
    let size = [size.rows, size.columns].map(|cells| OsString::from(cells.to_string()));
    let args = boot.into_iter().chain(size).chain([program.into_os_string()]).chain(args).collect();
    (PathBuf::from("/usr/bin/script"), args)
}

/// The process that runs `spec`.
fn command_of(spec: &PtySessionSpec, fence: Option<&CompiledSeatbeltProfile>) -> io::Result<ProcessSpec> {
    let (program, args) = match fence {
        Some(profile) => {
            let fenced = SeatbeltCommand::new(profile, &spec.program, &spec.args);
            (fenced.program, fenced.args)
        }
        None => (spec.program.clone(), spec.args.clone()),
    };
    let (program, args) = match host_target() {
        HostTarget::MacOs => on_a_terminal(program, args, spec.size),
        HostTarget::Windows => (program, args),
        HostTarget::Linux | HostTarget::Other => return Err(io::Error::from(io::ErrorKind::Unsupported)),
    };
    let command = args.into_iter().fold(ProcessSpec::new(program, &spec.working_dir), ProcessSpec::arg);
    Ok(spec.env.iter().fold(command, |command, (name, value)| command.env(name, value)))
}

/// One row of the process table.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TableRow {
    pid: u32,
    parent: u32,
    /// `ttys004`, or `??` for a process without a terminal.
    terminal: String,
    /// When it started; with the id it tells a process from a later one of the same id.
    started: String,
}

/// The rows of `ps -o pid=,ppid=,tty=,stat=,lstart=`. A process that ended and was not reaped yet
/// (`Z`) runs nothing.
fn table_rows(printed: &str) -> Vec<TableRow> {
    let row = |line: &str| {
        let mut fields = line.split_whitespace();
        let (pid, parent) = (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?);
        let terminal = fields.next()?.to_owned();
        let running = !fields.next()?.starts_with('Z');
        let started = fields.collect::<Vec<_>>().join(" ");
        running.then_some(TableRow { pid, parent, terminal, started })
    };
    printed.lines().filter_map(row).collect()
}

fn process_table() -> Option<Vec<TableRow>> {
    let args = ["-A", "-o", "pid=,ppid=,tty=,stat=,lstart="].map(OsString::from).to_vec();
    let tool = ToolRun {
        program: Path::new("/bin/ps"),
        args,
        stdin: Vec::new(),
        timeout: TOOL_TIMEOUT,
        stdout_cap: PROCESS_TABLE_BYTES,
    };
    let listed = run(tool).ok().filter(|listed| listed.status.success() && !listed.truncated)?;
    Some(table_rows(&String::from_utf8_lossy(&listed.stdout)))
}

/// The terminal `script` (process `leader`) allocated: the one its child runs on.
fn terminal_of(table: &[TableRow], leader: u32) -> Option<&str> {
    let child = table.iter().find(|row| row.parent == leader)?;
    (!child.terminal.starts_with('?')).then_some(child.terminal.as_str())
}

/// The processes of a session, as far as the process table showed them so far.
struct Members {
    leader: u32,
    /// The terminal, while its leader holds it.
    terminal: Option<String>,
    /// Start of each process by its id. One that was seen stays a member after its parent ended.
    known: BTreeMap<u32, String>,
}

impl Members {
    /// Adds what `table` shows for the first time and returns the members that still run.
    fn running(&mut self, table: &[TableRow]) -> Vec<u32> {
        // `script` holds the terminal. Once it has ended the system hands the same name to the next
        // terminal that opens, whose processes are none of this session's.
        self.terminal = table
            .iter()
            .any(|row| row.pid == self.leader)
            .then(|| self.terminal.take().or_else(|| terminal_of(table, self.leader).map(str::to_owned)))
            .flatten();
        self.known.retain(|pid, started| table.iter().any(|row| row.pid == *pid && row.started == *started));
        loop {
            let found: Vec<&TableRow> = table
                .iter()
                .filter(|row| row.pid != self.leader && !self.known.contains_key(&row.pid))
                .filter(|row| {
                    row.parent == self.leader
                        || self.known.contains_key(&row.parent)
                        || self.terminal.as_ref() == Some(&row.terminal)
                })
                .collect();
            if found.is_empty() {
                return self.known.keys().copied().collect();
            }
            self.known.extend(found.into_iter().map(|row| (row.pid, row.started.clone())));
        }
    }
}

fn signal(name: &str, processes: &[u32]) {
    let args = ["-s", name, "--"].map(OsString::from).into_iter();
    let args = args.chain(processes.iter().map(|pid| OsString::from(pid.to_string()))).collect();
    let stdout_cap = READ_CHUNK_BYTES;
    // A process that ended meanwhile makes `kill` fail; the process table tells what still runs.
    run(ToolRun { program: Path::new("/bin/kill"), args, stdin: Vec::new(), timeout: TOOL_TIMEOUT, stdout_cap }).ok();
}

/// Hangs up on every process of the terminal `leader` allocated and kills what still runs at
/// `kill_at`. `false` when some of it may be left.
fn end_terminal(leader: u32, kill_at: impl Fn() -> Instant) -> bool {
    let mut members = Members { leader, terminal: None, known: BTreeMap::new() };
    let mut told: BTreeMap<u32, String> = BTreeMap::new();
    let mut pause = Duration::from_millis(20);
    loop {
        let Some(table) = process_table() else { return false };
        let running = members.running(&table);
        if running.is_empty() {
            return true;
        }
        let now = Instant::now();
        let deadline = kill_at();
        if now >= deadline {
            if now >= deadline + KILL_TIMEOUT {
                return false;
            }
            signal("KILL", &running);
        } else {
            let new: Vec<u32> = running.into_iter().filter(|pid| told.get(pid) != members.known.get(pid)).collect();
            if !new.is_empty() {
                // A stopped process hears of the hang-up only once it continues.
                signal("HUP", &new);
                signal("CONT", &new);
                told.clone_from(&members.known);
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        thread::sleep(if left.is_zero() { Duration::from_millis(20) } else { pause.min(left) });
        pause = (pause * 2).min(Duration::from_millis(200));
    }
}

/// A session that is being started.
#[derive(Clone, Copy, Default)]
struct Opening {
    /// Released before it had started: it ends as soon as it has, with this grace.
    released: Option<Duration>,
}

#[derive(Default)]
struct Sessions {
    opening: BTreeMap<PtySessionHandle, Opening>,
    running: BTreeMap<PtySessionHandle, Session>,
    /// Sessions being ended off-thread.
    ending: usize,
    /// Sessions that were ended without confirming that nothing of them runs.
    unconfirmed: usize,
    /// Set by a shutdown until all it met has ended: nothing opens, and what still ends is killed by
    /// then.
    closed: Option<Instant>,
}

impl Sessions {
    /// Sessions that are starting or ending.
    fn busy(&self) -> usize {
        self.opening.len() + self.ending
    }

    /// Lets sessions open again once a shutdown has nothing left to end.
    fn settle(&mut self) {
        if self.busy() == 0 {
            self.closed = None;
        }
    }
}

#[derive(Default)]
struct Shared {
    sessions: Mutex<Sessions>,
    /// Notified when a session has started or ended.
    changed: Condvar,
    /// Who is told that a session has output.
    heard: Arc<OnOutput>,
}

impl Shared {
    /// Ends `session`, which `sessions` holds no more, off the calling thread.
    fn end(self: &Arc<Self>, sessions: &mut Sessions, session: Session, grace: Duration) {
        sessions.ending += 1;
        let shared = Arc::clone(self);
        let asked = Instant::now();
        let ending = move || {
            let kill_at = || {
                let own = asked + grace;
                locked(&shared.sessions).closed.map_or(own, |closing| closing.min(own))
            };
            let ended = session.end(kill_at);
            let mut sessions = locked(&shared.sessions);
            sessions.ending -= 1;
            sessions.unconfirmed += usize::from(!ended);
            sessions.settle();
            drop(sessions);
            shared.changed.notify_all();
        };
        if thread::Builder::new().name(String::from("terminal-end")).spawn(ending).is_err() {
            // The session went with the thread that could not start, which killed its leader only.
            sessions.ending -= 1;
            sessions.unconfirmed += 1;
            sessions.settle();
        }
    }
}

/// Runs the terminal sessions of this application on the system it was built for.
pub struct SystemPtySupervisor {
    fence: Box<SessionFence>,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for SystemPtySupervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sessions = locked(&self.shared.sessions);
        f.debug_struct("SystemPtySupervisor")
            .field("running", &sessions.running.len())
            .field("ending", &sessions.ending)
            .finish_non_exhaustive()
    }
}

impl SystemPtySupervisor {
    /// A supervisor whose sessions each start under what `fence` decides for their directory
    /// (ADR-051#sandbox: a terminal never lifts the fence by itself).
    pub fn new(fence: impl Fn(&Path) -> Result<SessionTerms, PtyError> + Send + Sync + 'static) -> Self {
        Self { fence: Box::new(fence), shared: Arc::default() }
    }

    fn sessions(&self) -> MutexGuard<'_, Sessions> {
        locked(&self.shared.sessions)
    }

    fn start(&self, spec: &PtySessionSpec) -> Result<Session, PtyError> {
        let SessionTerms { fence, env } = (self.fence)(&spec.working_dir)?;
        let env = spec.env.iter().cloned().chain(env).collect();
        let spec = PtySessionSpec { env, ..spec.clone() };
        Session::start(&spec, fence.as_ref(), &self.shared.heard).map_err(|error| PtyError::Spawn(error.kind()))
    }
}

impl PtySupervisor for SystemPtySupervisor {
    fn open(&self, lease: &ResourceLease, spec: &PtySessionSpec) -> Result<PtySessionHandle, PtyError> {
        let handle = PtySessionHandle::from(lease);
        {
            let mut sessions = self.sessions();
            if sessions.closed.is_some() {
                return Err(PtyError::Spawn(io::ErrorKind::Interrupted));
            }
            if sessions.running.contains_key(&handle) || sessions.opening.contains_key(&handle) {
                return Err(PtyError::Spawn(io::ErrorKind::AlreadyExists));
            }
            sessions.opening.insert(handle, Opening::default());
        }
        let started = self.start(spec);
        let mut sessions = self.sessions();
        let released = sessions.opening.remove(&handle).and_then(|opening| opening.released);
        let opened = match (started, released, sessions.closed) {
            (Err(error), _, _) => Err(error),
            (Ok(session), None, None) => {
                sessions.running.insert(handle, session);
                Ok(handle)
            }
            // It was closed while it started, so nobody would ever end it.
            (Ok(session), released, _) => {
                self.shared.end(&mut sessions, session, released.unwrap_or(SHUTDOWN_GRACE));
                Err(PtyError::Spawn(io::ErrorKind::Interrupted))
            }
        };
        sessions.settle();
        drop(sessions);
        self.shared.changed.notify_all();
        opened
    }

    fn write(&self, session: PtySessionHandle, input: &[u8]) -> Result<(), PtyError> {
        let sessions = self.sessions();
        let session = sessions.running.get(&session).ok_or(PtyError::UnknownSession)?;
        if host_target() == HostTarget::Windows {
            // A pipe has no line discipline that turns the return key into a line end.
            let lines =
                input.iter().flat_map(|byte| if *byte == b'\r' { &b"\r\n"[..] } else { std::slice::from_ref(byte) });
            return session.input.send(&lines.copied().collect::<Vec<u8>>());
        }
        session.input.send(input)
    }

    /// Runs two short system tools on the calling thread.
    fn resize(&self, session: PtySessionHandle, size: PtySize) -> Result<(), PtyError> {
        let (leader, is_up) = {
            let sessions = self.sessions();
            let running = sessions.running.get(&session).ok_or(PtyError::UnknownSession)?;
            (running.child.pid(), locked(&running.output.state).is_up)
        };
        if host_target() != HostTarget::MacOs {
            return Err(PtyError::Io(io::ErrorKind::Unsupported));
        }
        if !is_up {
            return Err(PtyError::Io(io::ErrorKind::WouldBlock));
        }
        let unknown = PtyError::Io(io::ErrorKind::Other);
        let table = process_table().ok_or(unknown)?;
        let device = format!("/dev/{}", terminal_of(&table, leader).ok_or(PtyError::Io(io::ErrorKind::NotFound))?);
        let (rows, columns) = (size.rows.to_string(), size.columns.to_string());
        let args = ["-f", &device, "rows", &rows, "cols", &columns].map(OsString::from).to_vec();
        let program = Path::new("/bin/stty");
        let stdout_cap = READ_CHUNK_BYTES;
        match run(ToolRun { program, args, stdin: Vec::new(), timeout: TOOL_TIMEOUT, stdout_cap }) {
            Ok(done) if done.status.success() => Ok(()),
            _ => Err(unknown),
        }
    }

    fn takes_size(&self, session: PtySessionHandle) -> bool {
        self.sessions().running.get(&session).is_some_and(|session| locked(&session.output.state).is_up)
    }

    fn wake_on_output(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.shared.heard.set(wake).ok();
    }

    fn is_fenced(&self, session: PtySessionHandle) -> bool {
        self.sessions().running.get(&session).is_some_and(|session| session.is_fenced)
    }

    fn take_output(&self, session: PtySessionHandle) -> Result<Vec<PtyOutputChunk>, PtyError> {
        let mut sessions = self.sessions();
        let running = sessions.running.get(&session).ok_or(PtyError::UnknownSession)?;
        if let Some(chunks) = running.output.take() {
            return Ok(chunks);
        }
        // Its program ended and everything it wrote was taken: only the leader is left to reap.
        if let Some(ended) = sessions.running.remove(&session) {
            self.shared.end(&mut sessions, ended, Duration::ZERO);
        }
        Err(PtyError::UnknownSession)
    }

    fn release(&self, session: PtySessionHandle, grace: Duration) -> Result<(), PtyError> {
        let mut sessions = self.sessions();
        if let Some(running) = sessions.running.remove(&session) {
            self.shared.end(&mut sessions, running, grace);
            return Ok(());
        }
        let opening = sessions.opening.get_mut(&session).ok_or(PtyError::UnknownSession)?;
        opening.released = Some(grace);
        Ok(())
    }

    fn shutdown(&self, deadline: Instant) -> usize {
        let mut sessions = self.sessions();
        let now = Instant::now();
        // Half of the time is left to confirm that what was killed has gone.
        let kill_at = now + (deadline.saturating_duration_since(now) / 2).min(SHUTDOWN_GRACE);
        sessions.closed = Some(sessions.closed.map_or(kill_at, |closing| closing.min(kill_at)));
        for (_, session) in std::mem::take(&mut sessions.running) {
            self.shared.end(&mut sessions, session, SHUTDOWN_GRACE);
        }
        loop {
            let busy = sessions.busy();
            let left = deadline.saturating_duration_since(Instant::now());
            if busy == 0 || left.is_zero() {
                sessions.settle();
                return busy + sessions.unconfirmed;
            }
            let waited = self.shared.changed.wait_timeout(sessions, left);
            sessions = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

impl Drop for SystemPtySupervisor {
    /// No session outlives the supervisor that owns it.
    fn drop(&mut self) {
        self.shutdown(Instant::now() + DROP_TIMEOUT);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::primitives::LeaseOwner;

    use super::*;

    fn row(pid: u32, parent: u32, terminal: &str, started: &str) -> TableRow {
        TableRow { pid, parent, terminal: terminal.to_owned(), started: started.to_owned() }
    }

    #[test]
    fn the_process_table_is_read_without_the_processes_that_ended() {
        // `ps -A -o pid=,ppid=,tty=,stat=,lstart=` on macOS 26.3, with one zombie.
        let printed = "    1     0 ??       Ss   Tue Dec 22 08:01:02 2026    \n\
                       35089 35088 ttys009  Ss+  Tue Dec 22 10:15:09 2026    \n\
                       35094 35089 ttys009  Z    Tue Dec 22 10:15:10 2026    \n";
        let expected =
            [row(1, 0, "??", "Tue Dec 22 08:01:02 2026"), row(35089, 35088, "ttys009", "Tue Dec 22 10:15:09 2026")];
        assert_eq!(table_rows(printed), expected);
    }

    #[test]
    fn a_session_keeps_its_own_processes_and_never_takes_those_of_a_reused_name_or_id() {
        let mut members = Members { leader: 10, terminal: None, known: BTreeMap::new() };
        let table = [
            row(10, 1, "??", "a"),
            row(11, 10, "ttys001", "b"),
            // In a group of its own, on the terminal, its parent already gone.
            row(12, 1, "ttys001", "c"),
            // Left the terminal, still below the shell.
            row(13, 11, "??", "d"),
            row(14, 1, "ttys002", "e"),
        ];
        assert_eq!(members.running(&table), [11, 12, 13]);

        // The shell and `script` ended: what was seen is still known, the terminal's name is not ours.
        let table = [row(12, 1, "??", "c"), row(13, 1, "??", "other"), row(20, 1, "ttys001", "f")];
        assert_eq!(members.running(&table), [12], "neither a reused id nor a reused terminal is ours");
    }

    #[test]
    fn a_handle_names_one_generation_of_its_lease() {
        let lease = |generation| ResourceLease {
            lease_id: LeaseId::new(7),
            owner: LeaseOwner::Application,
            generation: LeaseGeneration::new(generation),
        };
        assert_eq!(PtySessionHandle::from(&lease(1)), PtySessionHandle::from(&lease(1)));
        assert_ne!(PtySessionHandle::from(&lease(1)), PtySessionHandle::from(&lease(2)));
    }

    #[test]
    fn a_printed_spec_shows_no_argument_and_no_environment_value() {
        let spec = PtySessionSpec {
            program: PathBuf::from("shell"),
            args: vec![OsString::from("argument-secret")],
            working_dir: PathBuf::from("project"),
            env: vec![(OsString::from("TOKEN"), OsString::from("value-secret"))],
            size: PtySize { columns: 80, rows: 24 },
        };
        let printed = format!("{spec:?}");
        assert!(printed.contains("TOKEN") && !printed.contains("secret"), "{printed}");
    }

    #[test]
    fn a_shell_starts_in_its_folder_on_an_xterm_and_with_named_variables_only() {
        let spec = interactive_shell(Path::new("/project"), PtySize { columns: 100, rows: 30 });
        assert_eq!((spec.working_dir.as_path(), spec.size.columns), (Path::new("/project"), 100));
        let value = |name: &str| spec.env.iter().find(|(known, _)| known == name).map(|(_, value)| value.clone());
        let on = |target| shell_of(target, Path::new("/project"), spec.size, |_| None).env;
        let terminal = |env: Vec<(OsString, OsString)>| env.into_iter().find(|(name, _)| name == "TERM").unwrap().1;
        assert_eq!(terminal(on(HostTarget::MacOs)), "xterm-256color");
        assert_eq!(terminal(on(HostTarget::Windows)), "dumb", "a command runner over pipes has no screen");
        // Cargo sets this one for every test: a variable of the desktop itself does not pass.
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some() && value("CARGO_MANIFEST_DIR").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_takes_the_place_of_a_script_can_still_be_run() {
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!("cp-permissions-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let (script, copy) = (base.join("run.sh"), base.join("copy"));
        for file in [&script, &copy] {
            std::fs::write(file, "echo").unwrap();
        }
        let mode = |file: &Path| std::fs::metadata(file).unwrap().permissions().mode() & 0o777;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o750)).unwrap();
        keep_permissions(&script, &copy).unwrap();
        assert_eq!(mode(&copy), 0o750);
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o444)).unwrap();
        assert_eq!(keep_permissions(&script, &copy).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(mode(&copy), 0o750);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// EP-13: nothing fences a terminal of Windows, so it leaves the way its user set up. On macOS the
    /// caller names the way out, and the user's own variables would lead around it.
    #[test]
    fn a_windows_shell_keeps_the_proxy_its_user_set_up_and_a_fenced_one_is_told_its_own() {
        let proxy = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"];
        let theirs = |name: &str| Some(OsString::from(format!("their {name}")));
        let given = |target| {
            let spec = shell_of(target, Path::new("/project"), PtySize { columns: 100, rows: 30 }, theirs);
            let value = |name: &str| spec.env.iter().find(|(known, _)| known == name).map(|(_, value)| value.clone());
            proxy.map(value)
        };
        assert_eq!(given(HostTarget::Windows), proxy.map(theirs));
        assert_eq!(given(HostTarget::MacOs), [None, None, None, None]);
    }

    /// Real terminals. Every process id asked about below was printed by the session that started it.
    #[cfg(target_os = "macos")]
    mod sessions {
        use codepuppy_contracts::entities::CanonicalDirectory;

        use super::*;
        use crate::fence::{FencePolicySpec, compile_seatbelt_profile};
        use crate::process::Hanging;

        const LONG: Duration = Duration::from_secs(20);

        fn lease(id: u64) -> ResourceLease {
            ResourceLease {
                lease_id: LeaseId::new(id),
                owner: LeaseOwner::Application,
                generation: LeaseGeneration::new(1),
            }
        }

        fn supervisor() -> SystemPtySupervisor {
            SystemPtySupervisor::new(|_| Ok(SessionTerms::default()))
        }

        fn shell(args: &[&str]) -> PtySessionSpec {
            PtySessionSpec {
                program: PathBuf::from("/bin/sh"),
                args: args.iter().map(OsString::from).collect(),
                working_dir: PathBuf::from("/usr/share"),
                env: vec![(OsString::from("PATH"), OsString::from("/usr/bin:/bin"))],
                size: PtySize { columns: 91, rows: 17 },
            }
        }

        /// The output until `done` holds, checking that no chunk is missing.
        fn read_until(
            terminals: &SystemPtySupervisor,
            session: PtySessionHandle,
            next: &mut u64,
            done: impl Fn(&str) -> bool,
        ) -> String {
            let deadline = Instant::now() + LONG;
            let mut read = Vec::new();
            loop {
                for chunk in terminals.take_output(session).unwrap() {
                    assert_eq!(chunk.sequence, *next, "chunks count up without a gap");
                    *next += 1;
                    read.extend(chunk.bytes);
                }
                let text = String::from_utf8_lossy(&read).into_owned();
                if done(&text) {
                    return text;
                }
                assert!(Instant::now() < deadline, "still waiting after {text:?}");
                thread::sleep(Duration::from_millis(10));
            }
        }

        /// The number printed after `name=`.
        fn printed(text: &str, name: &str) -> u32 {
            let rest = text.split(&format!("{name}=")).nth(1).unwrap_or_else(|| panic!("no {name} in {text:?}"));
            rest.split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
        }

        fn runs(pid: u32) -> bool {
            process_table().unwrap().iter().any(|row| row.pid == pid)
        }

        fn gone(pid: u32) -> bool {
            let deadline = Instant::now() + LONG;
            while runs(pid) {
                if Instant::now() >= deadline {
                    return false;
                }
                thread::sleep(Duration::from_millis(20));
            }
            true
        }

        /// A shell with a background job that ignores the hang-up; returns both process ids.
        fn stubborn(terminals: &SystemPtySupervisor, id: u64) -> (PtySessionHandle, u64, u32, u32) {
            let job = "(trap '' HUP TERM; exec /bin/sleep 600) & echo shell=$$ job=$!.; exec /bin/sh";
            let session = terminals.open(&lease(id), &shell(&["-c", job])).unwrap();
            let mut next = 0;
            let text = read_until(terminals, session, &mut next, |text| text.contains("job=") && text.contains(".\r"));
            (session, next, printed(&text, "shell"), printed(&text, "job"))
        }

        #[test]
        fn a_session_is_a_real_terminal_in_its_folder_with_only_its_own_environment() {
            let terminals = supervisor();
            let session = terminals.open(&lease(1), &shell(&[])).unwrap();
            let mut next = 0;
            let ask =
                b"test -t 0 && test -t 1 && echo tty=yes; pwd; stty size; echo [$CARGO_MANIFEST_DIR]; echo done=$((0+1)).\r";
            terminals.write(session, ask).unwrap();
            let text = read_until(&terminals, session, &mut next, |text| text.contains("done=1.\r\n"));
            for shown in ["tty=yes\r\n", "/usr/share\r\n", "17 91\r\n", "\n[]\r\n"] {
                assert!(text.contains(shown), "{shown:?} in {text:?}");
            }

            terminals.resize(session, PtySize { columns: 120, rows: 40 }).unwrap();
            terminals.write(session, b"stty size\r").unwrap();
            read_until(&terminals, session, &mut next, |text| text.contains("40 120\r\n"));
            // An interrupt typed at the terminal reaches what runs in it. The program says that it runs:
            // `sh` can lose one that comes while it is still starting a program, on any terminal.
            terminals.write(session, b"/bin/sh -c 'echo up=$((0+1)).; exec /bin/sleep 600'\r").unwrap();
            read_until(&terminals, session, &mut next, |text| text.contains("up=1."));
            terminals.write(session, b"\x03").unwrap();
            terminals.write(session, b"echo back=$((40+2)).\r").unwrap();
            read_until(&terminals, session, &mut next, |text| text.contains("back=42."));
        }

        /// A terminal sets itself up in the background, and its window may have another size by then. That one
        /// is what the program finds, whenever it was told.
        #[test]
        fn a_size_told_while_a_terminal_sets_itself_up_is_the_one_its_program_finds() {
            for waits in ["", "/bin/sleep 0.4; "] {
                let (terminals, (wake, woken)) = (supervisor(), channel());
                terminals.wake_on_output(Arc::new(move || wake.send(()).unwrap_or_default()));
                let asked = shell(&["-c", "read _; stty size; echo done=1."]);
                let (program, mut args) = on_a_terminal(asked.program, asked.args, asked.size);
                let boot = args.iter().position(|arg| arg == BOOT).unwrap();
                args[boot] = OsString::from(format!("{waits}{BOOT}"));
                let spec = args.into_iter().fold(ProcessSpec::new(program, "/usr/share"), ProcessSpec::arg);
                let session = PtySessionHandle::from(&lease(1));
                let started =
                    Session::over(ManagedChild::spawn(&spec).unwrap(), false, &terminals.shared.heard).unwrap();
                terminals.sessions().running.insert(session, started);
                // The program writes nothing, and it is said all the same when it takes a size.
                while !terminals.takes_size(session) {
                    woken.recv_timeout(LONG).expect("nobody says that the terminal is set up");
                }
                terminals.resize(session, PtySize { columns: 120, rows: 40 }).unwrap();
                // The program reads this once it runs, after all that came before.
                terminals.write(session, b"\r").unwrap();
                let text = read_until(&terminals, session, &mut 0, |text| text.contains("done=1."));
                assert!(text.contains("40 120\r\n"), "after {waits:?}: {text:?}");
            }
        }

        #[test]
        fn an_application_that_ignores_interrupts_does_not_hand_that_on_to_its_terminals() {
            for signal in ["HUP", "INT", "QUIT", "TERM"] {
                let ask = format!("echo up=1.; kill -{signal} $$; echo ignored");
                let asked = shell(&["-c", &ask]);
                let (program, args) = on_a_terminal(asked.program, asked.args, asked.size);
                let ignoring = ["-c", &format!("trap '' {signal}; exec \"$@\""), "sh"].map(OsString::from);
                let command = ignoring.into_iter().chain([program.into_os_string()]).chain(args);
                let spec = command.fold(ProcessSpec::new("/bin/sh", "/usr/share"), ProcessSpec::arg);
                let mut child = ManagedChild::spawn(&spec).unwrap();
                let mut written = String::new();
                child.take_stdout().unwrap().read_to_string(&mut written).unwrap();
                assert!(written.contains("up=1.") && !written.contains("ignored"), "{signal}: {written:?}");
            }
        }

        #[test]
        fn releasing_one_session_ends_all_it_started_and_leaves_the_other_working() {
            let terminals = supervisor();
            let (first, _, shell_one, job_one) = stubborn(&terminals, 1);
            let (second, mut next, shell_two, job_two) = stubborn(&terminals, 2);

            let asked = Instant::now();
            terminals.release(first, Duration::from_millis(500)).unwrap();
            assert!(asked.elapsed() < Duration::from_millis(400), "the caller may be the one that draws");
            assert_eq!(terminals.write(first, b"echo\r"), Err(PtyError::UnknownSession));
            assert_eq!(terminals.release(first, Duration::ZERO), Err(PtyError::UnknownSession));
            assert!(gone(shell_one) && gone(job_one), "a job that ignores the hang-up is killed");

            assert!(runs(shell_two) && runs(job_two));
            terminals.write(second, b"echo still=$((40+2)).\r").unwrap();
            read_until(&terminals, second, &mut next, |text| text.contains("still=42."));

            assert_eq!(terminals.shutdown(Instant::now() + LONG), 0);
            assert!(!runs(shell_two) && !runs(job_two), "a shutdown reports none left only when none is");
        }

        #[test]
        fn a_shutdown_without_time_counts_what_it_could_not_confirm() {
            let terminals = supervisor();
            let (_, _, shell, job) = stubborn(&terminals, 1);
            assert_eq!(terminals.shutdown(Instant::now()), 1);
            assert_eq!(terminals.shutdown(Instant::now() + LONG), 0);
            assert!(!runs(shell) && !runs(job));
        }

        #[test]
        fn dropping_the_supervisor_leaves_no_process() {
            let terminals = supervisor();
            let (_, _, shell, job) = stubborn(&terminals, 1);
            drop(terminals);
            assert!(!runs(shell) && !runs(job));
        }

        /// `ps` and `kill` end a terminal, and both are started while the other one hangs. It has no more time than
        /// [`dropping_the_supervisor_leaves_no_process`] gives it.
        #[test]
        fn a_terminal_ends_in_its_time_though_another_program_hangs_at_its_start() {
            let terminals = supervisor();
            let session = terminals.open(&lease(1), &shell(&["-c", "echo shell=$$.; exec /bin/sh"])).unwrap();
            let text = read_until(&terminals, session, &mut 0, |text| text.contains(".\r"));
            let hangs = Hanging::new();
            let left = terminals.shutdown(Instant::now() + DROP_TIMEOUT);
            drop(hangs);
            assert_eq!(left, 0, "it waited for the one that hangs");
            assert!(!runs(printed(&text, "shell")));
        }

        #[test]
        fn a_session_whose_program_ended_hands_over_its_last_output_and_then_is_unknown() {
            let terminals = supervisor();
            let session = terminals.open(&lease(1), &shell(&["-c", "echo last=1."])).unwrap();
            let deadline = Instant::now() + LONG;
            let mut read = Vec::new();
            let ended = loop {
                match terminals.take_output(session) {
                    Ok(chunks) => read.extend(chunks.into_iter().flat_map(|chunk| chunk.bytes)),
                    Err(error) => break error,
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(10));
            };
            assert_eq!(ended, PtyError::UnknownSession);
            assert!(String::from_utf8_lossy(&read).contains("last=1."));
            assert_eq!(terminals.shutdown(Instant::now() + LONG), 0);
        }

        #[test]
        fn output_wakes_whoever_takes_it_once_until_it_is_taken_and_so_does_the_end() {
            let (terminals, (wake, woken)) = (supervisor(), channel());
            terminals.wake_on_output(Arc::new(move || wake.send(()).unwrap()));
            let ask = "echo one; read _; echo two; echo three; read _";
            let session = terminals.open(&lease(1), &shell(&["-c", ask])).unwrap();
            woken.recv_timeout(LONG).expect("somebody has to look for the first output");
            let mut next = 0;
            read_until(&terminals, session, &mut next, |text| text.contains("one"));
            while woken.try_recv().is_ok() {}
            terminals.write(session, b"\r").unwrap();
            woken.recv_timeout(LONG).unwrap();
            thread::sleep(Duration::from_millis(200));
            assert!(woken.try_recv().is_err(), "nobody took the first of it yet");
            read_until(&terminals, session, &mut next, |text| text.contains("three"));
            while woken.try_recv().is_ok() {}
            terminals.write(session, b"\r").unwrap();
            while terminals.take_output(session).is_ok() {
                woken.recv_timeout(LONG).expect("nobody would look at a terminal that ended");
            }
            assert_eq!(terminals.shutdown(Instant::now() + LONG), 0);
        }

        #[test]
        fn output_nobody_takes_is_bounded_and_does_not_keep_a_session_from_ending() {
            let terminals = supervisor();
            let session = terminals.open(&lease(1), &shell(&["-c", "echo shell=$$.; exec /usr/bin/yes"])).unwrap();
            thread::sleep(Duration::from_millis(800));
            let taken = terminals.take_output(session).unwrap();
            let bytes: usize = taken.iter().map(|chunk| chunk.bytes.len()).sum();
            assert!(bytes > READ_CHUNK_BYTES && bytes < OUTPUT_BUFFER_BYTES + READ_CHUNK_BYTES, "{bytes}");
            let shell = printed(&String::from_utf8_lossy(&taken[0].bytes), "shell");
            terminals.release(session, Duration::ZERO).unwrap();
            assert!(gone(shell));
        }

        #[test]
        fn a_session_released_while_it_starts_never_runs_on() {
            let (arrived, at_the_fence) = channel();
            let (let_go, wait) = channel::<()>();
            let (arrived, wait) = (Mutex::new(arrived), Mutex::new(wait));
            let terminals = Arc::new(SystemPtySupervisor::new(move |_| {
                arrived.lock().unwrap().send(()).unwrap();
                wait.lock().unwrap().recv().unwrap();
                Ok(SessionTerms::default())
            }));
            let opener = Arc::clone(&terminals);
            let opening = thread::spawn(move || opener.open(&lease(1), &shell(&[])));
            at_the_fence.recv().unwrap();
            terminals.release(PtySessionHandle::from(&lease(1)), Duration::ZERO).unwrap();
            let_go.send(()).unwrap();
            assert_eq!(opening.join().unwrap(), Err(PtyError::Spawn(io::ErrorKind::Interrupted)));
            assert_eq!(terminals.shutdown(Instant::now() + LONG), 0);
        }

        #[test]
        fn a_shutdown_ends_what_starts_meanwhile_and_terminals_open_again_afterwards() {
            let (arrived, at_the_fence) = channel();
            let (let_go, wait) = channel::<()>();
            let (arrived, wait) = (Mutex::new(arrived), Mutex::new(wait));
            let terminals = Arc::new(SystemPtySupervisor::new(move |_| {
                arrived.lock().unwrap().send(()).unwrap();
                wait.lock().unwrap().recv().unwrap();
                Ok(SessionTerms::default())
            }));
            let opener = Arc::clone(&terminals);
            let opening = thread::spawn(move || opener.open(&lease(1), &shell(&[])));
            at_the_fence.recv().unwrap();
            assert_eq!(terminals.shutdown(Instant::now()), 1, "one still starts");
            let interrupted = Err(PtyError::Spawn(io::ErrorKind::Interrupted));
            assert_eq!(terminals.open(&lease(2), &shell(&[])), interrupted, "nothing joins what is being ended");
            let_go.send(()).unwrap();
            assert_eq!(opening.join().unwrap(), interrupted);
            assert_eq!(terminals.shutdown(Instant::now() + LONG), 0);

            let_go.send(()).unwrap();
            let session = terminals.open(&lease(3), &shell(&["-c", "echo again=1.; sleep 60"])).unwrap();
            read_until(&terminals, session, &mut 0, |text| text.contains("again=1."));
            assert_eq!(terminals.shutdown(Instant::now() + LONG), 0);
            assert_eq!(terminals.take_output(session), Err(PtyError::UnknownSession));
        }

        #[test]
        fn what_cannot_start_is_refused_with_its_reason() {
            let terminals = supervisor();
            let missing = PtySessionSpec { program: PathBuf::from("/nowhere/shell"), ..shell(&[]) };
            assert_eq!(terminals.open(&lease(1), &missing), Err(PtyError::Spawn(io::ErrorKind::NotFound)));
            let nowhere = PtySessionSpec { working_dir: PathBuf::from("/nowhere"), ..shell(&[]) };
            assert_eq!(terminals.open(&lease(1), &nowhere), Err(PtyError::Spawn(io::ErrorKind::NotFound)));
            // A refused start leaves the lease free, a running one does not.
            terminals.open(&lease(1), &shell(&[])).unwrap();
            assert_eq!(terminals.open(&lease(1), &shell(&[])), Err(PtyError::Spawn(io::ErrorKind::AlreadyExists)));
        }

        #[test]
        fn a_session_runs_inside_the_fence_decided_for_its_folder() {
            let base = std::env::temp_dir().join(format!("cp-pty-fence-{}", std::process::id()));
            let (inside, outside) = (base.join("inside"), base.join("outside"));
            for folder in [&inside, &outside] {
                std::fs::create_dir_all(folder).unwrap();
            }
            let real = |path: &Path| {
                let real = std::fs::canonicalize(path).unwrap();
                CanonicalDirectory::new(real.to_string_lossy().into_owned()).unwrap()
            };
            let outside_file = PathBuf::from(real(&outside).as_str()).join("note");
            let terminals = SystemPtySupervisor::new(move |folder| {
                let spec = FencePolicySpec {
                    writable_roots: vec![real(folder)],
                    free_places: Vec::new(),
                    engine_storage: Vec::new(),
                    scratch: real(folder),
                    protected: Vec::new(),
                    desktop_data_root: None,
                    credential_stores: Vec::new(),
                    loopback_egress_proxy_port: None,
                    unix_sockets: Vec::new(),
                    office_sockets: None,
                };
                let fence = compile_seatbelt_profile(&spec);
                let fence = fence.map_err(|_| PtyError::Spawn(io::ErrorKind::InvalidInput))?;
                Ok(SessionTerms { fence: Some(fence), env: vec![("WAY_OUT".into(), "proxy".into())] })
            });
            let write = format!("echo $WAY_OUT > note; echo b > '{}'; echo done=1.", outside_file.display());
            let spec = PtySessionSpec { working_dir: inside.clone(), ..shell(&["-c", &write]) };
            let session = terminals.open(&lease(1), &spec).unwrap();
            let text = read_until(&terminals, session, &mut 0, |text| text.contains("done=1."));
            assert_eq!(std::fs::read_to_string(inside.join("note")).unwrap(), "proxy\n", "{text}");
            assert!(!outside_file.exists(), "{text}");
            assert_eq!(terminals.shutdown(Instant::now() + LONG), 0);
            std::fs::remove_dir_all(&base).unwrap();
        }
    }
}
