//! The door the helper of a delegated command knocks at (`package_manager.c`): a Mach service of macOS, whose
//! messages the kernel stamps with who sent them. Only our own helper is answered, unchanged and hardened, wherever
//! else the word it brings came from.
//!
//! This module calls the system by `unsafe`: Mach messages, the parents of a process and the signature of a running
//! program have no other interface. Three rules hold for all of it.
//! - **Shapes.** Each `repr(C)` type and constant is that of the macOS 13.3 SDK, and what is received is looked at
//!   only as far as the kernel says it wrote.
//! - **Ownership.** What a function named `Copy` or `Create` returns is released by [`Owned`]; a port is given back
//!   where [`ClaimService::stop`] ends its thread.
//! - **Threads.** Every function here may be called on any thread.
#![allow(unsafe_code)]

use std::ffi::{CString, c_char, c_int, c_long, c_void};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use codepuppy_contracts::primitives::Redacted;

use super::{Claim, Grant, Refusal};
use crate::fs_identity::canonical_path;
use crate::process::{ProcessBirth, process_birth};

type Port = u32;
type CfRef = *const c_void;

/// `mach_msg_header_t`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Header {
    bits: u32,
    size: u32,
    remote: Port,
    local: Port,
    voucher: Port,
    id: i32,
}

/// `pm_claim_message` of `package_manager_ipc.h`, with the audit trailer the kernel puts behind it.
#[repr(C)]
#[derive(Clone, Copy)]
struct ClaimMessage {
    header: Header,
    execution: [u8; 64],
    node: [u8; 64],
    proof: [u8; 65],
    trailer: AuditTrailer,
}

/// `mach_msg_audit_trailer_t`.
#[repr(C)]
#[derive(Clone, Copy)]
struct AuditTrailer {
    kind: u32,
    size: u32,
    sequence: u32,
    security: [u32; 2],
    audit: [u32; 8],
}

/// `pm_grant_message` of `package_manager_ipc.h`.
#[repr(C)]
struct GrantMessage {
    header: Header,
    kind: c_int,
    port: u32,
    authorization: [u8; 65],
}

const CLAIM_BYTES: u32 = 220;
const GRANT_BYTES: u32 = 100;
const _: () = assert!(size_of::<ClaimMessage>() == CLAIM_BYTES as usize + size_of::<AuditTrailer>());
const _: () = assert!(size_of::<GrantMessage>() == GRANT_BYTES as usize);

const DELEGATED: c_int = 1;
const FENCED: c_int = 2;
const UNAUTHORIZED: c_int = 3;
const INACTIVE: c_int = 4;
const CONSUMED: c_int = 5;

const KERN_SUCCESS: c_int = 0;
const MACH_SEND_MSG: c_int = 1;
const MACH_RCV_MSG: c_int = 2;
const MACH_SEND_TIMEOUT: c_int = 0x10;
/// `MACH_RCV_TRAILER_TYPE(MACH_MSG_TRAILER_FORMAT_0) | MACH_RCV_TRAILER_ELEMENTS(MACH_RCV_TRAILER_AUDIT)`.
const WITH_AUDIT_TRAILER: c_int = 3 << 24;
const MACH_MSGH_BITS_COMPLEX: u32 = 0x8000_0000;
const MOVE_SEND_ONCE: u32 = 18;
const MAKE_SEND: u32 = 20;
const RIGHT_RECEIVE: u32 = 1;
const TASK_AUDIT_TOKEN: u32 = 15;
/// Where an audit token has the process and the number of its image.
const AUDIT_PID: usize = 5;
const AUDIT_VERSION: usize = 7;

const PROC_PIDTBSDINFO: c_int = 3;
/// `struct proc_bsdinfo` in words of 32 bits, and which of them is the parent.
const BSD_INFO_WORDS: usize = 34;
const BSD_INFO_PARENT: usize = 4;
const RUSAGE_INFO_V0: c_int = 0;
/// `struct rusage_info_v0` in words of 64 bits, and which of them is the birth of the process.
const USAGE_WORDS: usize = 12;
const USAGE_START: usize = 10;
const PATH_BYTES: usize = 4096;

