//! Direct Unix kernel process table, inherited tree mark and identity-checked signalling.
//!
//! No signal is ever sent by a bare process or group number: right before every `kill(2)` call the
//! kernel is asked again for that process's birth stamp (`proc_bsdinfo` + `rusage_info_v4` on
//! macOS, `/proc/<pid>/stat` on Linux) so an exited and reused id is never touched.
#![allow(unsafe_code)]

use std::collections::BTreeMap;
use std::ffi::{c_int, c_short, c_ulong, c_void};
use std::io;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;

use super::{ProcessBirth, ProcessStamp, TreeSignal};

pub(super) const TREE_MARK_ENV: &str = "CODEPUPPY_PROCESS_TREE";

const SIGTERM: c_int = 15;
const SIGKILL: c_int = 9;
const ESRCH: i32 = 3;

const POLLIN: c_short = 1;
#[cfg(target_os = "macos")]
const FIONREAD: c_ulong = 0x4004_667f;
#[cfg(not(target_os = "macos"))]
const FIONREAD: c_ulong = 0x541b;
#[cfg(target_os = "macos")]
type HowMany = std::ffi::c_uint;
#[cfg(not(target_os = "macos"))]
type HowMany = c_ulong;

/// The system's `pollfd`.
#[repr(C)]
struct Looked {
    at: c_int,
    wanted: c_short,
    found: c_short,
}

unsafe extern "C" {
    fn getsockopt(of: c_int, level: c_int, name: c_int, value: *mut c_void, bytes: *mut u32) -> c_int;
    fn getpgid(pid: c_int) -> c_int;
    fn getpgrp() -> c_int;
    fn kill(pid: c_int, sig: c_int) -> c_int;
    fn ioctl(of: c_int, request: c_ulong, ...) -> c_int;
    fn poll(looked: *mut Looked, how_many: HowMany, within: c_int) -> c_int;
}

