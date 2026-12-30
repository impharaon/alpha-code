//! The calls of `libproc` a look at the running programs is made of.
//!
//! This module uses `unsafe`: the system has no other interface for it. One rule holds for every block: the call
//! gets a buffer of this process, valid for writes and aligned for eight bytes as every record it asks for is,
//! with its true length; it writes no more than that and says how much it wrote. Nothing it wrote is a pointer.
#![allow(unsafe_code)]

use std::ffi::{c_int, c_void};
use std::io;

/// `PROC_UID_ONLY`.
const OF_A_USER: u32 = 4;
/// `PROC_PIDLISTFDS`.
const OPEN_FILES: c_int = 1;
/// `PROC_PIDTBSDINFO`.
const PROCESS: c_int = 3;
/// `PROC_PIDCOALITIONINFO`.
const COALITION: c_int = 20;
/// `PROC_PIDFDVNODEINFO`.
const FILE: c_int = 1;
/// `PROC_PIDFDSOCKETINFO`.
const SOCKET: c_int = 3;
/// `RUSAGE_INFO_V4`.
const USAGE: c_int = 4;
/// `PROC_PIDPATHINFO_MAXSIZE`.
const LONGEST_PATH: usize = 4096;
/// `sizeof(struct vnode_fdinfo)`.
const FILE_BYTES: usize = 176;
/// `sizeof(struct socket_fdinfo)`.
const SOCKET_BYTES: usize = 792;
/// Room for what begins while it is counted.
const MORE: usize = 256;

unsafe extern "C" {
    fn getuid() -> u32;
    fn proc_listpids(which: u32, of: u32, buffer: *mut c_void, bytes: c_int) -> c_int;
    fn proc_pidinfo(id: c_int, what: c_int, of: u64, buffer: *mut c_void, bytes: c_int) -> c_int;
    fn proc_pidfdinfo(id: c_int, file: c_int, what: c_int, buffer: *mut c_void, bytes: c_int) -> c_int;
    fn proc_pidpath(id: c_int, buffer: *mut c_void, bytes: u32) -> c_int;
    fn proc_pid_rusage(id: c_int, version: c_int, buffer: *mut c_void) -> c_int;
}

/// One record of fixed length about a process.
#[derive(Clone, Copy)]
pub(super) enum Record {
    /// `struct proc_bsdinfo`.
    Process,
    /// `struct proc_pidcoalitioninfo`.
    Coalition,
    /// `struct rusage_info_v4`.
    Usage,
}

/// Room for `bytes`, aligned for eight of them.
fn room(bytes: usize) -> Vec<u64> {
    vec![0; bytes.div_ceil(8)]
}

/// The first `bytes` of `buffer`.
fn taken(buffer: &[u64], bytes: usize) -> Vec<u8> {
    buffer.iter().flat_map(|word| word.to_ne_bytes()).take(bytes).collect()
}

/// `buffer` as the system is given it, with its length in bytes.
fn given(buffer: &mut [u64]) -> (*mut c_void, c_int) {
    let bytes = c_int::try_from(buffer.len().saturating_mul(8)).unwrap_or(0);
    (buffer.as_mut_ptr().cast(), bytes)
}

/// The numbers of the processes of this user.
pub(super) fn processes() -> io::Result<Vec<i32>> {
    // SAFETY: it takes nothing and cannot fail.
    let user = unsafe { getuid() };
    // SAFETY: without a buffer it only says how many bytes there are.
    let counted = unsafe { proc_listpids(OF_A_USER, user, std::ptr::null_mut(), 0) };
    let counted = usize::try_from(counted).ok().filter(|bytes| *bytes > 0).ok_or_else(io::Error::last_os_error)?;
    let mut buffer = room(counted + MORE * size_of::<c_int>());
    let (place, bytes) = given(&mut buffer);
    // SAFETY: the rule of this module.
    let written = unsafe { proc_listpids(OF_A_USER, user, place, bytes) };
    let written = usize::try_from(written).ok().filter(|bytes| *bytes > 0).ok_or_else(io::Error::last_os_error)?;
    let listed = taken(&buffer, written);
    Ok(listed.as_chunks().0.iter().map(|id| i32::from_ne_bytes(*id)).collect())
}

/// `None` for a process that is gone, and for one of somebody else.
pub(super) fn record(id: i32, which: Record) -> Option<Vec<u8>> {
    let bytes = match which {
        Record::Process => 136,
        Record::Coalition => 40,
        Record::Usage => 296,
    };
    let mut buffer = room(bytes);
    let (place, length) = given(&mut buffer);
    let written = match which {
        // SAFETY: the rule of this module; the buffer has the length of the record of this version, which the call
        // is not told of but fills in. It says 0 when it did.
        Record::Usage => length + unsafe { proc_pid_rusage(id, USAGE, place) },
        // SAFETY: the rule of this module.
        Record::Process => unsafe { proc_pidinfo(id, PROCESS, 0, place, length) },
        // SAFETY: the rule of this module.
        Record::Coalition => unsafe { proc_pidinfo(id, COALITION, 0, place, length) },
    };
    (written == length).then(|| taken(&buffer, bytes))
}

/// The file of the program `id` runs, as it really is.
pub(super) fn executable(id: i32) -> Option<String> {
    let mut buffer = room(LONGEST_PATH);
    let (place, bytes) = given(&mut buffer);
    // SAFETY: the rule of this module.
    let written = unsafe { proc_pidpath(id, place, u32::try_from(bytes).ok()?) };
    let written = usize::try_from(written).ok().filter(|bytes| *bytes > 0)?;
    String::from_utf8(taken(&buffer, written)).ok()
}

/// What `id` has open, eight bytes for each: its number, then its kind. `None` when the system does not say.
pub(super) fn open_files(id: i32) -> Option<Vec<u8>> {
    // SAFETY: without a buffer it only says how many bytes there are.
    let counted = unsafe { proc_pidinfo(id, OPEN_FILES, 0, std::ptr::null_mut(), 0) };
    let mut wanted = usize::try_from(counted).ok().filter(|bytes| *bytes > 0)?;
    loop {
        let mut buffer = room(wanted + MORE);
        let (place, bytes) = given(&mut buffer);
        // SAFETY: the rule of this module.
        let written = unsafe { proc_pidinfo(id, OPEN_FILES, 0, place, bytes) };
        // A full buffer may be one that was too short.
        if written < bytes {
            return Some(taken(&buffer, usize::try_from(written).ok()?));
        }
        wanted = wanted.checked_mul(2)?;
    }
}

/// `struct vnode_fdinfo` of what `id` has open under the number `file`.
pub(super) fn file(id: i32, file: i32) -> Option<Vec<u8>> {
    opened(id, file, FILE, FILE_BYTES)
}

/// `struct socket_fdinfo` of what `id` has open under the number `file`.
pub(super) fn socket(id: i32, file: i32) -> Option<Vec<u8>> {
    opened(id, file, SOCKET, SOCKET_BYTES)
}

/// The record `what` of `length` bytes, a multiple of eight, about what `id` has open under the number `file`.
fn opened(id: i32, file: i32, what: c_int, length: usize) -> Option<Vec<u8>> {
    let mut buffer = room(length);
    let (place, bytes) = given(&mut buffer);
    // SAFETY: the rule of this module.
    let written = unsafe { proc_pidfdinfo(id, file, what, place, bytes) };
    (written == bytes).then(|| taken(&buffer, length))
}
