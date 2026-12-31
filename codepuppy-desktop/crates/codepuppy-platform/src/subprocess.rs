//! One bounded run of a system tool: arguments carry no secret, secret input goes over stdin, the
//! output is captured up to a cap and the run is killed at its deadline. Helpers of the key store,
//! the HTTPS client, the browser launcher and process termination share it. A program of the user that is only to say
//! something is asked by [`printed_by`].

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::process::{End, ManagedChild, ProcessSpec, start};

/// Interval between exit checks of a running tool.
const POLL_INTERVAL: Duration = Duration::from_millis(5);
/// How long a killed tool is given to be reaped before it is left behind.
const KILL_REAP_TIMEOUT: Duration = Duration::from_millis(500);
/// Bytes read of what a program complains of when that is told ([`printed_or_complained`]).
const STDERR_CAP: usize = 64 * 1024;

/// Hears what a tool writes to its stderr, part by part. Nothing of that is kept or surfaced.
pub(crate) type Complaints = Box<dyn FnMut(&[u8]) + Send>;

/// A finished run.
#[derive(Debug)]
pub(crate) struct RunOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    /// True when stdout exceeded the cap; the bytes past it were discarded.
    pub truncated: bool,
}

/// Why a run produced no output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunError {
    /// The tool could not be started.
    Spawn(io::ErrorKind),
    /// The deadline passed, or nobody waits for it any more; the tool was killed.
    TimedOut,
    /// Waiting on the tool failed.
    Wait(io::ErrorKind),
}

/// What one run executes.
pub(crate) struct ToolRun<'a> {
    pub program: &'a Path,
    pub args: Vec<OsString>,
    pub stdin: Vec<u8>,
    pub timeout: Duration,
    pub stdout_cap: usize,
}

/// Runs the tool, writes `stdin`, then closes it and collects stdout until exit or the deadline. A
/// tool past its deadline is killed and left, whatever still holds it or its pipes.
pub(crate) fn run(tool: ToolRun<'_>) -> Result<RunOutput, RunError> {
    run_while(tool, &mut || true)
}

/// [`run`] for as long as `goes_on`, which is asked again and again while the tool works.
pub(crate) fn run_while(tool: ToolRun<'_>, goes_on: &mut dyn FnMut() -> bool) -> Result<RunOutput, RunError> {
    run_hearing(tool, goes_on, Box::new(|_| ()))
}

/// [`run_while`], and what the tool complains of is told to `hears` as it comes.
pub(crate) fn run_hearing(
    tool: ToolRun<'_>,
    goes_on: &mut dyn FnMut() -> bool,
    hears: Complaints,
) -> Result<RunOutput, RunError> {
    // From here on, so that waiting for another program to be started counts too.
    let deadline = Instant::now() + tool.timeout;
    let failed = |error: io::Error| RunError::Spawn(error.kind());
    let end = End::new().map_err(failed)?;
    let mut command = Command::new(tool.program);
    command.args(&tool.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = start(&mut command).map_err(failed)?;
    let stdout = child.stdout.take().map(|pipe| drain(end.of(pipe), tool.stdout_cap));
    let stderr = child.stderr.take().map(|pipe| drain_stderr(end.of(pipe), hears));
    // Written on its own thread so a tool that stops reading cannot hold the caller past the deadline. One that exits
    // without reading need not close the pipe, as others may hold it too: the exit status decides, not the thread.
    if let Some(mut pipe) = child.stdin.take() {
        let input = tool.stdin;
        thread::spawn(move || {
            let _ = pipe.write_all(&input);
        });
    }
    let status = wait_until(&mut child, deadline, goes_on)?;
    end.has_come();
    let (stdout, truncated) = stdout.and_then(|handle| handle.join().ok()).unwrap_or_default();
    if let Some(handle) = stderr {
        let _ = handle.join();
    }
    Ok(RunOutput { status, stdout, truncated })
}

/// Why a program of the user said nothing that counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Silent {
    /// It did not start, or did not end as it should.
    Failed,
    /// It was ended before it was done.
    TooLate,
}

/// What the program `spec` prints when it is given nothing to read, up to `cap` bytes. It is ended with everything it
/// started once `limit` has passed, and as soon as `is_waited_for` says no more.
pub(crate) fn printed_by(
    spec: &ProcessSpec,
    limit: Duration,
    cap: usize,
    is_waited_for: &dyn Fn() -> bool,
) -> Result<Vec<u8>, Silent> {
    let end = End::new().map_err(|_| Silent::Failed)?;
    let mut child = ManagedChild::spawn(spec).map_err(|_| Silent::Failed)?;
    // What it complains about is read so that it never waits for that, and kept nowhere.
    drop(child.take_stderr().map(|pipe| follow(end.of(pipe), usize::MAX)));
    let printed = child.take_stdout().map(|pipe| follow(end.of(pipe), cap)).ok_or(Silent::Failed)?;
    let is_well = ended_well(&mut child, limit, is_waited_for)?;
    end.has_come();
    if is_well { Ok(heard(printed)) } else { Err(Silent::Failed) }
}