const STRICT_VALIDATE: u32 = 1 << 4;
const ALL_ARCHITECTURES: u32 = 1;
const SIGNING_INFORMATION: u32 = 1 << 1;
const HARDENED_RUNTIME: u32 = 0x10000;
const CF_NUMBER_SINT32: c_long = 3;

unsafe extern "C" {
    static mach_task_self_: Port;
    static bootstrap_port: Port;
    fn mach_msg(
        message: *mut Header,
        options: c_int,
        send_size: u32,
        receive_limit: u32,
        receive_name: Port,
        timeout: u32,
        notify: Port,
    ) -> c_int;
    fn mach_msg_destroy(message: *mut Header);
    fn mach_port_allocate(task: Port, right: u32, name: *mut Port) -> c_int;
    fn mach_port_insert_right(task: Port, name: Port, right: Port, kind: u32) -> c_int;
    fn mach_port_mod_refs(task: Port, name: Port, right: u32, delta: c_int) -> c_int;
    fn mach_port_deallocate(task: Port, name: Port) -> c_int;
    fn bootstrap_register(bootstrap: Port, name: *const c_char, service: Port) -> c_int;
    fn task_name_for_pid(task: Port, pid: c_int, name: *mut Port) -> c_int;
    fn task_info(task: Port, flavor: u32, info: *mut u32, count: *mut u32) -> c_int;
    fn proc_pidpath(pid: c_int, buffer: *mut c_void, size: u32) -> c_int;
    fn proc_pidinfo(pid: c_int, flavor: c_int, argument: u64, buffer: *mut c_void, size: c_int) -> c_int;
    fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut c_void) -> c_int;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFRelease(object: CfRef);
    fn CFEqual(one: CfRef, other: CfRef) -> u8;
    fn CFRetain(object: CfRef) -> CfRef;
    fn CFDataCreate(allocator: CfRef, bytes: *const u8, length: c_long) -> CfRef;
    fn CFDictionaryCreate(
        allocator: CfRef,
        keys: *const CfRef,
        values: *const CfRef,
        count: c_long,
        key_calls: *const c_void,
        value_calls: *const c_void,
    ) -> CfRef;
    fn CFDictionaryGetValue(dictionary: CfRef, key: CfRef) -> CfRef;
    fn CFDictionaryGetCount(dictionary: CfRef) -> c_long;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFGetTypeID(object: CfRef) -> usize;
    fn CFNumberGetValue(number: CfRef, kind: c_long, value: *mut c_void) -> u8;
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: CfRef,
        path: *const u8,
        length: c_long,
        is_directory: u8,
    ) -> CfRef;
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecGuestAttributeAudit: CfRef;
    static kSecCodeInfoFlags: CfRef;
    static kSecCodeInfoEntitlementsDict: CfRef;
    static kSecCodeInfoUnique: CfRef;
    static kSecCodeInfoIdentifier: CfRef;
    static kSecCodeInfoTeamIdentifier: CfRef;
    fn SecCodeCopySelf(flags: u32, code: *mut CfRef) -> i32;
    fn SecCodeCopyGuestWithAttributes(host: CfRef, attributes: CfRef, flags: u32, guest: *mut CfRef) -> i32;
    fn SecCodeCheckValidity(code: CfRef, flags: u32, requirement: CfRef) -> i32;
    fn SecStaticCodeCreateWithPath(path: CfRef, flags: u32, code: *mut CfRef) -> i32;
    fn SecStaticCodeCheckValidity(code: CfRef, flags: u32, requirement: CfRef) -> i32;
    fn SecCodeCopySigningInformation(code: CfRef, flags: u32, information: *mut CfRef) -> i32;
}

// ── signatures ──────────────────────────────────────────────────────────────────────────────

/// An object of Core Foundation this module owns.
struct Owned(CfRef);

// SAFETY: only immutable data, strings and dictionaries are kept beyond a call, which any thread may read.
unsafe impl Send for Owned {}
// SAFETY: as above.
unsafe impl Sync for Owned {}

impl Owned {
    fn new(object: CfRef) -> Option<Self> {
        (!object.is_null()).then_some(Self(object))
    }

