//! Files of a known content that are brought to the data root: fetched or copied to their place, checked byte for
//! byte there, and unpacked. What runs in a fence may write some of these folders, so nothing here follows a link
//! somebody put on the way.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use codepuppy_contracts::primitives::Sha256Digest;

use crate::fs_identity::digest_contained_file;
use crate::subprocess::{ToolRun, run};

/// Unpacks every kind of archive that is pinned.
const TAR: &str = "/usr/bin/tar";
/// Longer than the largest of them takes on a slow disk.
const UNPACKED_WITHIN: Duration = Duration::from_secs(15 * 60);
/// The names in an archive; the largest pinned one has a few thousand.
const LISTING_CAP: usize = 8 * 1024 * 1024;
/// Says of an unpacked folder what it was made from, once all of it is there.
const RECEIPT: &str = "ready.json";

/// What a file has to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExpectedFile {
    pub sha256: Sha256Digest,
    pub bytes: u64,
}

/// Why something is not at its place.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AssetFault {
    #[error("{0}")]
    Disk(String),
    /// It is not what it has to be.
    #[error("{0}")]
    Integrity(String),
}

impl From<io::Error> for AssetFault {
    fn from(error: io::Error) -> Self {
        Self::Disk(error.to_string())
    }
}

/// Whether `name` stays below the folder it is looked up in.
fn stays_below(name: &Path) -> bool {
    !name.as_os_str().is_empty() && name.components().all(|part| matches!(part, Component::Normal(_)))
}

/// The folder `relative` of `root`, made where it is missing and open to this user alone. A link on the way
/// is refused.
fn own_path(root: &Path, relative: &Path) -> Result<PathBuf, AssetFault> {
    if !stays_below(relative) {
        return Err(AssetFault::Disk(String::from("the folder is not below its root")));
    }
    let mut folder = fs::canonicalize(root)?;
    for part in relative.components() {
        folder.push(part);
        match fs::create_dir(&folder) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error.into()),
            _ => {}
        }
        if !fs::symlink_metadata(&folder)?.is_dir() {
            return Err(AssetFault::Disk(String::from("a folder on the way is a link or no folder")));
        }
        for_this_user(&folder, 0o700)?;
    }
    Ok(folder)
}

