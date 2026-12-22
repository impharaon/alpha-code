//! Managed child processes and their bounded drain (ADR-059 `sidecar-stop-drains`).
//!
//! A [`ManagedChild`] is started in its own process group (Unix) or process group of the console
//! (Windows), with explicit pipes, an explicit working directory and only the environment its
//! [`ProcessSpec`] names. [`ManagedChild::stop`] closes stdin, asks the whole tree to terminate
//! (`SIGTERM` to the group, `taskkill /T`), waits until a deadline and then kills the tree
//! (`SIGKILL` to the group, `taskkill /F /T`), always reaping the child.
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
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::ServerOwner;

use crate::subprocess::{ToolRun, run, windows_system_tool};

/// Interval between exit checks while draining.
const DRAIN_POLL: Duration = Duration::from_millis(10);
/// Deadline of one signalling tool run.
const SIGNAL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a forced kill waits for the child to be reaped.
const REAP_TIMEOUT: Duration = Duration::from_secs(5);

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
    /// The kill was sent but the child was not reaped in time.
    Unreaped,
}

/// A child process this application started and owns.
#[derive(Debug)]
pub struct ManagedChild {
    child: Child,
    pid: u32,
    exited: Option<ExitStatus>,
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
        let child = command.spawn()?;
        let pid = child.id();
        Ok(Self { child, pid, exited: None })
    }

    pub const fn pid(&self) -> u32 {
        self.pid
    }

    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }

    /// The exit status once the child has exited; reaps it. The tree lives as long as its leader:
    /// when the exit is first seen, members the leader left behind are killed right away, before
    /// the group id could ever be reused.
    pub fn try_status(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.exited.is_none() {
            self.exited = self.child.try_wait()?;
            if self.exited.is_some() {
                terminate_tree(self.pid, true);
            }
        }
        Ok(self.exited)
    }

    /// Closes stdin, asks the tree to terminate, waits up to `grace`, then kills the tree.
    pub fn stop(&mut self, grace: Duration) -> StopOutcome {
        if let Ok(Some(status)) = self.try_status() {
            return StopOutcome::AlreadyExited(status);
        }
        drop(self.child.stdin.take());
        terminate_tree(self.pid, false);
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            match self.try_status() {
                Ok(Some(status)) => return StopOutcome::Drained(status),
                Ok(None) => thread::sleep(DRAIN_POLL),
                Err(_) => break,
            }
        }
        terminate_tree(self.pid, true);
        let _ = self.child.kill();
        let reap_deadline = Instant::now() + REAP_TIMEOUT;
        while Instant::now() < reap_deadline {
            match self.try_status() {
                Ok(Some(_)) => return StopOutcome::Killed,
                Ok(None) => thread::sleep(DRAIN_POLL),
                Err(_) => break,
            }
        }
        StopOutcome::Unreaped
    }
}

impl Drop for ManagedChild {
    /// A child is never left running when its handle goes away.
    fn drop(&mut self) {
        if !matches!(self.try_status(), Ok(Some(_))) {
            terminate_tree(self.pid, true);
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Signals the process tree of `pid`: a graceful request, or a forced kill.
fn terminate_tree(pid: u32, force: bool) {
    let (program, args) = if cfg!(target_os = "windows") {
        let mut args = vec![OsString::from("/PID"), OsString::from(pid.to_string()), OsString::from("/T")];
        if force {
            args.push(OsString::from("/F"));
        }
        (windows_system_tool("taskkill.exe"), args)
    } else {
        // The negative id addresses the process group the child leads.
        let signal = if force { "KILL" } else { "TERM" };
        (
            PathBuf::from("/bin/kill"),
            vec![OsString::from("-s"), OsString::from(signal), OsString::from("--"), OsString::from(format!("-{pid}"))],
        )
    };
    // A tree that is already gone makes the tool fail; that is the wanted state.
    let _ = run(ToolRun { program: &program, args, stdin: Vec::new(), timeout: SIGNAL_TIMEOUT, stdout_cap: 4096 });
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
