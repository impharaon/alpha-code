//! What a program says through its pipes, up to its own end. A pipe closes only once nobody holds it any more, and others
//! may: something the program left running, or one that was started in the moment the pipe was made.

#[cfg(unix)]
use std::fs::File;
use std::io::{self, Read};
#[cfg(unix)]
use std::net::Shutdown;
#[cfg(unix)]
use std::os::fd::OwnedFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(windows)]
use std::os::windows::io::AsHandle;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::{Condvar, Mutex, PoisonError};
use std::thread;
#[cfg(windows)]
use std::time::Duration;

#[cfg(unix)]
use super::unix_sys::{bytes_in, has_ended_or_said_more};
#[cfg(windows)]
use super::windows_job;

/// The longest pause between two looks at a pipe that has nothing to say. Windows lets nobody wait for a pipe and for
/// something else, and some programs are listened to for hours.
#[cfg(windows)]
const LONGEST_PAUSE: Duration = Duration::from_millis(50);

#[cfg(unix)]
type Pipe = File;
#[cfg(windows)]
type Pipe = Box<dyn Speaks>;

#[cfg(windows)]
trait Speaks: Read + AsHandle + Send {}
#[cfg(windows)]
impl<T: Read + AsHandle + Send> Speaks for T {}

/// Where the end of a program is told.
#[cfg(unix)]
type Hears = UnixStream;
#[cfg(windows)]
#[derive(Default)]
struct Hears {
    has_come: Mutex<bool>,
    changed: Condvar,
}

/// The end of a program, for those who read what it says. It is told once this is gone.
pub(crate) struct End {
    #[cfg(unix)]
    tells: UnixStream,
    hears: Arc<Hears>,
}

impl End {
    /// To be had before the program is started.
    pub(crate) fn new() -> io::Result<Self> {
        #[cfg(unix)]
        {
            let (tells, hears) = UnixStream::pair()?;
            Ok(Self { tells, hears: Arc::new(hears) })
        }
        #[cfg(windows)]
        Ok(Self { hears: Arc::default() })
    }

    /// What the program says through `pipe`.
    #[cfg(unix)]
    pub(crate) fn of(&self, pipe: impl Into<OwnedFd>) -> Said {
        self.of_pipe(File::from(pipe.into()))
    }

    /// What the program says through `pipe`.
    #[cfg(windows)]
    pub(crate) fn of(&self, pipe: impl Read + AsHandle + Send + 'static) -> Said {
        self.of_pipe(Box::new(pipe))
    }

    fn of_pipe(&self, pipe: Pipe) -> Said {
        Said { pipe: Some(pipe), end: Arc::clone(&self.hears), left: None }
    }

    /// The program has ended: what lies in its pipes now is the rest of what it said.
    pub(crate) fn has_come(self) {}
}

impl Drop for End {
    fn drop(&mut self) {
        // Closing it would not do: another program may hold this as well.
        #[cfg(unix)]
        self.tells.shutdown(Shutdown::Both).ok();
        #[cfg(windows)]
        {
            *self.hears.has_come.lock().unwrap_or_else(PoisonError::into_inner) = true;
            self.hears.changed.notify_all();
        }
    }
}

/// What a program says through one pipe: all of it, and nothing is waited for once the program has ended.
pub(crate) struct Said {
    pipe: Option<Pipe>,
    end: Arc<Hears>,
    /// How much of what lay in the pipe when the program had ended is still to be read.
    left: Option<usize>,
}

impl Read for Said {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Some(pipe) = self.pipe.as_mut() else { return Ok(0) };
        if self.left.is_none() && has_ended_or_said_more(&*self.end, pipe)? {
            // Counted only now that it has ended, so that nothing it said is missed.
            self.left = Some(bytes_in(pipe)?);
        }
        let Some(left) = self.left.as_mut() else { return pipe.read(buffer) };
        let room = buffer.len().min(*left);
        if room == 0 {
            return Ok(0);
        }
        let read = pipe.read(&mut buffer[..room])?;
        *left -= read;
        Ok(read)
    }
}

impl Drop for Said {
    fn drop(&mut self) {
        let (Some(mut pipe), Some(_)) = (self.pipe.take(), self.left) else { return };
        // Whoever still writes to it would be ended for that if nobody read any more.
        thread::Builder::new().spawn(move || io::copy(&mut pipe, &mut io::sink()).ok()).ok();
    }
}