    /// What `call` writes when it succeeds, a reference of the caller's own.
    fn written_by(call: impl FnOnce(*mut CfRef) -> i32) -> Option<Self> {
        let mut object: CfRef = null();
        let succeeded = call(&mut object) == 0;
        Self::new(object).filter(|_| succeeded)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: it owns one reference.
        unsafe { CFRelease(self.0) }
    }
}

/// What macOS knows of how a program is signed.
struct Signing(Owned);

impl Signing {
    /// Of `code`, a `SecCode` or a `SecStaticCode`, which this function takes alike.
    fn of(code: &Owned) -> Option<Self> {
        // SAFETY: `code` is alive, and the result is the caller's.
        let read = |out| unsafe { SecCodeCopySigningInformation(code.0, SIGNING_INFORMATION, out) };
        Owned::written_by(read).map(Self)
    }

    /// The value under `key`, which lives as long as the information it is in.
    fn value(&self, key: CfRef) -> Option<CfRef> {
        // SAFETY: `self.0` is a dictionary, and `key` a string constant of the framework.
        let value = unsafe { CFDictionaryGetValue(self.0.0, key) };
        (!value.is_null()).then_some(value)
    }

    fn kept(&self, key: CfRef) -> Option<Owned> {
        // SAFETY: the value is alive as long as `self`, and is kept beyond that.
        self.value(key).and_then(|value| Owned::new(unsafe { CFRetain(value) }))
    }

    /// Hardened, and with no right of its own: nobody can load anything into it.
    fn is_strict(&self) -> bool {
        let mut flags = 0_u32;
        // SAFETY: the flags are a number, which fits the word it is written to.
        let read = |number| unsafe { CFNumberGetValue(number, CF_NUMBER_SINT32, (&raw mut flags).cast()) } != 0;
        let is_hardened = self.value(unsafe { kSecCodeInfoFlags }).is_some_and(read) && flags & HARDENED_RUNTIME != 0;
        // SAFETY: the count is asked only of what says that it is a dictionary.
        let is_empty =
            |rights| unsafe { CFGetTypeID(rights) == CFDictionaryGetTypeID() && CFDictionaryGetCount(rights) == 0 };
        is_hardened && self.value(unsafe { kSecCodeInfoEntitlementsDict }).is_none_or(is_empty)
    }
}

fn same(one: CfRef, other: CfRef) -> bool {
    // SAFETY: both are alive while the caller holds what they are in.
    unsafe { CFEqual(one, other) != 0 }
}

/// Our own helper as it lies in the installation.
struct TrustedHelper {
    /// Its real path.
    path: PathBuf,
    hash: Owned,
    identifier: Owned,
}

impl TrustedHelper {
    /// `None` for a file that is not signed as the helper of this application is.
    fn read(helper: &Path) -> Option<Self> {
        let path = canonical_path(helper).ok()?;
        let bytes = path.as_os_str().as_bytes();
        let length = c_long::try_from(bytes.len()).ok()?;
        // SAFETY: `bytes` holds `length` bytes for the length of the call.
        let url = Owned::new(unsafe { CFURLCreateFromFileSystemRepresentation(null(), bytes.as_ptr(), length, 0) })?;
        // SAFETY: `url` is alive, and the result is the caller's.
        let code = Owned::written_by(|out| unsafe { SecStaticCodeCreateWithPath(url.0, 0, out) })?;
        // SAFETY: `code` is alive, and there is no requirement to go with it.
        if unsafe { SecStaticCodeCheckValidity(code.0, STRICT_VALIDATE | ALL_ARCHITECTURES, null()) } != 0 {
            return None;
        }
        let signing = Signing::of(&code).filter(Signing::is_strict)?;
        // SAFETY: the result is the caller's.
        let own = Owned::written_by(|out| unsafe { SecCodeCopySelf(0, out) }).as_ref().and_then(Signing::of);
        // SAFETY: a constant of the framework.
        let team = unsafe { kSecCodeInfoTeamIdentifier };
        if let Some(own) = own.as_ref().and_then(|own| own.value(team)) {
            signing.value(team).filter(|team| same(*team, own))?;
        }
        // SAFETY: constants of the framework.
        let (unique, identifier) = unsafe { (kSecCodeInfoUnique, kSecCodeInfoIdentifier) };
        Some(Self { path, hash: signing.kept(unique)?, identifier: signing.kept(identifier)? })
    }