/// Waits until `end` was told, or `pipe` has something to read or closes. Whether it is the end.
pub(super) fn has_ended_or_said_more(end: &impl AsFd, pipe: &impl AsFd) -> io::Result<bool> {
    let looks_at = [end.as_fd(), pipe.as_fd()];
    let mut looked = looks_at.map(|one| Looked { at: one.as_raw_fd(), wanted: POLLIN, found: 0 });
    // SAFETY: a writable array of two, whose descriptors stay open while they are borrowed.
    while unsafe { poll(looked.as_mut_ptr(), 2, -1) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(looked[0].found != 0)
}

/// How much lies in `pipe`.
pub(super) fn bytes_in(pipe: &impl AsFd) -> io::Result<usize> {
    let mut bytes: c_int = 0;
    // SAFETY: this request writes one int to where its argument points.
    if unsafe { ioctl(pipe.as_fd().as_raw_fd(), FIONREAD, &raw mut bytes) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(usize::try_from(bytes).unwrap_or_default())
}

/// One live (non-zombie) Unix process observed in the kernel process table.
#[derive(Clone, Copy, Debug)]
pub(super) struct UnixProcess {
    pub pid: u32,
    pub ppid: u32,
    pub pgid: u32,
    pub stamp: ProcessStamp,
    /// Approximate start in Unix seconds (on macOS) or monotonic ticks (on Linux), for fast filtering.
    pub started_key: u64,
    /// True when the kernel records that PID 1 (`launchd`) forked this process directly.
    pub is_born_of_system: bool,
    /// What the system knows it by.
    pub names: Names,
    /// What it knows whoever started it by. That stays on record when that one has gone.
    pub started_by: Names,
}

/// The names of one process, as far as the system keeps any.
pub(super) type Names = [Option<Name>; 2];

/// A number macOS gives to one process, and to nothing else until the next start of the computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code, reason = "no other system keeps them"))]
pub(super) enum Name {
    /// The same whatever programs it runs one after the other. Once whoever started a process has gone and that begins
    /// another program, it names launchd here.
    Lifelong(u64),
    /// Another one with every program it begins. Whoever started a process is named for good here, as it was then.
    OfProgram(u32),
}

/// The process that listens at the other end of `stream`. `None` where the system does not say.
pub(crate) fn listener_of(stream: &UnixStream) -> Option<u32> {
    // `LOCAL_PEERPID` of `<sys/un.h>`, `SO_PEERCRED` of `<asm-generic/socket.h>`, whose first word is the number.
    #[cfg(target_os = "macos")]
    let (level, name) = (0, 2);
    #[cfg(not(target_os = "macos"))]
    let (level, name) = (1, 17);
    let mut said = [0 as c_int; 3];
    let mut bytes = u32::try_from(size_of_val(&said)).ok()?;
    // SAFETY: the kernel writes no more than the `bytes` that `said` has.
    let read = unsafe { getsockopt(stream.as_raw_fd(), level, name, said.as_mut_ptr().cast(), &raw mut bytes) };
    u32::try_from(said[0]).ok().filter(|&process| read == 0 && process > 0)
}

/// Every process there is.
pub(super) struct Listed {
    pub rows: Vec<UnixProcess>,
    /// Those that are there and that the system said nothing else of, each with its group, or with its own number where it
    /// did not say that either. None of them has ended.
    pub unsaid: BTreeMap<u32, u32>,
}

/// `None` when the system does not list them.
pub(super) fn processes() -> Option<Listed> {
    let mut listed = Listed { rows: Vec::new(), unsaid: BTreeMap::new() };
    for pid in pids()? {
        if let Some(row) = process_of(pid) {
            listed.rows.push(row);
        } else if process_birth(pid) != ProcessBirth::Ended {
            // SAFETY: it only reads, and says -1 of a process that is not there.
            let group = c_int::try_from(pid).map_or(-1, |pid| unsafe { getpgid(pid) });
            listed.unsaid.insert(pid, u32::try_from(group).unwrap_or(pid));
        }
    }
    Some(listed)
}

/// Looks up `(pid, expected)` in the kernel right before `kill(2)` and sends `SIGTERM` or `SIGKILL`
/// only when the exact incarnation still runs.
pub(super) fn signal_verified_process(pid: u32, expected: ProcessStamp, force: bool) -> TreeSignal {
    if pid <= 1 || pid == std::process::id() {
        return TreeSignal::Gone;
    }
    let Some(current) = process_of(pid) else {
        return TreeSignal::Gone;
    };
    if !current.stamp.matches(expected) {
        return TreeSignal::Gone;
    }
    let Ok(pid_i32) = i32::try_from(pid) else {
        return TreeSignal::Failed;
    };
    let sig = if force { SIGKILL } else { SIGTERM };
    // SAFETY: `pid_i32 > 1`, is not this process, and its kernel birth stamp was verified right above.
    let rc = unsafe { kill(pid_i32, sig) };
    if rc == 0 {
        TreeSignal::Delivered
    } else if io::Error::last_os_error().raw_os_error() == Some(ESRCH) {
        TreeSignal::Gone
    } else {
        TreeSignal::Failed
    }
}

/// Signals `-pgid` only when every live member observed in `snapshot` belongs to `proven` with its
/// matching birth stamp and `anchor` still belongs to `pgid` right before `kill(2)`.
pub(super) fn signal_verified_group_if_pure(
    pgid: u32,
    host_pgid: Option<u32>,
    snapshot: &[UnixProcess],
    proven: &BTreeMap<u32, ProcessStamp>,
    force: bool,
) -> Option<TreeSignal> {
    let host_pid = std::process::id();
    if pgid <= 1 || pgid == host_pid || host_pgid.is_some_and(|own| pgid == own) {
        return None;
    }
    let mut anchor: Option<(u32, ProcessStamp)> = None;
    for row in snapshot.iter().filter(|row| row.pgid == pgid) {
        if row.pid == host_pid {
            return None;
        }
        let expected = proven.get(&row.pid)?;
        if !row.stamp.matches(*expected) {
            return None;
        }
        if anchor.is_none() || row.pid == pgid {
            anchor = Some((row.pid, *expected));
        }
    }
    let (anchor_pid, anchor_stamp) = anchor?;
    let current = process_of(anchor_pid)?;
    if !current.stamp.matches(anchor_stamp) || current.pgid != pgid {
        return Some(TreeSignal::Gone);
    }
    let pgid_i32 = i32::try_from(pgid).ok()?;
    // SAFETY: `getpgrp()` takes no arguments and returns this process's own process group id.
    if pgid_i32 <= 1 || pgid_i32 == unsafe { getpgrp() } {
        return None;
    }
    let sig = if force { SIGKILL } else { SIGTERM };
    // SAFETY: `pgid_i32 > 1`, is neither this process nor its group, every member in `snapshot`
    // is proven ours, and `anchor` was re-verified in `pgid` immediately above.
    let rc = unsafe { kill(-pgid_i32, sig) };
    Some(if rc == 0 {
        TreeSignal::Delivered
    } else if io::Error::last_os_error().raw_os_error() == Some(ESRCH) {
        TreeSignal::Gone
    } else {
        TreeSignal::Failed
    })
}

/// Processes a test has the system say nothing of, as it does now and then of one that runs.
#[cfg(all(test, target_os = "macos"))]
pub(crate) mod unsaid {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, PoisonError};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum What {
        All,
        /// It says the rest.
        Birth,
    }

    static PIDS: Mutex<BTreeMap<u32, What>> = Mutex::new(BTreeMap::new());

    /// While this is there.
    pub(crate) struct Unsaid(u32);

    impl Unsaid {
        pub(crate) fn of(pid: u32, what: What) -> Self {
            PIDS.lock().unwrap_or_else(PoisonError::into_inner).insert(pid, what);
            Self(pid)
        }
    }

    impl Drop for Unsaid {
        fn drop(&mut self) {
            PIDS.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.0);
        }
    }

    pub(crate) fn is_unsaid(pid: u32, what: What) -> bool {
        PIDS.lock().unwrap_or_else(PoisonError::into_inner).get(&pid) == Some(&what)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_int, c_uint, c_void};

    use super::{Name, Names, ProcessStamp, UnixProcess};

    const PROC_UID_ONLY: u32 = 4;
    const PROC_PIDTBSDINFO: c_int = 3;
    const PROC_PIDUNIQIDENTIFIERINFO: c_int = 17;
    const RUSAGE_INFO_V4: c_int = 4;
    const BSDINFO_BYTES: usize = 136;
    const UNIQIDENTIFIERINFO_BYTES: usize = 56;
    const RUSAGE_V4_BYTES: usize = 296;
    const SZOMB: u32 = 5;
    const LAUNCHD_UNIQUEID: u64 = 1;

    const OFFSET_STATUS: usize = 4;
    const OFFSET_PID: usize = 12;
    const OFFSET_PPID: usize = 16;
    const OFFSET_PGID: usize = 100;
    const OFFSET_START_SEC: usize = 120;
    const OFFSET_START_USEC: usize = 128;
    const OFFSET_P_UNIQUEID: usize = 16;
    const OFFSET_P_PUNIQUEID: usize = 24;
    const OFFSET_IDVERSION: usize = 32;
    const OFFSET_ORIG_PPIDVERSION: usize = 36;
    const OFFSET_BORN_ABSTIME: usize = 80;

    const CTL_KERN: c_int = 1;
    const KERN_PROCARGS2: c_int = 49;
    const MAX_PROCARGS_BYTES: usize = 1024 * 1024;

    unsafe extern "C" {
        fn getuid() -> u32;
        fn proc_listpids(which: u32, of: u32, buffer: *mut c_void, bytes: c_int) -> c_int;
        fn proc_pidinfo(id: c_int, what: c_int, of: u64, buffer: *mut c_void, bytes: c_int) -> c_int;
        fn proc_pid_rusage(id: c_int, version: c_int, buffer: *mut c_void) -> c_int;
        fn sysctl(
            name: *const c_int,
            namelen: c_uint,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *const c_void,
            newlen: usize,
        ) -> c_int;
    }

    fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    }

    fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
        Some(u64::from_ne_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
    }

    fn born_abstime(id: c_int) -> Option<u64> {
        #[cfg(test)]
        if u32::try_from(id).is_ok_and(|pid| super::unsaid::is_unsaid(pid, super::unsaid::What::Birth)) {
            return None;
        }
        let mut aligned = [0u64; RUSAGE_V4_BYTES.div_ceil(8)];
        // SAFETY: `aligned` is 8-byte aligned and holds `RUSAGE_V4_BYTES` (296) writable bytes.
        let rc = unsafe { proc_pid_rusage(id, RUSAGE_INFO_V4, aligned.as_mut_ptr().cast()) };
        if rc != 0 {
            return None;
        }
        let raw: Vec<u8> = aligned.iter().flat_map(|w| w.to_ne_bytes()).take(RUSAGE_V4_BYTES).collect();
        u64_at(&raw, OFFSET_BORN_ABSTIME).filter(|&t| t != 0)
    }

    /// Its names, those of whoever started it, and whether that was launchd. One whose parent has gone names launchd as its
    /// parent as well as soon as it begins another program, but keeps on record who did start it. `None` when the system
    /// does not say.
    fn origin_of(id: c_int) -> Option<(Names, Names, bool)> {
        if id <= 1 {
            return Some(([None; 2], [None; 2], true));
        }
        let own = identity_of(id)?;
        let names = |lifelong: usize, of_program: usize| {
            let (lifelong, of_program) = (u64_at(&own, lifelong)?, u32_at(&own, of_program)?);
            // A system that keeps no such record says 0.
            Some([Some(Name::Lifelong(lifelong)), Some(of_program).filter(|&at| at != 0).map(Name::OfProgram)])
        };
        let (itself, started_by) =
            (names(OFFSET_P_UNIQUEID, OFFSET_IDVERSION)?, names(OFFSET_P_PUNIQUEID, OFFSET_ORIG_PPIDVERSION)?);
        let is_born_of_launchd = match started_by {
            [Some(Name::Lifelong(LAUNCHD_UNIQUEID)), None] => true,
            [Some(Name::Lifelong(LAUNCHD_UNIQUEID)), by] => {
                by == Some(Name::OfProgram(u32_at(&identity_of(1)?, OFFSET_IDVERSION)?))
            }
            _ => false,
        };
        Some((itself, started_by, is_born_of_launchd))
    }

    fn identity_of(id: c_int) -> Option<Vec<u8>> {
        let mut aligned = [0u64; UNIQIDENTIFIERINFO_BYTES.div_ceil(8)];
        let len = c_int::try_from(UNIQIDENTIFIERINFO_BYTES).ok()?;
        // SAFETY: `aligned` is 8-byte aligned and holds `UNIQIDENTIFIERINFO_BYTES` (56) writable bytes.
        let written = unsafe { proc_pidinfo(id, PROC_PIDUNIQIDENTIFIERINFO, 0, aligned.as_mut_ptr().cast(), len) };
        (usize::try_from(written).ok() == Some(UNIQIDENTIFIERINFO_BYTES))
            .then(|| aligned.iter().flat_map(|w| w.to_ne_bytes()).take(UNIQIDENTIFIERINFO_BYTES).collect())
    }

    pub(in crate::process) fn process_birth(pid: u32) -> crate::process::ProcessBirth {
        use std::io;

        use super::{ESRCH, kill};
        use crate::process::ProcessBirth;

        #[cfg(test)]
        if super::unsaid::is_unsaid(pid, super::unsaid::What::All) {
            return ProcessBirth::Unknown;
        }
        let Ok(id) = c_int::try_from(pid).map_err(|_| ()).and_then(|id| (id > 0).then_some(id).ok_or(())) else {
            return ProcessBirth::Unknown;
        };
        let mut aligned = [0u64; BSDINFO_BYTES.div_ceil(8)];
        let Ok(len) = c_int::try_from(BSDINFO_BYTES) else {
            return ProcessBirth::Unknown;
        };
        // With 1 for the third the kernel describes one that ended and was not reaped as well; `kill` finds that too.
        // SAFETY: `aligned` is 8-byte aligned and holds at least `BSDINFO_BYTES` writable bytes.
        let written = unsafe { proc_pidinfo(id, PROC_PIDTBSDINFO, 1, aligned.as_mut_ptr().cast(), len) };
        if usize::try_from(written).ok() == Some(BSDINFO_BYTES) {
            let raw: Vec<u8> = aligned.iter().flat_map(|w| w.to_ne_bytes()).take(BSDINFO_BYTES).collect();
            if u32_at(&raw, OFFSET_STATUS) == Some(SZOMB) {
                return ProcessBirth::Ended;
            }
            if u32_at(&raw, OFFSET_PID) != Some(pid) {
                return ProcessBirth::Unknown;
            }
            return born_abstime(id).map_or(ProcessBirth::Unknown, ProcessBirth::Running);
        }
        // SAFETY: signal 0 sends nothing and reports `ESRCH` only when no process with `id` exists.
        let rc = unsafe { kill(id, 0) };
        if rc != 0 && io::Error::last_os_error().raw_os_error() == Some(ESRCH) {
            ProcessBirth::Ended
        } else {
            ProcessBirth::Unknown
        }
    }

    pub(in crate::process) fn process_of(pid: u32) -> Option<UnixProcess> {
        #[cfg(test)]
        if super::unsaid::is_unsaid(pid, super::unsaid::What::All) {
            return None;
        }
        let id = c_int::try_from(pid).ok().filter(|&id| id > 0)?;
        let mut aligned = [0u64; BSDINFO_BYTES.div_ceil(8)];
        let len = c_int::try_from(BSDINFO_BYTES).ok()?;
        // SAFETY: `aligned` is 8-byte aligned and holds at least `BSDINFO_BYTES` writable bytes.
        let written = unsafe { proc_pidinfo(id, PROC_PIDTBSDINFO, 0, aligned.as_mut_ptr().cast(), len) };
        if usize::try_from(written).ok() != Some(BSDINFO_BYTES) {
            return None;
        }
        let raw: Vec<u8> = aligned.iter().flat_map(|w| w.to_ne_bytes()).take(BSDINFO_BYTES).collect();
        if u32_at(&raw, OFFSET_STATUS)? == SZOMB || u32_at(&raw, OFFSET_PID)? != pid {
            return None;
        }
        let ppid = u32_at(&raw, OFFSET_PPID)?;
        let pgid = u32_at(&raw, OFFSET_PGID)?;
        let tvsec = u64_at(&raw, OFFSET_START_SEC)?;
        let tvusec = u64_at(&raw, OFFSET_START_USEC)?;
        let start_us = tvsec.saturating_mul(1_000_000).saturating_add(tvusec);
        // Without its ticks it would match no other look at the same process, and count as another one.
        let stamp = ProcessStamp { abstime: Some(born_abstime(id)?), start_us };
        let (names, started_by, is_born_of_system) = origin_of(id)?;
        Some(UnixProcess { pid, ppid, pgid, stamp, started_key: tvsec, is_born_of_system, names, started_by })
    }

    pub(super) fn pids() -> Option<Vec<u32>> {
        // SAFETY: `getuid()` takes no arguments and cannot fail.
        let uid = unsafe { getuid() };
        // SAFETY: null buffer queries byte count needed for the PID list.
        let needed = unsafe { proc_listpids(PROC_UID_ONLY, uid, std::ptr::null_mut(), 0) };
        let needed = usize::try_from(needed).ok().filter(|&n| n > 0)?;
        let cap = (needed / size_of::<c_int>()).saturating_add(256);
        let mut pids = vec![0 as c_int; cap];
        let byte_cap = c_int::try_from(pids.len().saturating_mul(size_of::<c_int>())).ok()?;
        // SAFETY: `pids` is valid for `byte_cap` writable bytes.
        let written = unsafe { proc_listpids(PROC_UID_ONLY, uid, pids.as_mut_ptr().cast(), byte_cap) };
        let count = usize::try_from(written).ok()? / size_of::<c_int>();
        Some(pids.get(..count)?.iter().filter_map(|&id| u32::try_from(id).ok().filter(|&pid| pid > 0)).collect())
    }

    /// Whether `pid` was started with `expected_entry` in its environment. `None` when the system does not say, as it does
    /// not for a moment while the process begins its program, nor once it ends.
    pub(in crate::process) fn has_tree_mark(pid: u32, expected_entry: &[u8]) -> Option<bool> {
        let id = c_int::try_from(pid).ok()?;
        let mib = [CTL_KERN, KERN_PROCARGS2, id];
        let mut size: usize = 0;
        // SAFETY: queries required buffer length for `KERN_PROCARGS2`.
        if unsafe { sysctl(mib.as_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null(), 0) } != 0 || size < 5 {
            return None;
        }
        let alloc = size.saturating_add(4096).min(MAX_PROCARGS_BYTES);
        let mut buf = vec![0u8; alloc];
        let mut actual = buf.len();
        // SAFETY: `buf` is valid for `actual` writable bytes.
        if unsafe { sysctl(mib.as_ptr(), 3, buf.as_mut_ptr().cast(), &mut actual, std::ptr::null(), 0) } != 0 {
            return None;
        }
        let env = buf.get(..actual).and_then(environment);
        Some(env.is_some_and(|env| env.split(|&b| b == 0).any(|entry| entry == expected_entry)))
    }

    /// What is behind the arguments in `data`, which is what `KERN_PROCARGS2` says.
    fn environment(data: &[u8]) -> Option<&[u8]> {
        let argc = usize::try_from(i32::from_ne_bytes(data.get(..4)?.try_into().ok()?)).ok()?;
        // Skip `argc` (4 bytes), `exec_path\0`, alignment NULs, and `argc` argv strings.
        let mut pos = 4 + data.get(4..)?.iter().position(|&b| b == 0)? + 1;
        while data.get(pos) == Some(&0) {
            pos += 1;
        }
        for _ in 0..argc {
            pos += data.get(pos..)?.iter().position(|&b| b == 0)? + 1;
        }
        data.get(pos..)
    }

    pub(in crate::process) fn boot_id() -> Option<String> {
        const KERN_BOOTTIME: c_int = 21;
        let mib = [CTL_KERN, KERN_BOOTTIME];
        let mut buf = [0u64; 2];
        let mut size = size_of_val(&buf);
        // SAFETY: `buf` is 8-byte aligned and holds 16 writable bytes (`struct timeval` on 64-bit macOS).
        if unsafe { sysctl(mib.as_ptr(), 2, buf.as_mut_ptr().cast(), &mut size, std::ptr::null(), 0) } != 0 || size == 0
        {
            return None;
        }
        Some(format!("{:016x}:{:016x}", buf[0], buf[1]))
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::fs;
    use std::io::ErrorKind;

    use super::{ProcessStamp, UnixProcess};

    pub(in crate::process) fn process_birth(pid: u32) -> crate::process::ProcessBirth {
        use std::ffi::c_int;
        use std::io;

        use super::{ESRCH, kill};
        use crate::process::ProcessBirth;

        let Ok(id) = c_int::try_from(pid).map_err(|_| ()).and_then(|id| (id > 0).then_some(id).ok_or(())) else {
            return ProcessBirth::Unknown;
        };
        match fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => {
                let Some(close) = stat.rfind(')') else { return ProcessBirth::Unknown };
                let Some(mut fields) = stat.get(close + 1..).map(str::split_whitespace) else {
                    return ProcessBirth::Unknown;
                };
                let Some(state) = fields.next() else { return ProcessBirth::Unknown };
                if state.starts_with('Z') {
                    return ProcessBirth::Ended;
                }
                fields
                    .nth(18)
                    .and_then(|s| s.parse::<u64>().ok())
                    .filter(|&t| t > 0)
                    .map_or(ProcessBirth::Unknown, ProcessBirth::Running)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                // SAFETY: signal 0 sends nothing; under `hidepid=2` another user's live process is `EPERM`, not `ESRCH`.
                let rc = unsafe { kill(id, 0) };
                if rc != 0 && io::Error::last_os_error().raw_os_error() == Some(ESRCH) {
                    ProcessBirth::Ended
                } else {
                    ProcessBirth::Unknown
                }
            }
            Err(_) => ProcessBirth::Unknown,
        }
    }

    pub(in crate::process) fn process_of(pid: u32) -> Option<UnixProcess> {
        if pid == 0 {
            return None;
        }
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let close = stat.rfind(')')?;
        let mut fields = stat.get(close + 1..)?.split_whitespace();
        let state = fields.next()?;
        if state.starts_with('Z') {
            return None;
        }
        let ppid: u32 = fields.next()?.parse().ok()?;
        let pgid: u32 = fields.next()?.parse().ok()?;
        // Field 22 of `/proc/<pid>/stat` is 19 fields after `state` (field 3): `ppid`(4), `pgrp`(5), then 16 more.
        let starttime: u64 = fields.nth(16)?.parse().ok()?;
        let stamp = ProcessStamp { abstime: Some(starttime), start_us: starttime };
        // Who started it is not on record here once that one has gone. Its environment tells whose it is.
        let (names, started_by) = ([None; 2], [None; 2]);
        let is_born_of_system = false;
        Some(UnixProcess { pid, ppid, pgid, stamp, started_key: starttime, is_born_of_system, names, started_by })
    }

    pub(super) fn pids() -> Option<Vec<u32>> {
        let entries = fs::read_dir("/proc").ok()?.flatten();
        Some(entries.filter_map(|entry| entry.file_name().to_str()?.parse().ok()).collect())
    }

    pub(in crate::process) fn has_tree_mark(pid: u32, expected_entry: &[u8]) -> Option<bool> {
        match fs::read(format!("/proc/{pid}/environ")) {
            Ok(bytes) => Some(bytes.split(|&b| b == 0).any(|entry| entry == expected_entry)),
            // It is another user's, or it has ended.
            Err(error) if matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::NotFound) => Some(false),
            Err(_) => None,
        }
    }

    pub(in crate::process) fn boot_id() -> Option<String> {
        fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod imp {
    use super::{ProcessStamp, UnixProcess};

    pub(in crate::process) fn process_birth(_pid: u32) -> crate::process::ProcessBirth {
        crate::process::ProcessBirth::Unknown
    }

    pub(in crate::process) fn process_of(_pid: u32) -> Option<UnixProcess> {
        let _ = ProcessStamp { abstime: None, start_us: 0 };
        None
    }

    pub(super) fn pids() -> Option<Vec<u32>> {
        None
    }

    pub(in crate::process) fn has_tree_mark(_pid: u32, _expected_entry: &[u8]) -> Option<bool> {
        None
    }

    pub(in crate::process) fn boot_id() -> Option<String> {
        None
    }
}

use imp::pids;
pub(super) use imp::{boot_id, has_tree_mark, process_birth, process_of};
