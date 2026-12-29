//! The way to a proxy that wants TLS of whoever comes to it (`https://proxy.example:443`). macOS makes it
//! (`Network.framework`), so it trusts what this computer trusts: also the certificates a company put there.
//!
//! Everything else here speaks over sockets, so it gets the near end of a pair. What goes in there two threads carry
//! through the encrypted connection, and back. When the near end is gone the connection is ended, and when the proxy ends
//! it the near end comes to its end as well.
//!
//! This module uses `unsafe`: the framework has no other interface. Three rules hold for all of it.
//! - **Ownership.** What `create` and `copy` return is owned and released once, by [`Owned`]. What a block is told is
//!   somebody else's and not kept.
//! - **Threads.** The objects of the framework may be used on any thread. A block runs on the queue of its connection, so it
//!   only hands on what it was told and never waits.
//! - **Blocks.** Each has the arguments its declaration names, and the framework copies it before the call returns.
#![allow(unsafe_code)]

use std::ffi::{CString, c_char, c_int, c_void};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use rune_objc::{AnyObject, RcBlock};

use super::DialFailure;

/// How much is carried at a time.
const PART: usize = 64 * 1024;
/// How often it is looked whether anybody is left at the near end while something is waited for.
const LOOKS_EVERY: Duration = Duration::from_secs(1);

type Object = *mut AnyObject;

/// `nw_connection_state_t`.
const WAITING: c_int = 1;
const READY: c_int = 3;
const FAILED: c_int = 4;
const CANCELLED: c_int = 5;
/// `nw_error_domain_t`.
const OF_TLS: c_int = 3;

#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
    static _nw_parameters_configure_protocol_default_configuration: Object;
    static _nw_content_context_default_message: Object;
    static _nw_content_context_final_send: Object;
    fn nw_endpoint_create_host(name: *const c_char, port: *const c_char) -> Object;
    fn nw_parameters_create_secure_tcp(tls: Object, tcp: Object) -> Object;
    fn nw_parameters_set_prefer_no_proxy(parameters: Object, is_preferred: bool);
    fn nw_tls_copy_sec_protocol_options(options: Object) -> Object;
    fn nw_connection_create(endpoint: Object, parameters: Object) -> Object;
    fn nw_connection_set_queue(connection: Object, queue: Object);
    fn nw_connection_set_state_changed_handler(connection: Object, handler: Object);
    fn nw_connection_start(connection: Object);
    fn nw_connection_send(connection: Object, content: Object, context: Object, is_complete: bool, completion: Object);
    fn nw_connection_receive(connection: Object, minimum: u32, maximum: u32, completion: Object);
    fn nw_connection_cancel(connection: Object);
    fn nw_error_get_error_domain(error: Object) -> c_int;
    fn nw_error_get_error_code(error: Object) -> c_int;
    fn nw_release(object: Object);
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn sec_protocol_options_set_tls_server_name(options: Object, name: *const c_char);
    fn sec_release(object: Object);
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, kind: Object) -> Object;
    fn dispatch_data_create(bytes: *const c_void, count: usize, queue: Object, destructor: Object) -> Object;
    fn dispatch_data_create_map(data: Object, bytes: *mut *const c_void, count: *mut usize) -> Object;
    fn dispatch_release(object: Object);
}

/// An object of the system that is released once.
struct Owned(Object, unsafe extern "C" fn(Object));

impl Owned {
    /// `None` for what could not be made.
    fn new(object: Object, release: unsafe extern "C" fn(Object)) -> Option<Self> {
        (!object.is_null()).then_some(Self(object, release))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: `new` took what a `create` or `copy` returned, with the release of its kind, and nobody else has it.
        unsafe { (self.1)(self.0) }
    }
}

/// An encrypted connection to a proxy. It ends when this is dropped.
struct Connection {
    itself: Owned,
    /// Its blocks run there one after the other.
    queue: Owned,
}