    /// Whether the process of `audit` runs it, and nothing else.
    fn is_run_by(&self, audit: &[u32; 8]) -> bool {
        let Ok(pid) = c_int::try_from(audit[AUDIT_PID]) else { return false };
        let mut path = [0_u8; PATH_BYTES];
        // SAFETY: the buffer holds as many bytes as it is said to.
        let length = unsafe { proc_pidpath(pid, path.as_mut_ptr().cast(), PATH_BYTES as u32) };
        let runs = usize::try_from(length).ok().filter(|length| *length > 0).and_then(|length| path.get(..length));
        if runs != Some(self.path.as_os_str().as_bytes()) {
            return false;
        }
        self.guest(audit).is_some_and(|code| {
            // SAFETY: `code` is alive, and there is no requirement to go with it.
            let is_valid = unsafe { SecCodeCheckValidity(code.0, STRICT_VALIDATE, null()) } == 0;
            // SAFETY: constants of the framework.
            let (unique, identifier) = unsafe { (kSecCodeInfoUnique, kSecCodeInfoIdentifier) };
            is_valid
                && Signing::of(&code).filter(Signing::is_strict).is_some_and(|signing| {
                    signing.value(unique).is_some_and(|hash| same(hash, self.hash.0))
                        && signing.value(identifier).is_some_and(|identifier| same(identifier, self.identifier.0))
                })
        })
    }

    /// The running program of `audit`.
    fn guest(&self, audit: &[u32; 8]) -> Option<Owned> {
        let length = c_long::try_from(size_of_val(audit)).ok()?;
        // SAFETY: the token has as many bytes as it is said to.
        let token = Owned::new(unsafe { CFDataCreate(null(), audit.as_ptr().cast(), length) })?;
        // SAFETY: one key and one value, both alive; the dictionary keeps them.
        let attributes = Owned::new(unsafe {
            CFDictionaryCreate(
                null(),
                &raw const kSecGuestAttributeAudit,
                &raw const token.0,
                1,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            )
        })?;
        // SAFETY: `attributes` is alive, and the result is the caller's.
        Owned::written_by(|out| unsafe { SecCodeCopyGuestWithAttributes(null(), attributes.0, 0, out) })
    }
}

// ── processes ───────────────────────────────────────────────────────────────────────────────

/// One process, which another one that gets its number later is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProcessIdentity {
    pid: c_int,
    /// When the kernel made it; running another program changes nothing about that.
    start: u64,
}

impl ProcessIdentity {
    /// `None` for one that has ended.
    pub fn of(pid: u32) -> Option<Self> {
        let pid = c_int::try_from(pid).ok()?;
        Some(Self { pid, start: started(pid)? })
    }

    /// Whether it has ended for certain. One the system says nothing of now may still run.
    pub fn has_ended(&self) -> bool {
        started(self.pid).map_or_else(
            || u32::try_from(self.pid).is_ok_and(|pid| process_birth(pid) == ProcessBirth::Ended),
            |start| start != self.start,
        )
    }

    /// Whether the process that knocked descends from this one, and is still the program that did.
    pub fn is_above(&self, peer: &Peer) -> bool {
        if image_of(peer.pid) != Some(peer.version) {
            return false;
        }
        let mut pid = peer.pid;
        while pid != self.pid {
            match parent(pid) {
                Some(above) if above > 1 => pid = above,
                _ => return false,
            }
        }
        started(pid) == Some(self.start)
    }
}

fn started(pid: c_int) -> Option<u64> {
    #[cfg(test)]
    if u32::try_from(pid).is_ok_and(|pid| crate::process::unsaid::is_unsaid(pid, crate::process::unsaid::What::All)) {
        return None;
    }
    let mut usage = [0_u64; USAGE_WORDS];
    // SAFETY: the buffer is as large as the structure this flavour writes.
    let read = unsafe { proc_pid_rusage(pid, RUSAGE_INFO_V0, usage.as_mut_ptr().cast()) };
    (read == 0).then_some(usage[USAGE_START])
}

