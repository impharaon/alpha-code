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
