//! HTTP/1.1 framing: request bytes, the response head and a body reader shared by one-shot
//! answers and the event stream. Nothing here knows the engine's routes.

use std::collections::BTreeSet;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use codepuppy_platform::ManagedChild;

use super::NotSentReason;

/// Longest accepted response head, interim (1xx) heads included.
const MAX_HEAD_BYTES: u64 = 64 * 1024;
/// Longest accepted chunk-size line.
const MAX_CHUNK_LINE_BYTES: u64 = 4 * 1024;
/// How long an aborted exchange is given to unwind before the caller goes on without it.
const ABORT_UNWIND: Duration = Duration::from_millis(500);

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn malformed(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn timed_out() -> io::Error {
    io::Error::from(io::ErrorKind::TimedOut)
}

/// How long one read may take.
#[derive(Clone, Copy, Debug)]
pub(super) enum ReadLimit {
    /// The whole answer must be read by then.
    Until(Instant),
    /// A stream may stay silent this long.
    Idle(Duration),
    /// The answer comes when it does; only the end of the connection ends the wait for it.
    Unlimited,
}

/// Where response bytes come from.
pub(super) enum Source {
    Socket {
        socket: TcpStream,
        limit: ReadLimit,
    },
    /// The output of a tool that enforces its own deadlines.
    Pipe(Box<dyn Read + Send>),
}

impl Read for Source {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Pipe(pipe) => pipe.read(out),
            Self::Socket { socket, limit } => {
                let wait = match limit {
                    ReadLimit::Until(deadline) => Some(deadline.saturating_duration_since(Instant::now())),
                    ReadLimit::Idle(idle) => Some(*idle),
                    ReadLimit::Unlimited => None,
                };
                if wait.is_some_and(|wait| wait.is_zero()) {
                    return Err(timed_out());
                }
                socket.set_read_timeout(wait)?;
                socket.read(out).map_err(|error| match error.kind() {
                    io::ErrorKind::WouldBlock => timed_out(),
                    _ => error,
                })
            }
        }
    }
}

/// Writes all of `bytes` by `deadline`. The error carries whether any byte left.
pub(super) fn write_by(socket: &TcpStream, bytes: &[u8], deadline: Instant) -> Result<(), (bool, io::Error)> {
    let mut stream = socket;
    let mut written = 0;
    while let Some(rest) = bytes.get(written..).filter(|rest| !rest.is_empty()) {
        let wait = deadline.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            return Err((written > 0, timed_out()));
        }
        let sent = socket.set_write_timeout(Some(wait)).and_then(|()| stream.write(rest));
        match sent {
            Ok(0) => return Err((written > 0, io::Error::from(io::ErrorKind::WriteZero))),
            Ok(count) => written += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Err((written > 0, timed_out())),
            Err(error) => return Err((written > 0, error)),
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    /// Bytes left of a body of known length.
    Length(u64),
    /// Bytes left of the current chunk; `None` before the next size line.
    Chunked(Option<u64>),
    UntilClose,
    Done,
}

/// The status of a response and the body that follows it.
pub(super) struct ResponseReader {
    pub status: u16,
    input: BufReader<Source>,
    framing: Framing,
}

impl ResponseReader {
    /// Reads the head, skipping interim (1xx) heads.
    pub fn open(source: Source) -> io::Result<Self> {
        // A tool that speaks HTTP for us has already removed the transfer framing.
        let unframed = matches!(source, Source::Pipe(_));
        let mut input = BufReader::new(source);
        let mut budget = MAX_HEAD_BYTES;
        loop {
            let (status, framing) = read_head(&mut input, &mut budget)?;
            if (100..200).contains(&status) {
                continue;
            }
            let framing = match framing {
                _ if status == 204 || status == 304 => Framing::Done,
                _ if unframed => Framing::UntilClose,
                framing => framing,
            };
            return Ok(Self { status, input, framing });
        }
    }

    /// Changes how long the following reads may wait.
    pub fn set_limit(&mut self, next: ReadLimit) {
        if let Source::Socket { limit, .. } = self.input.get_mut() {
            *limit = next;
        }
    }

    /// Reads some body bytes; 0 once the body is complete. A body cut short is an error.
    pub fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.framing {
                Framing::Done => return Ok(0),
                Framing::UntilClose => return self.input.read(out),
                Framing::Length(0) => self.framing = Framing::Done,
                Framing::Length(left) => {
                    let count = read_some(&mut self.input, out, left)?;
                    self.framing = Framing::Length(left - count as u64);
                    return Ok(count);
                }
                Framing::Chunked(None) => match read_chunk_size(&mut self.input)? {
                    0 => {
                        while !read_line(&mut self.input, MAX_CHUNK_LINE_BYTES)?.is_empty() {}
                        self.framing = Framing::Done;
                    }
                    size => self.framing = Framing::Chunked(Some(size)),
                },
                Framing::Chunked(Some(0)) => {
                    if !read_line(&mut self.input, MAX_CHUNK_LINE_BYTES)?.is_empty() {
                        return Err(malformed("chunk does not end where its size says"));
                    }
                    self.framing = Framing::Chunked(None);
                }
                Framing::Chunked(Some(left)) => {
                    let count = read_some(&mut self.input, out, left)?;
                    self.framing = Framing::Chunked(Some(left - count as u64));
                    return Ok(count);
                }
            }
        }
    }

    /// Reads the rest of the body, which may hold at most `cap` bytes.
    pub fn read_to_end(&mut self, cap: usize) -> io::Result<Vec<u8>> {
        let mut body = Vec::new();
        let mut buffer = vec![0; 32 * 1024];
        loop {
            let count = self.read(&mut buffer)?;
            if count == 0 {
                return Ok(body);
            }
            if body.len() + count > cap {
                return Err(malformed("response body exceeds the cap"));
            }
            body.extend_from_slice(buffer.get(..count).unwrap_or_default());
        }
    }
}

