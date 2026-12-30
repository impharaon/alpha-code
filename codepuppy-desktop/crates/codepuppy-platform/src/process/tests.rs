#[cfg(unix)]
use std::io::{BufRead, BufReader, Read, Write};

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
fn a_leader_exiting_while_its_job_or_tree_still_runs_waits_for_the_tree_and_reports_unreaped_if_left() {
    #[derive(Debug)]
    struct JobStillOccupied {
        active_members: u32,
        clear_on_force: bool,
    }

    impl ProcessTree for JobStillOccupied {
        fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            // Leader itself has already crashed/exited.
            Ok(Some(ExitStatus::default()))
        }

        fn kill_leader(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn signal(&mut self, force: bool, _timeout: Duration) -> TreeSignal {
            if self.active_members == 0 {
                return TreeSignal::Gone;
            }
            if force {
                if self.clear_on_force {
                    self.active_members = 0;
                    TreeSignal::Delivered
                } else {
                    TreeSignal::Failed
                }
            } else {
                // Even if an exited leader gives no polite delivery, remaining job/tree members still run.
                TreeSignal::Gone
            }
        }

        fn is_left(&mut self, _timeout: Duration) -> bool {
            self.active_members > 0
        }
    }

    // When a leftover child remains in the job after leader exit and forced termination fails,
    // `stop` must NOT report `AlreadyExited` early on `signal(false) == Gone`.
    let mut stuck = ManagedChild {
        tree: Box::new(JobStillOccupied { active_members: 1, clear_on_force: false }),
        tracker: ProcessGroupTracker::default(),
        pid: 42,
        stdin: None,
        stdout: None,
        stderr: None,
        exited: None,
        tree_ended: false,
        stop_failed: false,
    };
    assert_eq!(stuck.stop_within(SHORT, SHORT), StopOutcome::Unreaped);

    // When forced job termination empties the job, `AlreadyExited` is reported only after confirmation.
    let mut cleared = ManagedChild {
        tree: Box::new(JobStillOccupied { active_members: 1, clear_on_force: true }),
        tracker: ProcessGroupTracker::default(),
        pid: 43,
        stdin: None,
        stdout: None,
        stderr: None,
        exited: None,
        tree_ended: false,
        stop_failed: false,
    };
    assert_eq!(cleared.stop_within(SHORT, SHORT), StopOutcome::AlreadyExited(ExitStatus::default()));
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

/// The system did not describe the leader as it was started. What that started later goes with it all the same.
#[cfg(unix)]
#[test]
fn what_a_leader_started_ends_with_it_though_the_leader_could_not_be_looked_up_at_first() {
    let script = "/bin/sleep 30 </dev/null >/dev/null 2>&1 & echo $!; wait";
    let mut child =
        ManagedChild::spawn(&ProcessSpec::new("/bin/sh", std::env::temp_dir()).arg("-c").arg(script)).unwrap();
    let leader_pid = child.pid();
    let _guard = KillGroup(leader_pid);
    // As `UnixDescent::new` leaves it then.
    *child.tracker.descent.lock().unwrap() = UnixDescent { leader_pid, ..UnixDescent::default() };
    let mut line = String::new();
    BufReader::new(child.take_stdout().unwrap()).read_line(&mut line).unwrap();
    let started: u32 = line.trim().parse().unwrap();
    let outcome = child.stop(Duration::from_secs(3));
    assert_eq!((outcome.end_state(), gone_within(started, Duration::from_secs(3))), (EndState::Ended, true));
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
    let mut unrelated_after = Command::new("/bin/sleep");
    unrelated_after.arg("30").process_group(0);
    let mut unrelated_after = unrelated_after.spawn().unwrap();
    // Neither a stale recorded member with an earlier birth stamp on the same pid nor an unverified
    // pid reported over the bridge without kernel descent may ever be signalled.
    leader.group_tracker().insert_synthetic_historical(unrelated.id(), 1);
    leader.group_tracker().observe_start(unrelated_after.id(), Some(unrelated_after.id()));
    assert!(matches!(leader.stop(Duration::from_secs(3)), StopOutcome::Drained(_)));
    assert!(alive(unrelated.id()), "a process started at another time must not be signalled");
    assert!(alive(unrelated_after.id()), "an unrelated process without kernel descent must not be signalled");
    let _ = unrelated.kill();
    let _ = unrelated.wait();
    let _ = unrelated_after.kill();
    let _ = unrelated_after.wait();
}

#[cfg(unix)]
fn node_on_path() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("node"))
        .find(|file| file.is_file())
        .unwrap_or_else(|| PathBuf::from("/Users/tide/.hermes/node/bin/node"))
}

