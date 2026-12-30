//! The programs that run for this user, and where they listen on this computer.
//!
//! The system tells this through `libproc`, which has no other interface than C; a look at all of them starts no
//! program. What it fills in is read at the places the headers of the system give each field
//! (`sys/proc_info.h`, `sys/resource.h`), which are part of the interface programs are linked against.

use std::io;

use codepuppy_extensions::local_app::RunningProgram;
use codepuppy_workspace::ObjectIdentity;

/// What runs now, as one look finds it. Where a program listens is asked of those only that `matters` picks by
/// their file; the others are listed without. A program that ends meanwhile is left out, and one the system does not say
/// it all of is marked as that.
pub fn running_programs(matters: impl Fn(&str) -> bool) -> io::Result<Vec<RunningProgram>> {
    #[cfg(target_os = "macos")]
    return macos::running(&matters);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = matters;
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Whether a program of this user has `file` open and can write into it. `false` also where the system does not say.
pub(crate) fn is_open_to_write(file: ObjectIdentity) -> bool {
    #[cfg(target_os = "macos")]
    return macos::is_open_to_write(file);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = file;
        false
    }
}

/// When the process `id` was born, by the clock of the system that only goes on: with it the process is told from
/// a later one of the same number. `None` when there is none, and where the system does not say.
pub fn born_at(id: u32) -> Option<u64> {
    match crate::process::process_birth(id) {
        crate::process::ProcessBirth::Running(born) => Some(born),
        crate::process::ProcessBirth::Ended | crate::process::ProcessBirth::Unknown => None,
    }
}

/// The number of this process, and [when it was born](born_at).
pub fn this_process() -> (u32, Option<u64>) {
    let id = std::process::id();
    (id, born_at(id))
}

#[cfg(target_os = "macos")]
mod libproc;

#[cfg(target_os = "macos")]
mod macos {
    use std::net::{Ipv4Addr, Ipv6Addr};
    use std::os::unix::fs::FileTypeExt;
    use std::path::Path;
    use std::{fs, io};

    use codepuppy_extensions::local_app::RunningProgram;
    use codepuppy_workspace::ObjectIdentity;

    use super::libproc::{self, Record};
    use crate::fence::unsafe_character;
    use crate::process::{ProcessBirth, process_birth};

    /// More than any chain of parents is long. One read while it changes might lead back to itself.
    const LONGEST_CHAIN: usize = 256;

    /// `struct proc_bsdinfo`.
    const MARKS: usize = 0;
    const PARENT: usize = 16;
    /// `PROC_FLAG_EXEC`.
    const HAS_BEGUN: u32 = 0x4000;
    /// `struct rusage_info_v4`.
    const BORN_AT: usize = 80;
    /// `struct proc_fdinfo`: eight bytes for each.
    const OPEN_FILE_BYTES: usize = 8;
    const IS_FILE: u32 = 1;
    const IS_SOCKET: u32 = 2;
    /// `struct vnode_fdinfo`: how it is open, the volume of the file and its number there.
    const OPEN_FOR: usize = 0;
    const VOLUME: usize = 24;
    const NUMBER: usize = 32;
    /// `FWRITE`.
    const WRITING: u32 = 2;
    /// `struct socket_fdinfo`.
    const SOCKET_OPTIONS: usize = 188;
    const SOCKET_KIND: usize = 256;
    const LOCAL_PORT: usize = 268;
    const IP_VERSION: usize = 288;
    const LOCAL_ADDRESS: usize = 312;
    const TCP_STATE: usize = 344;
    const LOCAL_PATH: usize = 282;
    const LONGEST_PATH: usize = 104;
    const KIND_TCP: u32 = 2;
    const KIND_LOCAL: u32 = 3;
    const TCP_LISTENS: u32 = 1;
    const ACCEPTS: u16 = 2;
    const IPV4: u8 = 1;
    const IPV6: u8 = 2;

    fn u16_at(record: &[u8], at: usize) -> Option<u16> {
        Some(u16::from_ne_bytes(record.get(at..at + 2)?.try_into().ok()?))
    }

