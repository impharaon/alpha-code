//! A service for programs of this user that run in the fence: a socket nobody else gets at, one connection for each
//! request, one line asked and one line answered.
//!
//! The socket lies in a folder of its own with a name nobody can guess, which is made for this user alone and gone
//! with the service. It has to be a short one: a socket's path has about a hundred bytes, which the temporary folder
//! of a macOS user nearly fills by itself.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

#[cfg(unix)]
pub use unix::Asker;
#[cfg(not(unix))]
pub use without::Asker;

/// The socket, until it is dropped.
#[derive(Debug)]
pub struct LineServer {
    folder: PathBuf,
    socket: PathBuf,
    closes: Arc<AtomicBool>,
}

impl LineServer {
    /// Listens in a folder whose name begins with `name`. `answer` is asked on a thread of its own for each line.
    pub fn start(
        name: &str,
        answer: impl Fn(&str, &Asker) -> String + Send + Sync + 'static,
    ) -> io::Result<LineServer> {
        #[cfg(unix)]
        return unix::start(name, Arc::new(answer));
        #[cfg(not(unix))]
        {
            let _ = (name, answer);
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    /// Whether anybody listens on `socket`.
    pub fn is_there(socket: &Path) -> bool {
        #[cfg(unix)]
        return unix::knock(socket);
        #[cfg(not(unix))]
        {
            let _ = socket;
            false
        }
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// The folder of the socket, for others of the same service.
    pub fn folder(&self) -> &Path {
        &self.folder
    }
}

#[cfg(unix)]
mod unix {
    use std::fs::{self, DirBuilder};
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::Duration;

    use super::LineServer;
    use crate::crypto::{OsSecretSource, SecretSource, encode_hex};
    use crate::hardening::restrict_file_to_owner;

    /// Where the sockets of every user are.
    const SHARED: &str = "/tmp";
    /// How long whoever connected has to say what it wants, and to take the answer.
    const SAYS_WITHIN: Duration = Duration::from_secs(10);
    /// More than any request comes to.
    const LONGEST: u64 = 32 * 1024 * 1024;

    type Answer = dyn Fn(&str, &Asker) -> String + Send + Sync;

    /// Who waits for an answer.
    pub struct Asker(UnixStream);

    impl Asker {
        /// Whether it closed its end: nobody reads the answer any more.
        pub fn is_gone(&self) -> bool {
            // It says one line and nothing else.
            let ends = self.0.set_nonblocking(true).and_then(|()| (&self.0).read(&mut [0; 64]));
            self.0.set_nonblocking(false).ok();
            match ends {
                Ok(read) => read == 0,
                Err(error) => !matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted),
            }
        }
    }

    pub(super) fn start(name: &str, answer: Arc<Answer>) -> io::Result<LineServer> {
        let mut own = [0; 8];
        OsSecretSource.fill(&mut own)?;
        // One that is there already is somebody else's.
        let folder = fs::canonicalize(SHARED)?.join(format!("{name}-{}", encode_hex(&own)));
        DirBuilder::new().mode(0o700).create(&folder)?;
        let (socket, closes) = (folder.join("h.sock"), Arc::<AtomicBool>::default());
        // It goes with its folder, however far this gets.
        let server = LineServer { folder, socket, closes: Arc::clone(&closes) };
        let listener = UnixListener::bind(&server.socket)?;
        restrict_file_to_owner(&server.socket)?;
        thread::Builder::new().name(name.to_owned()).spawn(move || {
            for asker in listener.incoming() {
                if closes.load(Ordering::SeqCst) {
                    return;
                }
                let (Ok(asker), answer) = (asker, Arc::clone(&answer)) else { continue };
                // One nobody has a thread for is hung up on.
                thread::Builder::new().spawn(move || serve(asker, &*answer).ok()).ok();
            }
        })?;
        Ok(server)
    }

    fn serve(stream: UnixStream, answer: &Answer) -> io::Result<()> {
        stream.set_read_timeout(Some(SAYS_WITHIN))?;
        stream.set_write_timeout(Some(SAYS_WITHIN))?;
        let mut line = String::new();
        BufReader::new((&stream).take(LONGEST)).read_line(&mut line)?;
        let Some(line) = line.strip_suffix('\n') else { return Ok(()) };
        let asker = Asker(stream);
        let said = answer(line, &asker);
        (&asker.0).write_all(format!("{said}\n").as_bytes())
    }

    /// Connects to `socket` and says nothing. A listener that is to close sees that.
    pub(super) fn knock(socket: &Path) -> bool {
        UnixStream::connect(socket).is_ok()
    }
}

#[cfg(not(unix))]
mod without {
    /// Nobody asks where there is no service.
    pub enum Asker {}

    impl Asker {
        pub fn is_gone(&self) -> bool {
            match *self {}
        }
    }
}

impl Drop for LineServer {
    fn drop(&mut self) {
        self.closes.store(true, std::sync::atomic::Ordering::SeqCst);
        #[cfg(unix)]
        unix::knock(&self.socket);
        std::fs::remove_dir_all(&self.folder).ok();
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::*;

    fn asks(socket: &Path, line: &str) -> String {
        let mut stream = UnixStream::connect(socket).unwrap();
        writeln!(stream, "{line}").unwrap();
        let mut said = String::new();
        BufReader::new(stream).read_line(&mut said).unwrap();
        said
    }

    #[test]
    fn a_line_is_answered_with_a_line_and_the_place_is_this_users_alone_and_gone_afterwards() {
        let server = LineServer::start("cp-line", |line, _| format!("heard {line}")).unwrap();
        let (socket, folder) = (server.socket().to_owned(), server.folder().to_owned());
        assert!(socket.to_str().unwrap().len() <= 103, "{socket:?}");
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&folder), mode(&socket)), (0o700, 0o600));
        assert_eq!((asks(&socket, "one"), asks(&socket, "two")), ("heard one\n".into(), "heard two\n".into()));
        assert!(LineServer::is_there(&socket));
        drop(server);
        assert!(!folder.exists() && !LineServer::is_there(&socket));
    }

    #[test]
    fn whoever_answers_knows_when_nobody_waits_any_more() {
        let (tell, told) = mpsc::channel();
        let server = LineServer::start("cp-line", move |_, asker| {
            let begin = asker.is_gone();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !asker.is_gone() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            tell.send((begin, asker.is_gone())).unwrap();
            String::new()
        })
        .unwrap();
        let mut stream = UnixStream::connect(server.socket()).unwrap();
        writeln!(stream, "asks").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        drop(stream);
        assert_eq!(told.recv_timeout(Duration::from_secs(6)), Ok((false, true)));
    }
}
