//! Where a file the cloud produced is written: inside the project of the session that asked for it,
//! and nowhere else.
//!
//! The path is checked before anything is paid for, and again right before each step that writes: a
//! file takes its time to be made, and a folder on the way may have become a link by then. Nothing
//! is left behind by a file that was not completely written.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use codepuppy_contracts::entities::CanonicalDirectory;

use crate::fs_identity::canonical_path;

/// Why a file cannot be written where it was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OutputRefusal {
    #[error("the path leaves the session project")]
    Outside,
    #[error("the path names something that is not a file")]
    NotAFile,
    #[error("the session project cannot be read or written")]
    Io(io::ErrorKind),
}

impl From<io::Error> for OutputRefusal {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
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

    /// Puts `bytes` there as one step: whoever looks finds the whole file or none of it.
    pub fn write(&self, bytes: &[u8]) -> Result<(), OutputRefusal> {
        let folder = self.file.parent().ok_or(OutputRefusal::Outside)?;
        self.check()?;
        fs::create_dir_all(folder)?;
        self.check()?;
        let part = self.part()?;
        let written = || -> Result<(), OutputRefusal> {
            let mut file = OpenOptions::new().write(true).create_new(true).open(&part)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            self.check()?;
            Ok(fs::rename(&part, &self.file)?)
        };
        written().inspect_err(|_| {
            // It is ours: nobody else uses this name.
            fs::remove_file(&part).ok();
        })
    }

    /// A name beside the file that no other write uses.
    fn part(&self) -> Result<PathBuf, OutputRefusal> {
        static WRITES: AtomicU64 = AtomicU64::new(0);
        let name = self.file.file_name().and_then(|name| name.to_str()).ok_or(OutputRefusal::NotAFile)?;
        let write = WRITES.fetch_add(1, Ordering::Relaxed);
        Ok(self.file.with_file_name(format!("{name}.{}-{write}.part", std::process::id())))
    }
}

/// Resolved destination of a generated image inside a session's project folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImagePlace {
    project: ProjectFolder,
    /// Caller-named output file; when `None`, the image uses the domain's default run path.
    named: Option<(ProjectOutput, String)>,
}

impl ImagePlace {
    pub fn find(directory: &str, named: Option<&str>) -> Result<Self, OutputRefusal> {
        let project = ProjectFolder::open(Path::new(directory))?;
        let named =
            named.map(|path| Ok::<_, OutputRefusal>((project.output(path)?, path.replace('\\', "/")))).transpose()?;
        Ok(Self { project, named })
    }

    pub fn canonical_directory(&self) -> Result<CanonicalDirectory, OutputRefusal> {
        self.project.canonical_directory()
    }

    pub fn write(&self, default_relative: &str, bytes: &[u8]) -> Result<(PathBuf, String), OutputRefusal> {
        let (out, rel) = match &self.named {
            Some((out, rel)) => (out.clone(), rel.clone()),
            None => (self.project.output(default_relative)?, default_relative.to_owned()),
        };
        out.write(bytes)?;
        Ok((out.path().to_path_buf(), rel))
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::os::unix::fs::symlink;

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
    }

    #[test]
    fn a_file_is_put_there_whole_with_the_folders_it_needs() {
        let place = Place::new("whole");
        let output = ProjectFolder::open(&place.project()).unwrap().output("assets/cat.png").unwrap();
        for bytes in [&b"first"[..], b"second"] {
            output.write(bytes).unwrap();
            assert_eq!(fs::read(output.path()).unwrap(), bytes);
        }
        assert_eq!(names(&place.project().join("assets")), ["cat.png"]);
    }

    #[test]
    fn a_folder_that_becomes_a_link_before_the_file_is_written_gets_nothing() {
        for exists in [false, true] {
            let place = Place::new("swapped");
            let assets = place.project().join("assets");
            if exists {
                fs::create_dir(&assets).unwrap();
            }
            let output = ProjectFolder::open(&place.project()).unwrap().output("assets/cat.png").unwrap();
            if exists {
                fs::remove_dir(&assets).unwrap();
            }
            symlink(place.outside(), &assets).unwrap();
            assert_eq!(output.write(b"cat"), Err(OutputRefusal::Outside), "{exists}");
            assert_eq!(names(&place.outside()), Vec::<String>::new(), "{exists}");
        }
    }
}