// SAFETY: a connection and its queue may be used and released on any thread, several at a time.
unsafe impl Send for Connection {}
// SAFETY: as above.
unsafe impl Sync for Connection {}

impl Drop for Connection {
    fn drop(&mut self) {
        self.end();
    }
}

/// What a connection said it is, and in which domain and with which code it broke.
type Said = (c_int, Option<(c_int, c_int)>);

/// What came of it: bytes, and whether they are the last.
type Received = (Vec<u8>, bool);

/// Connects to the proxy `name` at the first of `addresses` that answers, and returns the near end of a pair that leads
/// there. Without a certificate of that name which this computer trusts nothing is said to it.
pub(super) fn reach(name: &str, addresses: &[SocketAddr], until: Instant) -> Result<TcpStream, DialFailure> {
    let mut failure = DialFailure::ProxyUnreachable;
    for (index, address) in addresses.iter().enumerate() {
        let left = until.saturating_duration_since(Instant::now());
        let share = left / u32::try_from(addresses.len() - index).unwrap_or(u32::MAX);
        match Connection::open(name, address, share) {
            Ok(connection) => return carried(&Arc::new(connection)).ok_or(DialFailure::ProxyUnreachable),
            Err(failed) => failure = failed,
        }
    }
    Err(failure)
}

