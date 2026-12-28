//! What a process that died left running. A child outlives its parent on every system, and the next process
//! ends it: it was noted, or it carries a mark on its command line that nothing else has.
//!
//! A process id says nothing by itself: the system gives it to another process once the first one has
//! gone. With its exact kernel birth stamp (and boot identity across reboots) it does, and that stamp is
//! re-verified right before every signal, so nothing is ever signalled on a rounded time window or guess.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{
    EndState, ProcessStamp, SIGNAL_TIMEOUT, StampLook, TrackedGroup, current_boot_id, end_groups, process_stamp,
};
#[cfg(windows)]
use crate::subprocess::windows_system_tool;
use crate::subprocess::{RunOutput, ToolRun, run};

/// The most a look at the system may print: the command lines of everything this user runs.
const PRINTED_CAP: usize = 16 * 1024 * 1024;

/// The leader of a tree this computer runs, as another process finds it again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartedProcess {
    pid: u32,
    stamp: ProcessStamp,
    boot: Option<String>,
}

impl StartedProcess {
    /// Captures `pid`'s exact kernel birth stamp while it runs.
    pub(crate) fn of(pid: u32) -> Option<Self> {
        match process_stamp(pid) {
            StampLook::Runs(stamp) => Some(Self::born(pid, stamp)),
            StampLook::Gone | StampLook::Unsaid => None,
        }
    }

    fn born(pid: u32, stamp: ProcessStamp) -> Self {
        Self { pid, stamp, boot: current_boot_id() }
    }

    #[cfg(test)]
    #[allow(clippy::expect_used)]
    pub(crate) fn now(pid: u32) -> Self {
        Self::of(pid).expect("process is running")
    }

    pub(crate) const fn pid(&self) -> u32 {
        self.pid
    }

    fn is_from_earlier_boot(&self, now_boot: Option<&str>) -> bool {
        self.boot.as_deref().zip(now_boot).is_some_and(|(recorded, current)| recorded != current)
    }

    fn tracked(&self) -> TrackedGroup {
        TrackedGroup::from_recorded(self.pid, self.stamp)
    }
}

pub(super) fn now_ms() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(now.as_millis()).unwrap_or(u64::MAX)
}

/// Ends the tree of every one of `left` that still runs: it is asked to, and killed once `grace` is over
/// (counted after the terminate request was sent).
pub(crate) fn end_left_behind(left: &[StartedProcess], grace: Duration) -> EndState {
    let now_boot = current_boot_id();
    let of_this_boot = left.iter().filter(|process| !process.is_from_earlier_boot(now_boot.as_deref()));
    end_groups(&of_this_boot.map(StartedProcess::tracked).collect::<Vec<_>>(), grace)
}

/// The leaders of a tree that were started with `mark` on their command line and run, except those this process
/// started. `None` when the system does not say, of all of them.
pub(crate) fn started_with(mark: &str) -> Option<Vec<StartedProcess>> {
    found(|| marked_leaders(mark), process_stamp)
}

/// The processes that `list` names, by what `look` says of each. A row says nothing of when its process was born, and
/// the id may be another one's by the time that is looked up: a row is of the process that was born the same before
/// and after it. `None` when that could not be read of one of them, or was not so: it may still run.
fn found(mut list: impl FnMut() -> Option<Vec<u32>>, look: impl Fn(u32) -> StampLook) -> Option<Vec<StartedProcess>> {
    let mut before = BTreeMap::new();
    for pid in list()? {
        match look(pid) {
            StampLook::Runs(stamp) => _ = before.insert(pid, stamp),
            StampLook::Gone => {}
            StampLook::Unsaid => return None,
        }
    }
    if before.is_empty() {
        return Some(Vec::new());
    }
    let mut found = Vec::new();
    for pid in list()? {
        match (before.get(&pid), look(pid)) {
            (Some(before), StampLook::Runs(stamp)) if stamp.matches(*before) => {
                found.push(StartedProcess::born(pid, stamp));
            }
            (_, StampLook::Gone) => {}
            (_, StampLook::Runs(_) | StampLook::Unsaid) => return None,
        }
    }
    Some(found)
}