fn read_some(input: &mut BufReader<Source>, out: &mut [u8], left: u64) -> io::Result<usize> {
    let room = usize::try_from(left).unwrap_or(usize::MAX).min(out.len());
    match input.read(out.get_mut(..room).unwrap_or_default())? {
        0 => Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
        count => Ok(count),
    }
}

/// One line without its line ending; the connection ending inside it is an error.
fn read_line(input: &mut BufReader<Source>, limit: u64) -> io::Result<String> {
    let mut line = Vec::new();
    input.take(limit).read_until(b'\n', &mut line)?;
    if line.pop() != Some(b'\n') {
        let whole = line.len() as u64 + 1 >= limit;
        return Err(if whole { malformed("line too long") } else { io::Error::from(io::ErrorKind::UnexpectedEof) });
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    String::from_utf8(line).map_err(|_| malformed("line is not text"))
}

fn read_chunk_size(input: &mut BufReader<Source>) -> io::Result<u64> {
    let line = read_line(input, MAX_CHUNK_LINE_BYTES)?;
    let digits = line.split(';').next().unwrap_or_default().trim();
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(malformed("chunk size is not a number"));
    }
    u64::from_str_radix(digits, 16).map_err(|_| malformed("chunk size is out of range"))
}

fn read_head(input: &mut BufReader<Source>, budget: &mut u64) -> io::Result<(u16, Framing)> {
    let mut next = |input: &mut BufReader<Source>| {
        let line = read_line(input, *budget)?;
        *budget = budget.saturating_sub(line.len() as u64 + 2);
        Ok::<_, io::Error>(line)
    };
    let status_line = next(input)?;
    let mut words = status_line.split(' ');
    let status = match (words.next(), words.next().map(str::parse::<u16>)) {
        (Some(version), Some(Ok(status))) if version.starts_with("HTTP/") && (100..600).contains(&status) => status,
        _ => return Err(malformed("not an HTTP response")),
    };
    let mut length = None;
    let mut chunked = false;
    loop {
        let line = next(input)?;
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').ok_or(malformed("header without a colon"))?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            let parsed = value.parse::<u64>().map_err(|_| malformed("content length is not a number"))?;
            if length.is_some_and(|known| known != parsed) {
                return Err(malformed("conflicting content lengths"));
            }
            length = Some(parsed);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if !value.eq_ignore_ascii_case("chunked") {
                return Err(malformed("unknown transfer encoding"));
            }
            chunked = true;
        }
    }
    let framing = match (chunked, length) {
        (true, _) => Framing::Chunked(None),
        (false, Some(length)) => Framing::Length(length),
        (false, None) => Framing::UntilClose,
    };
    Ok((status, framing))
}

/// What ends an exchange from another thread.
pub(super) enum AbortHandle {
    Socket(TcpStream),
    Process(Arc<Mutex<ManagedChild>>),
}

impl AbortHandle {
    fn abort(&self) {
        match self {
            // A reader blocked on the socket returns at once.
            Self::Socket(socket) => drop(socket.shutdown(Shutdown::Both)),
            Self::Process(child) => drop(lock(child).stop(Duration::ZERO)),
        }
    }
}

struct OpenExchange {
    id: u64,
    /// What it is ended by from outside; only one that lasts has a name.
    name: Option<String>,
    handle: Option<AbortHandle>,
}

#[derive(Default)]
struct ExchangeTable {
    closed: bool,
    aborting: bool,
    next: u64,
    open: Vec<OpenExchange>,
    /// The names of those that were ended before there was anything to abort.
    ended: BTreeSet<String>,
}

/// The exchanges in progress on one connection, so stopping it is bounded: it refuses new ones,
/// waits for the open ones and then ends the rest.
#[derive(Default)]
pub(crate) struct Exchanges {
    table: Mutex<ExchangeTable>,
    changed: Condvar,
}