impl Connection {
    fn open(name: &str, address: &SocketAddr, within: Duration) -> Result<Self, DialFailure> {
        let (connection, said) = Self::begun(name, address).ok_or(DialFailure::ProxyUnreachable)?;
        let until = Instant::now() + within;
        loop {
            match said.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok((READY, _)) => return Ok(connection),
                Ok((_, Some((OF_TLS, code)))) if is_of_the_certificate(code) => {
                    return Err(DialFailure::ProxyUntrusted);
                }
                Ok((_, Some((OF_TLS, _)))) => return Err(DialFailure::ProxyRefused),
                // One that waits would try again whenever the network changes.
                Ok((WAITING | FAILED | CANCELLED, _)) => return Err(DialFailure::ProxyUnreachable),
                Ok(_) => {}
                Err(_) => return Err(DialFailure::TimedOut),
            }
        }
    }

    /// Begins to connect, and what comes of it. `None` when the system cannot even begin.
    fn begun(name: &str, address: &SocketAddr) -> Option<(Self, mpsc::Receiver<Said>)> {
        let text = |text: String| CString::new(text).ok();
        let (host, port) = (text(address.ip().to_string())?, text(address.port().to_string())?);
        // An address is what the certificate has to be for, and is no name.
        let name = name.parse::<std::net::IpAddr>().is_err().then(|| text(name.to_owned())).flatten();
        // SAFETY: a queue without a label or a kind runs one block after the other.
        let queue =
            Owned::new(unsafe { dispatch_queue_create(std::ptr::null(), std::ptr::null_mut()) }, dispatch_release)?;
        #[cfg(test)]
        let (trusted, at) = (tests::trusted_here(), queue.0);
        let secured = RcBlock::<dyn Fn(Object)>::new(move |options: Object| {
            // SAFETY: called with the TLS options of the connection that is being made, before the function it was given to
            // returns.
            let Some(options) = Owned::new(unsafe { nw_tls_copy_sec_protocol_options(options) }, sec_release) else {
                return;
            };
            if let Some(name) = &name {
                // SAFETY: the options are alive, and the name is copied.
                unsafe { sec_protocol_options_set_tls_server_name(options.0, name.as_ptr()) }
            }
            #[cfg(test)]
            if let Some(certificate) = &trusted {
                tests::trust(options.0, certificate.clone(), at);
            }
        });
        // SAFETY: both strings end with a 0 and are copied; `secured` has the one argument of
        // `nw_parameters_configure_protocol_block_t`, as the constant of the framework has.
        let (endpoint, parameters) = unsafe {
            (
                Owned::new(nw_endpoint_create_host(host.as_ptr(), port.as_ptr()), nw_release)?,
                Owned::new(
                    nw_parameters_create_secure_tcp(
                        secured.as_ptr().cast(),
                        _nw_parameters_configure_protocol_default_configuration,
                    ),
                    nw_release,
                )?,
            )
        };
        // SAFETY: both are alive, and the connection keeps what it needs of them. This is the way to the proxy itself, so
        // it is not looked for in the settings that name it.
        let itself = unsafe {
            nw_parameters_set_prefer_no_proxy(parameters.0, true);
            Owned::new(nw_connection_create(endpoint.0, parameters.0), nw_release)?
        };
        let connection = Self { itself, queue };
        let (say, said) = mpsc::channel::<Said>();
        let changed = RcBlock::<dyn Fn(c_int, Object)>::new(move |state: c_int, error: Object| {
            // SAFETY: `error` is null or an error that lives as long as this call.
            let broke = (!error.is_null())
                .then(|| unsafe { (nw_error_get_error_domain(error), nw_error_get_error_code(error)) });
            say.send((state, broke)).ok();
        });
        // SAFETY: the connection and its queue are alive, and `changed` has the two arguments of
        // `nw_connection_state_changed_handler_t`.
        unsafe {
            nw_connection_set_queue(connection.itself.0, connection.queue.0);
            nw_connection_set_state_changed_handler(connection.itself.0, changed.as_ptr().cast());
            nw_connection_start(connection.itself.0);
        }
        Some((connection, said))
    }

    /// Whatever still waits for it is told that it ended.
    fn end(&self) {
        // SAFETY: the connection is alive, and the framework keeps it and its blocks until everybody was told.
        unsafe { nw_connection_cancel(self.itself.0) }
    }

    /// Sends `bytes` said at the near end of `far`, or that nothing more comes. Returns whether that went out.
    fn send(&self, bytes: Option<&[u8]>, far: &UnixStream) -> bool {
        let (done, is_done) = mpsc::channel();
        let sent = RcBlock::<dyn Fn(Object)>::new(move |error: Object| {
            done.send(error.is_null()).ok();
        });
        let content = bytes.and_then(|bytes| {
            // SAFETY: without a destructor of its own the bytes are copied.
            let data = unsafe {
                dispatch_data_create(bytes.as_ptr().cast(), bytes.len(), std::ptr::null_mut(), std::ptr::null_mut())
            };
            Owned::new(data, dispatch_release)
        });
        if bytes.is_some() && content.is_none() {
            return false;
        }
        // SAFETY: the connection is alive and keeps the content, and `sent` has the one argument of
        // `nw_connection_send_completion_t`. The two contexts are constants of the framework.
        unsafe {
            let context =
                if bytes.is_some() { _nw_content_context_default_message } else { _nw_content_context_final_send };
            let content = content.as_ref().map_or(std::ptr::null_mut(), |content| content.0);
            nw_connection_send(self.itself.0, content, context, true, sent.as_ptr().cast());
        }
        drop(sent);
        self.waits_for(&is_done, far).unwrap_or(false)
    }

    /// Waits for `news`, which the connection is ended for once nobody has the near end of `far` any more. `None` when
    /// there will be none.
    fn waits_for<T>(&self, news: &mpsc::Receiver<T>, mut far: &UnixStream) -> Option<T> {
        loop {
            match news.recv_timeout(LOOKS_EVERY) {
                Ok(news) => return Some(news),
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                // Nothing is said by that, and it cannot be where the other end has gone.
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if far.write(&[]).is_err() {
                        self.end();
                    }
                }
            }
        }
    }

    /// Waits for what the proxy says next. `None` when the connection broke.
    fn receive(&self) -> Option<Received> {
        let (give, given) = mpsc::channel::<Option<Received>>();
        let received = RcBlock::<dyn Fn(Object, Object, bool, Object)>::new(
            move |content: Object, _context: Object, is_last: bool, error: Object| {
                let bytes = if content.is_null() { Vec::new() } else { bytes_of(content) };
                give.send((error.is_null() || !bytes.is_empty()).then_some((bytes, is_last))).ok();
            },
        );
        // SAFETY: the connection is alive, and `received` has the four arguments of `nw_connection_receive_completion_t`.
        unsafe {
            let at_most = u32::try_from(PART).unwrap_or(u32::MAX);
            nw_connection_receive(self.itself.0, 1, at_most, received.as_ptr().cast());
        }
        drop(received);
        given.recv().ok().flatten()
    }
}