/// [`printed_by`] for a program whose failure is told: with what it complained about, which is nothing when it never
/// came to say why.
pub(crate) fn printed_or_complained(spec: &ProcessSpec, limit: Duration, cap: usize) -> Result<Vec<u8>, Vec<u8>> {
    let failed = |error: io::Error| error.to_string().into_bytes();
    let end = End::new().map_err(failed)?;
    let mut child = ManagedChild::spawn(spec).map_err(failed)?;
    let complaints = child.take_stderr().map(|pipe| follow(end.of(pipe), STDERR_CAP)).ok_or_else(Vec::new)?;
    let printed = child.take_stdout().map(|pipe| follow(end.of(pipe), cap)).ok_or_else(Vec::new)?;
    let ended = ended_well(&mut child, limit, &|| true);
    end.has_come();
    match ended {
        Ok(true) => Ok(heard(printed)),
        Ok(false) | Err(Silent::Failed) => Err(heard(complaints)),
        Err(Silent::TooLate) => Err(Vec::new()),
    }
}

/// Waits for the end of `child`, which gets nothing to read, and says whether that went well.
fn ended_well(child: &mut ManagedChild, limit: Duration, is_waited_for: &dyn Fn() -> bool) -> Result<bool, Silent> {
    let deadline = Instant::now() + limit;
    drop(child.take_stdin());
    loop {
        match child.try_status() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) if is_waited_for() && Instant::now() < deadline => thread::sleep(POLL_INTERVAL),
            Ok(None) => {
                child.stop(Duration::ZERO);
                return Err(Silent::TooLate);
            }
            Err(_) => return Err(Silent::Failed),
        }
    }
}

/// All that a program that ended said through a pipe, which [`follow`] reads.
fn heard(told: mpsc::Receiver<Vec<u8>>) -> Vec<u8> {
    told.into_iter().collect::<Vec<_>>().concat()
}

/// Reads `pipe` on a thread of its own up to its end, or until it told more than `cap` bytes.
fn follow(mut pipe: impl Read + Send + 'static, cap: usize) -> mpsc::Receiver<Vec<u8>> {
    let (tell, told) = mpsc::channel();
    thread::spawn(move || {
        let (mut chunk, mut left) = ([0_u8; 16 * 1024], cap);
        loop {
            match pipe.read(&mut chunk) {
                Ok(read) if read > 0 && read <= left => {
                    left -= read;
                    // Nobody listens to what it complains about.
                    tell.send(chunk[..read].to_vec()).ok();
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                _ => return,
            }
        }
    });
    told
}

fn wait_until(child: &mut Child, deadline: Instant, goes_on: &mut dyn FnMut() -> bool) -> Result<ExitStatus, RunError> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if Instant::now() >= deadline || !goes_on() => {
                kill(child);
                return Err(RunError::TimedOut);
            }
            Ok(None) => thread::sleep(POLL_INTERVAL),
            Err(error) => {
                kill(child);
                return Err(RunError::Wait(error.kind()));
            }
        }
    }
}

/// Kills the tool and reaps it when it ends in time. A blocking wait could hold the caller forever.
fn kill(child: &mut Child) {
    let _ = child.kill();
    let deadline = Instant::now() + KILL_REAP_TIMEOUT;
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
        thread::sleep(POLL_INTERVAL);
    }
}

fn drain(mut pipe: impl Read + Send + 'static, cap: usize) -> JoinHandle<(Vec<u8>, bool)> {
    thread::spawn(move || {
        let mut kept = Vec::new();
        let mut truncated = false;
        let mut chunk = [0u8; 16 * 1024];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    let room = cap.saturating_sub(kept.len());
                    let take = read.min(room);
                    kept.extend_from_slice(&chunk[..take]);
                    truncated |= take < read;
                }
            }
        }
        (kept, truncated)
    })
}

fn drain_stderr(mut pipe: impl Read + Send + 'static, mut hears: Complaints) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut chunk = [0u8; 4 * 1024];
        while let Ok(read @ 1..) = pipe.read(&mut chunk) {
            hears(&chunk[..read]);
        }
    })
}

