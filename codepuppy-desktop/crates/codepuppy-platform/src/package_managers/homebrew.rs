//! The Homebrew the host runs outside the fence, bound to what it was when the fence that protects it was made
//! (`homebrew-installation.ts`). Nothing in a fence can change it, but anybody can put another program in front of
//! it: what a command names counts only when it is that very file.

use std::ffi::OsString;
use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};

use super::Variables;
use crate::fs_identity::{canonical_path, identity_of};

/// A file or folder by its real path, and which one it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Anchor {
    /// As it is named.
    path: PathBuf,
    pub real: PathBuf,
    identity: (u64, u64),
}

impl Anchor {
    fn read(path: PathBuf) -> io::Result<Self> {
        let real = canonical_path(&path)?;
        let identity = identity_of(&real, &std::fs::metadata(&real)?)?;
        Ok(Self { path, real, identity })
    }

    /// Whether both are one, whatever they are called.
    fn is(&self, other: &Self) -> bool {
        self.real == other.real && self.identity == other.identity
    }
}

/// One Homebrew of this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomebrewInstallation {
    prefix: Anchor,
    launcher: Anchor,
    repository: Anchor,
    library: Anchor,
    /// `Cellar` and `opt`, where what it installed lies: other installers, and the code they load.
    kegs: Vec<Anchor>,
}

impl HomebrewInstallation {
    /// The one in `prefix`; `None` where there is none.
    pub fn read(prefix: &Path) -> Option<Self> {
        let read = || -> io::Result<Option<Self>> {
            let launcher = Anchor::read(prefix.join("bin/brew"))?;
            let Some(repository) = launcher.real.parent().and_then(Path::parent) else { return Ok(None) };
            let repository = Anchor::read(repository.to_path_buf())?;
            let library = Anchor::read(repository.real.join("Library/Homebrew"))?;
            if !launcher.real.is_file() || !library.real.join("brew.sh").is_file() {
                return Ok(None);
            }
            let kegs = [CELLAR, "opt"].into_iter().filter_map(|name| Anchor::read(prefix.join(name)).ok());
            let kegs = kegs.filter(|keg| keg.real.is_dir()).collect();
            Ok(Some(Self { prefix: Anchor::read(prefix.to_path_buf())?, launcher, repository, library, kegs }))
        };
        read().ok().flatten()
    }

    /// The folder everything it installs is in.
    pub(super) fn prefix(&self) -> &Path {
        &self.prefix.path
    }

    /// Where the programs it installed are found, brew among them.
    pub(super) fn programs(&self) -> PathBuf {
        self.prefix.path.join("bin")
    }

    /// The same as it is now, unless another one stands in its place.
    fn unchanged(&self) -> Option<Self> {
        let now = Self::read(&self.prefix.path)?;
        let same = now.prefix.is(&self.prefix) && now.repository.is(&self.repository) && now.library.is(&self.library);
        same.then_some(now)
    }

    /// The folders of what it installed that are still the ones they were.
    pub(super) fn kept_kegs(&self) -> Vec<PathBuf> {
        let Some(now) = Self::read(&self.prefix.path).filter(|now| now.prefix.is(&self.prefix)) else {
            return Vec::new();
        };
        self.kegs.iter().filter(|keg| now.kegs.contains(keg)).map(|keg| keg.real.clone()).collect()
    }

    /// Its folder of versions, where each formula has one of its own.
    pub(super) fn cellar(&self) -> Option<&Path> {
        self.kegs.iter().find(|keg| keg.path.ends_with(CELLAR)).map(|keg| keg.real.as_path())
    }
}

const CELLAR: &str = "Cellar";

/// The first program the shell would find for `program` in `cwd`, whosever it is.
pub(super) fn first_executable(program: &str, cwd: &Path, variables: &Variables) -> Option<PathBuf> {
    let is_program = |path: &PathBuf| path.metadata().is_ok_and(|file| file.is_file() && is_executable(&file));
    if program.contains('/') {
        return Some(cwd.join(program)).filter(is_program);
    }
    let path = variables.get(&OsString::from("PATH"))?;
    std::env::split_paths(path).map(|folder| cwd.join(folder).join(program)).find(is_program)
}

#[cfg(unix)]
fn is_executable(file: &Metadata) -> bool {
    std::os::unix::fs::MetadataExt::mode(file) & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_file: &Metadata) -> bool {
    false
}

/// The one of `installations` whose brew `program` names, as it is now.
pub(super) fn installation_of(
    program: &str,
    cwd: &Path,
    variables: &Variables,
    installations: &[HomebrewInstallation],
) -> Option<HomebrewInstallation> {
    // `PATH` picks the first program, also when that is a shadow of the one that counts.
    let found = Anchor::read(first_executable(program, cwd, variables)?).ok()?;
    let of = |installation: &HomebrewInstallation| installation.unchanged().filter(|now| now.launcher.is(&found));
    installations.iter().find_map(of)
}

/// The brew that `program` names, when it is that of one of `installations`.
pub(super) fn brew(
    program: &str,
    cwd: &Path,
    variables: &Variables,
    installations: &[HomebrewInstallation],
) -> Option<PathBuf> {
    installation_of(program, cwd, variables, installations).map(|now| now.launcher.real)
}