#[cfg(unix)]
fn for_this_user(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn for_this_user(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

/// Whether `file` is what is `expected`. It reads all of it, unless its length tells already.
fn is_expected(folder: &Path, name: &Path, expected: &ExpectedFile) -> bool {
    let long_enough = fs::metadata(folder.join(name)).is_ok_and(|file| file.len() == expected.bytes);
    long_enough && digest_contained_file(folder, name) == Ok((expected.bytes, expected.sha256))
}

/// The regular file at `path`; `None` when there is nothing. A link or a folder there is refused.
fn there(path: &Path) -> Result<bool, AssetFault> {
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_file() => Ok(true),
        Ok(_) => Err(AssetFault::Disk(String::from("something else is at the place of the file"))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Which files were found to be what they have to be. The largest are some hundred megabytes, so one is read as a whole
/// only once while nobody writes it.
#[derive(Default)]
pub struct CheckedFiles(Mutex<HashMap<PathBuf, (ExpectedFile, SystemTime)>>);

impl CheckedFiles {
    /// Whether the file at `path` is there and is the `expected` one, byte for byte. Fails where nobody can tell.
    pub fn is_whole(&self, path: &Path, expected: &ExpectedFile) -> Result<bool, AssetFault> {
        if !there(path)? || fs::metadata(path)?.len() != expected.bytes {
            return Ok(false);
        }
        // Opened each time: it may have been checked before, and whether it can still be read is another question.
        let now = (*expected, fs::File::open(path)?.metadata()?.modified()?);
        if self.0.lock().unwrap_or_else(PoisonError::into_inner).get(path) == Some(&now) {
            return Ok(true);
        }
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else { return Ok(false) };
        let read = digest_contained_file(folder, Path::new(name));
        let is_whole =
            read.map_err(|error| AssetFault::Disk(format!("{error:?}")))? == (expected.bytes, expected.sha256);
        if is_whole {
            self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(path.to_path_buf(), now);
        }
        Ok(is_whole)
    }
}

/// Brings the file `relative` of `root` there and gives its real path, and whether it had to be brought: `bring`
/// writes it to the path it is given, which nobody sees before it was checked. One call at a time for a file.
pub fn place_file<E: From<AssetFault>>(
    root: &Path,
    relative: &Path,
    expected: &ExpectedFile,
    bring: impl FnOnce(&Path) -> Result<(), E>,
) -> Result<(PathBuf, bool), E> {
    let (folder, name) = place_of(root, relative)?;
    let path = folder.join(&name);
    if there(&path)? && is_expected(&folder, &name, expected) {
        for_this_user(&path, 0o600).map_err(AssetFault::from)?;
        return Ok((path, false));
    }
    let mut part = name.into_os_string();
    part.push(".part");
    let part = PathBuf::from(part);
    let brought = bring(&folder.join(&part)).and_then(|()| {
        if !is_expected(&folder, &part, expected) {
            let other = String::from("the file is not the one that is pinned");
            return Err(AssetFault::Integrity(other).into());
        }
        for_this_user(&folder.join(&part), 0o600).map_err(AssetFault::from)?;
        Ok(fs::rename(folder.join(&part), &path).map_err(AssetFault::from)?)
    });
    if brought.is_err() {
        fs::remove_file(folder.join(&part)).ok();
    }
    brought.map(|()| (path, true))
}

fn place_of(root: &Path, relative: &Path) -> Result<(PathBuf, PathBuf), AssetFault> {
    let (Some(parent), Some(name)) = (relative.parent(), relative.file_name()) else {
        return Err(AssetFault::Disk(String::from("the file has no name")));
    };
    Ok((own_path(root, parent)?, PathBuf::from(name)))
}

/// Copies `source` to the file `relative` of `root`, unless it is there.
pub fn copy_file(root: &Path, relative: &Path, expected: &ExpectedFile, source: &Path) -> Result<PathBuf, AssetFault> {
    let copy = |to: &Path| Ok(fs::copy(source, to).map(drop)?);
    place_file(root, relative, expected, copy).map(|(path, _)| path)
}

/// How a pinned file becomes the folder a program works with.
#[derive(Clone, Copy, Debug)]
pub struct Unpacking<'a> {
    pub archive: &'a Path,
    /// The file is no archive: it is the entry itself.
    pub is_plain: bool,
    /// The file or folder the program is told, below the folder.
    pub entry: &'a str,
    /// What has to be there besides.
    pub required: &'a [String],
    /// What the folder is made from, in words that change with it.
    pub made_from: &'a str,
}

impl Unpacking<'_> {
    /// Whether every part of it is in `folder`, by a path that does not lead out of it.
    fn is_whole(&self, folder: &Path) -> bool {
        let parts = self.required.iter().map(String::as_str).chain([self.entry]);
        fs::canonicalize(folder).is_ok_and(|real| {
            real == folder
                && parts.map(Path::new).all(|part| {
                    stays_below(part) && fs::canonicalize(folder.join(part)).is_ok_and(|part| part.starts_with(&real))
                })
        })
    }
}

/// Unpacks into the folder `relative` of `root` and gives the path of its entry. What is there already is kept
/// when it is whole and was made from the same. Until all of it is there it lies in the folder `beside`, which
/// must be on the same disk. One call at a time for a folder.
pub fn unpack(root: &Path, relative: &Path, beside: &Path, what: &Unpacking<'_>) -> Result<PathBuf, AssetFault> {
    let (parent, name) = place_of(root, relative)?;
    let folder = parent.join(name);
    match fs::symlink_metadata(&folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(found) if !found.is_dir() => {
            return Err(AssetFault::Disk(String::from("something else is at the place of the folder")));
        }
        Ok(_) => {
            let same = fs::read_to_string(folder.join(RECEIPT)).is_ok_and(|made_from| made_from == what.made_from);
            if same && what.is_whole(&folder) {
                return Ok(folder.join(what.entry));
            }
            fs::remove_dir_all(&folder)?;
        }
    }
    let staging = fs::canonicalize(beside)?.join("unpacking");
    let clear = || match fs::remove_dir_all(&staging) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    clear()?;
    let made = unpack_into(&staging, what).and_then(|()| Ok(fs::rename(&staging, &folder)?));
    if made.is_err() {
        clear().ok();
    }
    made.map(|()| folder.join(what.entry))
}

fn unpack_into(staging: &Path, what: &Unpacking<'_>) -> Result<(), AssetFault> {
    let astray = || AssetFault::Integrity(String::from("the archive leads out of its folder"));
    fs::create_dir(staging)?;
    if what.is_plain {
        let entry = Path::new(what.entry);
        if !stays_below(entry) {
            return Err(astray());
        }
        let entry = staging.join(entry);
        fs::create_dir_all(entry.parent().unwrap_or(staging))?;
        fs::copy(what.archive, entry)?;
    } else {
        let listing = tar(vec!["-tf".into(), what.archive.into()])?;
        let members = listing.lines().map(|member| member.trim_end_matches('/')).filter(|member| *member != ".");
        let members = members.map(|member| member.strip_prefix("./").unwrap_or(member));
        if !members.filter(|member| !member.is_empty()).all(|member| stays_below(Path::new(member))) {
            return Err(astray());
        }
        tar(vec!["-xf".into(), what.archive.into(), "-C".into(), staging.into()])?;
        if !links_stay(staging, staging)? {
            return Err(astray());
        }
    }
    if !what.is_whole(staging) {
        return Err(AssetFault::Integrity(String::from("the archive does not hold what it should")));
    }
    Ok(fs::write(staging.join(RECEIPT), what.made_from)?)
}

/// Whether every link below `folder` leads to something in `root`.
fn links_stay(folder: &Path, root: &Path) -> Result<bool, AssetFault> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let stays = if kind.is_dir() {
            links_stay(&entry.path(), root)?
        } else {
            !kind.is_symlink() || fs::canonicalize(entry.path()).is_ok_and(|target| target.starts_with(root))
        };
        if !stays {
            return Ok(false);
        }
    }
    Ok(true)
}

