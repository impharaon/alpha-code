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
