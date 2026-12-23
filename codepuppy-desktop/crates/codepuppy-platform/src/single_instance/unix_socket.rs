//! The door of a data root on systems with sockets in the file system.

use std::fs::{DirBuilder, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::Door;
use crate::hardening::restrict_directory_to_owner;

/// Where the sockets of every user are. A socket's path has about a hundred bytes, which the temporary
/// directory of a macOS user nearly fills by itself.
const SHARED: &str = "/tmp";

pub(super) struct UnixSocketDoor {
    /// The data root. The lock is on the directory itself, so no copy of its name can miss it.
    root: PathBuf,
    socket: PathBuf,
}

impl UnixSocketDoor {
    /// The door called `name` to `root`, in the folder of the user `root` belongs to.
    pub(super) fn of(root: &Path, name: &str) -> io::Result<Self> {
        let user = std::fs::metadata(root)?.uid();
        let folder = Path::new(SHARED).join(format!("codepuppy-{user}"));
        match DirBuilder::new().mode(0o700).create(&folder) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        // Anyone may make a folder there under this name. One that is a link or somebody else's is not used.
        let made = std::fs::symlink_metadata(&folder)?;
        if !made.is_dir() || made.uid() != user {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        restrict_directory_to_owner(&folder)?;
        Ok(Self { root: root.to_owned(), socket: folder.join(format!("{name}.sock")) })
    }

    #[cfg(test)]
    pub(super) fn socket(&self) -> &Path {
        &self.socket
    }
}

impl Door for UnixSocketDoor {
    type Listener = UnixListener;
    type Stream = UnixStream;

    fn lock_target(&self) -> io::Result<File> {
        File::open(&self.root)
    }

    fn open(&self) -> io::Result<(UnixListener, Vec<u8>)> {
        // The lock is held: whoever bound this socket is gone.
        self.remove();
        Ok((UnixListener::bind(&self.socket)?, Vec::new()))
    }

    fn accept(listener: &UnixListener) -> io::Result<UnixStream> {
        listener.accept().map(|(stream, _)| stream)
    }

    fn knock(&self) -> io::Result<(UnixStream, Vec<u8>)> {
        // The folder lets nobody else in, so there is nothing to know.
        Ok((UnixStream::connect(&self.socket)?, Vec::new()))
    }

    fn limit(stream: &UnixStream, within: Duration) -> io::Result<()> {
        stream.set_read_timeout(Some(within))?;
        stream.set_write_timeout(Some(within))
    }

    fn remove(&self) {
        std::fs::remove_file(&self.socket).ok();
    }
}