fn tar(args: Vec<OsString>) -> Result<String, AssetFault> {
    let tool =
        ToolRun { program: Path::new(TAR), args, stdin: Vec::new(), timeout: UNPACKED_WITHIN, stdout_cap: LISTING_CAP };
    let output = run(tool).map_err(|_| AssetFault::Disk(String::from("the archive tool did not end")))?;
    if !output.status.success() {
        return Err(AssetFault::Integrity(String::from("the archive cannot be unpacked")));
    }
    String::from_utf8(output.stdout)
        .map_err(|_| AssetFault::Integrity(String::from("the archive names files nobody can name")))
}

/// Whether the files below `root` are those of `expected`, each with its digest, and nothing else but `unlisted`.
/// It reads all of them.
pub fn holds_exactly(root: &Path, expected: &BTreeMap<String, Sha256Digest>, unlisted: &str) -> bool {
    fn names(folder: &Path, below: &str, found: &mut Vec<String>) -> io::Result<()> {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
            let name = if below.is_empty() { name } else { format!("{below}/{name}") };
            // A link to a folder keeps its shape, and what is behind it is listed where it is.
            let kind = entry.file_type()?;
            if kind.is_dir() {
                names(&entry.path(), &name, found)?;
            } else if !kind.is_symlink() || !entry.path().is_dir() {
                found.push(name);
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    let listed = names(root, "", &mut found).is_ok();
    found.retain(|name| name != unlisted);
    let digest = |name: &String| digest_contained_file(root, Path::new(name)).ok().map(|(_, digest)| digest);
    listed && found.len() == expected.len() && found.iter().all(|name| digest(name).as_ref() == expected.get(name))
}

#[cfg(all(test, target_os = "macos"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    /// A folder of its own for one test, by its real path.
    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("cp-assets-{name}-{}", std::process::id()));
            fs::remove_dir_all(&folder).ok();
            fs::create_dir_all(&folder).unwrap();
            Self(fs::canonicalize(folder).unwrap())
        }

        fn at(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    fn expected(content: &str) -> ExpectedFile {
        ExpectedFile { sha256: Sha256Digest::hash_bytes(content.as_bytes()), bytes: content.len() as u64 }
    }

    /// Writes `content` where it is asked to.
    fn writes(content: &str) -> impl FnOnce(&Path) -> Result<(), AssetFault> + '_ {
        move |to| Ok(fs::write(to, content)?)
    }

    fn never(_: &Path) -> Result<(), AssetFault> {
        panic!("it is there already")
    }

    #[test]
    fn a_file_is_seen_at_its_place_only_once_it_is_the_expected_one() {
        let root = Root::new("place");
        let (model, pinned) = (Path::new("speech/any/model.bin"), expected("the model"));
        let other = place_file(&root.0, model, &pinned, writes("another!!"));
        assert!(matches!(other, Err(AssetFault::Integrity(_))), "{other:?}");
        assert_eq!(fs::read_dir(root.at("speech/any")).unwrap().count(), 0, "nothing of it is left");
        let whole = place_file(&root.0, model, &pinned, writes("the model"));
        assert_eq!(whole, Ok((root.at("speech/any/model.bin"), true)));
        assert_eq!(place_file(&root.0, model, &pinned, never), Ok((root.at("speech/any/model.bin"), false)));
        let mode = |name: &str| fs::metadata(root.at(name)).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode("speech"), mode("speech/any/model.bin")), (0o700, 0o600));
        // One that broke meanwhile is brought again.
        fs::write(root.at("speech/any/model.bin"), "the modem").unwrap();
        assert!(place_file(&root.0, model, &pinned, writes("the model")).unwrap().1);
    }

    #[test]
    fn nothing_is_written_through_a_link_on_the_way() {
        let (root, elsewhere) = (Root::new("links"), Root::new("elsewhere"));
        fs::write(elsewhere.at("own"), "the user's").unwrap();
        symlink(&elsewhere.0, root.at("folder")).unwrap();
        symlink(elsewhere.at("own"), root.at("file")).unwrap();
        for place in ["folder/own", "file", "../own", "/own"] {
            let placed = place_file(&root.0, Path::new(place), &expected("new"), writes("new"));
            assert!(matches!(placed, Err(AssetFault::Disk(_))), "{place}: {placed:?}");
        }
        assert_eq!(fs::read_to_string(elsewhere.at("own")).unwrap(), "the user's");
        assert_eq!(fs::read_dir(&elsewhere.0).unwrap().count(), 1);
    }

    /// An archive of what `make` puts into the folder it is given.
    fn archive(root: &Root, name: &str, make: impl FnOnce(&Path)) -> PathBuf {
        let (folder, archive) = (root.at(&format!("{name}-source")), root.at(name));
        fs::create_dir_all(&folder).unwrap();
        make(&folder);
        tar(vec!["-czf".into(), archive.clone().into(), "-C".into(), folder.into(), ".".into()]).unwrap();
        archive
    }

    #[test]
    fn an_archive_is_unpacked_once_and_again_when_something_of_it_is_gone() {
        let root = Root::new("unpack");
        let packed = archive(&root, "model.tgz", |folder| {
            fs::create_dir(folder.join("model")).unwrap();
            fs::write(folder.join("model/weights"), "w").unwrap();
            symlink("weights", folder.join("model/latest")).unwrap();
        });
        let required = [String::from("model/weights")];
        let what = Unpacking {
            archive: &packed,
            is_plain: false,
            entry: "model",
            required: &required,
            made_from: "{\"id\":\"a\"}",
        };
        let place = Path::new("assets/a/recipe");
        let entry = unpack(&root.0, place, &root.0, &what).unwrap();
        assert_eq!(fs::read_to_string(entry.join("latest")).unwrap(), "w");
        let untouched = Unpacking { archive: Path::new("/nowhere"), ..what };
        assert_eq!(unpack(&root.0, place, &root.0, &untouched).as_ref(), Ok(&entry));
        fs::remove_file(entry.join("weights")).unwrap();
        assert!(unpack(&root.0, place, &root.0, &untouched).is_err(), "it is made anew");
        assert_eq!(unpack(&root.0, place, &root.0, &what), Ok(entry));
        let from_another = Unpacking { made_from: "{\"id\":\"b\"}", ..untouched };
        assert!(unpack(&root.0, place, &root.0, &from_another).is_err());
        assert!(!root.at("unpacking").exists());

        let plain =
            Unpacking { archive: &required_file(&root), is_plain: true, entry: "vad.onnx", required: &[], ..what };
        let entry = unpack(&root.0, Path::new("assets/b/recipe"), &root.0, &plain).unwrap();
        assert_eq!((entry.file_name(), fs::read_to_string(&entry).unwrap().as_str()), (Some("vad.onnx".as_ref()), "v"));
    }

    fn required_file(root: &Root) -> PathBuf {
        fs::write(root.at("silero"), "v").unwrap();
        root.at("silero")
    }

    #[test]
    fn an_archive_that_leads_out_of_its_folder_or_lacks_something_is_refused() {
        let root = Root::new("astray");
        fs::write(root.at("secret"), "s").unwrap();
        let leads = archive(&root, "leads.tgz", |folder| symlink("../secret", folder.join("model")).unwrap());
        let lacks = archive(&root, "lacks.tgz", |folder| fs::write(folder.join("other"), "").unwrap());
        for packed in [&leads, &lacks, &root.at("secret")] {
            let what = Unpacking { archive: packed, is_plain: false, entry: "model", required: &[], made_from: "" };
            let unpacked = unpack(&root.0, Path::new("assets/x"), &root.0, &what);
            assert!(matches!(unpacked, Err(AssetFault::Integrity(_))), "{packed:?}: {unpacked:?}");
        }
        assert!(!root.at("assets/x").exists() && !root.at("unpacking").exists());
    }

    #[test]
    fn a_folder_holds_exactly_what_is_listed() {
        let root = Root::new("exactly");
        fs::create_dir_all(root.at("lib/npm")).unwrap();
        let contents = [("lib/npm/cli.js", "npm"), ("uv", "uv")];
        contents.iter().for_each(|(name, content)| fs::write(root.at(name), content).unwrap());
        fs::write(root.at("runtime.json"), "{}").unwrap();
        let digest = |content: &str| Sha256Digest::hash_bytes(content.as_bytes());
        let listed: BTreeMap<_, _> =
            contents.iter().map(|(name, content)| (String::from(*name), digest(content))).collect();
        let holds = || holds_exactly(&root.0, &listed, "runtime.json");
        assert!(holds());
        fs::write(root.at("lib/npm/more.js"), "").unwrap();
        assert!(!holds(), "something more");
        fs::remove_file(root.at("lib/npm/more.js")).unwrap();
        fs::write(root.at("uv"), "vu").unwrap();
        assert!(!holds(), "something else");
        fs::remove_file(root.at("uv")).unwrap();
        assert!(!holds(), "something less");
    }
}
