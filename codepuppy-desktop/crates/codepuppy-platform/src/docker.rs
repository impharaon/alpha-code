//! The Docker Engine of this computer, on its own socket: one connection for each request, and one that stays for
//! what a container reads and writes. No program of Docker's runs, and no file of its settings is read.

use std::cell::Cell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use codepuppy_extensions::container::{DockerCall, Made, made, remove};

use crate::process::EndState;
#[cfg(unix)]
use crate::process::{ProcessBirth, listener_of, process_birth};

/// The version of the interface everything here is written for.
const VERSION: &str = "/v1.44";
/// Links from a place Docker listens at to the socket itself.
const LONGEST_CHAIN: usize = 8;
/// How long Docker says nothing to a request before it is asked [whether it says anything at all](DockerEngine::waits).
const PATIENCE: Duration = Duration::from_secs(120);
/// How long it may take to say what is there and to take one thing away. It is asked for that again.
const TAKES_AWAY_WITHIN: Duration = Duration::from_secs(10);
/// How long it may take to say that it is there.
const IS_THERE_WITHIN: Duration = Duration::from_secs(10);

/// Where Docker listens for the user whose home is `home`.
pub fn docker_places(home: &Path) -> Vec<PathBuf> {
    vec![PathBuf::from("/var/run/docker.sock"), home.join(".docker/run/docker.sock")]
}

/// The socket `place` leads to. `None` when there is none.
pub fn socket_at(place: &Path) -> Option<PathBuf> {
    let mut place = place.to_owned();
    for _ in 0..LONGEST_CHAIN {
        let kind = fs::symlink_metadata(&place).ok()?.file_type();
        if kind.is_symlink() {
            place = place.parent()?.join(fs::read_link(&place).ok()?);
            continue;
        }
        let real = fs::canonicalize(place.parent()?).ok()?.join(place.file_name()?);
        return is_socket(kind).then_some(real);
    }
    None
}

#[cfg(unix)]
fn is_socket(kind: fs::FileType) -> bool {
    std::os::unix::fs::FileTypeExt::is_socket(&kind)
}

#[cfg(not(unix))]
fn is_socket(_: fs::FileType) -> bool {
    false
}

/// What Docker answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockerAnswer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// The Docker that listens at one socket.
#[derive(Clone, Debug)]
pub struct DockerEngine {
    socket: PathBuf,
    patience: Duration,
    /// The process that listened there last, by its number and its birth.
    listener: Arc<Mutex<Option<(u32, u64)>>>,
    /// It was the one to end the last connection there was with it, before it had answered or while a container ran.
    has_hung_up: Arc<AtomicBool>,
    /// When it last left a request to make or change something without an answer.
    owes_since: Arc<Mutex<Option<Instant>>>,
}

impl DockerEngine {
    /// For how long Docker may still do what it was asked for and did not answer.
    pub const LATE_WITHIN: Duration = Duration::from_secs(60);

