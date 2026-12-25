//! Managed child processes and their bounded drain (ADR-059 `sidecar-stop-drains`).
//!
//! A [`ManagedChild`] is started in its own process group (Unix) or process group of the console
//! (Windows), with explicit pipes, an explicit working directory and only the environment its
//! [`ProcessSpec`] names. [`ManagedChild::stop`] closes stdin, asks the whole tree to terminate
//! (`SIGTERM` to the group, `taskkill /T`), waits until a deadline and then kills the tree
//! (`SIGKILL` to the group, `taskkill /F /T`). It reports the child stopped only once the child is
//! reaped and the end of its tree is confirmed; anything less is [`StopOutcome::Unreaped`]. No path,
//! dropping included, waits for a child without a limit.
//!
//! Windows has no process group to signal, and the job object that would bind a tree to its owner
//! needs an unsafe API this crate does not call. A tree is ended through its leader while that runs
//! and through the children that name it as their parent afterwards; a descendant whose own parent
//! had already exited before that is out of reach of both.
//!
//! [`ProcessSupervisor`] keeps which servers this process owns. Only a server it spawned
//! ([`ServerOwner::Managed`]) is drained and terminated on release; an external server is only
//! disconnected and never signalled, whatever its process id.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use codepuppy_contracts::entities::ServerOwner;

use crate::subprocess::{ToolRun, run, windows_system_tool};

mod left_behind;

pub(crate) use left_behind::{StartedProcess, end_left_behind, started_with};
/// What the process of the desktop itself ends with, for whoever started it.
pub use std::process::ExitCode;

/// Interval between exit checks while draining.
const DRAIN_POLL: Duration = Duration::from_millis(10);
/// Deadline of one signalling tool run.
const SIGNAL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a forced kill waits for the child to be reaped.
const REAP_TIMEOUT: Duration = Duration::from_secs(5);
/// Deadline of one signalling tool run while a child is dropped.
const DROP_SIGNAL_TIMEOUT: Duration = Duration::from_secs(1);
/// How long dropping a child waits for it to be reaped after the kill.
const DROP_REAP_TIMEOUT: Duration = Duration::from_millis(250);

/// What a managed child runs.
#[derive(Clone, PartialEq, Eq)]
pub struct ProcessSpec {
    program: PathBuf,
    args: Vec<OsString>,
    working_dir: PathBuf,
    env: Vec<(OsString, OsString)>,
}

impl std::fmt::Debug for ProcessSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Values may be secrets; only the variable names are shown.
        let names: Vec<_> = self.env.iter().map(|(name, _)| name).collect();
        f.debug_struct("ProcessSpec")
            .field("program", &self.program)
            .field("args", &self.args.len())
            .field("working_dir", &self.working_dir)
            .field("env", &names)
            .finish()
    }
}

impl ProcessSpec {
    /// Runs `program` in `working_dir` with an empty environment.
    pub fn new(program: impl Into<PathBuf>, working_dir: impl Into<PathBuf>) -> Self {
        Self { program: program.into(), args: Vec::new(), working_dir: working_dir.into(), env: Vec::new() }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Sets one variable; nothing of the parent's environment passes unless named.
    pub fn env(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        let name = name.into();
        self.env.retain(|(known, _)| *known != name);
        self.env.push((name, value.into()));
        self
    }

    /// Passes the parent's value of each named variable that is set.
    pub fn inherit_env(mut self, names: &[&str]) -> Self {
        for name in names {
            if let Some(value) = std::env::var_os(name) {
                self = self.env(*name, value);
            }
        }
        self
    }

    pub fn program(&self) -> &Path {
        &self.program
    }
}

/// How [`ManagedChild::stop`] ended the child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopOutcome {
    /// It had already exited before the stop.
    AlreadyExited(ExitStatus),
    /// It exited within the grace period.
    Drained(ExitStatus),
    /// It was killed when the grace period ended.
    Killed,
    /// The child was not reaped in time, or processes it started may still run: ending its tree
    /// failed. Whatever it held must not be handed to a successor.
    Unreaped,
}