/// Whether TLS broke because of the certificate the proxy showed (`SecureTransport.h`, `SecBase.h`): it is not trusted, is
/// for another name, or is not valid now.
const fn is_of_the_certificate(code: c_int) -> bool {
    matches!(code, -9807 | -9808 | -9815..=-9812 | -9843 | -67_999..=-67_000)
}

/// The bytes of a `dispatch_data_t`.
fn bytes_of(content: Object) -> Vec<u8> {
    let (mut bytes, mut count) = (std::ptr::null(), 0);
    // SAFETY: `content` lives as long as the block that was told it. The map is owned and has its bytes in one piece.
    let map =
        Owned::new(unsafe { dispatch_data_create_map(content, &raw mut bytes, &raw mut count) }, dispatch_release);
    match map {
        // SAFETY: the map is alive and has `count` bytes there.
        Some(_) if count > 0 => unsafe { std::slice::from_raw_parts(bytes.cast::<u8>(), count) }.to_vec(),
        _ => Vec::new(),
    }
}

/// The near end of a pair whose other end leads through `connection`, as long as anybody has either.
fn carried(connection: &Arc<Connection>) -> Option<TcpStream> {
    let (near, far) = UnixStream::pair().ok()?;
    let (up, down) = (Arc::clone(connection), Arc::clone(connection));
    let (far_down, near) = (far.try_clone().ok()?, TcpStream::from(OwnedFd::from(near)));
    let (ends, ended) = mpsc::channel::<()>();
    let downward = move || {
        bring(&down, &far_down);
        drop(ends);
    };
    let upward = move || {
        take(&up, &far);
        // Whoever has finished sending still receives the rest, for as long as they are there.
        up.waits_for(&ended, &far);
    };
    let begin = |name: &str| thread::Builder::new().name(name.to_owned());
    let both = begin("proxy-tls-down").spawn(downward).and_then(|_| begin("proxy-tls-up").spawn(upward));
    if both.is_err() {
        connection.end();
    }
    both.is_ok().then_some(near)
}

/// Takes what is said at the near end to the proxy, until that is all.
fn take(connection: &Connection, mut far: &UnixStream) {
    let mut part = vec![0; PART];
    while let Ok(count @ 1..) = far.read(&mut part) {
        if !connection.send(part.get(..count), far) {
            far.shutdown(Shutdown::Both).ok();
            return;
        }
    }
    connection.send(None, far);
}