    pub fn at(socket: PathBuf) -> Self {
        Self {
            socket,
            patience: PATIENCE,
            listener: Arc::default(),
            has_hung_up: Arc::default(),
            owes_since: Arc::default(),
        }
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Whether it still runs. What ran in a Docker that quit has ended with it: nobody listens there any more, and it hung
    /// up before that or its process is gone. Otherwise it may only be out of reach.
    pub fn state(&self) -> EndState {
        #[cfg(unix)]
        return match self.connect().map_err(|error| error.kind()) {
            Ok(_) => EndState::StillThere,
            Err(io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) if self.has_quit() => EndState::Ended,
            Err(_) => EndState::Unknown,
        };
        #[cfg(not(unix))]
        EndState::Ended
    }

    #[cfg(unix)]
    fn has_quit(&self) -> bool {
        let is_gone = |(process, born)| match process_birth(process) {
            ProcessBirth::Ended => true,
            ProcessBirth::Running(now) => now != born,
            ProcessBirth::Unknown => false,
        };
        self.has_hung_up.load(Ordering::SeqCst)
            || self.listener.lock().unwrap_or_else(PoisonError::into_inner).is_some_and(is_gone)
    }

    #[cfg(unix)]
    fn connect(&self) -> io::Result<std::os::unix::net::UnixStream> {
        let stream = std::os::unix::net::UnixStream::connect(&self.socket)?;
        if let Some(process) = listener_of(&stream)
            && let ProcessBirth::Running(born) = process_birth(process)
        {
            *self.listener.lock().unwrap_or_else(PoisonError::into_inner) = Some((process, born));
        }
        Ok(stream)
    }

    /// Asks for `call`. It takes as long as Docker does, and ends once that [says nothing at all](Self::waits) or `goes_on`
    /// says no, which is asked again and again meanwhile; whether Docker still did it is unknown then. An image is fetched
    /// for as long as `goes_on` says.
    pub fn ask(&self, call: &DockerCall, goes_on: &dyn Fn() -> bool) -> io::Result<DockerAnswer> {
        let waits = self.waits(goes_on);
        let goes_on = || if call.is_fetch() { goes_on() } else { waits() };
        #[cfg(unix)]
        {
            let answered = self.heard(self.connect().and_then(|stream| unix::ask(stream, call, &goes_on)));
            if answered.is_err() && call.method == "POST" {
                *self.owes_since.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
            }
            answered
        }
        #[cfg(not(unix))]
        {
            let _ = goes_on;
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    /// Whether an answer is waited for on, while `goes_on` says so. How long it takes decides nothing: where none came
    /// [for long](PATIENCE), Docker is asked something small on another connection. One that answers that is slow, and is
    /// waited for as long again; one that does not says nothing any more.
    fn waits<'a>(&'a self, goes_on: &'a dyn Fn() -> bool) -> impl Fn() -> bool + 'a {
        let until = Cell::new(Some(Instant::now() + self.patience));
        move || {
            let Some(at) = until.get().filter(|_| goes_on()) else { return false };
            if Instant::now() >= at {
                // The answer may have come meanwhile, so it is looked for once more in any case.
                until.set(self.is_there(goes_on).then(|| Instant::now() + self.patience));
            }
            true
        }
    }

    /// Whether it says anything, while `goes_on` says so.
    fn is_there(&self, goes_on: &dyn Fn() -> bool) -> bool {
        // No longer than the patience with this request itself, which asks nothing more for that reason.
        let until = Instant::now() + self.patience.min(IS_THERE_WITHIN);
        self.ask(&DockerCall::ping(), &|| goes_on() && Instant::now() < until).is_ok()
    }

    /// Notes of `said` whether Docker hung up.
    #[cfg(unix)]
    fn heard<T>(&self, said: io::Result<T>) -> io::Result<T> {
        use io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, NotConnected, UnexpectedEof};

        let ends =
            |kind| matches!(kind, UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe | NotConnected);
        match said.as_ref().map_err(io::Error::kind) {
            Ok(_) => self.has_hung_up.store(false, Ordering::SeqCst),
            Err(kind) if ends(kind) => self.has_hung_up.store(true, Ordering::SeqCst),
            Err(_) => {}
        }
        said
    }

    /// The same for an answer that comes within `limit` or does not count.
    pub fn ask_within(&self, call: &DockerCall, limit: Duration) -> io::Result<DockerAnswer> {
        let until = Instant::now() + limit;
        self.ask(call, &|| Instant::now() < until)
    }

    /// Takes away what `chosen` picks of what the answers to `asked` list, for as long as `goes_on` says so. The first says
    /// whether nothing of that runs any more: it is gone, or Docker is. The second is [`EndState::Ended`] once nothing of
    /// it is there and nothing more comes, which [may take a while](Self::LATE_WITHIN) after a request that Docker did not
    /// answer.
    pub fn take_away(
        &self,
        asked: &[DockerCall; 2],
        chosen: impl FnOnce(Vec<Made>) -> Vec<Made>,
        goes_on: &dyn Fn() -> bool,
    ) -> (bool, EndState) {
        // As it was before anybody looked.
        let owes_since = *self.owes_since.lock().unwrap_or_else(PoisonError::into_inner);
        let more_may_come = owes_since.is_some_and(|since| since.elapsed() < Self::LATE_WITHIN);
        if !self.has_taken_away(asked, chosen, goes_on) {
            return (self.state() == EndState::Ended, EndState::StillThere);
        }
        (true, if more_may_come { EndState::Unknown } else { EndState::Ended })
    }

    /// `false` when Docker did not say or do it all in time.
    fn has_taken_away(
        &self,
        asked: &[DockerCall; 2],
        chosen: impl FnOnce(Vec<Made>) -> Vec<Made>,
        goes_on: &dyn Fn() -> bool,
    ) -> bool {
        let ask = |call: &DockerCall| {
            let until = Instant::now() + TAKES_AWAY_WITHIN;
            goes_on().then(|| self.ask(call, &|| goes_on() && Instant::now() < until).ok()).flatten()
        };
        let [Some(containers), Some(networks)] = asked.each_ref().map(ask) else { return false };
        let Some(made) = made(&containers.body, &networks.body) else { return false };
        let is_gone = |call: DockerCall| ask(&call).is_some_and(|said| matches!(said.status, 200 | 204 | 404));
        // All are tried, also behind one that did not go.
        remove(chosen(made)).into_iter().map(is_gone).filter(|is_gone| !is_gone).count() == 0
    }

    /// Connects to what `container` reads and writes. Before it is started, so that nothing of it is lost.
    pub fn attach(&self, container: &str, goes_on: &dyn Fn() -> bool) -> io::Result<AttachedContainer> {
        let goes_on = self.waits(goes_on);
        #[cfg(unix)]
        return self
            .heard(self.connect().and_then(|stream| unix::attach(stream, container, &goes_on, &self.has_hung_up)));
        #[cfg(not(unix))]
        {
            let _ = (container, goes_on);
            Err(io::ErrorKind::Unsupported.into())
        }
    }
}

/// What a container wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContainerOutput {
    /// Among them what of its lines ends in the next one.
    Out(Vec<u8>),
    Errors(Vec<u8>),
}

#[cfg(unix)]
pub use unix::{AttachedContainer, ContainerInput};
#[cfg(not(unix))]
pub use without::{AttachedContainer, ContainerInput};

#[cfg(unix)]
mod unix {
    use std::io::{self, BufReader, ErrorKind, Read, Write};
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use codepuppy_extensions::container::DockerCall;