/// The ids of the leaders with `mark` on their command line that this process did not start.
fn marked_leaders(mark: &str) -> Option<Vec<u32>> {
    let own = std::process::id();
    #[cfg(windows)]
    {
        // The one that looks, which has it as well, is one of those.
        windows_marked_pids(&format!("$_.ParentProcessId -ne {own} -and \"$($_.CommandLine)\".Contains('{mark}')"))
    }
    #[cfg(unix)]
    {
        let printed = print(Path::new("/bin/ps"), &["xww", "-o", "pid=,ppid=,pgid=,stat=,command="])?;
        if !printed.status.success() {
            return None;
        }
        let rows = String::from_utf8_lossy(&printed.stdout);
        Some(rows.lines().filter_map(|line| marked(line.trim(), mark, own)).collect())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (mark, own);
        None
    }
}

/// A row of `ps -o pid=,ppid=,pgid=,stat=,command=`, if it is of a live leader with `mark` that `own` did not start.
#[cfg(any(unix, test))]
fn marked(row: &str, mark: &str, own: u32) -> Option<u32> {
    let mut fields = row.split_whitespace();
    let (pid_str, parent, group, stat) = (fields.next()?, fields.next()?, fields.next()?, fields.next()?);
    if pid_str != group || parent == own.to_string() || stat.starts_with('Z') || !row.contains(mark) {
        return None;
    }
    pid_str.parse().ok()
}

fn print(program: &Path, args: &[&str]) -> Option<RunOutput> {
    let args = args.iter().map(OsString::from).collect();
    let tool = ToolRun { program, args, stdin: Vec::new(), timeout: SIGNAL_TIMEOUT, stdout_cap: PRINTED_CAP };
    run(tool).ok().filter(|printed| !printed.truncated)
}

