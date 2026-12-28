//! Where a file the cloud produced is written: inside the project of the session that asked for it,
//! and nowhere else.
//!
//! The path is checked before anything is paid for, and again right before each step that writes: a
//! file takes its time to be made, and a folder on the way may have become a link by then. The one
//! executor of file commits writes, so nothing is left behind by a file that was not completely
//! written, and nothing is taken away but what the new file was ordered to replace.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::primitives::{RevisionToken, Sha256Digest};
use codepuppy_workspace::{CommitOutcome, ExpectedTarget, FileFailure, FileReplacePort, is_protected_path};

use crate::fs_identity::{canonical_path, file_revision};
use crate::system::new_file::{commit_save, io_file_failure};

/// Why a file cannot be written where it was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OutputRefusal {
    #[error("the path leaves the session project")]
    Outside,
    #[error("the path names something that is not a file")]
    NotAFile,
    /// It appeared or changed after the file for this place was ordered.
    #[error("{}", FileFailure::Changed)]
    Changed,
    #[error("the session project cannot be read or written")]
    Io(io::ErrorKind),
}

impl From<io::Error> for OutputRefusal {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

impl From<FileFailure> for OutputRefusal {
    fn from(failure: FileFailure) -> Self {
        match failure {
            FileFailure::Outside => Self::Outside,
            FileFailure::NotAFile => Self::NotAFile,
            FileFailure::Changed => Self::Changed,
            FileFailure::Missing => Self::Io(io::ErrorKind::NotFound),
            FileFailure::NoPermission => Self::Io(io::ErrorKind::PermissionDenied),
            FileFailure::Full => Self::Io(io::ErrorKind::StorageFull),
            FileFailure::Device => Self::Io(io::ErrorKind::Other),
        }
    }
}

/// The real directory of a session's project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFolder(PathBuf);

impl ProjectFolder {
    pub fn open(directory: &Path) -> Result<Self, OutputRefusal> {
        // A relative one would mean the process's own working directory.
        if !directory.is_absolute() {
            return Err(OutputRefusal::Outside);
        }
        let real = canonical_path(directory)?;
        if real.is_dir() { Ok(Self(real)) } else { Err(OutputRefusal::NotAFile) }
    }

    pub fn canonical_directory(&self) -> Result<CanonicalDirectory, OutputRefusal> {
        CanonicalDirectory::new(self.0.to_str().ok_or(OutputRefusal::Outside)?.replace('\\', "/"))
            .map_err(|_| OutputRefusal::Outside)
    }

    /// The file `relative` below the project, which need not exist yet.
    pub fn output(&self, relative: &str) -> Result<ProjectOutput, OutputRefusal> {
        // A backslash separates names on Windows only; `..` between them is refused everywhere.
        let climbs = relative.split(['/', '\\']).any(|name| name == "..");
        let below =
            Path::new(relative).components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
        let named = Path::new(relative).components().any(|part| matches!(part, Component::Normal(_)));
        if climbs || !below || !named {
            return Err(OutputRefusal::Outside);
        }
        let output = ProjectOutput { root: self.0.clone(), file: self.0.join(relative) };
        output.check()?;
        Ok(output)
    }

    /// Has the executor of `store` put `bytes` to `relative` where it finds what is `expected`, as one step: whoever
    /// looks finds the whole file or none of it. When the bytes are written and only that step is left, the path is
    /// looked at again, and it is only done if it still `may`.
    pub(super) fn commit(
        &self,
        store: &dyn FileReplacePort,
        relative: &str,
        expected: ExpectedTarget,
        bytes: &[u8],
        may: &dyn Fn() -> bool,
    ) -> Result<CommitOutcome, OutputRefusal> {
        let root = self.output(relative).and_then(|_| self.canonical_directory())?;
        let mut refusal = None;
        let mut fill = |staged: &Path| -> Result<(), FileFailure> {
            let opened = OpenOptions::new().write(true).truncate(true).open(staged);
            let written = opened.and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()));
            written.map_err(|error| io_file_failure(&error))?;
            refusal = self.output(relative).err();
            if refusal.is_some() {
                return Err(FileFailure::Outside);
            }
            if may() { Ok(()) } else { Err(FileFailure::Device) }
        };
        let names = Path::new(relative).components().filter(|part| matches!(part, Component::Normal(_)));
        let names: Vec<&str> = names.filter_map(|name| name.as_os_str().to_str()).collect();
        let outcome = commit_save(store, &root, &names.join("/"), expected, &mut fill);
        refusal.map_or(Ok(outcome), Err)
    }
}

