//! The door of a data root on systems without sockets in the file system: a port on the loopback
//! interface, and a note in a folder of this user that says which one. Any program on this computer can
//! reach the port, so the note also holds a secret a launch has to repeat. Nothing here belongs to one
//! system, and its tests run on every one.

use std::fs::{File, OpenOptions};
use std::io;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::Door;
use crate::crypto::{OsSecretSource, mint_token};
use crate::data_root::local_data_dir;
use crate::hardening::{restrict_directory_to_owner, restrict_file_to_owner};

pub(super) struct LoopbackDoor {
    folder: PathBuf,
    name: String,
}

impl LoopbackDoor {
    /// The door called `name`. Every process of this user looks for it in the one folder, whatever its shell
    /// calls the temporary directory. Without such a folder that one is better than no door.
    #[allow(clippy::unnecessary_wraps)]
    pub(super) fn of(_root: &Path, name: &str) -> io::Result<Self> {
        let folder = local_data_dir().unwrap_or_else(std::env::temp_dir);
        Ok(Self::within(&folder.join("codepuppy-instances"), name))
    }

    pub(super) fn within(folder: &Path, name: &str) -> Self {
        Self { folder: folder.to_owned(), name: name.to_owned() }
    }

    pub(super) fn ready(&self) -> io::Result<()> {
        if !self.folder.is_dir() {
            std::fs::create_dir_all(&self.folder)?;
            restrict_directory_to_owner(&self.folder)?;
        }
        Ok(())
    }

    /// The file called `kept`, to be locked. One that this user may only read is locked as well as any: a process
    /// that could not would have nothing left that only one of two can have.
    fn lock_file(&self, kept: &str) -> Option<File> {
        self.ready().ok()?;
        let path = self.folder.join(format!("{}.{kept}", self.name));
        let made = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path);
        made.or_else(|_| File::open(&path)).ok()
    }

    /// The note: the port and the secret, with a space between them.
    pub(super) fn note(&self) -> PathBuf {
        self.folder.join(format!("{}.door", self.name))
    }
}

impl Door for LoopbackDoor {
    type Listener = TcpListener;
    type Stream = TcpStream;

    fn lock_target(&self) -> io::Result<Option<File>> {
        // Not every system can lock a directory.
        Ok(self.lock_file("lock"))
    }

    fn stand_in(&self) -> Option<File> {
        self.lock_file("door.lock")
    }

    fn open(&self) -> io::Result<(TcpListener, Vec<u8>)> {
        self.ready()?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let secret = mint_token(&OsSecretSource)?.into_secret();
        let note = self.note();
        let staging = self.folder.join(format!("{}.{}.door.next", self.name, std::process::id()));
        // Nobody else can read it before the secret is in it, and knockers never see a half-written note.
        let wrote = (|| -> io::Result<()> {
            File::create(&staging)?;
            restrict_file_to_owner(&staging)?;
            std::fs::write(&staging, format!("{} {secret}", listener.local_addr()?.port()))?;
            std::fs::rename(&staging, &note)
        })();
        if let Err(error) = wrote {
            let _ = std::fs::remove_file(&staging);
            return Err(error);
        }
        Ok((listener, secret.into_bytes()))
    }

    fn accept(listener: &TcpListener) -> io::Result<TcpStream> {
        listener.accept().map(|(stream, _)| stream)
    }

    fn knock(&self) -> io::Result<(TcpStream, Vec<u8>)> {
        let note = std::fs::read_to_string(self.note())?;
        let unread = || io::Error::from(io::ErrorKind::InvalidData);
        let (port, secret) = note.split_once(' ').ok_or_else(unread)?;
        let port: u16 = port.parse().map_err(|_| unread())?;
        Ok((TcpStream::connect((Ipv4Addr::LOCALHOST, port))?, secret.as_bytes().to_vec()))
    }

    fn limit(stream: &TcpStream, within: Duration) -> io::Result<()> {
        stream.set_read_timeout(Some(within))?;
        stream.set_write_timeout(Some(within))
    }

    fn never_wait(stream: &TcpStream) -> io::Result<()> {
        stream.set_nonblocking(true)
    }

    fn remove(&self) {
        std::fs::remove_file(self.note()).ok();
    }

    fn notes(&self) -> io::Result<PathBuf> {
        self.ready()?;
        Ok(self.folder.join(format!("{}.children", self.name)))
    }
}
