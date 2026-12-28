//! Files the application keeps for the work of an engine, in folders the programs of that engine can write as well.
//! A link one of them left in the place of a folder is never followed.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::crypto::{OsSecretSource, mint_token};
use crate::fs_identity::canonical_path;

/// The real path of what is at `path`, every link followed.
pub fn real(path: &Path) -> io::Result<PathBuf> {
    canonical_path(path)
}

/// The folder `name` of the real folder `parent`, which has to be there and to be no link.
pub fn kept_folder(parent: &Path, name: &str) -> io::Result<PathBuf> {
    let folder = parent.join(name);
    if real(&folder)? != folder || !folder.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotADirectory, format!("{name} is not a folder of its own")));
    }
    Ok(folder)
}

/// The same folder, made where it is missing.
pub fn own_folder(parent: &Path, name: &str) -> io::Result<PathBuf> {
    match fs::create_dir(parent.join(name)) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
        _ => kept_folder(parent, name),
    }
}

/// Makes `folder` and what is missing above it.
pub fn make_folder(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(folder)
}

pub fn read(file: &Path) -> io::Result<Vec<u8>> {
    fs::read(file)
}

/// Writes `bytes` as the file `name` of the real folder `folder`, whole or not at all. A link left under that name is
/// replaced.
pub fn put(folder: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    if real(folder)? != folder {
        let detail = format!("the folder of {name} is not where it was");
        return Err(io::Error::new(io::ErrorKind::NotADirectory, detail));
    }
    let temporary = folder.join(format!(".{name}.{}", &mint_token(&OsSecretSource)?.expose_secret()[..32]));
    let written = fs::File::options().write(true).create_new(true).open(&temporary);
    let written = written.and_then(|mut file| file.write_all(bytes));
    let placed = written.and_then(|()| fs::rename(&temporary, folder.join(name)));
    if placed.is_err() {
        fs::remove_file(&temporary).ok();
    }
    placed
}

/// Something in a folder, by its name. A link is neither a file nor a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_file: bool,
}

/// Whether `found` says that nothing is there; any other failure says that nobody knows.
fn unless_missing<T>(found: io::Result<T>) -> io::Result<Option<T>> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(None),
        Err(error) => Err(error),
    }
}

/// What `file` holds, if it is there.
pub fn read_if_there(file: &Path) -> io::Result<Option<Vec<u8>>> {
    unless_missing(fs::read(file))
}

/// Whether something is at `path`.
pub fn is_there(path: &Path) -> io::Result<bool> {
    Ok(unless_missing(fs::metadata(path))?.is_some())
}

/// What is in `folder`, in no order. Nothing for one that cannot be read.
pub fn entries(folder: &Path) -> Vec<Entry> {
    let named = |entry: fs::DirEntry| {
        let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        Some(Entry { name: entry.file_name().into_string().ok()?, is_file })
    };
    fs::read_dir(folder).into_iter().flatten().flatten().filter_map(named).collect()
}

/// How many bytes what is at `path` holds, a folder with all that is in it. A link counts for itself, and what cannot
/// be read for nothing.
pub fn bytes_of(path: &Path) -> u64 {
    let Ok(facts) = fs::symlink_metadata(path) else { return 0 };
    if !facts.is_dir() {
        return facts.len();
    }
    fs::read_dir(path).into_iter().flatten().flatten().map(|entry| bytes_of(&entry.path())).sum()
}

/// Removes `folder` with all that is in it, if it is there.
pub fn remove_folder(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Gives the finished folder `from` its place at `to`, on the same volume, where nothing is yet.
pub fn place_folder(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

/// What the system says of `path` when nothing is there. `None` for what is there or cannot be told.
pub fn missing(path: &Path) -> Option<io::Error> {
    fs::metadata(path).err().filter(|error| error.kind() == io::ErrorKind::NotFound)
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    struct Root(PathBuf);

    impl Drop for Root {
        fn drop(&mut self) {
            remove_folder(&self.0).ok();
        }
    }

    #[test]
    fn a_link_in_the_place_of_a_folder_is_refused_and_one_in_the_place_of_a_file_is_replaced() {
        let root = std::env::temp_dir().join(format!("cp-own-files-{}", std::process::id()));
        remove_folder(&root).unwrap();
        make_folder(&root).unwrap();
        let root = Root(real(&root).unwrap());
        let [outside, own] = ["outside", "own"].map(|name| own_folder(&root.0, name).unwrap());
        assert_eq!(own_folder(&root.0, "own").unwrap(), own);
        assert!(kept_folder(&root.0, "none").is_err());
        put(&outside, "secret", b"theirs").unwrap();
        symlink(&outside, root.0.join("link")).unwrap();
        assert!(own_folder(&root.0, "link").is_err() && kept_folder(&root.0, "link").is_err());
        assert!(put(&root.0.join("link"), "secret", b"ours").is_err());

        symlink(outside.join("secret"), own.join("note")).unwrap();
        assert_eq!(entries(&own), [Entry { name: String::from("note"), is_file: false }]);
        let link = outside.join("secret").as_os_str().len() as u64;
        assert_eq!([&outside, &own, &root.0.join("none")].map(|path| bytes_of(path)), [6, link, 0]);
        put(&own, "note", b"ours").unwrap();
        assert_eq!(entries(&own), [Entry { name: String::from("note"), is_file: true }]);
        assert_eq!(
            (read(&own.join("note")).unwrap(), read(&outside.join("secret")).unwrap()),
            (b"ours".into(), b"theirs".into())
        );

        place_folder(&own, &root.0.join("placed")).unwrap();
        assert!(missing(&own).is_some() && missing(&root.0.join("placed/note")).is_none());
        remove_folder(&own).unwrap();
    }
}