/// A file below a project that something will be written to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectOutput {
    root: PathBuf,
    file: PathBuf,
}

impl ProjectOutput {
    pub fn path(&self) -> &Path {
        &self.file
    }

    /// The deepest folder of the path that exists lies really inside the project, and what stands at
    /// the path, if anything does, is a file.
    fn check(&self) -> Result<(), OutputRefusal> {
        match fs::symlink_metadata(&self.file) {
            // A link would be followed or replaced, wherever it leads.
            Ok(found) if found.is_symlink() => return Err(OutputRefusal::Outside),
            Ok(found) if !found.is_file() => return Err(OutputRefusal::NotAFile),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) if error.kind() == io::ErrorKind::NotADirectory => return Err(OutputRefusal::NotAFile),
            Err(error) => return Err(error.into()),
        }
        // A dangling link counts as existing: it cannot be resolved, so it is refused.
        let folder = self.file.ancestors().skip(1).find(|folder| fs::symlink_metadata(folder).is_ok());
        let real = canonical_path(folder.ok_or(OutputRefusal::Outside)?).map_err(|_| OutputRefusal::Outside)?;
        if real.starts_with(&self.root) { Ok(()) } else { Err(OutputRefusal::Outside) }
    }

    /// The content of the file that stands there; `None` when nothing does.
    fn standing(&self) -> Result<Option<Sha256Digest>, OutputRefusal> {
        match file_revision(&self.file, u64::MAX) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            found => Ok(Some(found?)),
        }
    }
}

/// Resolved destination of a generated image inside a session's project folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImagePlace {
    project: ProjectFolder,
    /// Caller-named output file; when `None`, the image uses the domain's default run path.
    named: Option<String>,
    /// The file that stood there when the image was ordered, and that the image replaces.
    over: Option<Sha256Digest>,
}

impl ImagePlace {
    /// The place of an image that is ordered now. What nobody may write is refused before anything is paid.
    pub fn find(directory: &str, named: Option<&str>) -> Result<Self, OutputRefusal> {
        let (place, over) = Self::standing(directory, named)?;
        let root = place.canonical_directory()?;
        if place.named.as_deref().is_some_and(|relative| is_protected_path(&root, relative, &|_| false)) {
            return Err(OutputRefusal::Outside);
        }
        Ok(Self { over, ..place })
    }

    /// The place of `image`, as far as that is known, which was ordered while `over` stood there. Whether something
    /// else took it is found out before the image is fetched.
    pub fn ordered(
        directory: &str,
        named: Option<&str>,
        over: Option<Sha256Digest>,
        image: Option<Sha256Digest>,
    ) -> Result<Self, OutputRefusal> {
        let (place, stands) = Self::standing(directory, named)?;
        let is_taken = stands.is_some() && stands != over && image.is_some() && stands != image;
        if is_taken { Err(OutputRefusal::Changed) } else { Ok(Self { over, ..place }) }
    }

    /// The place, and the content of the file that stands there now.
    fn standing(directory: &str, named: Option<&str>) -> Result<(Self, Option<Sha256Digest>), OutputRefusal> {
        let project = ProjectFolder::open(Path::new(directory))?;
        let named = named.map(|path| path.replace('\\', "/"));
        let output = named.as_deref().map(|relative| project.output(relative)).transpose()?;
        let stands = output.map(|output| output.standing()).transpose()?.flatten();
        Ok((Self { project, named, over: None }, stands))
    }

