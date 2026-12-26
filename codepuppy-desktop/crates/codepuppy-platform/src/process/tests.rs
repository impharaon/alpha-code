#[cfg(unix)]
use std::io::{BufRead, BufReader, Read};

use super::*;

/// True while `pid` names a live (non-zombie) process.
#[cfg(unix)]
fn alive(pid: u32) -> bool {
    let output = Command::new("/bin/ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().unwrap();
    let state = String::from_utf8_lossy(&output.stdout);
    output.status.success() && !state.trim().is_empty() && !state.trim().starts_with('Z')
}

#[cfg(unix)]
fn gone_within(pid: u32, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    !alive(pid)
}

/// Starts a shell that backgrounds a grandchild `sleep`, prints its pid and waits on it.
#[cfg(unix)]
fn shell_with_grandchild(script_prefix: &str) -> (ManagedChild, u32) {
    let spec = ProcessSpec::new("/bin/sh", std::env::temp_dir())
        .arg("-c")
        .arg(format!("{script_prefix} /bin/sleep 30 & echo $!; wait"));
    let mut child = ManagedChild::spawn(&spec).unwrap();
    let mut stdout = BufReader::new(child.take_stdout().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let grandchild: u32 = line.trim().parse().unwrap();
    assert!(alive(grandchild));
    (child, grandchild)
}

#[cfg(unix)]
#[test]
fn a_graceful_stop_drains_the_tree_and_leaves_no_grandchild() {
    let (mut child, grandchild) = shell_with_grandchild("");
    let started = Instant::now();
    let outcome = child.stop(Duration::from_secs(5));
    assert!(matches!(outcome, StopOutcome::Drained(_)), "{outcome:?}");
    assert!(started.elapsed() < Duration::from_secs(4), "the tree honoured SIGTERM");
    assert!(gone_within(grandchild, Duration::from_secs(3)), "the grandchild went with its group");
    assert!(matches!(child.stop(Duration::from_secs(1)), StopOutcome::AlreadyExited(_)));
}

#[cfg(unix)]
#[test]
fn a_tree_ignoring_sigterm_is_killed_at_the_deadline_with_no_orphan() {
    let (mut child, grandchild) = shell_with_grandchild("trap '' TERM;");
    let started = Instant::now();
    assert_eq!(child.stop(Duration::from_millis(300)), StopOutcome::Killed);
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(300) && elapsed < Duration::from_secs(5), "{elapsed:?}");
    assert!(gone_within(grandchild, Duration::from_secs(3)), "the ignoring grandchild was killed too");
    assert!(!alive(child.pid()));
}

#[cfg(unix)]
#[test]
fn dropping_a_running_child_kills_its_tree() {
    let (child, grandchild) = shell_with_grandchild("trap '' TERM;");
    let pid = child.pid();
    drop(child);
    assert!(gone_within(pid, Duration::from_secs(3)));
    assert!(gone_within(grandchild, Duration::from_secs(3)));
}

#[cfg(unix)]
#[test]
fn a_child_sees_only_its_named_environment_and_working_directory() {
    let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let spec = ProcessSpec::new("/bin/sh", &dir)
        .arg("-c")
        .arg("pwd; env")
        .env("CP_ALLOWED", "1")
        .env("CP_ALLOWED", "2")
        .inherit_env(&["CP_SURELY_UNSET_VARIABLE"]);
    let mut child = ManagedChild::spawn(&spec).unwrap();
    let mut output = String::new();
    child.take_stdout().unwrap().read_to_string(&mut output).unwrap();
    let mut lines = output.lines();
    assert_eq!(std::fs::canonicalize(lines.next().unwrap()).unwrap(), dir);
    let env: Vec<&str> = lines
        .filter(|line| !line.starts_with("PWD=") && !line.starts_with("SHLVL=") && !line.starts_with("_="))
        .collect();
    assert_eq!(env, ["CP_ALLOWED=2"], "the parent's environment is cleared");
    assert!(format!("{spec:?}").contains("CP_ALLOWED") && !format!("{spec:?}").contains("=2"));
}

#[cfg(unix)]
#[test]
fn the_supervisor_drains_owned_servers_and_never_signals_external_ones() {
    let supervisor = ProcessSupervisor::new();
    let managed = supervisor.spawn_managed(&ProcessSpec::new("/bin/sleep", std::env::temp_dir()).arg("30")).unwrap();
    let pid = supervisor.pid(managed).unwrap();
    assert!(alive(pid));
    assert_eq!(supervisor.owner(managed), Some(ServerOwner::Managed));

    // An external server that happens to be a live process of ours: it must survive release.
    let mut bystander = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let external = supervisor.track_external(ServerOwner::External).unwrap();
    let wsl = supervisor.track_external(ServerOwner::Wsl { distro: String::from("Ubuntu") }).unwrap();
    assert_eq!(supervisor.track_external(ServerOwner::Managed), Err(SuperviseError::ManagedWithoutChild));
    assert_eq!(supervisor.pid(external), None);
    assert_eq!(supervisor.len(), 3);

    assert_eq!(supervisor.release(external, Duration::from_secs(1)), Some(ReleaseOutcome::Disconnected));
    assert_eq!(supervisor.release(external, Duration::from_secs(1)), None, "released once");
    assert!(matches!(
        supervisor.release(managed, Duration::from_secs(5)),
        Some(ReleaseOutcome::Stopped(StopOutcome::Drained(_)))
    ));
    assert!(gone_within(pid, Duration::from_secs(3)));
    assert_eq!(supervisor.release_all(Duration::from_secs(1)), vec![(wsl, ReleaseOutcome::Disconnected)]);
    assert!(supervisor.is_empty());
    assert!(alive(bystander.id()), "nothing external was signalled");
    let _ = bystander.kill();
    let _ = bystander.wait();
}

#[cfg(unix)]
#[test]
fn release_all_drains_every_owned_server_in_parallel() {
    let supervisor = ProcessSupervisor::new();
    let stubborn =
        ProcessSpec::new("/bin/sh", std::env::temp_dir()).arg("-c").arg("trap '' TERM; echo ready; exec /bin/sleep 30");
    let ids: Vec<_> = (0..3).map(|_| supervisor.spawn_managed(&stubborn).unwrap()).collect();
    for id in &ids {
        // The trap is in place before any signal is sent.
        let (_, stdout, _) = supervisor.take_pipes(*id).unwrap();
        let mut line = String::new();
        BufReader::new(stdout.unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "ready");
    }
    let pids: Vec<_> = ids.iter().map(|id| supervisor.pid(*id).unwrap()).collect();
    let started = Instant::now();
    let released = supervisor.release_all(Duration::from_millis(300));
    assert!(started.elapsed() < Duration::from_secs(3), "three deadlines ran together");
    assert_eq!(released.len(), 3);
    assert!(released.iter().all(|(_, outcome)| *outcome == ReleaseOutcome::Stopped(StopOutcome::Killed)));
    assert!(pids.into_iter().all(|pid| gone_within(pid, Duration::from_secs(3))));
}

#[test]
fn a_missing_program_is_a_spawn_error() {
    let supervisor = ProcessSupervisor::new();
    let missing = ProcessSpec::new("/nonexistent/codepuppy-engine", std::env::temp_dir());
    assert!(matches!(supervisor.spawn_managed(&missing), Err(SuperviseError::Spawn(_))));
    assert!(supervisor.is_empty());
}

/// A child whose exit and whose tree signals are scripted.
#[derive(Debug)]
struct Scripted {
    /// Exits on its own at this check of its status; never when `None`.
    exits_at_check: Option<u32>,
    exits_when_killed: bool,
    /// What a forced signal of the tree does.
    forced: TreeSignal,
    checks: u32,
    killed: bool,
    calls: std::sync::Arc<Mutex<Vec<&'static str>>>,
}

impl ProcessTree for Scripted {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.checks += 1;
        let exited =
            self.exits_at_check.is_some_and(|check| self.checks >= check) || (self.killed && self.exits_when_killed);
        Ok(exited.then(ExitStatus::default))
    }

    fn kill_leader(&mut self) -> io::Result<()> {
        self.killed = true;
        self.calls.lock().unwrap().push("kill leader");
        Ok(())
    }

    fn signal(&mut self, force: bool, _timeout: Duration) -> TreeSignal {
        self.calls.lock().unwrap().push(if force { "kill tree" } else { "ask tree" });
        // Asking a windowless process is refused on Windows; only the forced kill counts.
        if force { self.forced } else { TreeSignal::Failed }
    }

    fn is_left(&mut self, _timeout: Duration) -> bool {
        !self.killed
    }
}