    fn u32_at(record: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_ne_bytes(record.get(at..at + 4)?.try_into().ok()?))
    }

    fn u64_at(record: &[u8], at: usize) -> Option<u64> {
        Some(u64::from_ne_bytes(record.get(at..at + 8)?.try_into().ok()?))
    }

    pub(super) fn born_at(id: i32) -> Option<u64> {
        u64_at(&libproc::record(id, Record::Usage)?, BORN_AT)
    }

    fn parent_of(id: i32) -> Option<i32> {
        let parent = u32_at(&libproc::record(id, Record::Process)?, PARENT)?;
        i32::try_from(parent).ok().filter(|parent| *parent > 1)
    }

    /// The group the system counts the work of `id` to. Whatever a program starts stays in its own, also once
    /// its parents are gone; what the system starts for the user has one for itself.
    fn work_of(id: i32) -> Option<u64> {
        u64_at(&libproc::record(id, Record::Coalition)?, 0).filter(|of| *of != 0)
    }

    /// This process, as others are held against it.
    pub(super) struct Own {
        id: i32,
        born_at: u64,
        work: Option<u64>,
    }

    impl Own {
        pub fn now() -> io::Result<Self> {
            let id = i32::try_from(std::process::id()).map_err(io::Error::other)?;
            let born_at = born_at(id).ok_or_else(|| io::Error::other("this process is not listed"))?;
            Ok(Self { id, born_at, work: work_of(id) })
        }

        /// Whether `id` is this process or was started by it, however long ago. `None` when the system does not say
        /// what its work is counted to: its parents alone cannot rule it out, since they may be gone.
        fn started(&self, id: i32) -> Option<bool> {
            let is_our_work = self.work.zip(work_of(id)).map(|(ours, its)| ours == its);
            if self.is_above(id) { Some(true) } else { is_our_work }
        }

        fn is_above(&self, mut id: i32) -> bool {
            for _ in 0..LONGEST_CHAIN {
                if id == self.id {
                    return born_at(id) == Some(self.born_at);
                }
                let Some(parent) = parent_of(id) else { return false };
                id = parent;
            }
            false
        }

        /// `program`, which the process `id` runs, with whose it is and where it listens. `None` when it ended
        /// meanwhile.
        pub fn look_at(&self, id: i32, mut program: RunningProgram) -> Option<RunningProgram> {
            let is_ours = self.started(id);
            program.is_ours = is_ours == Some(true);
            program.is_unclear = !listens(id, &mut program) || is_ours.is_none();
            let has_ended = || matches!(process_birth(id.unsigned_abs()), ProcessBirth::Ended);
            (!program.is_unclear || !has_ended()).then_some(program)
        }
    }

    pub(super) fn running(matters: &dyn Fn(&str) -> bool) -> io::Result<Vec<RunningProgram>> {
        let own = Own::now()?;
        let listed = libproc::processes()?.into_iter().filter(|id| *id > 0);
        let running = listed.filter_map(|id| {
            let executable = libproc::executable(id)?;
            let program = RunningProgram { executable, ..RunningProgram::default() };
            if matters(&program.executable) { own.look_at(id, program) } else { Some(program) }
        });
        Ok(running.collect())
    }

    /// Whether `id` is a program, and not one this process is only about to start: that has a copy of all that is open
    /// here until it begins, and loses it then. `None` when it ended meanwhile.
    fn has_begun(id: i32) -> Option<bool> {
        let process = libproc::record(id, Record::Process)?;
        Some(u32_at(&process, PARENT)? != std::process::id() || u32_at(&process, MARKS)? & HAS_BEGUN != 0)
    }

    pub(super) fn is_open_to_write(file: ObjectIdentity) -> bool {
        let is_it = |open: &[u8]| {
            // The volume is a signed number of four bytes there.
            let volume = i64::from(u32_at(open, VOLUME)?.cast_signed()).cast_unsigned();
            let is_it = volume == file.volume && u64_at(open, NUMBER)? == file.object;
            Some(is_it && u32_at(open, OPEN_FOR)? & WRITING != 0)
        };
        let has_it = |id: i32| {
            let open = libproc::open_files(id).unwrap_or_default();
            open.as_chunks::<OPEN_FILE_BYTES>().0.iter().any(|entry| {
                let (Some(number), Some(IS_FILE)) = (u32_at(entry, 0), u32_at(entry, 4)) else { return false };
                let open = i32::try_from(number).ok().and_then(|number| libproc::file(id, number));
                open.and_then(|open| is_it(&open)) == Some(true)
            })
        };
        // It may have begun after it was looked at, and what it had until then is no more: it is looked at again.
        let writes = |id: i32| has_it(id) && has_begun(id) == Some(true) && has_it(id);
        libproc::processes().is_ok_and(|all| all.into_iter().any(|id| id > 0 && writes(id)))
    }

    /// Notes in `program` where the process `id` listens. `false` when the system does not say.
    fn listens(id: i32, program: &mut RunningProgram) -> bool {
        let Some(open) = libproc::open_files(id) else { return false };
        for file in open.as_chunks::<OPEN_FILE_BYTES>().0 {
            let (Some(number), Some(IS_SOCKET)) = (u32_at(file, 0), u32_at(file, 4)) else { continue };
            let Some(socket) = i32::try_from(number).ok().and_then(|number| libproc::socket(id, number)) else {
                continue;
            };
            program.ports.extend(port_of(&socket).filter(|port| !program.ports.contains(port)));
            let place = path_of(&socket).and_then(|path| real_socket(Path::new(&path)));
            program.sockets.extend(place.filter(|path| !program.sockets.contains(path)));
        }
        true
    }

    /// The port of `socket` that this computer reaches it at, when it listens.
    fn port_of(socket: &[u8]) -> Option<u16> {
        let listens = u32_at(socket, SOCKET_KIND)? == KIND_TCP && u32_at(socket, TCP_STATE)? == TCP_LISTENS;
        let address: [u8; 16] = socket.get(LOCAL_ADDRESS..LOCAL_ADDRESS + 16)?.try_into().ok()?;
        let [.., a, b, c, d] = address;
        let of_v4 = |address: Ipv4Addr| address.is_loopback() || address.is_unspecified();
        let version = *socket.get(IP_VERSION)?;
        let is_here = if version & IPV4 != 0 {
            of_v4(Ipv4Addr::new(a, b, c, d))
        } else if version & IPV6 != 0 {
            let address = Ipv6Addr::from(address);
            address.is_loopback() || address.is_unspecified() || address.to_ipv4_mapped().is_some_and(of_v4)
        } else {
            false
        };
        // In the order of the network, in the first half of a whole number.
        let port = u16::from_be(u16_at(socket, LOCAL_PORT)?);
        (listens && is_here && port != 0).then_some(port)
    }

    /// Where the socket that was made at `path` really lies. `None` when something else is there by now, and for a
    /// place the fence of a connector cannot name.
    fn real_socket(path: &Path) -> Option<String> {
        let is_there = fs::symlink_metadata(path).ok()?.file_type().is_socket();
        let real =
            fs::canonicalize(path.parent()?).ok()?.join(path.file_name()?).into_os_string().into_string().ok()?;
        (is_there && !real.contains(unsafe_character)).then_some(real)
    }

    /// The path of `socket`, when it is one of this computer that takes connections.
    fn path_of(socket: &[u8]) -> Option<String> {
        let accepts = u32_at(socket, SOCKET_KIND)? == KIND_LOCAL && u16_at(socket, SOCKET_OPTIONS)? & ACCEPTS != 0;
        let path = socket.get(LOCAL_PATH..LOCAL_PATH + LONGEST_PATH)?;
        let end = path.iter().position(|byte| *byte == 0).filter(|end| *end > 0)?;
        let path = std::str::from_utf8(path.get(..end)?).ok()?;
        accepts.then(|| path.to_owned())
    }
}

#[cfg(all(test, target_os = "macos"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