/// A tool of the Windows system directory (`%SystemRoot%\System32\<name>`), so a same-named
/// program earlier in `PATH` is never run.
pub(crate) fn windows_system_tool(relative: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from("C:\\Windows"));
    let mut path = PathBuf::from(root);
    path.push("System32");
    for segment in relative.split('\\') {
        path.push(segment);
    }
    path
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::process::{Left, within};

    #[cfg(unix)]
    #[test]
    fn stdin_reaches_the_tool_and_stdout_is_capped() {
        let output = run(ToolRun {
            program: Path::new("/bin/cat"),
            args: Vec::new(),
            stdin: b"0123456789".to_vec(),
            timeout: Duration::from_secs(5),
            stdout_cap: 4,
        })
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"0123");
        assert!(output.truncated);
    }

    /// What the tool leaves behind keeps all three of its pipes, and reads nothing of what the tool was given.
    #[cfg(unix)]
    #[test]
    fn a_tool_that_has_ended_is_not_waited_for_though_what_it_left_holds_its_pipes() {
        let left = Left::new("tool");
        let alive = left.folder().join("alive");
        let after = format!("echo late; echo late >&2; echo > '{}'", alive.display());
        let script = format!("{}; printf said; printf complained >&2; exit 3", left.silent(&after));
        let ran = within(move || {
            let (hears, complaints) = mpsc::channel();
            let tool = ToolRun {
                program: Path::new("/bin/sh"),
                args: vec![OsString::from("-c"), OsString::from(script)],
                stdin: vec![b'x'; 1_000_000],
                timeout: Duration::from_secs(60),
                stdout_cap: 1_000,
            };
            let output = run_hearing(tool, &mut || true, Box::new(move |said| hears.send(said.to_vec()).unwrap()));
            (output.unwrap(), complaints.into_iter().collect::<Vec<_>>().concat())
        });
        let (output, complaints) = ran.expect("it waits for the pipes to close");
        assert_eq!((output.status.code(), output.truncated), (Some(3), false));
        assert_eq!((output.stdout, complaints), (b"said".to_vec(), b"complained".to_vec()));
        // Somebody still reads what it says, else it would be ended for saying it.
        left.lets_go();
        let until = Instant::now() + Duration::from_secs(20);
        while !alive.exists() {
            assert!(Instant::now() < until, "it was ended for what it said");
            thread::yield_now();
        }
    }

    /// Its last words fill the pipe many times over, and it ends right after them.
    #[cfg(unix)]
    #[test]
    fn a_large_output_right_before_the_end_is_complete_though_its_pipe_stays_open() {
        const SAID: usize = 1_000_000;
        let left = Left::new("large");
        let script = format!("{}; exec /usr/bin/head -c {SAID} /dev/zero", left.silent(":"));
        let spec = ProcessSpec::new("/bin/sh", std::env::temp_dir()).arg("-c").arg(&script);
        let said = within(move || {
            let tool = ToolRun {
                program: Path::new("/bin/sh"),
                args: vec![OsString::from("-c"), OsString::from(script)],
                stdin: Vec::new(),
                timeout: Duration::from_secs(60),
                stdout_cap: 2 * SAID,
            };
            let user = printed_or_complained(&spec, Duration::from_secs(60), 2 * SAID);
            (run(tool).unwrap().stdout.len(), user.unwrap().len())
        });
        assert_eq!(said, Some((SAID, SAID)));
    }

    /// It is never silent for as long as anybody might wait for that.
    #[cfg(unix)]
    #[test]
    fn a_program_of_the_user_is_heard_to_its_end_and_no_longer_though_what_it_left_goes_on_talking() {
        let left = Left::new("talking");
        let script = format!("printf said; {}; exit 0", left.talking());
        let spec = ProcessSpec::new("/bin/sh", std::env::temp_dir()).arg("-c").arg(script);
        let said = within(move || printed_by(&spec, Duration::from_secs(60), usize::MAX, &|| true));
        let said = said.expect("it listens on").unwrap();
        assert!(said.starts_with(b"said"), "{}", String::from_utf8_lossy(&said));
    }

    #[cfg(unix)]
    #[test]
    fn a_tool_past_its_deadline_is_killed() {
        let started = Instant::now();
        let outcome = run(ToolRun {
            program: Path::new("/bin/sleep"),
            args: vec![OsString::from("30")],
            stdin: Vec::new(),
            timeout: Duration::from_millis(100),
            stdout_cap: 16,
        });
        assert_eq!(outcome.err(), Some(RunError::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn a_tool_whose_child_keeps_the_pipes_open_still_ends_at_its_deadline() {
        let started = Instant::now();
        let outcome = run(ToolRun {
            program: Path::new("/bin/sh"),
            args: vec![OsString::from("-c"), OsString::from("/bin/sleep 5 & wait")],
            stdin: Vec::new(),
            timeout: Duration::from_millis(100),
            stdout_cap: 16,
        });
        assert_eq!(outcome.err(), Some(RunError::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    }

    #[test]
    fn a_missing_tool_is_a_spawn_error() {
        let outcome = run(ToolRun {
            program: Path::new("/nonexistent/codepuppy-tool"),
            args: Vec::new(),
            stdin: Vec::new(),
            timeout: Duration::from_secs(1),
            stdout_cap: 16,
        });
        assert!(matches!(outcome, Err(RunError::Spawn(_))));
    }

    #[test]
    fn windows_tools_resolve_below_the_system_directory() {
        let path = windows_system_tool("WindowsPowerShell\\v1.0\\powershell.exe");
        assert!(path.ends_with(Path::new("System32/WindowsPowerShell/v1.0/powershell.exe")));
    }
}