/// Brings what the proxy says to the near end, until that is all.
fn bring(connection: &Connection, mut far: &UnixStream) {
    while let Some((bytes, is_last)) = connection.receive() {
        if far.write_all(&bytes).is_err() || is_last {
            break;
        }
    }
    far.shutdown(Shutdown::Write).ok();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::fs;
    use std::net::{Ipv4Addr, TcpListener};
    use std::path::{Path, PathBuf};
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

    use rune_objc::Block;
    use rune_objc::cf::{CFArrayCreate, CFDataCreate, CFRelease, kCFTypeArrayCallBacks};

    use super::super::upstream::test_proxies::{GREETING, LET_THROUGH};
    use super::super::upstream::through_for_tests as through;
    use super::*;
    use crate::crypto::decode_base64;

    const LONG: Duration = Duration::from_secs(20);

    // ── a certificate that is trusted here, and nowhere else ───────────────────────────────

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn sec_protocol_options_set_verify_block(options: Object, verify: Object, queue: Object);
        fn sec_trust_copy_ref(trust: Object) -> *mut c_void;
        fn SecCertificateCreateWithData(allocator: *const c_void, data: *const c_void) -> *mut c_void;
        fn SecTrustSetAnchorCertificates(trust: *mut c_void, anchors: *const c_void) -> i32;
        fn SecTrustEvaluateWithError(trust: *mut c_void, error: *mut *mut c_void) -> bool;
    }

    thread_local! {
        static TRUSTED: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
    }

    /// The certificate this thread has its connections trust, as a company puts it into the settings of its computers.
    pub(super) fn trusted_here() -> Option<Vec<u8>> {
        TRUSTED.with_borrow(Clone::clone)
    }

    /// Has the system judge the proxy of `options` as it always does, but with `certificate` as the only one it trusts.
    pub(super) fn trust(options: Object, certificate: Vec<u8>, queue: Object) {
        let judges = RcBlock::<dyn Fn(Object, Object, *mut Block<dyn Fn(bool)>)>::new(
            move |_: Object, shown: Object, say: *mut Block<dyn Fn(bool)>| {
                // SAFETY: `shown` lives as long as this call and `say` is called once in it. What is created here is
                // released here.
                unsafe {
                    let count = isize::try_from(certificate.len()).unwrap();
                    let data = CFDataCreate(std::ptr::null(), certificate.as_ptr(), count);
                    let mut trusted = SecCertificateCreateWithData(std::ptr::null(), data.cast()).cast_const();
                    assert!(!trusted.is_null());
                    let all =
                        CFArrayCreate(std::ptr::null(), (&raw mut trusted).cast(), 1, &raw const kCFTypeArrayCallBacks);
                    let shown = sec_trust_copy_ref(shown);
                    assert_eq!(SecTrustSetAnchorCertificates(shown, all.cast()), 0);
                    (*say).call((SecTrustEvaluateWithError(shown, std::ptr::null_mut()),));
                    for object in [data.cast(), trusted, all.cast(), shown.cast_const()] {
                        CFRelease(object.cast());
                    }
                }
            },
        );
        // SAFETY: the options and the queue are alive, and `judges` has the three arguments of `sec_protocol_verify_t`.
        unsafe { sec_protocol_options_set_verify_block(options, judges.as_ptr().cast(), queue) }
    }

    // ── a proxy that speaks TLS: the `openssl` of the system ───────────────────────────────

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("cp-proxy-tls-{name}-{}", std::process::id()));
            fs::remove_dir_all(&folder).ok();
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    fn openssl(folder: &Path) -> Command {
        let mut command = Command::new("/usr/bin/openssl");
        command.current_dir(folder).stderr(Stdio::null());
        command
    }

    /// Shows a certificate for `localhost` alone, made for this one test, and tells what it hears.
    struct EncryptedProxy {
        port: u16,
        certificate: Vec<u8>,
        serves: Child,
        says: Option<ChildStdin>,
        hears: Option<ChildStdout>,
        _folder: Folder,
    }

    impl EncryptedProxy {
        fn start(name: &str) -> Self {
            let folder = Folder::new(name);
            let settings = "[req]\ndistinguished_name = name\nx509_extensions = more\nprompt = no\n[name]\nCN = localhost\n\
                            [more]\nsubjectAltName = DNS:localhost\nextendedKeyUsage = serverAuth\n";
            fs::write(folder.0.join("settings"), settings).unwrap();
            let made = openssl(&folder.0)
                .args(["req", "-x509", "-newkey", "rsa:2048", "-sha256", "-nodes", "-days", "2"])
                .args(["-config", "settings", "-keyout", "key", "-out", "certificate"])
                .status();
            assert!(made.unwrap().success());
            let written = fs::read_to_string(folder.0.join("certificate")).unwrap();
            let certificate = written.lines().filter(|line| !line.starts_with("-----")).collect::<String>();
            let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
            let mut serves = openssl(&folder.0)
                .args(["s_server", "-quiet", "-cert", "certificate", "-key", "key", "-accept", &port.to_string()])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let until = Instant::now() + LONG;
            while TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err() {
                assert!(Instant::now() < until, "the stand-in does not listen");
                thread::yield_now();
            }
            let (says, hears) = (serves.stdin.take(), serves.stdout.take());
            Self { port, certificate: decode_base64(&certificate).unwrap(), serves, says, hears, _folder: folder }
        }

        /// The head of what it is asked for.
        fn asked(&mut self) -> String {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                assert_eq!(
                    self.hears.as_mut().unwrap().read(&mut byte).unwrap(),
                    1,
                    "{}",
                    String::from_utf8_lossy(&head)
                );
                head.push(byte[0]);
            }
            String::from_utf8(head).unwrap()
        }

        fn hears<const COUNT: usize>(&mut self) -> [u8; COUNT] {
            let mut heard = [0; COUNT];
            self.hears.as_mut().unwrap().read_exact(&mut heard).unwrap();
            heard
        }

        fn says(&mut self, bytes: &[u8]) {
            self.says.as_mut().unwrap().write_all(bytes).unwrap();
        }
    }

    impl Drop for EncryptedProxy {
        fn drop(&mut self) {
            self.serves.kill().ok();
            self.serves.wait().ok();
        }
    }

    /// What it becomes of a connection through the proxy `url`, on a thread that trusts `certificate`.
    fn dialled(
        url: String,
        certificate: Option<Vec<u8>>,
        within: Duration,
    ) -> thread::JoinHandle<Result<TcpStream, DialFailure>> {
        thread::spawn(move || {
            TRUSTED.set(certificate);
            through(&url, "git.invalid:443", Instant::now() + within)
        })
    }

    #[test]
    fn a_proxy_that_wants_tls_carries_a_connection_as_every_other() {
        let mut proxy = EncryptedProxy::start("carries");
        let url = format!("https://me:p%40ss@localhost:{}", proxy.port);
        let dialling = dialled(url, Some(proxy.certificate.clone()), LONG);
        let asked = proxy.asked();
        assert_eq!(
            asked,
            "CONNECT git.invalid:443 HTTP/1.1\r\nHost: git.invalid:443\r\nProxy-Authorization: Basic bWU6cEBzcw==\r\n\r\n"
        );
        // The destination's first words come with the answer of the proxy.
        proxy.says(&[LET_THROUGH, GREETING].concat());
        let mut stream = dialling.join().unwrap().unwrap();
        let mut greeting = [0; GREETING.len()];
        stream.read_exact(&mut greeting).unwrap();
        assert_eq!(&greeting, GREETING);
        stream.write_all(b"ping").unwrap();
        assert_eq!(proxy.hears(), *b"ping");

        // More than any buffer on the way holds, both ways at once.
        let much: Vec<u8> = (0..3_000_000_u32).map(|at| at.to_le_bytes()[0] ^ at.to_le_bytes()[1]).collect();
        let (mut writes, sent) = (stream.try_clone().unwrap(), much.clone());
        let writing = thread::spawn(move || writes.write_all(&sent).unwrap());
        let (mut says, said) = (proxy.says.take().unwrap(), much.clone());
        let saying = thread::spawn(move || {
            says.write_all(&said).unwrap();
            says
        });
        let mut hears = proxy.hears.take().unwrap();
        let count = much.len();
        let hearing = thread::spawn(move || {
            let mut heard = vec![0; count];
            hears.read_exact(&mut heard).unwrap();
            (heard, hears)
        });
        let mut read = vec![0; count];
        stream.read_exact(&mut read).unwrap();
        writing.join().unwrap();
        let _says = saying.join().unwrap();
        let (heard, _hears) = hearing.join().unwrap();
        assert!(read == much && heard == much, "nothing is lost, and nothing is another");

        // Whoever ends it here ends it there: the stand-in serves one after the other, and takes the next one now.
        drop(stream);
        let next = dialled(format!("https://localhost:{}", proxy.port), None, LONG);
        assert_eq!(next.join().unwrap().unwrap_err(), DialFailure::ProxyUntrusted);
    }

    /// Nothing is said to one whose certificate this computer does not trust, or that is for another name.
    #[test]
    fn a_proxy_whose_certificate_is_not_trusted_hears_nothing() {
        let mut proxy = EncryptedProxy::start("untrusted");
        for (host, certificate) in [("localhost", None), ("127.0.0.1", Some(proxy.certificate.clone()))] {
            let refused = dialled(format!("https://me:secret@{host}:{}", proxy.port), certificate, LONG);
            assert_eq!(refused.join().unwrap().unwrap_err(), DialFailure::ProxyUntrusted, "{host}");
        }
        let said = DialFailure::ProxyUntrusted.to_string();
        assert_eq!(said, "the network proxy set up on this computer shows a certificate that is not trusted here");
        proxy.serves.kill().unwrap();
        let mut heard = Vec::new();
        proxy.hears.take().unwrap().read_to_end(&mut heard).unwrap();
        assert_eq!(String::from_utf8_lossy(&heard), "");
    }

    #[test]
    fn a_proxy_that_does_not_let_through_or_speaks_no_tls_is_named_as_such() {
        for (answer, failure) in [
            (&b"HTTP/1.1 407 No\r\n\r\n"[..], DialFailure::ProxyLogin),
            (b"HTTP/1.1 403 No\r\n\r\n", DialFailure::ProxyRefused),
        ] {
            let mut proxy = EncryptedProxy::start(&format!("answers-{failure:?}"));
            let url = format!("https://localhost:{}", proxy.port);
            let dialling = dialled(url, Some(proxy.certificate.clone()), LONG);
            proxy.asked();
            proxy.says(answer);
            assert_eq!(dialling.join().unwrap().unwrap_err(), failure);
        }

        let plain = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let at = |listener: &TcpListener| format!("https://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let dialling = dialled(at(&plain), None, LONG);
        let (mut stream, _) = plain.accept().unwrap();
        stream.write_all(b"HTTP/1.1 400 No\r\n\r\n").unwrap();
        assert_eq!(dialling.join().unwrap().unwrap_err(), DialFailure::ProxyRefused);

        let silent = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let began = Instant::now();
        let dialling = dialled(at(&silent), None, Duration::from_millis(300));
        assert_eq!(dialling.join().unwrap().unwrap_err(), DialFailure::TimedOut);
        assert!(began.elapsed() < Duration::from_secs(5));
        let closed = at(&silent);
        drop(silent);
        assert_eq!(dialled(closed, None, LONG).join().unwrap().unwrap_err(), DialFailure::ProxyUnreachable);
    }

    /// A proxy may never answer that a connection ended. Nothing of it stays here all the same once nobody has it any more.
    #[test]
    fn a_connection_nobody_has_any_more_leaves_nothing_behind() {
        let mut proxy = EncryptedProxy::start("stopped");
        TRUSTED.set(Some(proxy.certificate.clone()));
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, proxy.port));
        for says_much in [false, true] {
            let connection = Arc::new(Connection::open("localhost", &address, LONG).unwrap());
            let left = Arc::downgrade(&connection);
            let mut near = carried(&connection).unwrap();
            drop(connection);
            near.write_all(b"ping").unwrap();
            assert_eq!(proxy.hears(), *b"ping");
            let stand_in = proxy.serves.id().to_string();
            let tell = |signal: &str| Command::new("/bin/kill").args([signal, &stand_in]).status().unwrap();
            assert!(tell("-STOP").success());
            if says_much {
                // Until it does not go on: the stand-in takes none of it.
                near.set_write_timeout(Some(Duration::from_millis(300))).unwrap();
                while near.write(&[7; PART]).is_ok() {}
            }
            assert!(left.strong_count() > 0);
            drop(near);
            let until = Instant::now() + LONG;
            while left.strong_count() > 0 {
                assert!(Instant::now() < until, "it is still there");
                thread::sleep(Duration::from_millis(20));
            }
            assert!(tell("-CONT").success());
        }
    }
}