    pub const fn over(&self) -> Option<Sha256Digest> {
        self.over
    }

    pub fn canonical_directory(&self) -> Result<CanonicalDirectory, OutputRefusal> {
        self.project.canonical_directory()
    }

    /// Puts the image there: where nothing stands, or in the place of what it was ordered to replace. An earlier try
    /// may have put it there without knowing.
    pub fn write(
        &self,
        store: &dyn FileReplacePort,
        default_relative: &str,
        bytes: &[u8],
    ) -> Result<(PathBuf, String), OutputRefusal> {
        let relative = self.named.as_deref().unwrap_or(default_relative);
        let output = self.project.output(relative)?;
        let saved = (output.path().to_path_buf(), relative.to_owned());
        let expected = match output.standing()? {
            None => ExpectedTarget::Absent,
            Some(there) if there == Sha256Digest::hash_bytes(bytes) => return Ok(saved),
            Some(there) if Some(there) == self.over => {
                ExpectedTarget::present_digest(RevisionToken::from_digest(there), None)
            }
            Some(_) => return Err(OutputRefusal::Changed),
        };
        match self.project.commit(store, relative, expected, bytes, &|| true)? {
            CommitOutcome::Saved { .. } => Ok(saved),
            CommitOutcome::Changed { .. } => Err(OutputRefusal::Changed),
            CommitOutcome::Failed(failure) => Err(failure.into()),
            CommitOutcome::Unknown(_) => Err(OutputRefusal::Io(io::ErrorKind::Other)),
        }
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::os::unix::fs::symlink;

    use codepuppy_contracts::primitives::MutationFailure;
    use codepuppy_workspace::{FileCommitRequest, FolderFilesPort};

    use super::super::runs::tests::TestCommitStore;
    use super::*;

    /// A project beside a folder that is not part of it, both gone with the test.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            let place = std::env::temp_dir().join(format!("cp-output-{name}-{}", std::process::id()));
            fs::remove_dir_all(&place).ok();
            fs::create_dir_all(place.join("project")).unwrap();
            fs::create_dir_all(place.join("outside")).unwrap();
            Self(fs::canonicalize(place).unwrap())
        }

        fn project(&self) -> PathBuf {
            self.0.join("project")
        }

