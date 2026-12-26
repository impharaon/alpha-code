//! Windows job-object containment and handle-verified process termination.
//!
//! Every [`ManagedChild`](super::ManagedChild) on Windows is spawned suspended, assigned to an
//! unnamed job object without breakaway permission (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), and only
//! then resumed. Every process the child starts—detached or not, and even after the child or an
//! intermediate launcher has exited—stays inside that job; no process started by the user outside
//! it can ever enter it. "Gone" means `ActiveProcesses == 0` in the job; `taskkill` by process id
//! is never used.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use super::{DRAIN_POLL, TreeSignal, left_behind};

type Handle = *mut c_void;
type Bool = i32;

const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
const CREATE_SUSPENDED: u32 = 0x0000_0004;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CTRL_BREAK_EVENT: u32 = 1;

const JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION: i32 = 1;
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

const PROCESS_TERMINATE: u32 = 0x0001;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

const TH32CS_SNAPTHREAD: u32 = 0x0000_0004;
const THREAD_SUSPEND_RESUME: u32 = 0x0002;

/// Difference between Windows FILETIME epoch (1601-01-01) and Unix epoch (1970-01-01) in 100ns ticks.
const WINDOWS_TO_UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;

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
    fn CreateToolhelp32Snapshot(flags: u32, th32_process_id: u32) -> Handle;
    fn Thread32First(snapshot: Handle, entry: *mut ThreadEntry32) -> Bool;
    fn Thread32Next(snapshot: Handle, entry: *mut ThreadEntry32) -> Bool;
    fn OpenThread(desired_access: u32, inherit_handle: Bool, thread_id: u32) -> Handle;
    fn ResumeThread(thread: Handle) -> u32;
    fn CloseHandle(object: Handle) -> Bool;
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
        let mut limits = JobObjectExtendedLimitInformation::default();
        limits.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let Ok(limits_len) = u32::try_from(size_of::<JobObjectExtendedLimitInformation>()) else {
            return Err(io::Error::other("job limit struct size overflow"));
        };
        // SAFETY: `job.0` is valid and `limits` has exact byte size `limits_len`.
        let configured = unsafe {
            SetInformationJobObject(
                job.0,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                (&raw const limits).cast(),
                limits_len,
            )
        };
        if configured == 0 {
            return Err(io::Error::last_os_error());
        }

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

    pub(super) fn is_left(&self) -> bool {
        self.active_processes().is_none_or(|active| active > 0)
    }

    pub(super) fn signal(&self, force: bool, timeout: Duration) -> TreeSignal {
        match self.active_processes() {
            Some(0) => return TreeSignal::Gone,
            None if force => return TreeSignal::Failed,
            _ => {}
        }
        if !force {
            // Verify the leader handle still belongs to this job and matches its creation stamp right before CTRL_BREAK.
            // Holding `proc_handle` open prevents Windows from reusing `leader_pid` during the call.
            // SAFETY: opens leader process for limited query if it still exists.
            let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, self.leader_pid) };
            if !raw.is_null() {
                let proc_handle = OwnedHandle(raw);
                let mut in_job: Bool = 0;
                // SAFETY: both `proc_handle.0` and `self.job.0` are valid handles.
                let checked = unsafe { IsProcessInJob(proc_handle.0, self.job.0, &mut in_job) } != 0 && in_job != 0;
                if checked && creation_ticks(proc_handle.0) == Some(self.leader_creation) {
                    // SAFETY: `self.leader_pid` leads its own console process group (`CREATE_NEW_PROCESS_GROUP`)
                    // and its handle is pinned open and verified in this job right above.
                    let _ = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, self.leader_pid) };
                }
            }
            return TreeSignal::Delivered;
        }

        // SAFETY: terminates every process currently inside `self.job.0` atomically in the kernel.
        if unsafe { TerminateJobObject(self.job.0, 1) } == 0 {
            return if self.active_processes() == Some(0) { TreeSignal::Gone } else { TreeSignal::Failed };
        }
        let deadline = Instant::now() + timeout;
        loop {
            match self.active_processes() {
                Some(0) => return TreeSignal::Delivered,
                _ if Instant::now() >= deadline => return TreeSignal::Failed,
                _ => thread::sleep(DRAIN_POLL),
            }
        }
    }
}

/// Terminates a leftover Windows process recorded by an earlier run, verifying its creation time
/// on the open process handle immediately before `TerminateProcess` (never `taskkill` by bare id).
pub(super) fn signal_verified_leftover(pid: u32, started_ms: u64, force: bool) -> TreeSignal {
    if pid <= 4 || pid == std::process::id() {
        return TreeSignal::Gone;
    }
    let access =
        if force { PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE } else { PROCESS_QUERY_LIMITED_INFORMATION };
    // SAFETY: opens `pid` with requested rights; holding the returned handle prevents PID reuse.
    let raw = unsafe { OpenProcess(access, 0, pid) };
    if raw.is_null() {
        return TreeSignal::Gone;
    }
    let handle = OwnedHandle(raw);
    let Some(ticks) = creation_ticks(handle.0) else {
        return TreeSignal::Gone;
    };
    let created_ms = ticks.saturating_sub(WINDOWS_TO_UNIX_EPOCH_TICKS) / 10_000;
    if created_ms.abs_diff(started_ms) > left_behind::SAME_START_MS {
        return TreeSignal::Gone;
    }
    if !force {
        // SAFETY: `handle` is pinned open and creation time matched `started_ms` right above.
        let _ = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) };
        return TreeSignal::Delivered;
    }
    // SAFETY: `handle.0` is verified to be the exact process started at `started_ms`.
    if unsafe { TerminateProcess(handle.0, 1) } != 0 { TreeSignal::Delivered } else { TreeSignal::Failed }
}
