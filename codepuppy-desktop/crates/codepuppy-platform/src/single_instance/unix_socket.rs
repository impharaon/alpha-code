//! The door of a data root on systems with sockets in the file system.

use std::fs::{DirBuilder, File, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{Door, LOOK_AGAIN_AT_MOST};
use crate::hardening::restrict_directory_to_owner;

/// Where the sockets of every user are. A socket's path has about a hundred bytes, which the temporary
/// directory of a macOS user nearly fills by itself.
const SHARED: &str = "/tmp";

pub(super) struct UnixSocketDoor {
    /// The data root. The lock is on the directory itself, so no copy of its name can miss it.
    root: PathBuf,
    /// Whose it is.
    user: u32,
    folder: PathBuf,
    socket: PathBuf,
}

impl UnixSocketDoor {
    /// The door called `name` to `root`, in the folder of the user `root` belongs to.
    pub(super) fn of(root: &Path, name: &str) -> io::Result<Self> {
        let user = std::fs::metadata(root)?.uid();
        let folder = Path::new(SHARED).join(format!("codepuppy-{user}"));
        let socket = folder.join(format!("{name}.sock"));
        Ok(Self { root: root.to_owned(), user, folder, socket })
    }

    /// Makes sure that the folder is there and nobody else's: anyone may make one under its name.
    pub(super) fn ready(&self) -> io::Result<()> {
        match DirBuilder::new().mode(0o700).create(&self.folder) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        // One that is a link or somebody else's is not used.
        let made = std::fs::symlink_metadata(&self.folder)?;
        if !made.is_dir() || made.uid() != self.user {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        restrict_directory_to_owner(&self.folder)
    }

    #[cfg(test)]
    pub(super) fn socket(&self) -> &Path {
        &self.socket
    }
}

impl Door for UnixSocketDoor {
    type Listener = UnixListener;
    type Stream = UnixStream;

    fn lock_target(&self) -> io::Result<Option<File>> {
        File::open(&self.root).map(Some)
    }

    /// The lock is on the folder, for as long as this takes.
    fn alone(&self) -> Option<File> {
        self.ready().ok()?;
        let folder = File::open(&self.folder).ok()?;
        let deadline = Instant::now() + LOOK_AGAIN_AT_MOST;
        while matches!(folder.try_lock(), Err(TryLockError::WouldBlock)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        Some(folder)
    }

    fn open(&self) -> io::Result<(UnixListener, Vec<u8>)> {
        self.ready()?;
        // The place is this process's: whoever bound this socket is gone.
        self.remove();
        Ok((UnixListener::bind(&self.socket)?, Vec::new()))
    }

    fn accept(listener: &UnixListener) -> io::Result<UnixStream> {
        listener.accept().map(|(stream, _)| stream)
    }

    fn knock(&self) -> io::Result<(UnixStream, Vec<u8>)> {
        self.ready()?;
        // The folder lets nobody else in, so there is nothing to know.
        Ok((UnixStream::connect(&self.socket)?, Vec::new()))
    }

    fn limit(stream: &UnixStream, within: Duration) -> io::Result<()> {
        stream.set_read_timeout(Some(within))?;
        stream.set_write_timeout(Some(within))
    }

    fn never_wait(stream: &UnixStream) -> io::Result<()> {
        stream.set_nonblocking(true)
    }

    fn remove(&self) {
        std::fs::remove_file(&self.socket).ok();
    }

    fn notes(&self) -> io::Result<PathBuf> {
        self.ready()?;
        Ok(self.socket.with_extension("children"))
    }
}