#[cfg(windows)]
fn windows_marked_pids(which: &str) -> Option<Vec<u32>> {
    let script = format!(
        "$ErrorActionPreference='Stop';\
         Get-CimInstance Win32_Process | Where-Object {{ {which} }} | \
         ForEach-Object {{ \"$($_.ProcessId)\" }}"
    );
    let powershell = windows_system_tool("WindowsPowerShell\\v1.0\\powershell.exe");
    let printed = print(&powershell, &["-NoProfile", "-NonInteractive", "-Command", &script])?;
    if !printed.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&printed.stdout).lines().filter_map(|line| line.trim().parse().ok()).collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::Cell;
    use std::thread;
    use std::time::Instant;

    use super::*;

    /// A process nobody noted is found by its mark and ended with what it runs. Its own children are not, nor
    /// is one that only repeats the mark for the leader of its tree.
    #[cfg(unix)]
    #[test]
    fn what_nobody_noted_is_found_by_its_mark() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        let mark = format!("codepuppy-test:{}", std::process::id());
        // The shell in between is started here and has the mark as well.
        let script = format!("set -m; /bin/sh -c ': {mark}; sleep 60; :' & echo $!; wait");
        let mut between = Command::new("/bin/sh").args(["-c", &script]).stdout(Stdio::piped()).spawn().unwrap();
        let mut said = String::new();
        BufReader::new(between.stdout.take().unwrap()).read_line(&mut said).unwrap();
        let left: u32 = said.trim().parse().unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let found = loop {
            let found = started_with(&mark).unwrap();
            // It takes a moment until it is what it was started as.
            if !found.is_empty() || Instant::now() >= deadline {
                break found;
            }
        };
        assert_eq!(found.iter().map(StartedProcess::pid).collect::<Vec<_>>(), [left]);
        assert_eq!(end_left_behind(&found, Duration::from_secs(20)), EndState::Ended);
        assert_eq!(started_with(&mark), Some(Vec::new()));
        between.wait().unwrap();

        let row = |fields: &str| marked(&format!("{fields} node --eval // {mark}\\012"), &mark, 7);
        assert_eq!(row("41 1 41 S"), Some(41));
        assert_eq!(row("42 41 41 S"), None, "the leader ends it");
        assert_eq!(row("43 7 43 S"), None, "this process started it");
        assert_eq!(row("44 1 44 Z"), None, "it has ended");
        assert_eq!(marked("45 1 45 S node --eval // codepuppy-test:other", &mark, 7), None);
    }

    /// Only the process that was noted is ended. One that has its id now and was started even a tick or
    /// half a second earlier/later (inside the former 5-second window) is somebody else's, and one that
    /// ended has nothing left to end.
    #[cfg(unix)]
    #[test]
    fn only_what_was_noted_is_ended() {
        use std::os::unix::process::CommandExt;
        let sleeper = || {
            let mut sleeper = std::process::Command::new("/bin/sleep");
            sleeper.arg("60").process_group(0).spawn().unwrap()
        };
        let (mut left, mut other) = (sleeper(), sleeper());
        let noted = StartedProcess::now(left.id());
        assert_eq!(noted.tracked().state(), EndState::StillThere);
        let other_now = StartedProcess::now(other.id());
        // Half a second (and 1 tick) off: well inside the old 5-second window, yet a different incarnation.
        let slightly_off = StartedProcess {
            stamp: ProcessStamp {
                abstime: other_now.stamp.abstime.map(|t| t.saturating_sub(1)),
                start_us: other_now.stamp.start_us.saturating_sub(500_000),
            },
            ..other_now.clone()
        };
        let different_boot = StartedProcess { boot: Some(String::from("earlier-boot")), ..other_now };
        // It is this process that has to reap it.
        let reaped = thread::spawn(move || left.wait().unwrap());
        let left = [noted.clone(), slightly_off, different_boot];
        assert_eq!(end_left_behind(&left, Duration::from_secs(20)), EndState::Ended);
        assert!(!reaped.join().unwrap().success(), "it was asked to end");
        assert_eq!(end_left_behind(&[noted], Duration::ZERO), EndState::Ended, "nothing is left of it");
        assert_eq!(other.try_wait().unwrap(), None, "a process that was started at another time was ended");
        other.kill().unwrap();
        other.wait().unwrap();
    }

    /// What the system lists and then cannot describe may still run, and an id that somebody else has by then is not
    /// ended for it: neither look has found out what runs.
    #[test]
    fn a_look_that_could_not_read_all_of_it_has_found_nothing_out() {
        let born = |ticks| StampLook::Runs(ProcessStamp { abstime: Some(ticks), start_us: ticks });
        let pids = |found: Option<Vec<StartedProcess>>| {
            found.map(|found| found.iter().map(StartedProcess::pid).collect::<Vec<_>>())
        };
        let both = || Some(vec![41, 42]);
        assert_eq!(pids(found(both, |_| born(7))), Some(vec![41, 42]));
        assert_eq!(pids(found(both, |pid| if pid == 41 { StampLook::Gone } else { born(7) })), Some(vec![42]));
        assert_eq!(pids(found(both, |pid| if pid == 41 { StampLook::Unsaid } else { born(7) })), None);
        assert_eq!(pids(found(|| None, |_| born(7))), None);
        // One that ends while it is looked at, and one whose id goes to another process then.
        let looks = Cell::new(0);
        let changing = |then: StampLook| {
            looks.set(0);
            pids(found(
                || Some(vec![41]),
                |_| {
                    looks.set(looks.get() + 1);
                    if looks.get() == 1 { born(7) } else { then }
                },
            ))
        };
        assert_eq!(changing(StampLook::Gone), Some(Vec::new()));
        assert_eq!(changing(StampLook::Unsaid), None);
        assert_eq!(changing(born(8)), None, "a process that was not listed would be ended");
        // One that appears between the two was not looked at before.
        let mut lists = [vec![41], vec![41, 42]].into_iter();
        assert_eq!(pids(found(|| lists.next(), |_| born(7))), None);
    }
}
