//! The Docker Engine of this computer, on its own socket: one connection for each request, and one that stays for
//! what a container reads and writes. No program of Docker's runs, and no file of its settings is read.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use codepuppy_extensions::container::DockerCall;

use crate::process::EndState;

/// The version of the interface everything here is written for.
const VERSION: &str = "/v1.44";
/// Links from a place Docker listens at to the socket itself.
const LONGEST_CHAIN: usize = 8;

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
}

impl DockerEngine {
    pub fn at(socket: PathBuf) -> Self {
        Self { socket }
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Whether anybody still listens there. What ran in a Docker that quit has ended with it.
    pub fn state(&self) -> EndState {
        #[cfg(unix)]
        return match std::os::unix::net::UnixStream::connect(&self.socket).map_err(|error| error.kind()) {
            Ok(_) => EndState::StillThere,
            Err(io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => EndState::Ended,
            Err(_) => EndState::Unknown,
        };
        #[cfg(not(unix))]
        EndState::Ended
    }

    /// Asks for `call`. It takes as long as Docker does, and ends once `goes_on` says no, which is asked again and
    /// again meanwhile; whether Docker still did it is unknown then.
    pub fn ask(&self, call: &DockerCall, goes_on: &dyn Fn() -> bool) -> io::Result<DockerAnswer> {
        #[cfg(unix)]
        return unix::ask(&self.socket, call, goes_on);
        #[cfg(not(unix))]
        {
            let _ = (call, goes_on);
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    /// The same for an answer that comes within `limit` or does not count.
    pub fn ask_within(&self, call: &DockerCall, limit: Duration) -> io::Result<DockerAnswer> {
        let until = std::time::Instant::now() + limit;
        self.ask(call, &|| std::time::Instant::now() < until)
    }

    /// Connects to what `container` reads and writes. Before it is started, so that nothing of it is lost.
    pub fn attach(&self, container: &str, goes_on: &dyn Fn() -> bool) -> io::Result<AttachedContainer> {
        #[cfg(unix)]
        return unix::attach(&self.socket, container, goes_on);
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
    use std::path::Path;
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

    fn connect(socket: &Path) -> io::Result<UnixStream> {
        let stream = UnixStream::connect(socket)?;
        stream.set_read_timeout(Some(ASKED_EVERY))?;
        stream.set_write_timeout(Some(TAKEN_WITHIN))?;
        Ok(stream)
    }

    fn send(stream: &mut UnixStream, call: &DockerCall, more: &str) -> io::Result<()> {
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

    pub(super) fn ask(socket: &Path, call: &DockerCall, goes_on: &dyn Fn() -> bool) -> io::Result<DockerAnswer> {
        let mut stream = connect(socket)?;
        send(&mut stream, call, "Connection: close\r\n")?;
        let (mut received, mut is_in_parts) = (Vec::new(), None);
        loop {
            let is_open = more(&mut stream, &mut received, goes_on)?;
            if is_in_parts.is_none() {
                is_in_parts = parse_head(&received).map_err(io::Error::other)?.map(|head| head.is_in_parts());
            }
            // The progress of an image comes in thousands of parts, which are taken apart once.
            if is_open && is_in_parts == Some(true) && !received.ends_with(LAST_PART) {
                continue;
            }
            if let Some(answer) = parse_response(&received, !is_open).map_err(io::Error::other)? {
                return Ok(DockerAnswer { status: answer.status, body: answer.body });
            }
        }
    }

    /// The two ends of a container. What it writes is read here.
    #[derive(Debug)]
    pub struct AttachedContainer {
        stream: UnixStream,
        output: BufReader<io::Chain<io::Cursor<Vec<u8>>, UnixStream>>,
    }

    /// Where a container reads.
    #[derive(Debug)]
    pub struct ContainerInput(UnixStream);

    pub(super) fn attach(socket: &Path, container: &str, goes_on: &dyn Fn() -> bool) -> io::Result<AttachedContainer> {
        let mut stream = connect(socket)?;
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
        Ok(AttachedContainer { stream, output })
    }

    impl AttachedContainer {
        pub fn input(&self) -> io::Result<ContainerInput> {
            self.stream.try_clone().map(ContainerInput)
        }

        /// Waits for what it writes next. `None` once it writes nothing more.
        pub fn read(&mut self) -> io::Result<Option<ContainerOutput>> {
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
