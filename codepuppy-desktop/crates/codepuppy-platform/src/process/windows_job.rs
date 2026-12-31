//! Windows job-object containment and handle-verified process termination.
//!
//! Every [`ManagedChild`](super::ManagedChild) on Windows is spawned suspended, assigned to an
//! unnamed job object without breakaway permission (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), and only
//! then resumed. At an orderly stop, headless members are ended one by one while any member owning
//! a visible top-level window (such as an editor or browser opened via `start`) is left running and
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` is taken off before closing the job handle. Named limit:
//! if the desktop host itself dies abruptly, the kernel closes the handle and ends everything in the
//! job. `taskkill` by process id is never used.
#![allow(unsafe_code)]

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use super::{DRAIN_POLL, EndState, ProcessBirth, ProcessStamp, TreeSignal};

type Handle = *mut c_void;
type Bool = i32;

const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
const CREATE_SUSPENDED: u32 = 0x0000_0004;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CTRL_BREAK_EVENT: u32 = 1;

const JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION: i32 = 1;
const JOB_OBJECT_BASIC_PROCESS_ID_LIST: i32 = 3;
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
const ERROR_INVALID_PARAMETER: i32 = 87;
const ERROR_MORE_DATA: i32 = 234;
const ERROR_INVALID_WINDOW_HANDLE: i32 = 1400;

const PROCESS_TERMINATE: u32 = 0x0001;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

const TH32CS_SNAPTHREAD: u32 = 0x0000_0004;
const THREAD_SUSPEND_RESUME: u32 = 0x0002;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FileTime {
    low_date_time: u32,
    high_date_time: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct JobObjectBasicAccountingInformation {
    total_user_time: i64,
    total_kernel_time: i64,
    this_period_total_user_time: i64,
    this_period_total_kernel_time: i64,
    total_page_fault_count: u32,
    total_processes: u32,
    active_processes: u32,
    total_terminated_processes: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct JobObjectExtendedLimitInformation {
    basic_limit_information: JobObjectBasicLimitInformation,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ThreadEntry32 {
    size: u32,
    cnt_usage: u32,
    thread_id: u32,
    owner_process_id: u32,
    base_pri: i32,
    delta_pri: i32,
    flags: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(job_attributes: *mut c_void, name: *const u16) -> Handle;
    fn SetInformationJobObject(job: Handle, info_class: i32, info: *const c_void, info_length: u32) -> Bool;
    fn AssignProcessToJobObject(job: Handle, process: Handle) -> Bool;
    fn QueryInformationJobObject(
        job: Handle,
        info_class: i32,
        info: *mut c_void,
        info_length: u32,
        return_length: *mut u32,
    ) -> Bool;
    fn TerminateJobObject(job: Handle, exit_code: u32) -> Bool;
    fn IsProcessInJob(process_handle: Handle, job_handle: Handle, result: *mut Bool) -> Bool;
    fn OpenProcess(desired_access: u32, inherit_handle: Bool, process_id: u32) -> Handle;
    fn TerminateProcess(process: Handle, exit_code: u32) -> Bool;
    fn GetProcessTimes(
        process: Handle,
        creation_time: *mut FileTime,
        exit_time: *mut FileTime,
        kernel_time: *mut FileTime,
        user_time: *mut FileTime,
    ) -> Bool;
    fn GenerateConsoleCtrlEvent(ctrl_event: u32, process_group_id: u32) -> Bool;
    fn PeekNamedPipe(
        pipe: Handle,
        buffer: *mut c_void,
        buffer_size: u32,
        bytes_read: *mut u32,
        total_bytes_avail: *mut u32,
        bytes_left_this_message: *mut u32,
    ) -> Bool;
    fn CreateToolhelp32Snapshot(flags: u32, th32_process_id: u32) -> Handle;
    fn Thread32First(snapshot: Handle, entry: *mut ThreadEntry32) -> Bool;
    fn Thread32Next(snapshot: Handle, entry: *mut ThreadEntry32) -> Bool;
    fn OpenThread(desired_access: u32, inherit_handle: Bool, thread_id: u32) -> Handle;
    fn ResumeThread(thread: Handle) -> u32;
    fn CloseHandle(object: Handle) -> Bool;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(callback: unsafe extern "system" fn(isize, isize) -> Bool, lparam: isize) -> Bool;
    fn GetWindowThreadProcessId(hwnd: isize, process_id: *mut u32) -> u32;
    fn IsWindowVisible(hwnd: isize) -> Bool;
}

unsafe extern "system" fn collect_visible_window_pid(hwnd: isize, lparam: isize) -> Bool {
    // SAFETY: `hwnd` comes from `EnumWindows`.
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        return 1;
    }
    let mut pid = 0u32;
    // SAFETY: `pid` is writable.
    let tid = unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
    if tid == 0 || pid == 0 {
        // A window that closed concurrently (`ERROR_INVALID_WINDOW_HANDLE`) is gone; any other
        // error aborts `EnumWindows` so `visible_window_pids` reports `None` (unknown).
        return Bool::from(io::Error::last_os_error().raw_os_error() == Some(ERROR_INVALID_WINDOW_HANDLE));
    }
    // SAFETY: `EnumWindows` invokes this callback synchronously on the current thread.
    unsafe { (&mut *(lparam as *mut BTreeSet<u32>)).insert(pid) };
    1
}

/// Processes owning a visible top-level window, or `None` when enumeration failed (never an empty set).
fn visible_window_pids() -> Option<BTreeSet<u32>> {
    let mut pids = BTreeSet::new();
    // SAFETY: `collect_visible_window_pid` only accesses `pids` during this synchronous call.
    let ok = unsafe { EnumWindows(collect_visible_window_pid, (&raw mut pids) as isize) };
    (ok != 0).then_some(pids)
}

fn set_job_limit_flags(job: Handle, limit_flags: u32) -> io::Result<()> {
    let mut limits = JobObjectExtendedLimitInformation::default();
    limits.basic_limit_information.limit_flags = limit_flags;
    let len = u32::try_from(size_of::<JobObjectExtendedLimitInformation>()).map_err(io::Error::other)?;
    // SAFETY: `job` is a valid job handle and `limits` has exact byte size `len`.
    let ok =
        unsafe { SetInformationJobObject(job, JOB_OBJECT_EXTENDED_LIMIT_INFORMATION, (&raw const limits).cast(), len) };
    if ok != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

struct OwnedHandle(Handle);

// SAFETY: Win32 kernel object handles (`Job`, `Process`, `Thread`, snapshot) are process-wide
// kernel table indices safe to send and share across threads.
unsafe impl Send for OwnedHandle {}
// SAFETY: Win32 job queries and `TerminateJobObject` are thread-safe kernel calls.
unsafe impl Sync for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: `self.0` is an owned Win32 kernel handle closed once here.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn creation_ticks(process: Handle) -> Option<u64> {
    let (mut creation, mut exit, mut kernel, mut user) =
        (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
    // SAFETY: `process` is a valid process handle and all four `FileTime` pointers are writable.
    let ok = unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) };
    (ok != 0).then(|| (u64::from(creation.high_date_time) << 32) | u64::from(creation.low_date_time))
}

fn resume_process_threads(pid: u32) -> io::Result<()> {
    // SAFETY: `TH32CS_SNAPTHREAD` snapshots thread ids of the system and returns a handle or `INVALID_HANDLE_VALUE`.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snap.is_null() || snap == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snap = OwnedHandle(snap);
    let Ok(entry_size) = u32::try_from(size_of::<ThreadEntry32>()) else {
        return Err(io::Error::other("ThreadEntry32 size overflow"));
    };
    let mut entry = ThreadEntry32 { size: entry_size, ..ThreadEntry32::default() };
    // SAFETY: `snap.0` is valid and `entry.size` is initialized to `sizeof(THREADENTRY32)`.
    let mut has = unsafe { Thread32First(snap.0, &mut entry) } != 0;
    let mut resumed = false;
    while has {
        if entry.owner_process_id == pid {
            // SAFETY: opens the thread just enumerated for `ResumeThread`.
            let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.thread_id) };
            if !thread.is_null() {
                let thread = OwnedHandle(thread);
                // SAFETY: `thread.0` is a valid thread handle with `THREAD_SUSPEND_RESUME`.
                if unsafe { ResumeThread(thread.0) } != u32::MAX {
                    resumed = true;
                }
            }
        }
        entry.size = entry_size;
        // SAFETY: advances enumeration on the valid snapshot handle `snap.0`.
        has = unsafe { Thread32Next(snap.0, &mut entry) } != 0;
    }
    if resumed { Ok(()) } else { Err(io::Error::other("initial thread of child was not found")) }
}

/// What a process id in the list of a job stands for by the time it is looked at.
enum Member {
    Runs(OwnedHandle),
    /// It ended: nothing has the id, or something outside the job.
    Gone,
    /// The system did not say. It may be a window of the user.
    Unknown,
}

/// How much lies in `pipe`. An error once it has closed and nothing is left in it.
pub(super) fn bytes_in(pipe: &impl AsHandle) -> io::Result<usize> {
    let (pipe, null) = (pipe.as_handle().as_raw_handle(), std::ptr::null_mut());
    let mut bytes = 0;
    // SAFETY: the handle is open while it is borrowed. Nothing is read, and only the count is written.
    if unsafe { PeekNamedPipe(pipe, null, 0, null.cast(), &raw mut bytes, null.cast()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(usize::try_from(bytes).unwrap_or(usize::MAX))
}

/// Unnamed Win32 Job Object holding a [`ManagedChild`](super::ManagedChild) and every process it starts.
pub(super) struct WindowsJob {
    job: OwnedHandle,
    leader_pid: u32,
    leader_creation: u64,
}

impl std::fmt::Debug for WindowsJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowsJob").field("leader_pid", &self.leader_pid).finish()
    }
}

impl WindowsJob {
    /// Spawns `command` suspended, binds it into a fresh kill-on-close job object, and resumes it.
    pub(super) fn spawn(command: &mut Command) -> io::Result<(Child, Self)> {
        // SAFETY: creates a new unnamed job object owned by this process.
        let raw_job = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
        if raw_job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle(raw_job);
        set_job_limit_flags(job.0, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;

        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED);
        let mut child = command.spawn()?;
        let process_handle: Handle = child.as_raw_handle().cast();
        let leader_creation = match creation_ticks(process_handle) {
            Some(ticks) => ticks,
            None => {
                let err = io::Error::last_os_error();
                let _ = child.kill();
                let _ = child.wait();
                return Err(err);
            }
        };
        // SAFETY: `job.0` and `process_handle` are valid Win32 handles; child is suspended so no grandchild exists yet.
        if unsafe { AssignProcessToJobObject(job.0, process_handle) } == 0 {
            let err = io::Error::last_os_error();
            let _ = child.kill();
            let _ = child.wait();
            return Err(err);
        }
        let leader_pid = child.id();
        if let Err(err) = resume_process_threads(leader_pid) {
            // SAFETY: `job.0` is valid; terminates the suspended child if resuming failed.
            unsafe {
                TerminateJobObject(job.0, 1);
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(err);
        }
        Ok((child, Self { job, leader_pid, leader_creation }))
    }

    fn active_processes(&self) -> Option<u32> {
        let mut info = JobObjectBasicAccountingInformation::default();
        let len = u32::try_from(size_of::<JobObjectBasicAccountingInformation>()).ok()?;
        // SAFETY: `self.job.0` is valid and `info` is writable for `len` bytes.
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.0,
                JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION,
                (&raw mut info).cast(),
                len,
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(info.active_processes)
    }

    fn member(&self, pid: u32, access: u32) -> Member {
        // SAFETY: opens `pid` so holding the handle pins identity across job and start-time checks.
        let raw = unsafe { OpenProcess(access, 0, pid) };
        if raw.is_null() {
            let has_ended = io::Error::last_os_error().raw_os_error() == Some(ERROR_INVALID_PARAMETER);
            return if has_ended { Member::Gone } else { Member::Unknown };
        }
        let handle = OwnedHandle(raw);
        let mut in_job: Bool = 0;
        // SAFETY: both `handle.0` and `self.job.0` are valid Win32 handles.
        if unsafe { IsProcessInJob(handle.0, self.job.0, &mut in_job) } == 0 {
            return Member::Unknown;
        }
        if in_job != 0 { Member::Runs(handle) } else { Member::Gone }
    }

    /// The leader, unless its id is another one's by now.
    fn leader(&self, access: u32) -> Option<OwnedHandle> {
        match self.member(self.leader_pid, access) {
            Member::Runs(leader) => (creation_ticks(leader.0) == Some(self.leader_creation)).then_some(leader),
            Member::Gone | Member::Unknown => None,
        }
    }

    fn job_pids(&self) -> Option<Vec<u32>> {
        let hdr_words = 8 / size_of::<usize>();
        let mut cap = usize::try_from(self.active_processes()?.saturating_add(32)).ok()?;
        for _ in 0..2 {
            let mut buf = vec![0usize; hdr_words + cap];
            let len = u32::try_from(buf.len().saturating_mul(size_of::<usize>())).ok()?;
            // SAFETY: `self.job.0` is valid and `buf` is writable for `len` bytes.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.job.0,
                    JOB_OBJECT_BASIC_PROCESS_ID_LIST,
                    buf.as_mut_ptr().cast(),
                    len,
                    std::ptr::null_mut(),
                )
            };
            // SAFETY: `buf` holds at least 8 initialized header bytes (`[assigned: u32, count: u32]`).
            let [assigned, count] = unsafe { buf.as_ptr().cast::<[u32; 2]>().read_unaligned() };
            if ok != 0 {
                let slice = buf.get(hdr_words..hdr_words + usize::try_from(count).ok()?)?;
                return Some(slice.iter().filter_map(|&id| u32::try_from(id).ok()).collect());
            }
            (io::Error::last_os_error().raw_os_error() == Some(ERROR_MORE_DATA)).then_some(())?;
            cap = usize::try_from(assigned).ok()?.saturating_add(32);
        }
        None
    }

    /// Live headless members of this job, or `None` when the job, one of its members or the window list could not
    /// be read. Clears `KILL_ON_JOB_CLOSE` then, as it does where a live member owns a visible window: closing the
    /// job handle never ends a window of the user, nor what may be one.
    fn headless_members(&self) -> Option<Vec<u32>> {
        let headless = self.members_by_window().and_then(|(headless, windowed)| {
            let is_free = windowed.is_empty() || set_job_limit_flags(self.job.0, 0).is_ok();
            is_free.then_some(headless)
        });
        if headless.is_none() {
            let _ = set_job_limit_flags(self.job.0, 0);
        }
        headless
    }

    /// The live members of this job without and with a visible window. `None` when that is not known of every one.
    fn members_by_window(&self) -> Option<(Vec<u32>, Vec<u32>)> {
        if self.active_processes()? == 0 {
            return Some((Vec::new(), Vec::new()));
        }
        let visible = visible_window_pids()?;
        let mut live = Vec::new();
        for pid in self.job_pids()? {
            match self.member(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
                Member::Runs(_) => live.push(pid),
                Member::Gone => {}
                Member::Unknown => return None,
            }
        }
        Some(live.into_iter().partition(|pid| !visible.contains(pid)))
    }

    pub(super) fn is_left(&self) -> bool {
        self.headless_members().is_none_or(|headless| !headless.is_empty())
    }

    pub(super) fn kill_leader_if_headless(&self) -> io::Result<()> {
        let Some(visible) = visible_window_pids() else {
            let _ = set_job_limit_flags(self.job.0, 0);
            return Err(io::Error::other("visible window list could not be read"));
        };
        if visible.contains(&self.leader_pid) {
            let _ = set_job_limit_flags(self.job.0, 0);
            return Ok(());
        }
        if let Some(h) = self.leader(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE) {
            // SAFETY: `h.0` is verified in this job with matching creation ticks and confirmed headless.
            if unsafe { TerminateProcess(h.0, 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub(super) fn signal(&self, force: bool, timeout: Duration) -> TreeSignal {
        match self.headless_members() {
            Some(headless) if headless.is_empty() => return TreeSignal::Gone,
            None => return TreeSignal::Failed,
            Some(_) => {}
        }
        if !force {
            let Some(visible) = visible_window_pids() else {
                let _ = set_job_limit_flags(self.job.0, 0);
                return TreeSignal::Failed;
            };
            if !visible.contains(&self.leader_pid)
                && let Some(_leader) = self.leader(PROCESS_QUERY_LIMITED_INFORMATION)
            {
                // SAFETY: `self.leader_pid` leads its own console group and is verified in this job.
                let _ = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, self.leader_pid) };
            }
            return TreeSignal::Delivered;
        }

        let (deadline, mut killed) = (Instant::now() + timeout, false);
        let done = |any| if any { TreeSignal::Delivered } else { TreeSignal::Gone };
        loop {
            let Some(headless) = self.headless_members() else { return TreeSignal::Failed };
            if headless.is_empty() {
                return done(killed);
            }
            for pid in headless {
                if let Member::Runs(h) = self.member(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE)
                    && creation_ticks(h.0).is_some_and(|t| t >= self.leader_creation)
                    && unsafe { TerminateProcess(h.0, 1) } != 0
                {
                    killed = true;
                }
            }
            if Instant::now() >= deadline {
                return self.headless_members().filter(Vec::is_empty).map_or(TreeSignal::Failed, |_| done(killed));
            }
            thread::sleep(DRAIN_POLL);
        }
    }
}

pub(super) fn process_birth(pid: u32) -> crate::process::ProcessBirth {
    use crate::process::ProcessBirth;

    if pid == 0 {
        return ProcessBirth::Unknown;
    }
    if pid <= 4 {
        return ProcessBirth::Unknown;
    }
    // SAFETY: queries limited info on `pid`; null with `ERROR_INVALID_PARAMETER` means no process has `pid`.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return if io::Error::last_os_error().raw_os_error() == Some(ERROR_INVALID_PARAMETER) {
            ProcessBirth::Ended
        } else {
            ProcessBirth::Unknown
        };
    }
    let handle = OwnedHandle(raw);
    let (mut creation, mut exit, mut kernel, mut user) =
        (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
    // SAFETY: `handle.0` is a valid process handle and all four `FileTime` pointers are writable.
    if unsafe { GetProcessTimes(handle.0, &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
        return ProcessBirth::Unknown;
    }
    if exit.high_date_time != 0 || exit.low_date_time != 0 {
        return ProcessBirth::Ended;
    }
    let ticks = (u64::from(creation.high_date_time) << 32) | u64::from(creation.low_date_time);
    if ticks > 0 { ProcessBirth::Running(ticks) } else { ProcessBirth::Unknown }
}

pub(super) fn process_stamp(pid: u32) -> Option<ProcessStamp> {
    match process_birth(pid) {
        ProcessBirth::Running(ticks) => Some(ProcessStamp { abstime: Some(ticks), start_us: ticks }),
        ProcessBirth::Ended | ProcessBirth::Unknown => None,
    }
}

pub(super) fn leftover_state(pid: u32, expected: ProcessStamp) -> EndState {
    match process_birth(pid) {
        ProcessBirth::Running(ticks) if expected.matches(ProcessStamp { abstime: Some(ticks), start_us: ticks }) => {
            EndState::StillThere
        }
        // Its id is another one's now.
        ProcessBirth::Running(_) | ProcessBirth::Ended => EndState::Ended,
        ProcessBirth::Unknown => EndState::Unknown,
    }
}

/// Terminates a leftover Windows process recorded by an earlier run, verifying its exact creation
/// ticks on the open process handle immediately before `TerminateProcess` (never `taskkill` by bare id).
pub(super) fn signal_verified_leftover(pid: u32, expected: ProcessStamp, force: bool) -> TreeSignal {
    if pid <= 4 || pid == std::process::id() {
        return TreeSignal::Gone;
    }
    let access =
        if force { PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE } else { PROCESS_QUERY_LIMITED_INFORMATION };
    // SAFETY: opens `pid` with requested rights; holding the returned handle prevents PID reuse.
    let raw = unsafe { OpenProcess(access, 0, pid) };
    if raw.is_null() {
        return if io::Error::last_os_error().raw_os_error() == Some(ERROR_INVALID_PARAMETER) {
            TreeSignal::Gone
        } else {
            TreeSignal::Failed
        };
    }
    let handle = OwnedHandle(raw);
    let (mut creation, mut exit, mut kernel, mut user) =
        (FileTime::default(), FileTime::default(), FileTime::default(), FileTime::default());
    // SAFETY: `handle.0` is a valid process handle and all four `FileTime` pointers are writable.
    if unsafe { GetProcessTimes(handle.0, &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
        return TreeSignal::Failed;
    }
    if exit.high_date_time != 0 || exit.low_date_time != 0 {
        return TreeSignal::Gone;
    }
    let ticks = (u64::from(creation.high_date_time) << 32) | u64::from(creation.low_date_time);
    if !expected.matches(ProcessStamp { abstime: Some(ticks), start_us: ticks }) {
        return TreeSignal::Gone;
    }
    if !force {
        // SAFETY: `handle` is pinned open and exact creation ticks matched `expected` right above.
        let _ = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) };
        return TreeSignal::Delivered;
    }
    // SAFETY: `handle.0` is verified to be the exact process started at `expected`.
    if unsafe { TerminateProcess(handle.0, 1) } != 0 { TreeSignal::Delivered } else { TreeSignal::Failed }
}