    use super::{ContainerOutput, DockerAnswer, VERSION};
    use crate::network::http::{MAX_HEAD_BYTES, parse_head, parse_response};

    /// How often whoever waits is asked whether they still do.
    const ASKED_EVERY: Duration = Duration::from_millis(100);
    /// How long Docker may take in what it is sent.
    const TAKEN_WITHIN: Duration = Duration::from_secs(10);
    /// More than any answer comes to: a list of what this app made, or the progress of one image.
    const LONGEST: usize = 64 * 1024 * 1024;
    const LAST_PART: &[u8] = b"0\r\n\r\n";
    /// In front of everything a container writes: which of the two it is, and how long.
    const FRAME_HEAD: usize = 8;

    fn send(stream: &mut UnixStream, call: &DockerCall, more: &str) -> io::Result<()> {
        stream.set_read_timeout(Some(ASKED_EVERY))?;
        stream.set_write_timeout(Some(TAKEN_WITHIN))?;
        let body = call.body.as_ref().map(|body| body.to_string().into_bytes()).unwrap_or_default();
        let kind = if body.is_empty() { "" } else { "Content-Type: application/json\r\n" };
        let DockerCall { method, path, .. } = call;
        let length = body.len();
        let head = format!(
            "{method} {VERSION}{path} HTTP/1.1\r\nHost: docker\r\n{more}{kind}Content-Length: {length}\r\n\r\n"
        );
        stream.write_all(&[head.into_bytes(), body].concat())
    }