type Calls = std::sync::Arc<Mutex<Vec<&'static str>>>;

fn scripted(exits_at_check: Option<u32>, exits_when_killed: bool, forced: TreeSignal) -> (ManagedChild, Calls) {
    let calls = Calls::default();
    let tree = Scripted { exits_at_check, exits_when_killed, forced, checks: 0, killed: false, calls: calls.clone() };
    let child = ManagedChild {
        tree: Box::new(tree),
        tracker: ProcessGroupTracker::default(),
        pid: 1,
        stdin: None,
        stdout: None,
        stderr: None,
        exited: None,
        tree_ended: false,
        stop_failed: false,
    };
    (child, calls)
}

const SHORT: Duration = Duration::from_millis(30);

#[test]
fn a_child_that_is_never_reaped_holds_neither_its_stop_nor_its_drop() {
    let (mut child, calls) = scripted(None, false, TreeSignal::Delivered);
    let started = Instant::now();
    assert_eq!(child.stop_within(SHORT, SHORT), StopOutcome::Unreaped);
    drop(child);
    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
    let expected = ["ask tree", "kill tree", "kill leader", "kill tree", "kill leader"];
    assert_eq!(*calls.lock().unwrap(), expected, "dropping kills once more, without waiting for the exit");

    let (unstopped, calls) = scripted(None, false, TreeSignal::Failed);
    let started = Instant::now();
    drop(unstopped);
    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
    assert_eq!(*calls.lock().unwrap(), ["kill tree", "kill leader"]);
}

