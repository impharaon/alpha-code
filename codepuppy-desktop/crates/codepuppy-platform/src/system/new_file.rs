//! A file that is there as a whole or not at all, and the names nobody else uses that takes.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use codepuppy_workspace::FreePlaceKind;

use crate::hardening::rename_exclusive;

/// Has `write` fill a new file beside `to`, which then takes the place of `to` in one step. No link is
/// followed to it, and when that fails nothing but this file is taken away.
pub(super) fn put_in_place(to: &Path, write: impl FnOnce(&Path, File) -> io::Result<()>) -> io::Result<()> {
    put(to, write, |beside| fs::rename(beside, to))
}

/// Like [`put_in_place`] where nothing has the name `to`. What got it meanwhile stays: `AlreadyExists`.
pub(crate) fn put_where_free(to: &Path, write: impl FnOnce(&Path, File) -> io::Result<()>) -> io::Result<()> {
    put(to, write, |beside| place_where_free(beside, to).map(drop))
}

/// Places `from` at `to` only when nothing currently exists at `to`, never overwriting a concurrent creator:
/// tries atomic `hard_link`, then platform exclusive rename (`renamex_np(RENAME_EXCL)` / `MoveFileExW(..., 0)`),
/// then `O_CREAT | O_EXCL` copy + fsync on filesystems that support neither (such as macOS exFAT).
pub(crate) fn place_where_free(from: &Path, to: &Path) -> io::Result<FreePlaceKind> {
    match fs::hard_link(from, to) {
        Ok(()) => {
            fs::remove_file(from).ok();
            return Ok(FreePlaceKind::AtomicHardLink);
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Err(error),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::Unsupported | ErrorKind::InvalidInput | ErrorKind::PermissionDenied
            ) => {}
        Err(error) => return Err(error),
    }
    match rename_exclusive(from, to) {
        Ok(()) => return Ok(FreePlaceKind::AtomicExclusiveRename),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Err(error),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::Unsupported | ErrorKind::InvalidInput | ErrorKind::PermissionDenied
            ) => {}
        Err(error) => return Err(error),
    }
    let mut dst = OpenOptions::new().write(true).create_new(true).open(to)?;
    let copied = (|| -> io::Result<()> {
        let mut src = File::open(from)?;
        io::copy(&mut src, &mut dst)?;
        if let Ok(meta) = fs::metadata(from) {
            fs::set_permissions(to, meta.permissions()).ok();
        }
        dst.sync_all()
    })();
    drop(dst);
    match copied {
        Ok(()) => {
            fs::remove_file(from).ok();
            Ok(FreePlaceKind::ExclusiveCreateCopy)
        }
        Err(error) => {
            fs::remove_file(to).ok();
            Err(error)
        }
    }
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