#[cfg(unix)]
fn ppid_of(pid: u32) -> Option<u32> {
    let output = Command::new("/bin/ps").args(["-o", "ppid=", "-p", &pid.to_string()]).output().ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

/// A launcher that spawns a grandchild in its own process group and exits before the engine stops
/// must not let the grandchild escape; an unrelated process stays untouched. Also documents the
/// exact Unix escape boundary: an unobserved native launcher that strips the inherited environment
/// (`env -i`), creates a new process group, and exits before any snapshot cannot be guessed.
#[cfg(unix)]
#[test]
fn a_launcher_that_exits_first_leaving_a_grandchild_in_its_own_group_still_ends_it() {
    use std::os::unix::process::CommandExt;

    let dir = std::env::temp_dir().join(format!("cp-proc-exited-launcher-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let node = node_on_path();

    let grand_pid_file = dir.join("grand.pid");
    let grand_term_file = dir.join("grand.term");
    let grand_js = dir.join("grand.mjs");
    std::fs::write(
        &grand_js,
        format!(
            "import {{ renameSync, writeFileSync }} from 'node:fs'\n\
             process.on('SIGTERM', () => {{ writeFileSync({grand_term_file:?}, 'term'); process.exit(0) }})\n\
             writeFileSync({grand_pid_file:?} + '.tmp', String(process.pid))\n\
             renameSync({grand_pid_file:?} + '.tmp', {grand_pid_file:?})\n\
             setInterval(() => {{}}, 60_000)\n"
        ),
    )
    .unwrap();
    let launcher_js = dir.join("launcher.mjs");
    std::fs::write(
        &launcher_js,
        format!(
            "import {{ existsSync }} from 'node:fs'\n\
             import {{ spawn }} from 'node:child_process'\n\
             spawn(process.execPath, [{grand_js:?}], {{ detached: true, stdio: 'ignore' }}).unref()\n\
             const wait = () => existsSync({grand_pid_file:?}) ? process.exit(0) : setTimeout(wait, 10)\n\
             wait()\n"
        ),
    )
    .unwrap();

    let mut leader = ManagedChild::spawn(&ProcessSpec::new(&node, &dir).arg(&launcher_js).with_tree_mark()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let grand_pid: u32 = loop {
        if let Ok(text) = std::fs::read_to_string(&grand_pid_file)
            && let Ok(pid) = text.trim().parse()
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "grandchild never wrote pid");
        thread::sleep(Duration::from_millis(10));
    };
    let _guard_leader = KillGroup(leader.pid());
    let _guard_grand = KillGroup(grand_pid);
    assert!(gone_within(leader.pid(), Duration::from_secs(3)), "launcher exited before stop");
    let reparent_deadline = Instant::now() + Duration::from_secs(3);
    while ppid_of(grand_pid) == Some(leader.pid()) && Instant::now() < reparent_deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(pgid_of(grand_pid), Some(grand_pid), "grandchild leads its own group");
    assert_ne!(ppid_of(grand_pid), Some(leader.pid()), "launcher is already gone");
    assert!(alive(grand_pid));

    let mut bystander = Command::new("/bin/sleep");
    bystander.arg("30").process_group(0);
    let mut bystander = bystander.spawn().unwrap();

    let outcome = leader.stop(Duration::from_secs(3));
    assert!(matches!(outcome, StopOutcome::AlreadyExited(_) | StopOutcome::Drained(_)), "{outcome:?}");
    assert!(gone_within(grand_pid, Duration::from_secs(3)), "grandchild in its own group outlived its exited launcher");
    assert_eq!(
        std::fs::read_to_string(&grand_term_file).unwrap_or_default(),
        "term",
        "grandchild must be asked with SIGTERM before SIGKILL"
    );
    assert!(alive(bystander.id()), "bystander must not be touched");
    let _ = bystander.kill();
    let _ = bystander.wait();

    // Documented Unix escape boundary: an unobserved native launcher that wipes its environment
    // (`env -i`), puts a child in a new session/group, and exits before any observation leaves no
    // kernel provenance tying that child to the tree; `ManagedChild` refuses to guess.
    let escaped_pid_file = dir.join("escaped.pid");
    let strip_script = format!(
        "set -m; /usr/bin/env -i /bin/sh -c '/bin/sleep 30 >/dev/null 2>&1 & echo $! > \"{}.tmp\" && /bin/mv \"{}.tmp\" \"{}\"' </dev/null >/dev/null 2>&1 & exit 0",
        escaped_pid_file.display(),
        escaped_pid_file.display(),
        escaped_pid_file.display(),
    );
    let mut stripped =
        ManagedChild::spawn(&ProcessSpec::new("/bin/sh", &dir).arg("-c").arg(strip_script).with_tree_mark()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let escaped_pid: u32 = loop {
        if let Ok(text) = std::fs::read_to_string(&escaped_pid_file)
            && let Ok(pid) = text.trim().parse()
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "escaped fixture never wrote pid");
        thread::sleep(Duration::from_millis(10));
    };
    let _guard_escaped = KillGroup(escaped_pid);
    assert!(gone_within(stripped.pid(), Duration::from_secs(3)));
    let _ = stripped.stop(Duration::from_millis(150));
    assert!(alive(escaped_pid), "unproven process with wiped env and exited unobserved parent is never guessed");
    drop(_guard_escaped);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_grace_period_begins_after_each_terminate_request_is_sent_and_is_measured() {
    #[derive(Debug)]
    struct SlowAskTree {
        ask_delay: Duration,
        asked_at: Arc<Mutex<Option<Instant>>>,
        forced_at: Arc<Mutex<Option<Instant>>>,
        killed: bool,
    }

    impl ProcessTree for SlowAskTree {
        fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            Ok(self.killed.then(ExitStatus::default))
        }

        fn kill_leader(&mut self) -> io::Result<()> {
            self.killed = true;
            Ok(())
        }

        fn signal(&mut self, force: bool, _timeout: Duration) -> TreeSignal {
            if !force {
                thread::sleep(self.ask_delay);
                *self.asked_at.lock().unwrap() = Some(Instant::now());
                TreeSignal::Delivered
            } else {
                *self.forced_at.lock().unwrap() = Some(Instant::now());
                self.killed = true;
                TreeSignal::Delivered
            }
        }

        fn is_left(&mut self, _timeout: Duration) -> bool {
            !self.killed
        }
    }

    let asked_at = Arc::new(Mutex::new(None));
    let forced_at = Arc::new(Mutex::new(None));
    let tree = SlowAskTree {
        ask_delay: Duration::from_millis(140),
        asked_at: Arc::clone(&asked_at),
        forced_at: Arc::clone(&forced_at),
        killed: false,
    };
    let mut child = ManagedChild {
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
    let grace = Duration::from_millis(90);
    assert_eq!(child.stop_within(grace, SHORT), StopOutcome::Killed);
    let interval = forced_at.lock().unwrap().unwrap().duration_since(asked_at.lock().unwrap().unwrap());
    assert!(
        interval >= grace,
        "grace expired during scan/ask before tree had its full time to end: interval={interval:?}, grace={grace:?}"
    );

    #[cfg(unix)]
    {
        let dir = std::env::temp_dir().join(format!("cp-proc-grace-measured-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let node = node_on_path();
        let ready_file = dir.join("ready");
        let term_at_file = dir.join("term_at");
        let script = dir.join("stubborn.mjs");
        std::fs::write(
            &script,
            format!(
                "import {{ writeFileSync }} from 'node:fs'\n\
                 process.on('SIGTERM', () => {{ writeFileSync({term_at_file:?}, String(Date.now())) }})\n\
                 writeFileSync({ready_file:?}, String(process.pid))\n\
                 setInterval(() => {{}}, 60_000)\n"
            ),
        )
        .unwrap();
        let mut real = ManagedChild::spawn(&ProcessSpec::new(&node, &dir).arg(&script)).unwrap();
        let _guard = KillGroup(real.pid());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready_file.is_file() {
            assert!(Instant::now() < deadline, "stubborn child never started");
            thread::sleep(Duration::from_millis(10));
        }
        let real_grace = Duration::from_millis(240);
        assert_eq!(real.stop(real_grace), StopOutcome::Killed);
        let stopped_ms = left_behind::now_ms();
        let term_ms: u64 = std::fs::read_to_string(&term_at_file).unwrap().trim().parse().unwrap();
        let measured_ms = stopped_ms.saturating_sub(term_ms);
        assert!(
            measured_ms >= 220,
            "measured interval between SIGTERM delivery and SIGKILL ({measured_ms}ms) was shorter than grace"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The leader of a group has gone, and the system says nothing of the one that is left in it this once. It may still run,
/// also for a process that has the group on record and never saw who is in it.
#[cfg(target_os = "macos")]
#[test]
fn a_group_has_not_ended_while_the_system_says_nothing_of_one_that_is_in_it() {
    use std::os::unix::process::CommandExt;
    use unsaid::What;
    for (is_recorded, what) in [(false, What::All), (true, What::All), (false, What::Birth), (true, What::Birth)] {
        let mut shell = Command::new("/bin/sh")
            .args(["-c", "/bin/sleep 600 >/dev/null & echo $!; read _"])
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(shell.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let left: u32 = line.trim().parse().unwrap();
        let _guards = [KillGroup(shell.id()), KillGroup(left)];
        let StampLook::Runs(stamp) = process_stamp(shell.id()) else { panic!("the shell runs") };
        let group = if is_recorded {
            TrackedGroup::from_recorded(shell.id(), stamp)
        } else {
            let group = TrackedGroup::of(shell.id()).unwrap();
            assert_eq!(group.state(), EndState::StillThere);
            group
        };
        drop(shell.stdin.take());
        shell.wait().unwrap();
        let told = {
            let _unsaid = unsaid::Unsaid::of(left, what);
            (group.state(), group.end(Duration::from_millis(100)))
        };
        assert_eq!((told, alive(left)), ((EndState::Unknown, EndState::Unknown), true), "{is_recorded} {what:?}");
        assert_eq!(group.end(Duration::from_secs(5)), EndState::Ended, "{is_recorded} {what:?}");
        assert!(gone_within(left, Duration::from_secs(3)), "{is_recorded} {what:?}");
    }
}

/// One of a group begins its program only after its parent has gone, as whatever goes on in the background does. The
/// system names launchd as its parent then. It is of the group all the same, and no program that launchd started.
#[cfg(target_os = "macos")]
#[test]
fn one_that_begins_its_program_after_its_parent_has_gone_is_still_of_its_group() {
    use std::os::unix::process::CommandExt;
    let mut shell = Command::new("/bin/sh")
        .args(["-c", "(while kill -0 $$ 2>/dev/null; do :; done; exec /bin/sleep 600) >/dev/null & echo $!; read _"])
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(shell.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let left: u32 = line.trim().parse().unwrap();
    let _guards = [KillGroup(shell.id()), KillGroup(left)];
    let StampLook::Runs(stamp) = process_stamp(shell.id()) else { panic!("the shell runs") };
    let group = TrackedGroup::from_recorded(shell.id(), stamp);
    drop(shell.stdin.take());
    shell.wait().unwrap();
    let runs = || Command::new("/bin/ps").args(["-o", "command=", "-p", &left.to_string()]).output().unwrap().stdout;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !runs().starts_with(b"/bin/sleep 600") {
        assert!(Instant::now() < deadline, "it never began");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!((group.state(), alive(left)), (EndState::StillThere, true));
    assert_eq!(group.end(Duration::from_secs(5)), EndState::Ended);
    assert!(gone_within(left, Duration::from_secs(3)));
}

#[cfg(unix)]
#[test]
fn system_born_processes_are_excluded_even_when_marked_or_grouped_while_orphaned_children_stay() {
    let stamp = |t: u64| ProcessStamp { abstime: Some(t), start_us: t };
    let row = |pid: u32, ppid: u32, pgid: u32, t: u64, is_born_of_system: bool| unix_sys::UnixProcess {
        pid,
        ppid,
        pgid,
        stamp: stamp(t),
        started_key: t,
        is_born_of_system,
        names: [None; 2],
        started_by: [None; 2],
    };

    let host = row(10, 1, 10, 100, true);
    let leader = row(20, 10, 20, 200, false);
    // `code .` / `open -n -a ... --env CODEPUPPY_PROCESS_TREE=...`: carries our mark, born of launchd.
    let marked_editor = row(30, 1, 30, 300, true);
    // Child of a command whose launcher exited: parent is now 1, carry mark, NOT born of launchd.
    let marked_orphan = row(40, 1, 40, 310, false);
    // Born of system while sharing our process group or parent id.
    let grouped_system = row(50, 1, 20, 320, true);
    let parented_system = row(60, 20, 60, 330, true);

    let mut descent = UnixDescent {
        leader_pid: leader.pid,
        leader_stamp: Some(leader.stamp),
        leader_started_key: leader.started_key,
        mark_entry: Some(b"CODEPUPPY_PROCESS_TREE=10-1".to_vec()),
        members: BTreeMap::from([(leader.pid, leader)]),
        groups: BTreeMap::from([(leader.pgid, leader.stamp)]),
        names: BTreeMap::new(),
    };

    let (_, _, live_proven) = descent.refresh_from(
        vec![host, leader, marked_editor, marked_orphan, grouped_system, parented_system],
        &BTreeMap::new(),
        host.pid,
        |pid, entry| entry == b"CODEPUPPY_PROCESS_TREE=10-1" && matches!(pid, 30 | 40),
    );
    let proven_pids: Vec<u32> = live_proven.iter().map(|p| p.pid).collect();
    assert_eq!(
        proven_pids,
        vec![20, 40],
        "marked or grouped processes born of system must never be claimed, while orphaned children stay ours"
    );
    assert!(!descent.groups.contains_key(&30), "a system-born process's group must not be recorded");
}

/// The program `pid` runs, as `ps` names it.
#[cfg(target_os = "macos")]
fn runs(pid: u32) -> String {
    let output = Command::new("/bin/ps").args(["-o", "comm=", "-p", &pid.to_string()]).output().unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// An engine starts a command and dies before it could say so. The command has a group of its own, its parent has gone,
/// and the system does not tell the environment of a program of its own: only who started it is on record. That is so if
/// the one that started it had begun another program since anybody looked (`/bin/sh` of macOS goes on as `bash`), and if
/// the command begins its own only now that its parent has gone.
#[cfg(target_os = "macos")]
#[test]
fn what_was_started_right_before_its_parent_died_ends_with_the_tree_though_nobody_had_looked() {
    let dir = std::env::temp_dir().join(format!("cp-proc-left-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let gate = dir.join("gate");
    assert!(Command::new("/usr/bin/mkfifo").arg(&gate).status().unwrap().success());
    let late = format!("(read -r _ < '{}'; exec /bin/sleep 300)", gate.display());
    for (shell, command, is_late) in [("/bin/sh", "/bin/sleep 300", false), ("/bin/bash", late.as_str(), true)] {
        let script = format!("set -m; {command} >/dev/null 2>&1 & echo $!; wait");
        let spec = ProcessSpec::new(shell, std::env::temp_dir()).arg("-c").arg(script).with_tree_mark();
        let mut leader = ManagedChild::spawn(&spec).unwrap();
        let mut line = String::new();
        BufReader::new(leader.take_stdout().unwrap()).read_line(&mut line).unwrap();
        let left: u32 = line.trim().parse().unwrap();
        let _guard = KillGroup(left);
        let begins = || {
            let until = Instant::now() + Duration::from_secs(20);
            while runs(left) != "/bin/sleep" {
                assert!(Instant::now() < until, "{shell}: {}", runs(left));
            }
        };
        if !is_late {
            begins();
        }
        // It was there, and nobody has looked at the tree yet.
        assert_eq!((ppid_of(left), pgid_of(left)), (Some(leader.pid()), Some(left)), "{shell}");
        assert!(Command::new("/bin/kill").args(["-KILL", &leader.pid().to_string()]).status().unwrap().success());
        while leader.try_leader_status().unwrap().is_none() {
            thread::yield_now();
        }
        if is_late {
            std::fs::write(&gate, "\n").unwrap();
            begins();
        }
        assert!(alive(left) && ppid_of(left) != Some(leader.pid()), "{shell}");

        let outcome = leader.stop(Duration::from_secs(3));
        assert!(matches!(outcome, StopOutcome::AlreadyExited(_)), "{shell}: {outcome:?}");
        assert!(!alive(left), "{shell}: it outlived the one that started it");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Who started a process says whose it is whatever became of that one: it may have begun another program meanwhile, or
/// have gone. It says nothing of one that is older, or that a stranger started.
#[cfg(unix)]
#[test]
fn a_process_belongs_to_the_tree_of_whoever_started_it() {
    use unix_sys::Name::{Lifelong, OfProgram};
    // The system is 1 to the end, and the first program it ran.
    let row = |pid: u32, ppid: u32, program: u32, by: (u64, u32)| {
        let stamp = ProcessStamp { abstime: Some(u64::from(pid)), start_us: u64::from(pid) };
        unix_sys::UnixProcess {
            pid,
            ppid,
            pgid: pid,
            stamp,
            started_key: pid.into(),
            is_born_of_system: false,
            names: [Some(Lifelong(u64::from(pid) + 1_000)), Some(OfProgram(program))],
            started_by: [Some(Lifelong(by.0)), Some(OfProgram(by.1))],
        }
    };
    let host = row(10, 1, 100, (1, 1));
    let mut descent = UnixDescent { leader_pid: 20, ..UnixDescent::default() };
    descent.is_led_by(row(20, 10, 200, (1_010, 100)));
    let mut found = |rows: &[unix_sys::UnixProcess]| {
        let rows = std::iter::once(host).chain(rows.iter().copied()).collect();
        let (_, _, ours) = descent.refresh_from(rows, &BTreeMap::new(), host.pid, |_, _| false);
        ours.iter().map(|one| one.pid).collect::<Vec<_>>()
    };
    // The leader began another program, and started 30 with that.
    assert_eq!(found(&[row(20, 10, 201, (1_010, 100)), row(30, 20, 300, (1_020, 201))]), [20, 30]);
    // Both have gone. What they had started is found, also with a program nobody saw (39) or once it began one itself, and
    // what that started.
    let left = [
        row(15, 1, 150, (1, 200)),
        row(39, 1, 390, (1_020, 209)),
        row(40, 1, 400, (1, 200)),
        row(41, 1, 410, (1, 201)),
        row(42, 1, 420, (1, 300)),
    ];
    let others = [row(43, 1, 430, (1, 100)), row(44, 1, 440, (1_999, 999)), row(46, 1, 460, (1_043, 43))];
    let last = row(45, 1, 450, (1, 420));
    assert_eq!(found(&[&left[..], &others, &[last]].concat()), [39, 40, 41, 42, 45]);
    // A later look still knows them, and whoever they started last.
    assert_eq!(found(&[last, row(47, 1, 470, (1, 410))]), [45, 47]);
    assert!(found(&[]).is_empty());
    assert_eq!(found(&[row(48, 1, 480, (1, 450)), others[1]]), [48]);
}

/// For a moment after its start macOS does not tell the environment of a process (`EINVAL` or `EIO` of `KERN_PROCARGS2`, for
/// up to 2 ms on 2026-12-28), and one that ends never tells it again. The leader has gone and left one that is just
/// beginning, in a group of its own: it is found, and nothing is said to be over before it is. Whatever goes on not telling
/// it is none of ours and holds nobody up, and while something is known to run nobody is waited for.
#[cfg(unix)]
#[test]
fn one_that_does_not_tell_its_mark_at_once_is_asked_for_again_before_the_tree_is_said_to_have_gone() {
    let row = |pid: u32, ppid: u32| {
        let stamp = ProcessStamp { abstime: Some(u64::from(pid)), start_us: u64::from(pid) };
        let (names, started_by, is_born_of_system) = ([None; 2], [None; 2], false);
        unix_sys::UnixProcess {
            pid,
            ppid,
            pgid: pid,
            stamp,
            started_key: pid.into(),
            is_born_of_system,
            names,
            started_by,
        }
    };
    let (leader, left, other) = (row(20, 10), row(40, 1), row(41, 1));
    let finds = |runs: &[unix_sys::UnixProcess], told_from: usize| {
        let mut descent = UnixDescent {
            leader_pid: leader.pid,
            leader_stamp: Some(leader.stamp),
            leader_started_key: leader.started_key,
            mark_entry: Some(b"CODEPUPPY_PROCESS_TREE=10-1".to_vec()),
            ..UnixDescent::default()
        };
        let looks = Cell::new(0);
        let list = || {
            looks.set(looks.get() + 1);
            Some(unix_sys::Listed { rows: runs.to_vec(), unsaid: BTreeMap::new() })
        };
        let found = descent.refresh_by(list, |pid, _| (looks.get() >= told_from).then_some(pid == left.pid));
        (found.unwrap().2.iter().map(|live| live.pid).collect::<Vec<_>>(), looks.get())
    };
    assert_eq!(finds(&[left, other], 2), (vec![left.pid], 2));
    assert_eq!(finds(&[other], 2), (Vec::new(), 2));
    assert_eq!(finds(&[leader, left], 2), (vec![leader.pid], 1));
    let (found, looks) = finds(&[other], usize::MAX);
    assert!(found.is_empty() && looks < 100, "{looks}");
}

#[cfg(target_os = "macos")]
#[test]
fn macos_kernel_distinguishes_a_process_born_of_launchd_from_an_orphaned_child() {
    let ps = Command::new("/bin/ps").args(["-axo", "uid=,pid=,ppid=,comm="]).output().unwrap();
    let text = String::from_utf8_lossy(&ps.stdout);
    let my_uid_out = Command::new("/usr/bin/id").arg("-u").output().unwrap();
    let my_uid: u32 = String::from_utf8_lossy(&my_uid_out.stdout).trim().parse().unwrap();

    let system_pid = text
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let uid: u32 = parts.next()?.parse().ok()?;
            let pid: u32 = parts.next()?.parse().ok()?;
            let ppid: u32 = parts.next()?.parse().ok()?;
            let comm = parts.next()?;
            (uid == my_uid
                && ppid == 1
                && (comm.ends_with("/cfprefsd")
                    || comm.ends_with("/distnoted")
                    || comm.ends_with("/UserEventAgent")
                    || comm.contains("loginwindow.app")))
            .then_some(pid)
        })
        .next()
        .expect("at least one user daemon born of launchd runs on macOS");
    let sys_info = unix_sys::process_of(system_pid).expect("system daemon is readable");
    assert_eq!(sys_info.ppid, 1);
    assert!(sys_info.is_born_of_system, "daemon {system_pid} started by launchd must report is_born_of_system=true");

    // Spawn a launcher that waits for its child's `posix_spawn`/`execve` (`'spawn'` event) and then
    // exits immediately so launchd adopts the already-exec'd orphan (`ppid == 1`, `p_puniqueid != 1`).
    let node = node_on_path();
    let mut launcher = Command::new(&node)
        .args([
            "-e",
            "const { spawn } = require('node:child_process'); \
             const c = spawn('/bin/sleep', ['30'], { detached: true, stdio: 'ignore' }); \
             c.on('spawn', () => { process.stdout.write(String(c.pid) + '\\n', () => process.exit(0)); });",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(launcher.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let orphan_pid: u32 = line.trim().parse().unwrap();
    let _guard = KillGroup(orphan_pid);
    let _ = launcher.wait();

    let deadline = Instant::now() + Duration::from_secs(3);
    while ppid_of(orphan_pid) != Some(1) {
        assert!(Instant::now() < deadline, "orphan was never reparented to launchd");
        thread::sleep(Duration::from_millis(10));
    }
    let orphan_info = unix_sys::process_of(orphan_pid).expect("orphan child is readable");
    assert_eq!(orphan_info.ppid, 1, "orphan now has parent launchd");
    assert!(!orphan_info.is_born_of_system, "orphan left by its parent was NOT born of launchd");
    let _ = Command::new("/bin/kill").args(["-KILL", &orphan_pid.to_string()]).output();
}

#[cfg(unix)]
#[test]
fn owner_presence_distinguishes_running_ended_and_could_not_be_asked() {
    use codepuppy_extensions::container::{ContainerOwner, OwnerPresence};

    let own = std::process::id();
    let ProcessBirth::Running(own_born) = process_birth(own) else {
        panic!("own process birth must be readable");
    };
    assert_eq!(owner_presence(ContainerOwner { process: own, born: own_born }), OwnerPresence::Running);
    assert_eq!(owner_presence(ContainerOwner { process: own, born: own_born + 1 }), OwnerPresence::Ended);
    assert_eq!(owner_presence(ContainerOwner { process: own, born: 0 }), OwnerPresence::Unknown);

    // PID 1 runs as root, so non-root cannot read its rusage birth stamp: "could not be asked", never Ended.
    #[cfg(target_os = "macos")]
    assert_eq!(owner_presence(ContainerOwner { process: 1, born: 5 }), OwnerPresence::Unknown);

    let mut short = Command::new("/usr/bin/true").spawn().unwrap();
    let exited_pid = short.id();
    // It has ended before anybody asks how.
    let deadline = Instant::now() + Duration::from_secs(20);
    while matches!(process_birth(exited_pid), ProcessBirth::Running(_)) && Instant::now() < deadline {
        thread::sleep(DRAIN_POLL);
    }
    assert_eq!(process_birth(exited_pid), ProcessBirth::Ended);
    let _ = short.wait();
    assert_eq!(owner_presence(ContainerOwner { process: exited_pid, born: 5 }), OwnerPresence::Ended);
}

#[cfg(unix)]
#[test]
fn tracked_group_rechecks_exact_birth_stamp_before_every_signal() {
    use std::os::unix::process::CommandExt;

    let mut stranger = Command::new("/bin/sh").args(["-c", "trap '' TERM; sleep 60"]).process_group(0).spawn().unwrap();
    let StampLook::Runs(stranger_stamp) = process_stamp(stranger.id()) else { panic!("stranger stamp") };
    let stale_group = TrackedGroup::from_recorded(
        stranger.id(),
        ProcessStamp {
            abstime: stranger_stamp.abstime.map(|t| t.saturating_sub(1)),
            start_us: stranger_stamp.start_us.saturating_sub(1),
        },
    );
    assert_eq!(stale_group.end(Duration::from_millis(50)), EndState::Ended);
    assert_eq!(stranger.try_wait().unwrap(), None, "reused group id with newer birth stamp must not be hit");
    let _ = stranger.kill();
    let _ = stranger.wait();

    // A process recorded by id+stamp that leads no process group of its own is seen as running,
    // yet never signalled inside an unowned/ambient process group.
    let mut non_leader = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let non_leader_group = TrackedGroup::of(non_leader.id()).expect("non-leader stamp");
    assert_eq!(
        (non_leader_group.state(), non_leader_group.end(Duration::from_millis(20)), non_leader.try_wait().unwrap()),
        (EndState::StillThere, EndState::StillThere, None),
    );
    let _ = non_leader.kill();
    let _ = non_leader.wait();

    let mut owned = Command::new("/bin/sh")
        .args(["-c", "trap '' TERM; sleep 60 & echo $!; wait"])
        .process_group(0)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut child_line = String::new();
    BufReader::new(owned.stdout.take().unwrap()).read_line(&mut child_line).unwrap();
    let child_pid: u32 = child_line.trim().parse().unwrap();
    let _guard = KillGroup(owned.id());
    let group = TrackedGroup::of(owned.id()).expect("owned group");
    let reaped = thread::spawn(move || owned.wait().unwrap());
    assert_eq!(group.end(Duration::from_millis(80)), EndState::Ended);
    let _ = reaped.join().unwrap();
    assert_eq!(process_birth(child_pid), ProcessBirth::Ended);
}

/// A start that hangs until this is gone. To all others that is a turn nobody gives back. A real one would be a copy of
/// this program with all it has open, and other cases wait for their ports and locks to be free.
#[cfg(unix)]
pub(crate) struct Hanging(u64);

#[cfg(unix)]
impl Hanging {
    pub(crate) fn new() -> Self {
        Self(STARTS.take())
    }
}

#[cfg(unix)]
impl Drop for Hanging {
    fn drop(&mut self) {
        STARTS.give_back(self.0);
    }
}

/// A pipe that is just being made is taken along by whatever is started meanwhile, so nothing is.
#[cfg(unix)]
#[test]
#[allow(unsafe_code)]
fn no_program_is_started_while_another_one_is() {
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;
    let turn = Arc::new(Turn::new());
    let (mut here, there) = UnixStream::pair().unwrap();
    let mut command = Command::new("/usr/bin/true");
    // SAFETY: before the program begins this only writes to and reads from a socket that is open already.
    unsafe {
        command.pre_exec(move || {
            (&there).write_all(b"1")?;
            (&there).read_exact(&mut [0])
        });
    }
    let its = Arc::clone(&turn);
    let starts = thread::spawn(move || start_in(&its, &mut command, &can_be_run).unwrap().wait().unwrap());
    // It is being started, and stays there until it is let go.
    here.read_exact(&mut [0]).unwrap();
    let is_alone = turn.taken().since.is_some();
    here.write_all(b"1").unwrap();
    assert!(starts.join().unwrap().success());
    assert!(is_alone, "another program could be started meanwhile");
    assert!(turn.taken().since.is_none(), "whoever comes next would wait for nobody");
}

/// One that hangs has made its pipes long ago.
#[test]
fn whoever_starts_a_program_waits_a_moment_for_another_start_and_no_longer() {
    let turn = Arc::new(Turn::new());
    let (hangs, second) = (turn.take(), Arc::clone(&turn));
    let since = turn.taken().since.unwrap();
    let which = within(move || second.take()).expect("it waits for the one that hangs");
    assert!(since.elapsed() >= MOMENT, "it did not wait at all");
    // The first one comes back late, and gives back nothing that is another one's.
    turn.give_back(hangs);
    assert!(turn.taken().since.is_some());
    turn.give_back(which);
    assert!(turn.taken().since.is_none(), "whoever comes next would wait for nobody");
}

/// The first one goes on only once the other is through.
#[cfg(unix)]
#[test]
fn a_program_that_hangs_at_its_start_holds_up_no_other() {
    let hangs = Hanging::new();
    let other = within(|| start(&mut Command::new("/usr/bin/true")).unwrap().wait().unwrap());
    drop(hangs);
    assert!(other.expect("it waits for the one that hangs").success());
}

/// Whoever ends a terminal counts on that. A tool is asked for as long as its time is not over, and waiting for the one
/// that hangs is part of it.
#[cfg(unix)]
#[test]
fn a_tool_has_no_more_than_its_time_though_another_program_hangs_at_its_start() {
    use crate::subprocess::{RunError, ToolRun, run_while};
    let hangs = Hanging::new();
    let (program, args) = (Path::new("/bin/sleep"), vec!["600".into()]);
    let tool = ToolRun { program, args, stdin: Vec::new(), timeout: MOMENT / 2, stdout_cap: 0 };
    let (began, mut last) = (Instant::now(), Duration::ZERO);
    let ran = run_while(tool, &mut || {
        last = began.elapsed();
        true
    });
    drop(hangs);
    assert_eq!(ran.unwrap_err(), RunError::TimedOut);
    assert!(last < MOMENT, "it still had time after {last:?}");
}

/// The first folder of the `PATH` may be on a drive that does not answer. Whoever wants something there waits for it
/// without having the turn.
#[test]
fn a_program_is_looked_for_in_its_path_up_to_where_it_is_before_it_has_the_turn() {
    let turn = Turn::new();
    let asked = std::cell::RefCell::new(Vec::new());
    let is_there = |place: &Path| {
        assert!(turn.taken().since.is_none(), "all others would wait for {}", place.display());
        asked.borrow_mut().push(place.to_owned());
        place == Path::new("/nowhere/second").join("git")
    };
    let path = std::env::join_paths(["/nowhere/first", "/nowhere/second", "/nowhere/third"]).unwrap();
    start_in(&turn, Command::new("git").env("PATH", path).current_dir("/nowhere"), &is_there).unwrap_err();
    start_in(&turn, &mut Command::new("/nowhere/tool"), &is_there).unwrap_err();
    let looked = ["/nowhere", "/nowhere/first/git", "/nowhere/second/git", "/nowhere/tool"].map(PathBuf::from);
    assert_eq!(*asked.borrow(), looked);
}
