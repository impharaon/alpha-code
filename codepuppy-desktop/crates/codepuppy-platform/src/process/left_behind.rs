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

/// How often, and after how long, one is asked for again whose command line was not told. Of a process that goes on the
/// system tells it again after a millisecond or two; one that ends just then never says it.
#[cfg(any(unix, test))]
const ASKED_AGAIN: (usize, Duration) = (20, Duration::from_millis(5));

/// Has `look` look again until it was told of everything, which it says. Whatever goes on not being told holds nobody up.
/// `None` when a look failed.
#[cfg(any(unix, test))]
pub(super) fn until_told(mut look: impl FnMut() -> Option<bool>) -> Option<()> {
    for _ in 0..ASKED_AGAIN.0 {
        if look()? {
            break;
        }
        std::thread::sleep(ASKED_AGAIN.1);
    }
    Some(())
}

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
        let list = |of: &[&str]| {
            let (all, some) = (["xww", "-o", ROW], ["-ww", "-o", ROW, "-p", &of.join(",")]);
            let printed = print(Path::new("/bin/ps"), if of.is_empty() { &all[..] } else { &some[..] })?;
            // It fails where none of those it is asked for is there any more.
            let is_said = printed.status.success() || !of.is_empty();
            is_said.then(|| String::from_utf8_lossy(&printed.stdout).into_owned())
        };
        leaders(list, mark, own)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (mark, own);
        None
    }
}

/// What is asked of every process.
#[cfg(unix)]
const ROW: &str = "pid=,ppid=,pgid=,stat=,command=";

/// The live leaders with `mark` that `own` did not start, by the rows `list` prints: of all, or of those it is given.
/// `None` when it does not say.
#[cfg(any(unix, test))]
fn leaders(list: impl Fn(&[&str]) -> Option<String>, mark: &str, own: u32) -> Option<Vec<u32>> {
    let (mut found, mut untold) = (Vec::new(), Vec::<String>::new());
    until_told(|| {
        let rows = list(&untold.iter().map(String::as_str).collect::<Vec<_>>())?;
        let of: Vec<_> = rows.lines().filter_map(|row| leader(row, own)).collect();
        let marked = of.iter().filter(|(_, command)| command.contains(mark));
        found.extend(marked.filter_map(|(pid, _)| pid.parse::<u32>().ok()));
        // Where the system does not tell the command line `ps` has the name of the program in its place, in brackets.
        untold = of.iter().filter(|(_, command)| command.starts_with('(')).map(|(pid, _)| (*pid).to_owned()).collect();
        Some(untold.is_empty())
    })?;
    Some(found)
}

/// The id and the command line of the row of a live leader that `own` did not start.
#[cfg(any(unix, test))]
fn leader(row: &str, own: u32) -> Option<(&str, &str)> {
    let mut rest = row.trim();
    let mut field = || {
        let (field, behind) = rest.split_once(char::is_whitespace)?;
        rest = behind.trim_start();
        Some(field)
    };
    let (pid, parent, group, stat) = (field()?, field()?, field()?, field()?);
    let is_one = pid == group && parent != own.to_string() && !stat.starts_with('Z');
    is_one.then_some((pid, rest))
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

        let row = |fields: &str| {
            let found = leaders(|_| Some(format!("{fields} node --eval // {mark}\\012")), &mark, 7);
            found.unwrap().first().copied()
        };
        assert_eq!(row("41 1 41 S"), Some(41));
        assert_eq!(row("42 41 41 S"), None, "the leader ends it");
        assert_eq!(row("43 7 43 S"), None, "this process started it");
        assert_eq!(row("44 1 44 Z"), None, "it has ended");
        let other = |_: &[&str]| Some(String::from("45 1 45 S node --eval // codepuppy-test:other"));
        assert_eq!(leaders(other, &mark, 7), Some(Vec::new()));
    }

    /// For a moment macOS does not tell the command line of a process that runs all the while (`EIO` of
    /// `KERN_PROCARGS2`), and `ps` prints the name of the program instead. The rows are those of an engine and of two
    /// others on 2026-12-28, 37 ms apart, with the group and the parent an engine has that was left behind. It is found.
    #[test]
    fn one_whose_command_line_is_not_told_at_once_is_asked_for_again() {
        const MARK: &str = "codepuppy-root:cbe608e03d32ef2a7134aa7470ffc479";
        let told =
            format!("15447 1 15447 S    /usr/local/bin/bun --eval // {MARK}\\012// Engine end of the private pipe");
        let first = "15447 1 15447 S    (bun)\n15759 1 15759 S    (sleep)\n15767 14554 15767 R    (ps)\n";
        let asked = Cell::new(0);
        let found = leaders(
            |of| {
                asked.set(asked.get() + 1);
                match of {
                    [] => Some(first.to_owned()),
                    // The other two have ended.
                    ["15447", "15759", "15767"] => Some(told.clone()),
                    _ => panic!("{of:?}"),
                }
            },
            MARK,
            7,
        );
        assert_eq!((found, asked.get()), (Some(vec![15447]), 2));
        // The last time it is asked for counts as well.
        asked.set(0);
        let last = |_: &[&str]| {
            asked.set(asked.get() + 1);
            Some(if asked.get() < ASKED_AGAIN.0 { String::from("15447 1 15447 S    (bun)") } else { told.clone() })
        };
        assert_eq!((leaders(last, MARK, 7), asked.get()), (Some(vec![15447]), ASKED_AGAIN.0));
        // Whatever goes on not saying it is none of ours, and holds nobody up.
        assert_eq!(leaders(|_| Some(String::from("46 1 46 ?E   (Other)")), MARK, 7), Some(Vec::new()));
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