        fn outside(&self) -> PathBuf {
            self.0.join("outside")
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    /// Has the user put a file there right before the image is.
    struct Late(TestCommitStore, Option<(PathBuf, &'static str)>);

    impl FileReplacePort for Late {
        fn replace(
            &self,
            root: &CanonicalDirectory,
            path: &str,
            before: Option<&[u8]>,
            bytes: &[u8],
        ) -> Result<(), MutationFailure<FileFailure>> {
            self.0.replace(root, path, before, bytes)
        }

        fn commit_file(&self, request: &mut FileCommitRequest<'_>, files: &dyn FolderFilesPort) -> CommitOutcome {
            self.1.iter().for_each(|(file, text)| fs::write(file, text).unwrap());
            self.0.commit_file(request, files)
        }
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap());
        entries.collect()
    }

    #[test]
    fn a_path_that_leads_out_of_the_project_names_no_output() {
        let place = Place::new("leaves");
        let project = place.project();
        symlink(place.outside(), project.join("away")).unwrap();
        symlink(place.outside().join("cat.png"), project.join("link.png")).unwrap();
        fs::create_dir(project.join("folder")).unwrap();
        let folder = ProjectFolder::open(&project).unwrap();
        let absolute = place.outside().join("cat.png");
        for path in ["../cat.png", "a/../../cat.png", absolute.to_str().unwrap(), "away/cat.png", "link.png", "", "."] {
            assert_eq!(folder.output(path), Err(OutputRefusal::Outside), "{path}");
        }
        assert_eq!(folder.output("folder"), Err(OutputRefusal::NotAFile));
        assert_eq!(names(&place.outside()), Vec::<String>::new());
        // The executor writes nothing there, so it is no place to pay for.
        assert_eq!(ImagePlace::find(project.to_str().unwrap(), Some(".git/cat.png")), Err(OutputRefusal::Outside));
    }

    #[test]
    fn an_image_is_put_there_whole_with_the_folders_it_needs() {
        let (place, store) = (Place::new("whole"), TestCommitStore::default());
        let project = place.project();
        for bytes in [&b"first"[..], b"second"] {
            let image = ImagePlace::find(project.to_str().unwrap(), Some("./assets/cat.png")).unwrap();
            let (file, _) = image.write(&store, "unused", bytes).unwrap();
            assert_eq!(fs::read(file).unwrap(), bytes);
        }
        assert_eq!(names(&project.join("assets")), ["cat.png"]);
    }

    /// What the user puts there after the image was ordered is theirs, also when it comes at the very last moment.
    #[test]
    fn an_image_replaces_what_it_was_ordered_for_and_nothing_else() {
        for (stood, there, is_kept) in [
            (None, None, false),
            (Some("old"), Some("old"), false),
            (Some("old"), None, false),
            (None, Some("image"), false),
            (None, Some("theirs"), true),
            (Some("old"), Some("theirs"), true),
        ] {
            for at_the_last_moment in [false, true] {
                let case = format!("{stood:?} {there:?} {at_the_last_moment}");
                let place = Place::new("replaces");
                let (project, file) = (place.project(), place.project().join("cat.png"));
                let put = |content: Option<&str>| match content {
                    Some(content) => fs::write(&file, content).unwrap(),
                    None => drop(fs::remove_file(&file)),
                };
                put(stood);
                let image = ImagePlace::find(project.to_str().unwrap(), Some("cat.png")).unwrap();
                let late = there.filter(|_| at_the_last_moment && is_kept);
                if late.is_none() {
                    put(there);
                }
                // A later try sees it before the image is fetched.
                let digest = Some(Sha256Digest::hash_bytes(b"image"));
                let again = ImagePlace::ordered(project.to_str().unwrap(), Some("cat.png"), image.over(), digest);
                let is_free = !is_kept || late.is_some();
                assert_eq!(again, if is_free { Ok(image.clone()) } else { Err(OutputRefusal::Changed) }, "{case}");
                let store = Late(TestCommitStore::default(), late.map(|text| (file.clone(), text)));
                let written = image.write(&store, "unused", b"image").map(|(path, _)| path);
                let expected = if is_kept { Err(OutputRefusal::Changed) } else { Ok(file.clone()) };
                assert_eq!(written, expected, "{case}");
                let content = if is_kept { "theirs" } else { "image" };
                assert_eq!(fs::read_to_string(&file).unwrap(), content, "{case}");
                assert_eq!(names(&project), ["cat.png"], "{case}: nothing else is left behind");
            }
        }
    }

    #[test]
    fn a_folder_that_becomes_a_link_before_the_image_is_written_gets_nothing() {
        for exists in [false, true] {
            let (place, store) = (Place::new("swapped"), TestCommitStore::default());
            let assets = place.project().join("assets");
            if exists {
                fs::create_dir(&assets).unwrap();
            }
            let image = ImagePlace::find(place.project().to_str().unwrap(), Some("assets/cat.png")).unwrap();
            if exists {
                fs::remove_dir(&assets).unwrap();
            }
            symlink(place.outside(), &assets).unwrap();
            assert_eq!(image.write(&store, "unused", b"cat"), Err(OutputRefusal::Outside), "{exists}");
            assert_eq!(names(&place.outside()), Vec::<String>::new(), "{exists}");
        }
    }
}
