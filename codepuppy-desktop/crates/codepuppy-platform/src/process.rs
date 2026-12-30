//! Managed child processes and their bounded drain (ADR-059 `sidecar-stop-drains`).
//!
//! [`ManagedChild`] is the sole owner of which operating-system processes belong to an engine or
//! managed server, and never sends any signal without checking the target's `(pid, start_time)`
//! identity right before:
//! - **Windows**: the child is spawned suspended, assigned to an unnamed kill-on-close job object
//!   without breakaway permission, and resumed (`process/windows_job.rs`). At an orderly stop,
//!   headless members are ended one by one while any process owning a visible top-level window is
//!   spared and `KILL_ON_JOB_CLOSE` is cleared before closing the job handle; if the host itself
//!   crashes, the job still ends everything (named Windows limit). `taskkill` by number is never used.
//! - **macOS and Linux**: the child runs in its own process group (`process/unix_sys.rs`), carries
//!   an inherited `CODEPUPPY_PROCESS_TREE` environment mark when tree tracking is requested, and
//!   records `(pid, birth_stamp, ppid, pgid)` descent whenever the bridge reports a child start or
//!   exit and on every tree check. On macOS `PROC_PIDUNIQIDENTIFIERINFO` excludes any process
//!   forked directly by `launchd` (`p_puniqueid == 1`, such as apps opened via `open --env`), while
//!   children left behind by an exited launcher (`ppid == 1`, `p_puniqueid != 1`) stay ours. macOS also keeps
//!   on record who started a process (`p_puniqueid`, `p_orig_ppidversion`), so one that was started right before
//!   its parent died is found although nobody had looked. What can still escape on Unix without a subreaper/cgroup is
//!   what an intermediate native launcher started that strips its environment (`env -i` — or on macOS spawns
//!   an Apple SIP platform binary whose `KERN_PROCARGS2` environment XNU redacts), creates a new process
//!   group, and exits before any observation: nothing ties such a process to the tree, and it is never guessed.
//!
//! [`ManagedChild::stop`] closes stdin, asks every group of the tree to terminate first, begins
//! each group's grace countdown only after its terminate request has been sent, and forces any
//! remaining members once that grace has elapsed.

#[cfg(unix)]
use std::cell::Cell;
use std::collections::BTreeMap;
#[cfg(unix)]
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::ServerOwner;
use serde::{Deserialize, Serialize};

use crate::hardening::is_executable;

mod end_state;
mod left_behind;
mod said;
#[cfg(unix)]
mod unix_sys;
#[cfg(windows)]
mod windows_job;

pub use end_state::{EndState, Ends, LetGo};
pub(crate) use left_behind::{StartedProcess, end_left_behind, started_with};
#[cfg(all(test, unix))]
pub(crate) use said::tests::Left;
#[cfg(test)]
pub(crate) use said::tests::within;
pub(crate) use said::{End, Said};
/// What the process of the desktop itself ends with, for whoever started it.
pub use std::process::ExitCode;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use tests::Hanging;
#[cfg(unix)]
pub(crate) use unix_sys::listener_of;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use unix_sys::unsaid;

/// Interval between exit checks while draining.
const DRAIN_POLL: Duration = Duration::from_millis(10);
/// Deadline of one signalling tool run or forced tree confirmation.
const SIGNAL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a forced kill waits for the child to be reaped.
const REAP_TIMEOUT: Duration = Duration::from_secs(5);
/// Deadline of one signalling pass while a child is dropped.
const DROP_SIGNAL_TIMEOUT: Duration = Duration::from_secs(1);
/// How long dropping a child waits for it to be reaped after the kill.
const DROP_REAP_TIMEOUT: Duration = Duration::from_millis(250);

static NEXT_TREE_MARK: AtomicU64 = AtomicU64::new(1);

/// What a managed child runs.
#[derive(Clone, PartialEq, Eq)]
pub struct ProcessSpec {
    program: PathBuf,
    args: Vec<OsString>,
    working_dir: PathBuf,
    env: Vec<(OsString, OsString)>,
    mark_tree: bool,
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
        Self {
            program: program.into(),
            args: Vec::new(),
            working_dir: working_dir.into(),
            env: Vec::new(),
            mark_tree: false,
        }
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

    /// Marks the spawned child with a unique inherited tree identifier so detached grandchildren
    /// whose intermediate launcher already exited are still proven to belong to this child.
    #[must_use]
    pub fn with_tree_mark(mut self) -> Self {
        self.mark_tree = true;
        self
    }

    pub fn program(&self) -> &Path {
        &self.program
    }
}

/// Exact kernel birth identity of one process incarnation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProcessStamp {
    /// Monotonic kernel start ticks (`ri_proc_start_abstime` on macOS, `starttime` ticks on Linux,
    /// 100ns `FILETIME` creation ticks on Windows).
    pub abstime: Option<u64>,
    /// Start timestamp in microseconds (macOS `p_start`) or ticks (Linux/Windows).
    pub start_us: u64,
}

impl ProcessStamp {
    pub fn matches(self, other: Self) -> bool {
        match (self.abstime, other.abstime) {
            (Some(a), Some(b)) => a == b && self.start_us == other.start_us,
            (None, None) => self.start_us != 0 && self.start_us == other.start_us,
            _ => false,
        }
    }

    /// True unless `self` demonstrably started before `parent` (allowing 1s granularity slack on
    /// `start_us` only when monotonic `abstime` is absent).
    pub fn not_before(self, parent: Self) -> bool {
        if let (Some(own), Some(par)) = (self.abstime, parent.abstime) {
            return own >= par;
        }
        self.start_us.saturating_add(1_000_000) >= parent.start_us
    }
}

/// What the system says of the process that runs under one id.
#[derive(Clone, Copy, Debug)]
pub(crate) enum StampLook {
    Runs(ProcessStamp),
    /// Nothing runs under it.
    Gone,
    /// It did not say, or not all of it.
    Unsaid,
}