/// What signalling a process tree did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TreeSignal {
    /// The signal reached the tree.
    Delivered,
    /// There is no process of the tree left to signal.
    Gone,
    /// The signal did not reach the whole tree, or that could not be established.
    Failed,
}

/// The operating system's side of a managed child. It offers no blocking wait, so a child that is
/// never reaped cannot hold its owner.
trait ProcessTree: std::fmt::Debug + Send + Sync {
    /// The leader's exit status once it has exited; reaps it.
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>>;
    /// Kills the leader alone.
    fn kill_leader(&mut self) -> io::Result<()>;
    /// Asks the whole tree to terminate, or kills it when `force`. Takes at most a few `timeout`s.
    fn signal(&mut self, force: bool, timeout: Duration) -> TreeSignal;
    /// Whether a process of the tree still runs, as far as that can be told.
    fn is_left(&mut self, timeout: Duration) -> bool;
}

/// A tree led by a child this process spawned. The handle keeps the leader's process id from being
/// reused on Windows; on Unix the unreaped leader does.
#[derive(Debug)]
struct SpawnedTree {
    child: Child,
    /// Milliseconds since the Unix epoch just before the leader was started.
    started: u128,
}

impl ProcessTree for SpawnedTree {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    fn kill_leader(&mut self) -> io::Result<()> {
        self.child.kill()
    }

    fn signal(&mut self, force: bool, timeout: Duration) -> TreeSignal {
        let leader = self.child.id();
        if cfg!(target_os = "windows") {
            signal_windows_tree(leader, self.started, force, timeout)
        } else {
            signal_group(leader, force, timeout)
        }
    }

    fn is_left(&mut self, timeout: Duration) -> bool {
        // Windows knows a tree by its leader alone, so what became of the rest is not told before it is killed.
        cfg!(target_os = "windows") || group_is_left(self.child.id(), timeout)
    }
}

/// A child process this application started and owns.
#[derive(Debug)]
pub struct ManagedChild {
    tree: Box<dyn ProcessTree>,
    pid: u32,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    exited: Option<ExitStatus>,
    /// True once the leader has exited and nothing it left behind is known or feared to run.
    tree_ended: bool,
}

#[cfg(unix)]
fn isolate(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(windows)]
fn isolate(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    /// `CREATE_NEW_PROCESS_GROUP`: console control events of the parent do not reach the tree.
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(CREATE_NEW_PROCESS_GROUP);
}

#[cfg(not(any(unix, windows)))]
fn isolate(_command: &mut Command) {}

