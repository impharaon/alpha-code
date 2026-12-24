//! A file that is there as a whole or not at all, and the names nobody else uses that takes.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Has `write` fill a new file beside `to`, which then takes the place of `to` in one step. No link is
/// followed to it, and when that fails nothing but this file is taken away.
pub(super) fn put_in_place(to: &Path, write: impl FnOnce(&Path, File) -> io::Result<()>) -> io::Result<()> {
    let folder = to.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let (beside, file) = with_own_name(folder, |beside| OpenOptions::new().write(true).create_new(true).open(beside))?;
    let done = write(&beside, file).and_then(|()| fs::rename(&beside, to));
    if done.is_err() {
        fs::remove_file(&beside).ok();
    }
    done
}

/// Has `make` make something new in `folder`, under a name of its own. `make` refuses one that is there.
pub(super) fn with_own_name<T>(folder: &Path, make: impl Fn(&Path) -> io::Result<T>) -> io::Result<(PathBuf, T)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let own = folder.join(format!("{}{}", own_names(), NEXT.fetch_add(1, Ordering::Relaxed)));
        match make(&own) {
            // An earlier process of the same number left it.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            made => return made.map(|made| (own, made)),
        }
    }
}

/// What the names of this process begin with.
pub(super) fn own_names() -> String {
    format!(".codepuppy-{}-", std::process::id())
}
