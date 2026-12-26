//! A file that is there as a whole or not at all, and the names nobody else uses that takes.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_workspace::{
    CommitKind, CommitOutcome, CommitSource, ExpectedTarget, FileCommitRequest, FileFailure, FileReplacePort,
};

use crate::PlatformWorkspaceFs;

pub(crate) fn io_file_failure(error: &io::Error) -> FileFailure {
    #[cfg(unix)]
    if matches!(error.raw_os_error(), Some(28 | 69 | 122)) {
        return FileFailure::Full;
    }
    match error.kind() {
        ErrorKind::NotFound => FileFailure::Missing,
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => FileFailure::NoPermission,
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => FileFailure::Full,
        ErrorKind::IsADirectory | ErrorKind::NotADirectory => FileFailure::NotAFile,
        _ => FileFailure::Device,
    }
}

pub(crate) fn commit_save(
    store: &dyn FileReplacePort,
    root: &CanonicalDirectory,
    place: &str,
    expected: ExpectedTarget,
    write: &mut dyn FnMut(&Path) -> Result<(), FileFailure>,
) -> CommitOutcome {
    let mut req =
        FileCommitRequest { root, place, kind: CommitKind::Save, expected, source: CommitSource::WriteToPath(write) };
    store.commit_file(&mut req, &PlatformWorkspaceFs)
}

/// Has `write` fill a new file beside `to`, which then takes the place of `to` in one step. No link is
/// followed to it, and when that fails nothing but this file is taken away.
pub(super) fn put_in_place(to: &Path, write: impl FnOnce(&Path, File) -> io::Result<()>) -> io::Result<()> {
    put(to, write, |beside| fs::rename(beside, to))
}

/// Like [`put_in_place`], only where nothing stands at `to` yet (`hard_link`). Volumes without hard
/// links go through the single `codepuppy-storage` `FileReplacePort::commit_file` executor (I-45).
pub(crate) fn put_where_free(to: &Path, write: impl FnOnce(&Path, File) -> io::Result<()>) -> io::Result<()> {
    put(to, write, |beside| fs::hard_link(beside, to).inspect(|()| drop(fs::remove_file(beside))))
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn put_where_free_places_atomically_via_hard_link_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("cp-new-file-{}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        fs::create_dir_all(&dir).unwrap();

        let target = dir.join("result.md");
        put_where_free(&target, |_, mut f| {
            f.write_all(b"complete payload")?;
            f.sync_all()
        })
        .unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"complete payload");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "staged temp file must be removed");

        let err = put_where_free(&target, |_, mut f| f.write_all(b"overwrite attempt")).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&target).unwrap(), b"complete payload");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "staged temp file must be cleaned up on conflict");

        fs::remove_dir_all(&dir).ok();
    }
}