/// Waits until `end` was told, or `pipe` has something to read or closes. Whether it is the end.
#[cfg(windows)]
fn has_ended_or_said_more(end: &Hears, pipe: &Pipe) -> io::Result<bool> {
    let mut pause = Duration::from_millis(1);
    let mut has_come = end.has_come.lock().unwrap_or_else(PoisonError::into_inner);
    while !*has_come {
        // One that cannot be looked at has closed, and reading it says so.
        if !matches!(windows_job::bytes_in(pipe), Ok(0)) {
            return Ok(false);
        }
        has_come = end.changed.wait_timeout(has_come, pause).unwrap_or_else(PoisonError::into_inner).0;
        pause = (pause * 2).min(LONGEST_PAUSE);
    }
    Ok(true)
}

/// How much lies in `pipe`, which is nothing once it has closed.
#[cfg(windows)]
fn bytes_in(pipe: &Pipe) -> io::Result<usize> {
    match windows_job::bytes_in(pipe) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(0),
        lies => lies,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests {
    #[cfg(unix)]
    use std::fs;
    use std::io::Write;
    #[cfg(unix)]
    use std::path::{Path, PathBuf};
    #[cfg(unix)]
    use std::process::Command;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// What `does` comes to, or `None` when it does not come back.
    pub(crate) fn within<T: Send + 'static>(does: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let (tells, told) = mpsc::channel();
        thread::spawn(move || tells.send(does()).ok());
        told.recv_timeout(Duration::from_secs(20)).ok()
    }

    /// Those a program leaves behind with its pipes. They are gone once this is.
    #[cfg(unix)]
    pub(crate) struct Left {
        folder: PathBuf,
        gate: File,
    }

    #[cfg(unix)]
    impl Left {
        pub(crate) fn new(tag: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("cp-left-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            let gate = folder.join("gate");
            assert!(Command::new("/usr/bin/mkfifo").arg(&gate).status().unwrap().success());
            let gate = File::options().read(true).write(true).open(gate).unwrap();
            Self { folder, gate }
        }

        pub(crate) fn folder(&self) -> &Path {
            &self.folder
        }

        /// What a shell runs to leave one that does `what`. It is in a group of its own and whoever started it is gone:
        /// nothing ties it to the program whose pipes it holds, so it is not ended with that one.
        fn one(what: &str) -> String {
            format!("/bin/sh -c \"set -m; ({what}) &\"")
        }

        /// One that is silent until it is let go, and then does `what`.
        pub(crate) fn silent(&self, what: &str) -> String {
            Self::one(&format!("read -r _ < '{}'; {what}", self.folder.join("gate").display()))
        }

        /// One that never stops talking.
        pub(crate) fn talking(&self) -> String {
            Self::one(&format!("while [ -e '{}' ]; do echo more; done", self.folder.display()))
        }

        pub(crate) fn lets_go(&self) {
            (&self.gate).write_all(b"\n").unwrap();
        }
    }

    #[cfg(unix)]
    impl Drop for Left {
        fn drop(&mut self) {
            // Nobody comes to the gate any more, and whoever is there passes it once it closes.
            fs::remove_dir_all(&self.folder).ok();
        }
    }

    /// The case itself holds the writing end the whole time, so the pipe never closes. It says more than one read takes,
    /// and no more than any pipe holds.
    #[test]
    fn what_lies_in_the_pipe_when_the_program_has_ended_is_the_rest_though_the_pipe_stays_open() {
        let (pipe, mut writes) = io::pipe().unwrap();
        let before = [b'x'; 500];
        writes.write_all(&before).unwrap();
        let end = End::new().unwrap();
        let mut said = end.of(pipe);
        end.has_come();
        let heard = within(move || {
            let (mut first, mut rest) = ([0; 200], Vec::new());
            said.read_exact(&mut first).unwrap();
            // Said by somebody else, after the end of the program was seen.
            writes.write_all(b"late").unwrap();
            said.read_to_end(&mut rest).unwrap();
            ([&first[..], &rest].concat(), writes)
        });
        let (all, _writes) = heard.expect("it waits for the pipe to close");
        assert_eq!(all, before);
    }

    /// As long as nobody has told the end, only a closed pipe is one.
    #[test]
    fn a_program_that_goes_on_is_heard_until_its_pipe_closes() {
        let (pipe, mut writes) = io::pipe().unwrap();
        let end = End::new().unwrap();
        let mut said = end.of(pipe);
        for word in [b"one", b"two"] {
            writes.write_all(word).unwrap();
            let mut heard = [0; 3];
            said.read_exact(&mut heard).unwrap();
            assert_eq!(&heard, word);
        }
        drop(writes);
        assert_eq!(said.read(&mut [0; 3]).unwrap(), 0);
        end.has_come();
    }
}