fn parent(pid: c_int) -> Option<c_int> {
    let mut info = [0_u32; BSD_INFO_WORDS];
    let size = c_int::try_from(size_of_val(&info)).ok()?;
    // SAFETY: the buffer holds as many bytes as it is said to.
    let read = unsafe { proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) };
    (read == size).then(|| c_int::try_from(info[BSD_INFO_PARENT]).ok()).flatten()
}

/// The number of the image `pid` runs now, which another program does not have.
fn image_of(pid: c_int) -> Option<u32> {
    let mut task: Port = 0;
    // SAFETY: the name of a task gives no right over it; it is given back below.
    if unsafe { task_name_for_pid(mach_task_self_, pid, &raw mut task) } != KERN_SUCCESS {
        return None;
    }
    let mut audit = [0_u32; 8];
    let mut count = 8;
    // SAFETY: the buffer holds the eight words this flavour writes.
    let read = unsafe { task_info(task, TASK_AUDIT_TOKEN, audit.as_mut_ptr(), &raw mut count) };
    // SAFETY: the one reference this function got.
    unsafe { mach_port_deallocate(mach_task_self_, task) };
    (read == KERN_SUCCESS).then_some(audit[AUDIT_VERSION])
}

/// The helper that knocked, as the kernel knows it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Peer {
    pid: c_int,
    version: u32,
}

// ── the service ─────────────────────────────────────────────────────────────────────────────

/// Answers one claim. It may take as long as the engine takes to say which process its shell is.
pub(super) type Answer = dyn Fn(&Claim, &Peer) -> Grant + Send + Sync;