#[test]
fn a_child_that_exited_is_not_reported_stopped_while_its_tree_may_run() {
    let status = ExitStatus::default();
    // Exited before the stop, within the grace period, and only when killed.
    let exits = [
        (Some(1), StopOutcome::AlreadyExited(status)),
        (Some(3), StopOutcome::Drained(status)),
        (None, StopOutcome::Killed),
    ];
    for (exits_at_check, stopped) in exits {
        for (forced, expected) in
            [(TreeSignal::Delivered, stopped), (TreeSignal::Gone, stopped), (TreeSignal::Failed, StopOutcome::Unreaped)]
        {
            let (mut child, _) = scripted(exits_at_check, true, forced);
            assert_eq!(child.stop_within(SHORT, SHORT), expected, "{exits_at_check:?} {forced:?}");
            assert_eq!(child.try_status().unwrap(), Some(status), "the child itself is reaped");
            assert_eq!(child.stop_within(SHORT, SHORT) == StopOutcome::Unreaped, forced == TreeSignal::Failed);
        }
    }
}

#[test]
fn only_success_and_no_such_process_count_as_an_ended_windows_tree() {
    assert_eq!(taskkill_signal(Some(0)), TreeSignal::Delivered);
    assert_eq!(taskkill_signal(Some(128)), TreeSignal::Gone);
    for failed in [None, Some(1), Some(5), Some(255), Some(-1)] {
        assert_eq!(taskkill_signal(failed), TreeSignal::Failed, "{failed:?}");
    }
}

#[test]
fn the_windows_orphan_script_ends_only_children_of_this_leader_and_confirms_it() {
    let script = windows_orphan_script(4242, 1_766_275_200_123);
    assert!(script.contains("-Filter 'ParentProcessId=4242'"));
    assert!(script.contains("FromUnixTimeMilliseconds(1766275200123)") && script.contains("-ge $since"));
    assert!(script.contains("'\\System32\\taskkill.exe') /PID $child.ProcessId /T /F"));
    assert!(script.contains("if (@(Left).Count -eq 0) { exit 0 }") && script.ends_with("exit 1"));
    assert!(script.starts_with("$ErrorActionPreference='Stop';"), "a failed query is not an empty answer");
    assert!(!script.contains('"') && !script.contains('\n'), "one argument without quoting of its own");
}

#[cfg(unix)]
struct KillGroup(u32);

#[cfg(unix)]
impl Drop for KillGroup {
    fn drop(&mut self) {
        if self.0 > 0 {
            let _ = Command::new("/bin/kill").args(["-KILL", "--", &format!("-{}", self.0)]).output();
            let _ = Command::new("/bin/kill").args(["-KILL", "--", &self.0.to_string()]).output();
        }
    }
}

