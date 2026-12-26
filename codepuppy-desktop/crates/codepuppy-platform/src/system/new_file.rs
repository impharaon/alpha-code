//! A file that is there as a whole or not at all, and the names nobody else uses that takes.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::hardening::create_empty_exclusive;

/// Has `write` fill a new file beside `to`, which then takes the place of `to` in one step. No link is
/// followed to it, and when that fails nothing but this file is taken away.
pub(super) fn put_in_place(to: &Path, write: impl FnOnce(&Path, File) -> io::Result<()>) -> io::Result<()> {
    put(to, write, |beside| fs::rename(beside, to))
}

/// Like [`put_in_place`] where nothing has the name `to`. What got it meanwhile stays: `AlreadyExists`.
pub(crate) fn put_where_free(to: &Path, write: impl FnOnce(&Path, File) -> io::Result<()>) -> io::Result<()> {
    put(to, write, |beside| match fs::hard_link(beside, to) {
        Ok(()) => {
            fs::remove_file(beside).ok();
            Ok(())
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Err(error),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::Unsupported | ErrorKind::InvalidInput | ErrorKind::PermissionDenied
            ) =>
        {
            create_empty_exclusive(to)?;
            let meta = fs::symlink_metadata(to)?;
            if !meta.is_file() || meta.len() != 0 {
                return Err(io::Error::from(ErrorKind::AlreadyExists));
            }
            if let Err(err) = fs::rename(beside, to) {
                if fs::symlink_metadata(to).is_ok_and(|m| m.is_file() && m.len() == 0) {
                    let _ = fs::remove_file(to);
                }
                return Err(err);
            }
            Ok(())
        }
        Err(error) => Err(error),
    })
}

fn put(
    to: &Path,
    write: impl FnOnce(&Path, File) -> io::Result<()>,
    name: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let folder = to.parent().ok_or(ErrorKind::InvalidInput)?;
    let (beside, file) = with_own_name(folder, |beside| OpenOptions::new().write(true).create_new(true).open(beside))?;
    let done = write(&beside, file).and_then(|()| name(&beside));
    if done.is_err() {
        fs::remove_file(&beside).ok();
    }
    done
}

/// Has `make` make something new in `folder`, under a name of its own. `make` refuses one that is there.
pub(crate) fn with_own_name<T>(folder: &Path, make: impl Fn(&Path) -> io::Result<T>) -> io::Result<(PathBuf, T)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let own = folder.join(format!("{}{}", own_names(), NEXT.fetch_add(1, Ordering::Relaxed)));
        match make(&own) {
            // An earlier process of the same number left it.
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            made => return made.map(|made| (own, made)),
        }
    }
}

/// What the names of this process begin with.
pub(super) fn own_names() -> String {
    format!(".codepuppy-{}-", std::process::id())
}
