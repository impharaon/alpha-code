//! What a process that died left running. A child outlives its parent on every system, and only one that
//! notes which ones it started lets the next process end them.
//!
//! A process id says nothing by itself: the system gives it to another process once the first one has
//! gone. With the time it was started at it does, so nothing is ever signalled that was not noted.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{REAP_TIMEOUT, SIGNAL_TIMEOUT, TreeSignal, signal_group, signal_tool, signal_windows_tree};
use crate::subprocess::{ToolRun, run, windows_system_tool};

/// Between two looks whether they have gone.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// How far a noted start may be from what the system says: it counts whole seconds, and a note is
/// written a moment after the start.
const SAME_START_MS: u64 = 5_000;

/// The leader of a tree this computer runs, as another process finds it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartedProcess {
    pid: u32,
    /// Milliseconds since the Unix epoch.
    started_ms: u64,
}

impl StartedProcess {
    /// The process `pid`, which was started just now.
    pub(crate) fn now(pid: u32) -> Self {
        Self { pid, started_ms: now_ms() }
    }

    /// Whether there is no process group of this id.
    fn leads_nothing(&self) -> bool {
        let args = ["-0", "--", &format!("-{}", self.pid)].map(OsString::from).to_vec();
        signal_tool(Path::new("/bin/kill"), args, SIGNAL_TIMEOUT).is_some_and(|code| code != 0)
    }

    fn signal(&self, force: bool) -> TreeSignal {
        if cfg!(target_os = "windows") {
            signal_windows_tree(self.pid, u128::from(self.started_ms), force, SIGNAL_TIMEOUT)
        } else {
            signal_group(self.pid, force, SIGNAL_TIMEOUT)
        }
    }
}

fn now_ms() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(now.as_millis()).unwrap_or(u64::MAX)
}

/// Ends the tree of every one of `left` that still runs: it is asked to, and killed once `grace` is over.
/// `false` when one of them may still run.
pub(crate) fn end_left_behind(left: &[StartedProcess], grace: Duration) -> bool {
    for (force, within) in [(false, grace), (true, REAP_TIMEOUT)] {
        // Without a look at the system nothing is signalled. They may still end by themselves.
        for process in still_running(left).unwrap_or_default() {
            process.signal(force);
        }
        let deadline = Instant::now() + within;
        loop {
            if have_gone(left) {
                return true;
            }
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(LOOK_EVERY);
        }
    }
    false
}

fn have_gone(left: &[StartedProcess]) -> bool {
    match still_running(left) {
        Some(running) => running.is_empty(),
        // Nobody says when they were started, but where no process has the id none of them runs.
        None => !cfg!(target_os = "windows") && left.iter().all(StartedProcess::leads_nothing),
    }
}

/// Which of `left` run. `None` when the system does not say.
fn still_running(left: &[StartedProcess]) -> Option<Vec<StartedProcess>> {
    let running = started_at(left)?;
    let runs = |process: &&StartedProcess| {
        running.get(&process.pid).is_some_and(|started| started.abs_diff(process.started_ms) <= SAME_START_MS)
    };
    Some(left.iter().filter(runs).copied().collect())
}

/// When each process that has the id of one of `of` was started.
fn started_at(of: &[StartedProcess]) -> Option<BTreeMap<u32, u64>> {
    let ids = of.iter().map(|process| process.pid.to_string()).collect::<Vec<_>>().join(",");
    let print = |program: &Path, args: &[&str]| {
        let args = args.iter().map(OsString::from).collect();
        let printed = run(ToolRun { program, args, stdin: Vec::new(), timeout: SIGNAL_TIMEOUT, stdout_cap: 64 * 1024 });
        printed.ok().filter(|printed| !printed.truncated)
    };
    if cfg!(target_os = "windows") {
        let script = format!(
            "$ErrorActionPreference='Stop';\
             Get-CimInstance Win32_Process | Where-Object {{ @({ids}) -contains $_.ProcessId }} | \
             ForEach-Object {{ \"$($_.ProcessId) $(([DateTimeOffset]$_.CreationDate).ToUnixTimeMilliseconds())\" }}"
        );
        let powershell = windows_system_tool("WindowsPowerShell\\v1.0\\powershell.exe");
        let printed = print(&powershell, &["-NoProfile", "-NonInteractive", "-Command", &script])?;
        let row = |line: &str| {
            let (pid, started) = line.split_once(' ')?;
            Some((pid.parse().ok()?, started.trim().parse().ok()?))
        };
        return printed.status.success().then(|| rows(&printed.stdout, row));
    }
    // It ends with 1 when it knows none of them, and prints nothing then.
    let printed = print(Path::new("/bin/ps"), &["-o", "pid=,stat=,etime=", "-p", &ids])?;
    let now = now_ms();
    Some(rows(&printed.stdout, |line| started_of(line, now)))
}

fn rows(printed: &[u8], row: impl Fn(&str) -> Option<(u32, u64)>) -> BTreeMap<u32, u64> {
    String::from_utf8_lossy(printed).lines().filter_map(|line| row(line.trim())).collect()
}

/// A row of `ps -o pid=,stat=,etime=` at `now`. A process that ended and was not reaped yet (`Z`) runs
/// nothing.
fn started_of(row: &str, now: u64) -> Option<(u32, u64)> {
    let mut fields = row.split_whitespace();
    let pid = fields.next()?.parse().ok()?;
    if fields.next()?.starts_with('Z') {
        return None;
    }
    Some((pid, now.saturating_sub(elapsed_seconds(fields.next()?)?.saturating_mul(1_000))))
}

/// `[[days-]hours:]minutes:seconds`.
fn elapsed_seconds(printed: &str) -> Option<u64> {
    let (days, time) = printed.split_once('-').unwrap_or(("0", printed));
    let within = time.split(':').try_fold(0, |larger, part| Some(larger * 60 + part.parse::<u64>().ok()?));
    Some(days.parse::<u64>().ok()? * 86_400 + within?)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_time_a_process_runs_is_read_in_every_length() {
        for (printed, seconds) in
            [("00:07", 7), ("12:34", 754), ("01:00:00", 3_600), ("08-06:44:38", 8 * 86_400 + 24_278), ("x", 0)]
        {
            assert_eq!(elapsed_seconds(printed).unwrap_or_default(), seconds, "{printed}");
        }
    }

    /// Only the process that was noted is ended. One that has its id now and was started at another time is
    /// somebody else's, and one that ended has nothing left to end.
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
        assert_eq!(still_running(&[noted]), Some(vec![noted]));
        let earlier = StartedProcess { started_ms: now_ms() - 60_000, ..StartedProcess::now(other.id()) };
        // It is this process that has to reap it.
        let reaped = thread::spawn(move || left.wait().unwrap());
        assert!(end_left_behind(&[noted, earlier], Duration::from_secs(20)));
        assert!(!reaped.join().unwrap().success(), "it was asked to end");
        assert!(end_left_behind(&[noted], Duration::ZERO), "nothing is left of it");
        assert!(noted.leads_nothing());
        assert!(other.try_wait().unwrap().is_none(), "a process that was started at another time was ended");
        other.kill().unwrap();
        other.wait().unwrap();
    }
}