impl Exchanges {
    /// Registers an exchange before it does anything; `None` once closed.
    pub(super) fn begin(self: &Arc<Self>) -> Option<ExchangeTicket> {
        self.begin_named(None).ok()
    }

    /// [`Self::begin`] for one that lasts as `name`, unless it was ended already.
    pub(super) fn begin_named(self: &Arc<Self>, name: Option<&str>) -> Result<ExchangeTicket, NotSentReason> {
        let mut table = lock(&self.table);
        if table.closed {
            return Err(NotSentReason::Closed);
        }
        if name.is_some_and(|name| table.ended.remove(name)) {
            return Err(NotSentReason::Ended);
        }
        table.next += 1;
        let id = table.next;
        table.open.push(OpenExchange { id, name: name.map(str::to_owned), handle: None });
        Ok(ExchangeTicket { owner: Arc::clone(self), id })
    }

    /// Ends the exchange that lasts as `name`, or keeps it from beginning.
    pub(super) fn end(&self, name: &str) {
        let mut table = lock(&self.table);
        let open = table.open.iter_mut().find(|open| open.name.as_deref() == Some(name));
        let handle = open.and_then(|open| open.handle.take());
        if handle.is_none() {
            table.ended.insert(name.to_owned());
        }
        drop(table);
        handle.iter().for_each(AbortHandle::abort);
    }

    /// How many exchanges were registered so far, the ended ones included.
    pub(crate) fn begun(&self) -> u64 {
        lock(&self.table).next
    }

    /// Refuses new exchanges from now on.
    pub(crate) fn close(&self) {
        lock(&self.table).closed = true;
    }

    /// Closes, waits up to `grace` for the open exchanges and ends the rest. One that lasts is ended at once, for
    /// no grace says when it would be over. Returns how many were ended before their answer.
    pub(crate) fn drain(&self, grace: Duration) -> usize {
        let deadline = Instant::now() + grace;
        let mut table = lock(&self.table);
        table.closed = true;
        let lasting = table.open.iter_mut().filter(|open| open.name.is_some());
        let lasting: Vec<_> = lasting.filter_map(|open| Some((open.id, open.handle.take()?))).collect();
        drop(table);
        lasting.iter().for_each(|(_, handle)| handle.abort());
        let mut table = self.wait_empty(lock(&self.table), deadline);
        let is_new = |open: &&OpenExchange| lasting.iter().all(|(id, _)| *id != open.id);
        let cut = lasting.len() + table.open.iter().filter(is_new).count();
        if !table.open.is_empty() {
            table.aborting = true;
            let handles: Vec<_> = table.open.iter_mut().filter_map(|open| open.handle.take()).collect();
            drop(table);
            handles.iter().for_each(AbortHandle::abort);
            drop(self.wait_empty(lock(&self.table), Instant::now() + ABORT_UNWIND));
        }
        cut
    }

    fn wait_empty<'a>(
        &self,
        mut table: MutexGuard<'a, ExchangeTable>,
        deadline: Instant,
    ) -> MutexGuard<'a, ExchangeTable> {
        while !table.open.is_empty() {
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                break;
            }
            table = self.changed.wait_timeout(table, wait).unwrap_or_else(PoisonError::into_inner).0;
        }
        table
    }
}

/// One registered exchange; dropping it ends the registration.
pub(super) struct ExchangeTicket {
    owner: Arc<Exchanges>,
    id: u64,
}

impl ExchangeTicket {
    /// Makes the exchange abortable. An exchange already being aborted ends at once.
    pub fn attach(&self, handle: AbortHandle) {
        let mut table = lock(&self.owner.table);
        let ExchangeTable { aborting, open, ended, .. } = &mut *table;
        let Some(open) = open.iter_mut().find(|open| open.id == self.id) else { return };
        if *aborting || open.name.as_ref().is_some_and(|name| ended.contains(name)) {
            drop(table);
            handle.abort();
        } else {
            open.handle = Some(handle);
        }
    }
}

impl Drop for ExchangeTicket {
    fn drop(&mut self) {
        let mut table = lock(&self.owner.table);
        let ended = table.open.iter().position(|open| open.id == self.id).map(|at| table.open.swap_remove(at));
        if let Some(name) = ended.as_ref().and_then(|ended| ended.name.as_ref()) {
            table.ended.remove(name);
        }
        drop(table);
        self.owner.changed.notify_all();
        // Outside the lock: a tool still running is ended here.
        drop(ended);
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub(crate) fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let word = group.iter().fold(0_u32, |word, byte| word << 8 | u32::from(*byte)) << (8 * (3 - group.len()));
        for index in 0..4 {
            let sextet = (word >> (18 - 6 * index) & 0x3f) as usize;
            out.push(if index <= group.len() { char::from(BASE64[sextet]) } else { '=' });
        }
    }
    out
}

/// Percent-encodes everything but the unreserved characters.
pub(crate) fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