/// Looks up the exact birth stamp of `pid`, keeping one that could not be read distinct from one that has ended.
pub(crate) fn process_stamp(pid: u32) -> StampLook {
    #[cfg(unix)]
    let stamp = unix_sys::process_of(pid).map(|info| info.stamp);
    #[cfg(windows)]
    let stamp = windows_job::process_stamp(pid);
    #[cfg(not(any(unix, windows)))]
    let stamp = None::<ProcessStamp>;
    // Without its ticks it would match no later look at the same process.
    match stamp.filter(|stamp| stamp.abstime.is_some()) {
        Some(stamp) => StampLook::Runs(stamp),
        None if process_birth(pid) == ProcessBirth::Ended => StampLook::Gone,
        None => StampLook::Unsaid,
    }
}

pub(crate) fn current_boot_id() -> Option<String> {
    #[cfg(unix)]
    {
        unix_sys::boot_id()
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// What the process table of the operating system says of one process id's birth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessBirth {
    /// A live (non-zombie) process runs under this id, born at this monotonic kernel stamp.
    Running(u64),
    /// Confirmed gone: no live process runs under this id.
    Ended,
    /// Could not be asked; nothing owned by it may be ended or removed.
    Unknown,
}

/// Looks up whether `pid` runs and when it was born, keeping "could not be asked" distinct from
/// "confirmed gone".
pub fn process_birth(pid: u32) -> ProcessBirth {
    #[cfg(unix)]
    {
        unix_sys::process_birth(pid)
    }
    #[cfg(windows)]
    {
        windows_job::process_birth(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        ProcessBirth::Unknown
    }
}

/// The platform's one answer on whether a [`ContainerOwner`](codepuppy_extensions::container::ContainerOwner)
/// still runs, has certainly ended, or could not be asked.
pub fn owner_presence(
    owner: codepuppy_extensions::container::ContainerOwner,
) -> codepuppy_extensions::container::OwnerPresence {
    use codepuppy_extensions::container::OwnerPresence;
    if owner.process == 0 || owner.born == 0 {
        return OwnerPresence::Unknown;
    }
    match process_birth(owner.process) {
        ProcessBirth::Ended => OwnerPresence::Ended,
        ProcessBirth::Running(born) if born == owner.born => OwnerPresence::Running,
        ProcessBirth::Running(_) => OwnerPresence::Ended,
        ProcessBirth::Unknown => OwnerPresence::Unknown,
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

impl StopOutcome {
    /// Whether the child and everything it started have ended.
    pub const fn end_state(self) -> EndState {
        match self {
            Self::AlreadyExited(_) | Self::Drained(_) | Self::Killed => EndState::Ended,
            Self::Unreaped => EndState::Unknown,
        }
    }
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
    /// Asks the whole tree to terminate, or kills it when `force`.
    fn signal(&mut self, force: bool, timeout: Duration) -> TreeSignal;
    /// Whether a process of the tree still runs, as far as that can be told.
    fn is_left(&mut self, timeout: Duration) -> bool;
    /// Asks any newly discovered groups and returns remaining grace when a group was asked more
    /// recently than the initial tree ask.
    fn remaining_grace(&mut self, _grace: Duration, _timeout: Duration) -> Option<Duration> {
        None
    }
}

/// `(snapshot, host_pgid, live_proven)`.
#[cfg(unix)]
type Looked = (Vec<unix_sys::UnixProcess>, Option<u32>, Vec<unix_sys::UnixProcess>);

#[cfg(unix)]
#[derive(Debug, Default)]
struct UnixDescent {
    leader_pid: u32,
    leader_stamp: Option<ProcessStamp>,
    leader_started_key: u64,
    mark_entry: Option<Vec<u8>>,
    /// Every process proven to belong to this tree, keyed by `pid` with its verified birth stamp.
    members: BTreeMap<u32, unix_sys::UnixProcess>,
    /// Process groups created by a proven member (`pgid == member.pid`), with the creator's stamp.
    groups: BTreeMap<u32, ProcessStamp>,
    /// The names of everything that was ever proven to belong to this tree. What one of them started names it, so it is
    /// found even if nobody looked while that one was there.
    names: BTreeMap<unix_sys::Name, ProcessStamp>,
}

#[cfg(unix)]
impl UnixDescent {
    fn new(leader_pid: u32, mark: Option<&str>) -> Self {
        let mark_entry = mark.map(|m| format!("{}={m}", unix_sys::TREE_MARK_ENV).into_bytes());
        let mut descent = Self {
            leader_pid,
            leader_stamp: None,
            leader_started_key: 0,
            mark_entry,
            members: BTreeMap::new(),
            groups: BTreeMap::new(),
            names: BTreeMap::new(),
        };
        if let Some(info) = unix_sys::process_of(leader_pid) {
            descent.is_led_by(info);
        }
        descent
    }

    fn is_led_by(&mut self, leader: unix_sys::UnixProcess) {
        self.leader_stamp = Some(leader.stamp);
        self.leader_started_key = leader.started_key;
        self.has(leader, leader.pgid > 1);
    }

    /// `row` belongs to the tree, with its group if it leads one and that `may_be_ours`.
    fn has(&mut self, row: unix_sys::UnixProcess, may_be_ours: bool) {
        self.members.insert(row.pid, row);
        self.names.extend(row.names.into_iter().flatten().map(|name| (name, row.stamp)));
        if row.pgid == row.pid && may_be_ours {
            self.groups.insert(row.pgid, row.stamp);
        }
    }

    /// Whether `row` was started by one of the tree, in its group, or by one that has gone since.
    fn has_started(&self, row: &unix_sys::UnixProcess, may_be_ours: bool) -> bool {
        let is_after = |origin: &ProcessStamp| row.stamp.not_before(*origin);
        self.members.get(&row.ppid).is_some_and(|parent| is_after(&parent.stamp))
            || (may_be_ours && self.groups.get(&row.pgid).is_some_and(is_after))
            || row.started_by.iter().flatten().filter_map(|by| self.names.get(by)).any(is_after)
    }

    fn from_recorded(leader_pid: u32, stamp: ProcessStamp) -> Self {
        let mut groups = BTreeMap::new();
        if leader_pid > 1 && leader_pid != std::process::id() {
            groups.insert(leader_pid, stamp);
        }
        Self {
            leader_pid,
            leader_stamp: Some(stamp),
            leader_started_key: 0,
            mark_entry: None,
            members: BTreeMap::new(),
            groups,
            names: BTreeMap::new(),
        }
    }

    /// Updates the recorded descent from a fresh kernel snapshot and returns `(snapshot, host_pgid, live_proven)`. `None`
    /// while the system does not say whether any of it still runs: it did not list what runs, or said nothing of the last
    /// that is known here.
    fn refresh(&mut self) -> Option<Looked> {
        self.refresh_by(unix_sys::processes, unix_sys::has_tree_mark)
    }

    /// Before nothing of it runs any more, whoever does not say whether it has the mark is asked again. While something is
    /// known to run nobody is waited for: there is another look before that is over.
    fn refresh_by(
        &mut self,
        list: impl Fn() -> Option<unix_sys::Listed>,
        has_mark: impl Fn(u32, &[u8]) -> Option<bool>,
    ) -> Option<Looked> {
        let mut looked = None;
        left_behind::until_told(|| {
            let unix_sys::Listed { rows, unsaid } = list()?;
            let is_told = Cell::new(true);
            let has_mark = |pid, entry: &[u8]| {
                let told = has_mark(pid, entry);
                is_told.set(is_told.get() && told.is_some());
                told == Some(true)
            };
            let found = self.refresh_from(rows, &unsaid, std::process::id(), has_mark);
            let is_ours =
                |(pid, group): (&u32, &u32)| self.members.contains_key(pid) || self.groups.contains_key(group);
            let is_live = !found.2.is_empty();
            looked = (is_live || !unsaid.iter().any(is_ours)).then_some(found);
            Some(is_live || is_told.get())
        })?;
        looked
    }

    /// Pure descent step over a snapshot `rows`. Of those in `unsaid` the system said nothing, each with its group: what is
    /// on record of them stays.
    fn refresh_from(
        &mut self,
        rows: Vec<unix_sys::UnixProcess>,
        unsaid: &BTreeMap<u32, u32>,
        host_pid: u32,
        has_mark: impl Fn(u32, &[u8]) -> bool,
    ) -> Looked {
        let host_pgid = rows.iter().find(|row| row.pid == host_pid).map(|row| row.pgid);
        let forbidden_pgid = |pgid: u32| pgid <= 1 || pgid == host_pid || host_pgid.is_some_and(|own| pgid == own);

        let by_pid: BTreeMap<u32, unix_sys::UnixProcess> = rows.iter().map(|row| (row.pid, *row)).collect();

        // Evict any recorded pid or group id whose pid has since been reused by a different process incarnation.
        self.members.retain(|pid, recorded| by_pid.get(pid).is_none_or(|live| live.stamp.matches(recorded.stamp)));
        self.groups.retain(|pgid, creator| by_pid.get(pgid).is_none_or(|live| live.stamp.matches(*creator)));

        if let Some(ls) = self.leader_stamp
            && let Some(&live_leader) = by_pid.get(&self.leader_pid)
            && live_leader.stamp.matches(ls)
        {
            self.has(live_leader, !forbidden_pgid(live_leader.pgid));
        }
        // One that has begun another program since is still the same one, with another name.
        for row in rows.iter().filter(|row| self.members.contains_key(&row.pid)) {
            self.names.extend(row.names.into_iter().flatten().map(|name| (name, row.stamp)));
        }

        let mut marked = Vec::new();
        if let Some(mark_entry) = &self.mark_entry {
            for &row in &rows {
                if row.pid <= 1 || row.pid == host_pid || row.is_born_of_system || self.members.contains_key(&row.pid) {
                    continue;
                }
                if row.started_key.saturating_add(2) < self.leader_started_key {
                    continue;
                }
                if self.leader_stamp.is_some_and(|ls| !row.stamp.not_before(ls)) {
                    continue;
                }
                if has_mark(row.pid, mark_entry) {
                    marked.push(row);
                }
            }
        }

        for row in marked {
            self.has(row, !forbidden_pgid(row.pgid));
        }

        loop {
            let before = (self.members.len(), self.groups.len());
            for &row in &rows {
                if row.pid <= 1 || row.pid == host_pid || row.is_born_of_system || self.members.contains_key(&row.pid) {
                    continue;
                }
                let may_be_ours = !forbidden_pgid(row.pgid);
                if self.has_started(&row, may_be_ours) {
                    self.has(row, may_be_ours);
                }
            }
            if (self.members.len(), self.groups.len()) == before {
                break;
            }
        }

        let live_proven: Vec<unix_sys::UnixProcess> = rows
            .iter()
            .copied()
            .filter(|row| self.members.get(&row.pid).is_some_and(|recorded| row.stamp.matches(recorded.stamp)))
            .collect();
        // Ended processes and empty groups leave the record.
        self.members.retain(|pid, recorded| {
            by_pid.get(pid).map_or(unsaid.contains_key(pid), |live| live.stamp.matches(recorded.stamp))
        });
        self.groups.retain(|&pgid, _| {
            live_proven.iter().any(|member| member.pgid == pgid) || unsaid.values().any(|group| *group == pgid)
        });
        (rows, host_pgid, live_proven)
    }
}

/// Bridge-fed handle through which child process starts and exits are reported into [`ManagedChild`].
/// `codepuppy-platform::process` alone verifies and records who belongs to the tree.
#[derive(Clone, Debug, Default)]
pub struct ProcessGroupTracker {
    #[cfg(unix)]
    descent: Arc<Mutex<UnixDescent>>,
}

impl ProcessGroupTracker {
    #[cfg(unix)]
    fn for_unix(leader_pid: u32, mark: Option<&str>) -> Self {
        Self { descent: Arc::new(Mutex::new(UnixDescent::new(leader_pid, mark))) }
    }

    #[cfg(not(unix))]
    fn for_non_unix() -> Self {
        Self {}
    }

    /// Notes that the managed child started a detached process group led by `pgid`.
    pub fn track(&self, pgid: u32) {
        self.observe_start(pgid, Some(pgid));
    }

    /// Snapshots the kernel tree when the engine bridge reports a child start while the parent chain stands.
    pub fn observe_start(&self, pid: u32, pgid: Option<u32>) {
        if pid <= 1 || pid == std::process::id() {
            return;
        }
        let _ = pgid;
        #[cfg(unix)]
        {
            let mut descent = self.descent.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = descent.refresh();
        }
    }

    /// Records a child process exit reported by the engine bridge, capturing any descendants it
    /// spawned before the chain disappears.
    pub fn observe_exit(&self, _pid: u32) {
        #[cfg(unix)]
        {
            let mut descent = self.descent.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = descent.refresh();
        }
    }

    #[cfg(all(test, unix))]
    fn insert_synthetic_historical(&self, pid: u32, start_us: u64) {
        let mut descent = self.descent.lock().unwrap_or_else(PoisonError::into_inner);
        let stamp = ProcessStamp { abstime: Some(0), start_us };
        let synthetic = unix_sys::UnixProcess {
            pid,
            ppid: 1,
            pgid: pid,
            stamp,
            started_key: start_us / 1_000_000,
            is_born_of_system: false,
            names: [None; 2],
            started_by: [None; 2],
        };
        descent.members.insert(pid, synthetic);
        descent.groups.insert(pid, stamp);
    }
}

#[cfg(unix)]
#[derive(Debug)]
struct SpawnedUnixTree {
    child: Child,
    descent: Arc<Mutex<UnixDescent>>,
    /// Timestamp recorded immediately AFTER `SIGTERM` was sent to each group id.
    asked_groups: BTreeMap<u32, Instant>,
}

#[cfg(unix)]
impl SpawnedUnixTree {
    fn proven_stamps(descent: &UnixDescent) -> BTreeMap<u32, ProcessStamp> {
        descent.members.iter().map(|(&pid, proc_info)| (pid, proc_info.stamp)).collect()
    }

    /// Sends `SIGTERM` to every live group/member (or only unasked groups when `only_unasked`) and
    /// stamps `asked_groups` immediately AFTER each group's request has been sent.
    fn ask_groups(&mut self, only_unasked: bool) -> TreeSignal {
        let (rows, host_pgid, live_proven, proven_stamps, owned_groups) = {
            let mut descent = self.descent.lock().unwrap_or_else(PoisonError::into_inner);
            let Some((rows, host_pgid, live_proven)) = descent.refresh() else {
                return TreeSignal::Failed;
            };
            let stamps = Self::proven_stamps(&descent);
            let groups = descent.groups.clone();
            (rows, host_pgid, live_proven, stamps, groups)
        };
        if live_proven.is_empty() {
            return TreeSignal::Gone;
        }

        let mut by_group: BTreeMap<u32, Vec<unix_sys::UnixProcess>> = BTreeMap::new();
        for member in live_proven {
            by_group.entry(member.pgid).or_default().push(member);
        }

        let (mut delivered, mut failed) = (false, false);
        for (pgid, members) in by_group {
            if only_unasked && self.asked_groups.contains_key(&pgid) {
                continue;
            }
            if owned_groups.contains_key(&pgid)
                && let Some(group_res) =
                    unix_sys::signal_verified_group_if_pure(pgid, host_pgid, &rows, &proven_stamps, false)
            {
                match group_res {
                    TreeSignal::Delivered => delivered = true,
                    TreeSignal::Gone => {}
                    TreeSignal::Failed => failed = true,
                }
            }
            for member in members {
                match unix_sys::signal_verified_process(member.pid, member.stamp, false) {
                    TreeSignal::Delivered => delivered = true,
                    TreeSignal::Gone => {}
                    TreeSignal::Failed => failed = true,
                }
            }
            // The grace period of this group begins now, after its terminate request has been sent.
            self.asked_groups.entry(pgid).or_insert_with(Instant::now);
        }

        if failed {
            TreeSignal::Failed
        } else if delivered {
            TreeSignal::Delivered
        } else {
            TreeSignal::Gone
        }
    }

    fn force_all(&mut self, timeout: Duration) -> TreeSignal {
        let deadline = Instant::now() + timeout;
        let mut ever_delivered = false;
        loop {
            let (rows, host_pgid, live_proven, proven_stamps, owned_groups) = {
                let mut descent = self.descent.lock().unwrap_or_else(PoisonError::into_inner);
                let Some((rows, host_pgid, live_proven)) = descent.refresh() else {
                    return TreeSignal::Failed;
                };
                let stamps = Self::proven_stamps(&descent);
                let groups = descent.groups.clone();
                (rows, host_pgid, live_proven, stamps, groups)
            };
            if live_proven.is_empty() {
                return if ever_delivered { TreeSignal::Delivered } else { TreeSignal::Gone };
            }

            let mut by_group: BTreeMap<u32, Vec<unix_sys::UnixProcess>> = BTreeMap::new();
            for member in &live_proven {
                by_group.entry(member.pgid).or_default().push(*member);
            }
            for (pgid, members) in by_group {
                if owned_groups.contains_key(&pgid)
                    && let Some(res) =
                        unix_sys::signal_verified_group_if_pure(pgid, host_pgid, &rows, &proven_stamps, true)
                {
                    match res {
                        TreeSignal::Delivered => ever_delivered = true,
                        TreeSignal::Gone => {}
                        TreeSignal::Failed => return TreeSignal::Failed,
                    }
                }
                for member in members {
                    match unix_sys::signal_verified_process(member.pid, member.stamp, true) {
                        TreeSignal::Delivered => ever_delivered = true,
                        TreeSignal::Gone => {}
                        TreeSignal::Failed => return TreeSignal::Failed,
                    }
                }
            }
            if Instant::now() >= deadline {
                let mut descent = self.descent.lock().unwrap_or_else(PoisonError::into_inner);
                return match descent.refresh() {
                    Some((_, _, remaining)) if remaining.is_empty() => {
                        if ever_delivered {
                            TreeSignal::Delivered
                        } else {
                            TreeSignal::Gone
                        }
                    }
                    _ => TreeSignal::Failed,
                };
            }
            thread::sleep(DRAIN_POLL);
        }
    }
}

#[cfg(unix)]
impl ProcessTree for SpawnedUnixTree {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let mut descent = self.descent.lock().unwrap_or_else(PoisonError::into_inner);
        if descent.leader_stamp.is_some() {
            return self.child.try_wait();
        }
        // The system did not say who it is as it was started. Its number is nobody else's until it was waited for.
        if let Some(leader) = unix_sys::process_of(descent.leader_pid) {
            descent.is_led_by(leader);
        }
        let ended = self.child.try_wait()?;
        if ended.is_some() && descent.leader_stamp.is_none() {
            descent.leader_pid = 0;
        }
        Ok(ended)
    }

    fn kill_leader(&mut self) -> io::Result<()> {
        self.child.kill()
    }

    fn signal(&mut self, force: bool, timeout: Duration) -> TreeSignal {
        if force { self.force_all(timeout) } else { self.ask_groups(false) }
    }

    fn is_left(&mut self, _timeout: Duration) -> bool {
        let mut descent = self.descent.lock().unwrap_or_else(PoisonError::into_inner);
        descent.refresh().is_none_or(|(_, _, live_proven)| !live_proven.is_empty())
    }

    fn remaining_grace(&mut self, grace: Duration, _timeout: Duration) -> Option<Duration> {
        let _ = self.ask_groups(true);
        let live_groups: BTreeSet<u32> = {
            let mut descent = self.descent.lock().unwrap_or_else(PoisonError::into_inner);
            let (_, _, live_proven) = descent.refresh()?;
            live_proven.into_iter().map(|m| m.pgid).collect()
        };
        let now = Instant::now();
        live_groups
            .into_iter()
            .filter_map(|pgid| {
                let asked_at = *self.asked_groups.get(&pgid)?;
                (asked_at + grace).checked_duration_since(now)
            })
            .max()
    }
}

#[cfg(windows)]
#[derive(Debug)]
struct SpawnedWindowsTree {
    child: Child,
    job: windows_job::WindowsJob,
}

#[cfg(windows)]
impl ProcessTree for SpawnedWindowsTree {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    fn kill_leader(&mut self) -> io::Result<()> {
        self.job.kill_leader_if_headless()
    }

    fn signal(&mut self, force: bool, timeout: Duration) -> TreeSignal {
        self.job.signal(force, timeout)
    }

    fn is_left(&mut self, _timeout: Duration) -> bool {
        self.job.is_left()
    }
}

/// How long whoever starts a program waits for the start of another one. That takes a few milliseconds, or it hangs: a
/// drive does not answer, or the system checks a new program first. By then that one has long made its pipes.
const MOMENT: Duration = Duration::from_millis(250);

/// Whose turn it is to start a program.
static STARTS: Turn = Turn::new();

struct Turn {
    taken: Mutex<Taken>,
    is_free: Condvar,
}

struct Taken {
    /// How often it was taken. Whoever comes back late sees by this that it is another one's turn.
    times: u64,
    /// `None` while it is nobody's.
    since: Option<Instant>,
}

impl Turn {
    const fn new() -> Self {
        Self { taken: Mutex::new(Taken { times: 0, since: None }), is_free: Condvar::new() }
    }

    fn taken(&self) -> MutexGuard<'_, Taken> {
        self.taken.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes it once it is nobody's. Not even one that hangs is waited for longer than a [`MOMENT`], and that counts from
    /// when it took the turn: it costs all that come after it that one moment together.
    fn take(&self) -> u64 {
        let came = Instant::now();
        let mut taken = self.taken();
        while let Some(since) = taken.since {
            let left = MOMENT.saturating_sub(since.min(came).elapsed());
            if left.is_zero() {
                break;
            }
            taken = self.is_free.wait_timeout(taken, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        taken.times += 1;
        taken.since = Some(Instant::now());
        taken.times
    }

    /// Gives back the turn that [`Self::take`] called `which`, unless somebody else has it by now.
    fn give_back(&self, which: u64) {
        let mut taken = self.taken();
        if taken.times == which {
            taken.since = None;
            self.is_free.notify_one();
        }
    }
}

/// Starts `command` in its turn: every program this application starts on a Mac comes from here. That system makes a pipe
/// first and has it marked as this application's only then. A program that is started in between takes it along, and
/// whoever is fed through that pipe never sees it close while that program runs.
pub(crate) fn start(command: &mut Command) -> io::Result<Child> {
    start_in(&STARTS, command, &can_be_run)
}

fn start_in(turn: &Turn, command: &mut Command, is_there: &dyn Fn(&Path) -> bool) -> io::Result<Child> {
    // Before it is its turn: a drive that does not answer holds up only whoever wants something there.
    look_for(command, is_there);
    let which = turn.take();
    let started = command.spawn();
    turn.give_back(which);
    started
}

/// Looks where the system will look to start `command`: at its folder, and at its program. One without a folder is looked
/// for in each of the `PATH`, up to where it is.
fn look_for(command: &Command, is_there: &dyn Fn(&Path) -> bool) {
    if let Some(folder) = command.get_current_dir() {
        is_there(folder);
    }
    let program = Path::new(command.get_program());
    if program.file_name() != Some(program.as_os_str()) {
        is_there(program);
        return;
    }
    let own = command.get_envs().find(|(name, _)| *name == "PATH").map(|(_, value)| value.map(ToOwned::to_owned));
    let path = own.unwrap_or_else(|| std::env::var_os("PATH")).unwrap_or_default();
    for folder in std::env::split_paths(&path) {
        if is_there(&folder.join(program)) {
            return;
        }
    }
}

fn can_be_run(file: &Path) -> bool {
    file.metadata().is_ok_and(|found| found.is_file() && is_executable(&found))
}

/// A child process this application started and owns.
#[derive(Debug)]
pub struct ManagedChild {
    tree: Box<dyn ProcessTree>,
    tracker: ProcessGroupTracker,
    pid: u32,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    exited: Option<ExitStatus>,
    /// True once the leader has exited and nothing it left behind is known or feared to run.
    tree_ended: bool,
    /// True after a forced tree kill failed; a later stop must confirm signalling succeeded.
    stop_failed: bool,
}

fn next_tree_mark() -> String {
    let seq = NEXT_TREE_MARK.fetch_add(1, Ordering::Relaxed);
    format!("{}:{}:{seq}", std::process::id(), left_behind::now_ms())
}

impl ManagedChild {
    /// Starts `spec` with piped stdin, stdout and stderr in its own process group (Unix) or
    /// kill-on-close job object (Windows).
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

        #[cfg(unix)]
        let mark = spec.mark_tree.then(next_tree_mark);
        #[cfg(unix)]
        if let Some(mark) = &mark {
            command.env(unix_sys::TREE_MARK_ENV, mark);
        }

        #[cfg(unix)]
        let (mut child, tracker, tree): (Child, ProcessGroupTracker, Box<dyn ProcessTree>) = {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
            let child = start(&mut command)?;
            let tracker = ProcessGroupTracker::for_unix(child.id(), mark.as_deref());
            let tree = Box::new(SpawnedUnixTree {
                child,
                descent: Arc::clone(&tracker.descent),
                asked_groups: BTreeMap::new(),
            });
            // Re-borrow pid/pipes via `tree.child` below is avoided by taking pipes before boxing:
            return Self::finish_unix(tree, tracker);
        };

        #[cfg(windows)]
        {
            let (mut child, job) = windows_job::WindowsJob::spawn(&mut command)?;
            let (pid, stdin, stdout, stderr) =
                (child.id(), child.stdin.take(), child.stdout.take(), child.stderr.take());
            let tracker = ProcessGroupTracker::for_non_unix();
            let tree: Box<dyn ProcessTree> = Box::new(SpawnedWindowsTree { child, job });
            return Ok(Self {
                tree,
                tracker,
                pid,
                stdin,
                stdout,
                stderr,
                exited: None,
                tree_ended: false,
                stop_failed: false,
            });
        }

        #[cfg(not(any(unix, windows)))]
        {
            Err(io::Error::from(io::ErrorKind::Unsupported))
        }
    }

    #[cfg(unix)]
    fn finish_unix(mut tree: Box<SpawnedUnixTree>, tracker: ProcessGroupTracker) -> io::Result<Self> {
        let (pid, stdin, stdout, stderr) =
            (tree.child.id(), tree.child.stdin.take(), tree.child.stdout.take(), tree.child.stderr.take());
        Ok(Self { tree, tracker, pid, stdin, stdout, stderr, exited: None, tree_ended: false, stop_failed: false })
    }

    pub const fn pid(&self) -> u32 {
        self.pid
    }

    /// A handle through which the engine bridge reports child process starts and exits.
    pub fn group_tracker(&self) -> ProcessGroupTracker {
        self.tracker.clone()
    }

    /// Records a detached process group started by this child.
    pub fn track_group(&self, pgid: u32) {
        self.tracker.track(pgid);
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

    /// The exit status once the leader itself has exited; reaps it without signalling remaining
    /// process groups. Call [`Self::stop`] afterwards to ask and then end what the leader started.
    pub fn try_leader_status(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.exited.is_none() {
            self.exited = self.tree.try_wait()?;
        }
        Ok(self.exited)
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
        }
        if self.exited.is_some() && !self.tree_ended {
            self.tree_ended = self.tree.signal(true, signal_timeout) != TreeSignal::Failed;
        }
        Ok(self.exited)
    }

    /// Like [`Self::try_status`] for a child that others may outlive for good reasons: what it left behind is asked
    /// to end first, and killed after `grace` only. [`Self::end_state`] says whether that is so.
    pub(crate) fn finished(&mut self, grace: Duration) -> io::Result<Option<ExitStatus>> {
        let Some(status) = self.tree.try_wait()? else { return Ok(None) };
        self.exited = Some(status);
        self.clear(grace);
        Ok(Some(status))
    }

    /// Like [`Self::stop`], but `grace` is that of the whole tree: it does not end with the leader.
    /// [`Self::end_state`] says whether it did.
    pub(crate) fn stop_tree(&mut self, grace: Duration) {
        drop(self.stdin.take());
        self.clear(grace);
    }

    /// Whether the child and everything it started were seen to end. Looks at nothing itself.
    pub(crate) const fn end_state(&self) -> EndState {
        match (&self.exited, self.tree_ended) {
            (None, _) => EndState::StillThere,
            (Some(_), false) => EndState::Unknown,
            (Some(_), true) => EndState::Ended,
        }
    }

    /// Asks everything of the tree to end and kills what is left of it after `grace` (counted
    /// after the terminate request has been sent).
    fn clear(&mut self, grace: Duration) {
        self.tree.signal(false, SIGNAL_TIMEOUT);
        let first_deadline = Instant::now() + grace;
        let safety_cap = Instant::now() + grace.saturating_mul(4).max(SIGNAL_TIMEOUT);
        loop {
            if self.exited.is_none() {
                self.exited = self.tree.try_wait().ok().flatten();
            }
            if self.exited.is_some() && !self.tree.is_left(SIGNAL_TIMEOUT) {
                self.tree_ended = true;
                return;
            }
            let more = self.tree.remaining_grace(grace, SIGNAL_TIMEOUT);
            if Instant::now() >= first_deadline && (more.is_none() || Instant::now() >= safety_cap) {
                break;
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

    /// Reaps the leader until `limit` has passed, at least once, without signalling the tree.
    fn reap_leader_within(&mut self, limit: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + limit;
        loop {
            match self.try_leader_status() {
                Ok(None) if Instant::now() < deadline => thread::sleep(DRAIN_POLL),
                Ok(status) => return status,
                Err(_) => return None,
            }
        }
    }

    /// Kills the tree, and the leader by its handle in case the tree could not be signalled.
    fn kill(&mut self, signal_timeout: Duration) {
        self.tree.signal(true, signal_timeout);
        let _ = self.tree.kill_leader();
    }

    /// Closes stdin, asks the tree (including any remaining descendant groups after the leader
    /// exited) to terminate, waits up to `grace` counted after each request was sent, then forces
    /// every remaining member.
    pub fn stop(&mut self, grace: Duration) -> StopOutcome {
        self.stop_within(grace, REAP_TIMEOUT)
    }

    fn stop_within(&mut self, grace: Duration, reap: Duration) -> StopOutcome {
        let already_exited = self.try_leader_status().ok().flatten();
        if let Some(status) = already_exited
            && (self.tree_ended || (!self.stop_failed && !self.tree.is_left(SIGNAL_TIMEOUT)))
        {
            self.tree_ended = true;
            return StopOutcome::AlreadyExited(status);
        }
        let had_stdin = self.stdin.take().is_some();
        // Ask every process group of the tree to terminate first; the grace countdown begins only
        // after the terminate request has been sent.
        let asked = self.tree.signal(false, SIGNAL_TIMEOUT);
        let classify_exit = |status: ExitStatus| {
            let did_nothing = !had_stdin && asked == TreeSignal::Gone;
            #[cfg(unix)]
            let crashed_by_signal =
                std::os::unix::process::ExitStatusExt::signal(&status).is_some_and(|sig| sig != 15 && sig != 9);
            #[cfg(not(unix))]
            let crashed_by_signal = false;
            if already_exited.is_some() || did_nothing || crashed_by_signal {
                StopOutcome::AlreadyExited(status)
            } else {
                StopOutcome::Drained(status)
            }
        };
        let first_deadline = Instant::now() + grace;
        let safety_cap = Instant::now() + grace.saturating_mul(4).max(SIGNAL_TIMEOUT);
        if asked == TreeSignal::Gone
            && !self.stop_failed
            && !self.tree.is_left(SIGNAL_TIMEOUT)
            && let Some(status) = self.exited.or_else(|| self.try_leader_status().ok().flatten())
        {
            self.tree_ended = true;
            return classify_exit(status);
        }
        if !self.stop_failed {
            loop {
                if self.exited.is_none() {
                    let _ = self.try_leader_status();
                }
                if let Some(status) = self.exited
                    && !self.tree.is_left(SIGNAL_TIMEOUT)
                {
                    self.tree_ended = true;
                    return classify_exit(status);
                }
                let more = self.tree.remaining_grace(grace, SIGNAL_TIMEOUT);
                if Instant::now() >= first_deadline && (more.is_none() || Instant::now() >= safety_cap) {
                    break;
                }
                thread::sleep(DRAIN_POLL);
            }
        }
        let exited_before_kill = self.exited;
        let killed = self.tree.signal(true, SIGNAL_TIMEOUT);
        if self.exited.is_none() {
            let _ = self.tree.kill_leader();
        }
        self.tree_ended = killed != TreeSignal::Failed;
        self.stop_failed = !self.tree_ended;
        let status = self.reap_leader_within(reap);
        match (already_exited, exited_before_kill, status) {
            (Some(status), _, _) => self.settled(StopOutcome::AlreadyExited(status)),
            (None, Some(status), _) => self.settled(classify_exit(status)),
            (None, None, Some(_)) => self.settled(StopOutcome::Killed),
            (None, None, None) => StopOutcome::Unreaped,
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
        if self.exited.is_some() && self.tree_ended {
            return;
        }
        if matches!(self.observe_exit(DROP_SIGNAL_TIMEOUT), Ok(Some(_))) {
            return;
        }
        self.kill(DROP_SIGNAL_TIMEOUT);
        self.exited_within(DROP_REAP_TIMEOUT, DROP_SIGNAL_TIMEOUT);
    }
}

/// A process group observed while its leader belonged to us, ended only after re-verifying exact
/// kernel birth stamps right before every signal.
#[derive(Clone, Debug)]
pub(crate) struct TrackedGroup {
    #[cfg(unix)]
    descent: Arc<Mutex<UnixDescent>>,
    #[cfg(windows)]
    leader: (u32, ProcessStamp),
}

impl TrackedGroup {
    /// Captures `pid`'s exact kernel birth stamp while it runs.
    pub(crate) fn of(pid: u32) -> Option<Self> {
        if pid <= 1 || pid == std::process::id() {
            return None;
        }
        #[cfg(unix)]
        {
            let descent = UnixDescent::new(pid, None);
            descent.leader_stamp.map(|_| Self { descent: Arc::new(Mutex::new(descent)) })
        }
        #[cfg(windows)]
        {
            windows_job::process_stamp(pid).map(|stamp| Self { leader: (pid, stamp) })
        }
        #[cfg(not(any(unix, windows)))]
        {
            None
        }
    }

    pub(crate) fn from_recorded(pid: u32, stamp: ProcessStamp) -> Self {
        #[cfg(unix)]
        {
            Self { descent: Arc::new(Mutex::new(UnixDescent::from_recorded(pid, stamp))) }
        }
        #[cfg(windows)]
        {
            Self { leader: (pid, stamp) }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (pid, stamp);
            Self {}
        }
    }

    /// Whether a verified member still runs.
    pub(crate) fn state(&self) -> EndState {
        #[cfg(unix)]
        {
            let mut descent = self.descent.lock().unwrap_or_else(PoisonError::into_inner);
            match descent.refresh() {
                Some((_, _, live_proven)) if live_proven.is_empty() => EndState::Ended,
                Some(_) => EndState::StillThere,
                None => EndState::Unknown,
            }
        }
        #[cfg(windows)]
        {
            windows_job::leftover_state(self.leader.0, self.leader.1)
        }
        #[cfg(not(any(unix, windows)))]
        {
            EndState::Unknown
        }
    }

    fn ask(&self) -> TreeSignal {
        #[cfg(unix)]
        {
            let (rows, host_pgid, live_proven, proven_stamps, owned_groups) = {
                let mut descent = self.descent.lock().unwrap_or_else(PoisonError::into_inner);
                let Some((rows, host_pgid, live_proven)) = descent.refresh() else {
                    return TreeSignal::Failed;
                };
                let stamps = SpawnedUnixTree::proven_stamps(&descent);
                let groups = descent.groups.clone();
                (rows, host_pgid, live_proven, stamps, groups)
            };
            if live_proven.is_empty() {
                return TreeSignal::Gone;
            }
            let mut by_group: BTreeMap<u32, Vec<unix_sys::UnixProcess>> = BTreeMap::new();
            for member in live_proven {
                by_group.entry(member.pgid).or_default().push(member);
            }
            let (mut delivered, mut failed) = (false, false);
            for (pgid, members) in by_group {
                if !owned_groups.contains_key(&pgid) {
                    failed = true;
                    continue;
                }
                if let Some(res) =
                    unix_sys::signal_verified_group_if_pure(pgid, host_pgid, &rows, &proven_stamps, false)
                {
                    match res {
                        TreeSignal::Delivered => delivered = true,
                        TreeSignal::Gone => {}
                        TreeSignal::Failed => failed = true,
                    }
                }
                for member in members {
                    match unix_sys::signal_verified_process(member.pid, member.stamp, false) {
                        TreeSignal::Delivered => delivered = true,
                        TreeSignal::Gone => {}
                        TreeSignal::Failed => failed = true,
                    }
                }
            }
            if failed {
                TreeSignal::Failed
            } else if delivered {
                TreeSignal::Delivered
            } else {
                TreeSignal::Gone
            }
        }
        #[cfg(windows)]
        {
            windows_job::signal_verified_leftover(self.leader.0, self.leader.1, false)
        }
        #[cfg(not(any(unix, windows)))]
        {
            TreeSignal::Failed
        }
    }

    fn force(&self, timeout: Duration) -> TreeSignal {
        #[cfg(unix)]
        {
            let deadline = Instant::now() + timeout;
            let mut ever_delivered = false;
            loop {
                let (rows, host_pgid, live_proven, proven_stamps, owned_groups) = {
                    let mut descent = self.descent.lock().unwrap_or_else(PoisonError::into_inner);
                    let Some((rows, host_pgid, live_proven)) = descent.refresh() else {
                        return TreeSignal::Failed;
                    };
                    let stamps = SpawnedUnixTree::proven_stamps(&descent);
                    let groups = descent.groups.clone();
                    (rows, host_pgid, live_proven, stamps, groups)
                };
                if live_proven.is_empty() {
                    return if ever_delivered { TreeSignal::Delivered } else { TreeSignal::Gone };
                }
                let mut by_group: BTreeMap<u32, Vec<unix_sys::UnixProcess>> = BTreeMap::new();
                for member in &live_proven {
                    by_group.entry(member.pgid).or_default().push(*member);
                }
                for (pgid, members) in by_group {
                    if !owned_groups.contains_key(&pgid) {
                        return TreeSignal::Failed;
                    }
                    if let Some(res) =
                        unix_sys::signal_verified_group_if_pure(pgid, host_pgid, &rows, &proven_stamps, true)
                    {
                        match res {
                            TreeSignal::Delivered => ever_delivered = true,
                            TreeSignal::Gone => {}
                            TreeSignal::Failed => return TreeSignal::Failed,
                        }
                    }
                    for member in members {
                        match unix_sys::signal_verified_process(member.pid, member.stamp, true) {
                            TreeSignal::Delivered => ever_delivered = true,
                            TreeSignal::Gone => {}
                            TreeSignal::Failed => return TreeSignal::Failed,
                        }
                    }
                }
                if Instant::now() >= deadline {
                    return if self.state() == EndState::Ended {
                        if ever_delivered { TreeSignal::Delivered } else { TreeSignal::Gone }
                    } else {
                        TreeSignal::Failed
                    };
                }
                thread::sleep(DRAIN_POLL);
            }
        }
        #[cfg(windows)]
        {
            let _ = timeout;
            windows_job::signal_verified_leftover(self.leader.0, self.leader.1, true)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = timeout;
            TreeSignal::Failed
        }
    }

    /// Asks the verified group to end, waits up to `grace` counted after the request was sent, and
    /// forces any remaining verified members.
    pub(crate) fn end(&self, grace: Duration) -> EndState {
        end_groups(std::slice::from_ref(self), grace)
    }
}

/// Ends all of `groups` as [`TrackedGroup::end`] does one, in the time of one.
fn end_groups(groups: &[TrackedGroup], grace: Duration) -> EndState {
    let state = || groups.iter().map(TrackedGroup::state).fold(EndState::Ended, EndState::and);
    let settles = |within: Duration| {
        let deadline = Instant::now() + within;
        loop {
            let state = state();
            if state == EndState::Ended || Instant::now() >= deadline {
                return state;
            }
            thread::sleep(DRAIN_POLL);
        }
    };
    if state() == EndState::Ended {
        return EndState::Ended;
    }
    for group in groups {
        group.ask();
    }
    if settles(grace) == EndState::Ended {
        return EndState::Ended;
    }
    for group in groups {
        group.force(SIGNAL_TIMEOUT);
    }
    settles(REAP_TIMEOUT)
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

    /// Spawns and owns a managed server, marking its inherited process tree.
    pub fn spawn_managed(&self, spec: &ProcessSpec) -> Result<SupervisedId, SuperviseError> {
        let marked = spec.clone().with_tree_mark();
        let child = ManagedChild::spawn(&marked).map_err(|error| SuperviseError::Spawn(error.kind()))?;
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