impl ManagedChild {
    /// Starts `spec` with piped stdin, stdout and stderr in its own process group.
    pub fn spawn(spec: &ProcessSpec) -> io::Result<Self> {
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.working_dir)
            .env_clear()
            .envs(spec.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        isolate(&mut command);
        let started = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis());
        let mut child = command.spawn()?;
        let (pid, stdin, stdout, stderr) = (child.id(), child.stdin.take(), child.stdout.take(), child.stderr.take());
        let tree = Box::new(SpawnedTree { child, started });
        Ok(Self { tree, pid, stdin, stdout, stderr, exited: None, tree_ended: false })
    }

    pub const fn pid(&self) -> u32 {
        self.pid
    }

    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.stderr.take()
    }

    /// The exit status once the child has exited; reaps it. The tree lives as long as its leader:
    /// when the exit is first seen, members the leader left behind are killed right away, before
    /// the group id could ever be reused.
    pub fn try_status(&mut self) -> io::Result<Option<ExitStatus>> {
        self.observe_exit(SIGNAL_TIMEOUT)
    }

    fn observe_exit(&mut self, signal_timeout: Duration) -> io::Result<Option<ExitStatus>> {
        if self.exited.is_none() {
            self.exited = self.tree.try_wait()?;
            if self.exited.is_some() {
                self.tree_ended = self.tree.signal(true, signal_timeout) != TreeSignal::Failed;
            }
        }
        Ok(self.exited)
    }

    /// Like [`Self::try_status`] for a child that others may outlive for good reasons: what it left behind is asked
    /// to end first, and killed after `grace` only.
    pub(crate) fn finished(&mut self, grace: Duration) -> io::Result<Option<ExitStatus>> {
        let Some(status) = self.tree.try_wait()? else { return Ok(None) };
        self.exited = Some(status);
        self.clear(grace);
        Ok(Some(status))
    }

    /// Like [`Self::stop`], but `grace` is that of the whole tree: it does not end with the leader.
    pub(crate) fn stop_tree(&mut self, grace: Duration) {
        drop(self.stdin.take());
        self.clear(grace);
    }

    /// Asks everything of the tree to end and kills what is left of it after `grace`.
    fn clear(&mut self, grace: Duration) {
        let deadline = Instant::now() + grace;
        self.tree.signal(false, SIGNAL_TIMEOUT);
        while Instant::now() < deadline {
            if self.exited.is_none() {
                self.exited = self.tree.try_wait().ok().flatten();
            }
            if self.exited.is_some() && !self.tree.is_left(SIGNAL_TIMEOUT) {
                self.tree_ended = true;
                return;
            }
            thread::sleep(DRAIN_POLL);
        }
        self.tree_ended = self.tree.signal(true, SIGNAL_TIMEOUT) != TreeSignal::Failed;
        let _ = self.tree.kill_leader();
        self.exited_within(REAP_TIMEOUT, SIGNAL_TIMEOUT);
    }

    /// Checks for the exit until `limit` has passed, at least once.
    fn exited_within(&mut self, limit: Duration, signal_timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + limit;
        loop {
            match self.observe_exit(signal_timeout) {
                Ok(None) if Instant::now() < deadline => thread::sleep(DRAIN_POLL),
                Ok(status) => return status,
                Err(_) => return None,
            }
        }
    }

    /// Kills the tree, and the leader by its handle in case the tree could not be signalled.
    fn kill(&mut self, signal_timeout: Duration) {
        // What this reached does not count: the tree is settled once the leader is seen to exit.
        self.tree.signal(true, signal_timeout);
        let _ = self.tree.kill_leader();
    }

    /// Closes stdin, asks the tree to terminate, waits up to `grace`, then kills the tree.
    pub fn stop(&mut self, grace: Duration) -> StopOutcome {
        self.stop_within(grace, REAP_TIMEOUT)
    }

    fn stop_within(&mut self, grace: Duration, reap: Duration) -> StopOutcome {
        if let Ok(Some(status)) = self.try_status() {
            return self.settled(StopOutcome::AlreadyExited(status));
        }
        drop(self.stdin.take());
        // A tree that does not take the request is killed when the grace period ends.
        self.tree.signal(false, SIGNAL_TIMEOUT);
        if let Some(status) = self.exited_within(grace, SIGNAL_TIMEOUT) {
            return self.settled(StopOutcome::Drained(status));
        }
        self.kill(SIGNAL_TIMEOUT);
        match self.exited_within(reap, SIGNAL_TIMEOUT) {
            Some(_) => self.settled(StopOutcome::Killed),
            None => StopOutcome::Unreaped,
        }
    }

    /// `outcome` of an exited child, unless processes it started may still run.
    fn settled(&self, outcome: StopOutcome) -> StopOutcome {
        if self.tree_ended { outcome } else { StopOutcome::Unreaped }
    }
}

impl Drop for ManagedChild {
    /// A child is never left running when its handle goes away. One that cannot be reaped is left
    /// to the operating system: waiting for it could hold a window, or the application's exit.
    fn drop(&mut self) {
        if matches!(self.observe_exit(DROP_SIGNAL_TIMEOUT), Ok(Some(_))) {
            return;
        }
        self.kill(DROP_SIGNAL_TIMEOUT);
        self.exited_within(DROP_REAP_TIMEOUT, DROP_SIGNAL_TIMEOUT);
    }
}

/// Runs one signalling tool; its exit code, or `None` when it did not run to its end.
fn signal_tool(program: &Path, args: Vec<OsString>, timeout: Duration) -> Option<i32> {
    run(ToolRun { program, args, stdin: Vec::new(), timeout, stdout_cap: 4096 }).ok()?.status.code()
}