/// The service of one engine.
pub(super) struct ClaimService {
    name: CString,
    port: Port,
    serving: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ClaimService {
    /// Answers the claims of `helper` under `name` from now on.
    pub fn start(name: &str, helper: &Path, answer: Arc<Answer>) -> io::Result<Self> {
        let refused = |what: &str| io::Error::other(format!("package managers: {what}"));
        let name = CString::new(name).map_err(io::Error::other)?;
        let helper = TrustedHelper::read(helper).ok_or_else(|| refused("the helper is not signed as it should be"))?;
        let helper = Arc::new(helper);
        let mut port: Port = 0;
        // SAFETY: a new port of this process, with a right to send to it for the registration.
        let registered = unsafe {
            mach_port_allocate(mach_task_self_, RIGHT_RECEIVE, &raw mut port) == KERN_SUCCESS
                && mach_port_insert_right(mach_task_self_, port, port, MAKE_SEND) == KERN_SUCCESS
                && bootstrap_register(bootstrap_port, name.as_ptr(), port) == KERN_SUCCESS
        };
        let mut service = Self { name, port, serving: Arc::new(AtomicBool::new(registered)), thread: None };
        if !registered {
            return Err(refused("the service cannot be registered"));
        }
        let serving = Arc::clone(&service.serving);
        let serve = move || {
            while serving.load(Ordering::SeqCst) {
                serve_one(port, &helper, &answer);
            }
        };
        service.thread = Some(thread::Builder::new().name("package-manager-claims".into()).spawn(serve)?);
        Ok(service)
    }

    /// Whoever knocks from now on finds nobody. What has knocked already is still answered.
    fn stop(&mut self) {
        self.serving.store(false, Ordering::SeqCst);
        if self.port == 0 {
            return;
        }
        // SAFETY: the port and its rights are this service's; without the right to receive, the wait of its thread
        // ends.
        unsafe {
            bootstrap_register(bootstrap_port, self.name.as_ptr(), 0);
            mach_port_mod_refs(mach_task_self_, self.port, RIGHT_RECEIVE, -1);
        }
        self.thread.take().map(JoinHandle::join);
        // SAFETY: the right to send it was registered with.
        unsafe { mach_port_deallocate(mach_task_self_, self.port) };
        self.port = 0;
    }
}

impl Drop for ClaimService {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Waits for one claim on `port` and has it answered on a thread of its own: no command waits for another one.
fn serve_one(port: Port, helper: &Arc<TrustedHelper>, answer: &Arc<Answer>) {
    // SAFETY: every field is a number or an array of them.
    let mut message: ClaimMessage = unsafe { std::mem::zeroed() };
    let size = size_of::<ClaimMessage>() as u32;
    // SAFETY: the buffer is as large as it is said to be, and a longer message is refused by the kernel.
    let received = unsafe { mach_msg(&raw mut message.header, MACH_RCV_MSG | WITH_AUDIT_TRAILER, 0, size, port, 0, 0) };
    if received != KERN_SUCCESS {
        return;
    }
    if message.header.size != CLAIM_BYTES || message.header.bits & MACH_MSGH_BITS_COMPLEX != 0 {
        // SAFETY: the message was received and nothing of it was taken.
        unsafe { mach_msg_destroy(&raw mut message.header) };
        return;
    }
    let reply = Reply(message.header.remote);
    let (helper, answer) = (Arc::clone(helper), Arc::clone(answer));
    let serve = move || {
        let grant = message.read(&helper).map(|(claim, peer)| answer(&claim, &peer));
        reply.send(&grant.unwrap_or(Grant::Refused(Refusal::Unauthorized)));
    };
    thread::Builder::new().name("package-manager-claim".into()).spawn(serve).ok();
}

impl ClaimMessage {
    /// What it claims and who sent it; `None` when that is not `helper`.
    fn read(&self, helper: &TrustedHelper) -> Option<(Claim, Peer)> {
        let text = |field: &[u8]| {
            let length = field.iter().position(|byte| *byte == 0)?;
            std::str::from_utf8(field.get(..length)?).ok().map(str::to_owned)
        };
        let audit = self.trailer.audit;
        if (self.trailer.size as usize) < size_of::<AuditTrailer>() || !helper.is_run_by(&audit) {
            return None;
        }
        let (execution, node) = (text(&self.execution)?, text(&self.node)?);
        let peer = Peer { pid: c_int::try_from(audit[AUDIT_PID]).ok()?, version: audit[AUDIT_VERSION] };
        Some((Claim { execution, node, proof: Redacted::new(text(&self.proof)?) }, peer))
    }
}

/// The right to answer one claim. Without an answer, the one who waits for it is told that there will be none.
struct Reply(Port);

impl Drop for Reply {
    fn drop(&mut self) {
        // SAFETY: the right is this value's; none is left once it was sent.
        unsafe { mach_port_deallocate(mach_task_self_, self.0) };
    }
}

impl Reply {
    fn send(mut self, grant: &Grant) {
        send(std::mem::take(&mut self.0), grant);
    }
}

fn send(to: Port, grant: &Grant) {
    let header = Header { bits: MOVE_SEND_ONCE, size: GRANT_BYTES, remote: to, local: 0, voucher: 0, id: 0 };
    let mut message = GrantMessage { header, kind: UNAUTHORIZED, port: 0, authorization: [0; 65] };
    match grant {
        Grant::Delegated { port, authorization } => {
            let token = authorization.expose_secret().as_bytes();
            if let Some(place) = message.authorization.get_mut(..token.len()) {
                place.copy_from_slice(token);
                (message.kind, message.port) = (DELEGATED, u32::from(*port));
            }
        }
        Grant::Fenced => message.kind = FENCED,
        Grant::Refused(Refusal::Unauthorized) => {}
        Grant::Refused(Refusal::Inactive) => message.kind = INACTIVE,
        Grant::Refused(Refusal::Consumed) => message.kind = CONSUMED,
    }
    let options = MACH_SEND_MSG | MACH_SEND_TIMEOUT;
    // SAFETY: the message has the size its header says, and gives the one right to answer away.
    if unsafe { mach_msg(&raw mut message.header, options, GRANT_BYTES, 0, 0, 0, 0) } != KERN_SUCCESS {
        // SAFETY: what was not sent is still this process's.
        unsafe { mach_msg_destroy(&raw mut message.header) };
    }
}
