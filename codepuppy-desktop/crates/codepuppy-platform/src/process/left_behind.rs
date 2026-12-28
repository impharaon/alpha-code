//! What a process that died left running. A child outlives its parent on every system, and the next process
//! ends it: it was noted, or it carries a mark on its command line that nothing else has.
//!
//! A process id says nothing by itself: the system gives it to another process once the first one has
//! gone. With its exact kernel birth stamp (and boot identity across reboots) it does, and that stamp is
//! re-verified right before every signal, so nothing is ever signalled on a rounded time window or guess.

use std::ffi::OsString;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{ProcessStamp, REAP_TIMEOUT, SIGNAL_TIMEOUT, TrackedGroup, current_boot_id, process_stamp};
#[cfg(windows)]
use crate::subprocess::windows_system_tool;
use crate::subprocess::{RunOutput, ToolRun, run};

/// Between two looks whether they have gone.
const LOOK_EVERY: Duration = Duration::from_millis(50);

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
        Some(Self { pid, stamp: process_stamp(pid)?, boot: current_boot_id() })
    }

    #[cfg(test)]
    #[allow(clippy::expect_used)]
    pub(crate) fn now(pid: u32) -> Self {
        Self::of(pid).expect("process is running")
    }

    #[cfg(unix)]
    fn of_marked(pid: u32, mark: &str) -> Option<Self> {
        let before = super::unix_sys::process_of(pid)?;
        if !super::unix_sys::command_contains(pid, mark) {
            return None;
        }
        let after = super::unix_sys::process_of(pid)?;
        before.stamp.matches(after.stamp).then(|| Self { pid, stamp: before.stamp, boot: current_boot_id() })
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
/// (counted after the terminate request was sent). `false` when one of them may still run or could not be asked.
pub(crate) fn end_left_behind(left: &[StartedProcess], grace: Duration) -> bool {
    let now_boot = current_boot_id();
    let groups: Vec<TrackedGroup> =
        left.iter().filter(|p| !p.is_from_earlier_boot(now_boot.as_deref())).map(StartedProcess::tracked).collect();
    if groups.iter().all(TrackedGroup::is_gone) {
        return true;
    }

    for group in &groups {
        group.ask();
    }
    let ask_deadline = Instant::now() + grace;
    loop {
        if groups.iter().all(TrackedGroup::is_gone) {
            return true;
        }
        if Instant::now() >= ask_deadline {
            break;
        }
        thread::sleep(LOOK_EVERY);
    }

    for group in &groups {
        group.force(SIGNAL_TIMEOUT);
    }
    let force_deadline = Instant::now() + REAP_TIMEOUT;
    loop {
        if groups.iter().all(TrackedGroup::is_gone) {
            return true;
        }
        if Instant::now() >= force_deadline {
            return false;
        }
        thread::sleep(LOOK_EVERY);
    }
}

/// Which of `left` run. `None` when the system could not say.
#[cfg(test)]
fn still_running(left: &[StartedProcess]) -> Option<Vec<StartedProcess>> {
    let now_boot = current_boot_id();
    let mut running = Vec::new();
    for process in left {
        if process.is_from_earlier_boot(now_boot.as_deref()) {
            continue;
        }
        if process.tracked().is_running()? {
            running.push(process.clone());
        }
    }
    Some(running)
}

/// The leaders of a tree that were started with `mark` on their command line and run, except those this process
/// started. `None` when the system does not say.
pub(crate) fn started_with(mark: &str) -> Option<Vec<StartedProcess>> {
    #[cfg(windows)]
    {
        // The one that looks, which has it as well, is one of those.
        let own = std::process::id();
        let pids = windows_marked_pids(&format!(
            "$_.ParentProcessId -ne {own} -and \"$($_.CommandLine)\".Contains('{mark}')"
        ))?;
        Some(pids.into_iter().filter_map(StartedProcess::of).collect())
    }
    #[cfg(unix)]
    {
        let printed = print(Path::new("/bin/ps"), &["xww", "-o", "pid=,ppid=,pgid=,stat=,command="])?;
        if !printed.status.success() {
            return None;
        }
        let own = std::process::id();
        let pids: Vec<u32> = String::from_utf8_lossy(&printed.stdout)
            .lines()
            .filter_map(|line| marked(line.trim(), mark, own))
            .collect();
        Some(pids.into_iter().filter_map(|pid| StartedProcess::of_marked(pid, mark)).collect())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = mark;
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
        assert!(end_left_behind(&found, Duration::from_secs(20)));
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
        assert_eq!(still_running(std::slice::from_ref(&noted)), Some(vec![noted.clone()]));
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
        assert!(end_left_behind(&[noted.clone(), slightly_off, different_boot], Duration::from_secs(20)));
        assert!(!reaped.join().unwrap().success(), "it was asked to end");
        assert!(end_left_behind(std::slice::from_ref(&noted), Duration::ZERO), "nothing is left of it");
        assert!(noted.tracked().is_gone());
        assert_eq!(other.try_wait().unwrap(), None, "a process that was started at another time was ended");
        other.kill().unwrap();
        other.wait().unwrap();
    }
}