/// Signals the Unix process group `leader` leads.
fn signal_group(leader: u32, force: bool, timeout: Duration) -> TreeSignal {
    let signal = if force { "KILL" } else { "TERM" };
    // The negative id addresses the group.
    let args = ["-s", signal, "--", &format!("-{leader}")].map(OsString::from).to_vec();
    match signal_tool(Path::new("/bin/kill"), args, timeout) {
        Some(0) => TreeSignal::Delivered,
        // `kill` finds no process it may signal in the group.
        Some(_) => TreeSignal::Gone,
        None => TreeSignal::Failed,
    }
}

/// Asks the Unix process group `leader` leads to end, and kills what is left of it after `grace`. It may be of
/// somebody else's making, so nobody here waits for its exit.
pub(crate) fn end_group(leader: u32, grace: Duration) {
    let deadline = Instant::now() + grace;
    signal_group(leader, false, SIGNAL_TIMEOUT);
    while group_is_left(leader, SIGNAL_TIMEOUT) {
        if Instant::now() >= deadline {
            signal_group(leader, true, SIGNAL_TIMEOUT);
            return;
        }
        thread::sleep(DRAIN_POLL);
    }
}

/// Whether the Unix process group `leader` led still has a process.
fn group_is_left(leader: u32, timeout: Duration) -> bool {
    let args = ["-0", "--", &format!("-{leader}")].map(OsString::from).to_vec();
    signal_tool(Path::new("/bin/kill"), args, timeout).is_none_or(|code| code == 0)
}

/// Signals the Windows process tree below `leader`, which was started at `started`.
fn signal_windows_tree(leader: u32, started: u128, force: bool, timeout: Duration) -> TreeSignal {
    let mut args = ["/PID", &leader.to_string(), "/T"].map(OsString::from).to_vec();
    if force {
        args.push(OsString::from("/F"));
    }
    match taskkill_signal(signal_tool(&windows_system_tool("taskkill.exe"), args, timeout)) {
        // `taskkill` finds a tree only through a running leader, so an exited one says nothing
        // about the children it left.
        TreeSignal::Gone if force => {
            let powershell = windows_system_tool("WindowsPowerShell\\v1.0\\powershell.exe");
            let script = windows_orphan_script(leader, started);
            let args = ["-NoProfile", "-NonInteractive", "-Command", &script].map(OsString::from).to_vec();
            match signal_tool(&powershell, args, timeout) {
                Some(0) => TreeSignal::Gone,
                _ => TreeSignal::Failed,
            }
        }
        signal => signal,
    }
}

/// What an exit code of `taskkill` says about the tree. Everything but success and "no such
/// process" (128) leaves at least one process of it running, or unknown.
fn taskkill_signal(code: Option<i32>) -> TreeSignal {
    match code {
        Some(0) => TreeSignal::Delivered,
        Some(128) => TreeSignal::Gone,
        _ => TreeSignal::Failed,
    }
}

/// PowerShell that kills the trees of the children `leader` left behind and exits 0 only once none
/// of them runs. An orphan keeps its parent's id on Windows; children older than the leader belong
/// to an earlier process of the same id and are not touched.
fn windows_orphan_script(leader: u32, started: u128) -> String {
    format!(
        "$ErrorActionPreference='Stop';\
         $since=[DateTimeOffset]::FromUnixTimeMilliseconds({started}).LocalDateTime;\
         function Left {{ Get-CimInstance Win32_Process -Filter 'ParentProcessId={leader}' | \
         Where-Object {{ $_.CreationDate -ge $since }} }};\
         foreach ($child in @(Left)) {{ \
         & ($env:SystemRoot + '\\System32\\taskkill.exe') /PID $child.ProcessId /T /F | Out-Null }};\
         for ($i = 0; $i -lt 10; $i++) {{ if (@(Left).Count -eq 0) {{ exit 0 }}; Start-Sleep -Milliseconds 100 }};\
         exit 1"
    )
}