    /// Reads on into `received`. `false` at the end.
    fn more(stream: &mut UnixStream, received: &mut Vec<u8>, goes_on: &dyn Fn() -> bool) -> io::Result<bool> {
        let mut chunk = [0; 16 * 1024];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => return Ok(false),
                Ok(read) => {
                    received.extend_from_slice(&chunk[..read]);
                    return if received.len() > LONGEST { Err(ErrorKind::FileTooLarge.into()) } else { Ok(true) };
                }
                Err(error) => match error.kind() {
                    ErrorKind::Interrupted => {}
                    ErrorKind::WouldBlock | ErrorKind::TimedOut if goes_on() => {}
                    ErrorKind::WouldBlock => return Err(ErrorKind::TimedOut.into()),
                    _ => return Err(error),
                },
            }
        }
    }

    pub(super) fn ask(
        mut stream: UnixStream,
        call: &DockerCall,
        goes_on: &dyn Fn() -> bool,
    ) -> io::Result<DockerAnswer> {
        send(&mut stream, call, "Connection: close\r\n")?;
        let (mut received, mut is_in_parts) = (Vec::new(), None);
        loop {
            let is_open = more(&mut stream, &mut received, goes_on)?;
            let broken = |why| io::Error::new(if is_open { ErrorKind::Other } else { ErrorKind::UnexpectedEof }, why);
            if is_in_parts.is_none() {
                is_in_parts = parse_head(&received).map_err(broken)?.map(|head| head.is_in_parts());
            }
            // The progress of an image comes in thousands of parts, which are taken apart once.
            if is_open && is_in_parts == Some(true) && !received.ends_with(LAST_PART) {
                continue;
            }
            if let Some(answer) = parse_response(&received, !is_open).map_err(broken)? {
                return Ok(DockerAnswer { status: answer.status, body: answer.body });
            }
        }
    }

    /// The two ends of a container. What it writes is read here.
    #[derive(Debug)]
    pub struct AttachedContainer {
        stream: UnixStream,
        output: BufReader<io::Chain<io::Cursor<Vec<u8>>, UnixStream>>,
        is_cut: Arc<AtomicBool>,
        has_hung_up: Arc<AtomicBool>,
    }

    /// Where a container reads, and whether it was cut here.
    #[derive(Debug)]
    pub struct ContainerInput(UnixStream, Arc<AtomicBool>);

    pub(super) fn attach(
        mut stream: UnixStream,
        container: &str,
        goes_on: &dyn Fn() -> bool,
        has_hung_up: &Arc<AtomicBool>,
    ) -> io::Result<AttachedContainer> {
        send(&mut stream, &DockerCall::attach(container), "Connection: Upgrade\r\nUpgrade: tcp\r\n")?;
        let mut received = Vec::new();
        let head = loop {
            let is_open = more(&mut stream, &mut received, goes_on)?;
            match parse_head(&received).map_err(io::Error::other)? {
                Some(head) => break head,
                None if !is_open || received.len() > MAX_HEAD_BYTES => return Err(ErrorKind::UnexpectedEof.into()),
                None => {}
            }
        };
        if !matches!(head.status, 101 | 200) {
            return Err(io::Error::other(format!("attach: {}", head.status)));
        }
        // It says nothing for as long as it has nothing to say, and takes in what it is sent when it gets to it.
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        let early = io::Cursor::new(received.split_off(head.body_start));
        let output = BufReader::new(early.chain(stream.try_clone()?));
        Ok(AttachedContainer { stream, output, is_cut: Arc::default(), has_hung_up: Arc::clone(has_hung_up) })
    }

    impl AttachedContainer {
        pub fn input(&self) -> io::Result<ContainerInput> {
            Ok(ContainerInput(self.stream.try_clone()?, Arc::clone(&self.is_cut)))
        }

        /// Waits for what it writes next. `None` once it writes nothing more.
        pub fn read(&mut self) -> io::Result<Option<ContainerOutput>> {
            let read = self.next();
            if !matches!(read, Ok(Some(_))) && !self.is_cut.load(Ordering::SeqCst) {
                self.has_hung_up.store(true, Ordering::SeqCst);
            }
            read
        }

        fn next(&mut self) -> io::Result<Option<ContainerOutput>> {
            loop {
                let mut head = [0; FRAME_HEAD];
                match self.output.read_exact(&mut head) {
                    Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Ok(None),
                    read => read?,
                }
                let [kind, _, _, _, length @ ..] = head;
                let length = u64::from(u32::from_be_bytes(length));
                let mut written = Vec::new();
                // Read as it comes: a length alone keeps no memory.
                (&mut self.output).take(length).read_to_end(&mut written)?;
                match kind {
                    1 => return Ok(Some(ContainerOutput::Out(written))),
                    2 => return Ok(Some(ContainerOutput::Errors(written))),
                    _ => {}
                }
            }
        }
    }

    impl ContainerInput {
        pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
            self.0.write_all(bytes)
        }

        /// It hears that nothing more comes. What it still writes is read.
        pub fn finish(&self) {
            self.0.shutdown(Shutdown::Write).ok();
        }

        /// Whoever reads what it writes hears that it is over.
        pub fn cut(&self) {
            self.1.store(true, Ordering::SeqCst);
            self.0.shutdown(Shutdown::Both).ok();
        }
    }
}

#[cfg(not(unix))]
mod without {
    use std::io;

    use super::ContainerOutput;

    #[derive(Debug)]
    pub struct AttachedContainer(std::convert::Infallible);

    #[derive(Debug)]
    pub struct ContainerInput(std::convert::Infallible);

    impl AttachedContainer {
        pub fn input(&self) -> io::Result<ContainerInput> {
            match self.0 {}
        }

        pub fn read(&mut self) -> io::Result<Option<ContainerOutput>> {
            match self.0 {}
        }
    }

    impl ContainerInput {
        pub fn write(&mut self, _: &[u8]) -> io::Result<()> {
            match self.0 {}
        }

        pub fn finish(&self) {
            match self.0 {}
        }

        pub fn cut(&self) {
            match self.0 {}
        }
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