#[cfg(unix)]
fn pgid_of(pid: u32) -> Option<u32> {
    let output = Command::new("/bin/ps").args(["-o", "pgid=", "-p", &pid.to_string()]).output().ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

#[cfg(unix)]
#[test]
fn a_leader_that_already_exited_still_asks_its_leftover_child_before_killing_it() {
    let dir = std::env::temp_dir().join(format!("cp-proc-exited-ask-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ready = dir.join("ready");
    let term = dir.join("term");
    let script = format!(
        "/bin/sh -c 'trap \"printf term > \\\"$2\\\"; exit 0\" TERM; printf ready > \"$1\"; /bin/sleep 30 & wait' \
         _ '{}' '{}' </dev/null >/dev/null 2>&1 & echo $!; \
         while [ ! -f '{}' ]; do /bin/sleep 0.01; done; exit 0",
        ready.display(),
        term.display(),
        ready.display()
    );
    let mut child = ManagedChild::spawn(&ProcessSpec::new("/bin/sh", &dir).arg("-c").arg(script)).unwrap();
    let mut line = String::new();
    BufReader::new(child.take_stdout().unwrap()).read_line(&mut line).unwrap();
    let leftover: u32 = line.trim().parse().unwrap();
    let _guard = KillGroup(child.pid());
    let _guard_leftover = KillGroup(leftover);
    assert!(gone_within(child.pid(), Duration::from_secs(3)), "the leader exited before stop");
    assert!(alive(leftover), "the leftover child still runs");

    let outcome = child.stop(Duration::from_secs(3));
    assert!(matches!(outcome, StopOutcome::AlreadyExited(_)), "{outcome:?}");
    assert!(gone_within(leftover, Duration::from_secs(3)), "the leftover child ended");
    assert_eq!(
        std::fs::read_to_string(&term).unwrap_or_default(),
        "term",
        "leftover child must be asked with SIGTERM before SIGKILL"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_detached_child_and_grandchild_end_with_their_leader_without_touching_others() {
    let dir = std::env::temp_dir().join(format!("cp-proc-detached-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pids_file = dir.join("pids");
    let term_file = dir.join("term");
    let inner = format!(
        "trap 'printf term > \"{term}\"; kill $GRAND 2>/dev/null; exit 0' TERM; \
         /bin/sleep 30 & GRAND=$!; printf '%s %s\\n' $$ $GRAND > \"{pids}\"; wait",
        term = term_file.display(),
        pids = pids_file.display(),
    );
    let outer = format!("set -m; /bin/sh -c '{}' </dev/null >/dev/null 2>&1 & wait", inner.replace('\'', "'\\''"));
    let mut leader = ManagedChild::spawn(&ProcessSpec::new("/bin/sh", &dir).arg("-c").arg(outer)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let (detached_child, grandchild) = loop {
        if let Ok(text) = std::fs::read_to_string(&pids_file) {
            let mut parts = text.split_whitespace();
            if let (Some(c), Some(g)) =
                (parts.next().and_then(|s| s.parse().ok()), parts.next().and_then(|s| s.parse().ok()))
            {
                break (c, g);
            }
        }
        assert!(Instant::now() < deadline, "detached child never wrote pids");
        thread::sleep(Duration::from_millis(10));
    };
    let _guard_c = KillGroup(detached_child);
    let _guard_g = KillGroup(grandchild);
    assert_eq!(pgid_of(detached_child), Some(detached_child), "child leads its own process group");
    assert_ne!(detached_child, leader.pid());
    assert!(alive(detached_child) && alive(grandchild));

    let mut bystander = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let outcome = leader.stop(Duration::from_secs(3));
    assert!(matches!(outcome, StopOutcome::Drained(_) | StopOutcome::Killed), "{outcome:?}");
    assert!(gone_within(detached_child, Duration::from_secs(3)), "detached child must end with leader");
    assert!(gone_within(grandchild, Duration::from_secs(3)), "grandchild must end with leader");
    assert_eq!(
        std::fs::read_to_string(&term_file).unwrap_or_default(),
        "term",
        "detached child must be asked with SIGTERM first"
    );
    assert!(alive(bystander.id()), "a process the leader did not start must stay alive");
    let _ = bystander.kill();
    let _ = bystander.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_tracked_group_whose_pid_was_reused_by_another_process_is_not_signalled() {
    use std::os::unix::process::CommandExt;

    let mut unrelated = Command::new("/bin/sleep");
    unrelated.arg("30").process_group(0);
    let mut unrelated = unrelated.spawn().unwrap();
    let mut leader = ManagedChild::spawn(&ProcessSpec::new("/bin/sleep", std::env::temp_dir()).arg("30")).unwrap();
    // Simulate a stale tracked group recorded 60 seconds before the unrelated process started.
    leader.group_tracker().track_with_start(unrelated.id(), left_behind::now_ms().saturating_sub(60_000));
    assert!(matches!(leader.stop(Duration::from_secs(3)), StopOutcome::Drained(_)));
    assert!(alive(unrelated.id()), "a process started at another time must not be signalled");
    let _ = unrelated.kill();
    let _ = unrelated.wait();
}