/// Identifier of one supervised server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SupervisedId(u64);

/// Why a server could not be put under supervision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SuperviseError {
    #[error("a managed server is supervised with the child this process spawned")]
    ManagedWithoutChild,
    #[error("the managed server could not be started")]
    Spawn(io::ErrorKind),
}

/// What releasing a supervised server did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseOutcome {
    /// The owned child was drained and terminated.
    Stopped(StopOutcome),
    /// The server is not this process's; only the connection is given up.
    Disconnected,
}

struct Supervised {
    owner: ServerOwner,
    child: Option<ManagedChild>,
}

/// The servers this process connects to, and which of them it owns.
#[derive(Default)]
pub struct ProcessSupervisor {
    next: Mutex<u64>,
    entries: Mutex<BTreeMap<SupervisedId, Supervised>>,
}

impl std::fmt::Debug for ProcessSupervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessSupervisor").field("entries", &self.len()).finish()
    }
}

impl ProcessSupervisor {
    pub fn new() -> Self {
        Self::default()
    }

    fn insert(&self, supervised: Supervised) -> SupervisedId {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        *next = next.saturating_add(1);
        let id = SupervisedId(*next);
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).insert(id, supervised);
        id
    }

    /// Spawns and owns a managed server.
    pub fn spawn_managed(&self, spec: &ProcessSpec) -> Result<SupervisedId, SuperviseError> {
        let child = ManagedChild::spawn(spec).map_err(|error| SuperviseError::Spawn(error.kind()))?;
        Ok(self.insert(Supervised { owner: ServerOwner::Managed, child: Some(child) }))
    }

    /// Tracks a server this process connects to but did not start. It is never signalled.
    pub fn track_external(&self, owner: ServerOwner) -> Result<SupervisedId, SuperviseError> {
        if owner == ServerOwner::Managed {
            return Err(SuperviseError::ManagedWithoutChild);
        }
        Ok(self.insert(Supervised { owner, child: None }))
    }

    pub fn owner(&self, id: SupervisedId) -> Option<ServerOwner> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).get(&id).map(|entry| entry.owner.clone())
    }

    /// The process id of an owned child.
    pub fn pid(&self, id: SupervisedId) -> Option<u32> {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.get(&id).and_then(|entry| entry.child.as_ref()).map(ManagedChild::pid)
    }

    /// Takes the pipes of an owned child, for the adapter that speaks to it.
    pub fn take_pipes(
        &self,
        id: SupervisedId,
    ) -> Option<(Option<ChildStdin>, Option<ChildStdout>, Option<ChildStderr>)> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let child = entries.get_mut(&id)?.child.as_mut()?;
        Some((child.take_stdin(), child.take_stdout(), child.take_stderr()))
    }

    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Releases one server: an owned child is drained within `grace` and terminated, any other
    /// server is only disconnected. `None` for an unknown id.
    pub fn release(&self, id: SupervisedId, grace: Duration) -> Option<ReleaseOutcome> {
        // Removed first, so the (possibly long) drain does not hold the table.
        let entry = self.entries.lock().unwrap_or_else(PoisonError::into_inner).remove(&id)?;
        Some(release_entry(entry, grace))
    }

    /// Releases every server, for application exit.
    pub fn release_all(&self, grace: Duration) -> Vec<(SupervisedId, ReleaseOutcome)> {
        let entries = std::mem::take(&mut *self.entries.lock().unwrap_or_else(PoisonError::into_inner));
        let drains: Vec<_> =
            entries.into_iter().map(|(id, entry)| thread::spawn(move || (id, release_entry(entry, grace)))).collect();
        drains.into_iter().filter_map(|drain| drain.join().ok()).collect()
    }
}

fn release_entry(entry: Supervised, grace: Duration) -> ReleaseOutcome {
    match (entry.owner, entry.child) {
        (ServerOwner::Managed, Some(mut child)) => ReleaseOutcome::Stopped(child.stop(grace)),
        _ => ReleaseOutcome::Disconnected,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
