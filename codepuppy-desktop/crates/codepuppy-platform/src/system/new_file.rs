//! A file that is there as a whole or not at all, and the names nobody else uses that takes.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Port for linking a staged temp file into a free target path so volumes that refuse hard links
/// (such as exFAT / FAT32 / network mounts) can be verified deterministically without mounting.
pub(crate) trait FreeLinkPort: Send + Sync + std::fmt::Debug {
    fn hard_link(&self, from: &Path, to: &Path) -> io::Result<()>;
}

/// Real OS hard-link implementation.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SystemFreeLink;

impl FreeLinkPort for SystemFreeLink {
    fn hard_link(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::hard_link(from, to)
    }
}

/// Has `write` fill a new file beside `to`, which then takes the place of `to` in one step. No link is
/// followed to it, and when that fails nothing but this file is taken away.
pub(super) fn put_in_place(to: &Path, write: impl FnOnce(&Path, File) -> io::Result<()>) -> io::Result<()> {
    put(to, write, |beside| fs::rename(beside, to))
}

/// Single "put it there, never over something" helper shared by cloud runs and system copies.
/// Writes a staged sibling file first, attempts atomic `hard_link`, and on volumes that refuse hard
/// links (e.g. exFAT) falls back to `O_CREAT | O_EXCL` (`create_new`) + streaming copy + `sync_all`.
/// Anything already at `to` stays untouched (`AlreadyExists`).
pub(crate) fn put_where_free(to: &Path, write: impl FnOnce(&Path, File) -> io::Result<()>) -> io::Result<()> {
    put_where_free_via(to, write, &SystemFreeLink)
}

pub(crate) fn put_where_free_via(
    to: &Path,
    write: impl FnOnce(&Path, File) -> io::Result<()>,
    links: &dyn FreeLinkPort,
) -> io::Result<()> {
    put(to, write, |beside| match links.hard_link(beside, to) {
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
            let mut dst = OpenOptions::new().write(true).create_new(true).open(to)?;
            let copied = (|| -> io::Result<()> {
                let mut src = File::open(beside)?;
                io::copy(&mut src, &mut dst)?;
                dst.sync_all()
            })();
            drop(dst);
            match copied {
                Ok(()) => {
                    fs::remove_file(beside).ok();
                    Ok(())
                }
                Err(err) => {
                    fs::remove_file(to).ok();
                    Err(err)
                }
            }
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io::Write;

    use super::*;

    #[derive(Debug)]
    struct UnsupportedLink;

    impl FreeLinkPort for UnsupportedLink {
        fn hard_link(&self, _: &Path, _: &Path) -> io::Result<()> {
            Err(io::Error::from(ErrorKind::Unsupported))
        }
    }

    #[test]
    fn put_where_free_falls_back_to_create_new_without_overwriting_when_hard_link_is_unsupported() {
        let dir = std::env::temp_dir().join(format!("cp-new-file-{}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        fs::create_dir_all(&dir).unwrap();

        let target = dir.join("result.md");
        put_where_free_via(
            &target,
            |_, mut f| {
                f.write_all(b"complete payload")?;
                f.sync_all()
            },
            &UnsupportedLink,
        )
        .unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"complete payload");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "staged temp file must be removed");

        // Existing target on a non-hardlink volume is never overwritten.
        let err =
            put_where_free_via(&target, |_, mut f| f.write_all(b"overwrite attempt"), &UnsupportedLink).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&target).unwrap(), b"complete payload");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "staged temp file must be cleaned up on conflict");

        fs::remove_dir_all(&dir).ok();
    }
}
