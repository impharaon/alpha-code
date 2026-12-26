//! The places the tools of a user write outside of every project without a question (BR-07, BR-09 and BR-10): the files
//! the shell and the usual tools are configured with, and where the package managers of this computer install, which
//! `codepuppy_platform::package_managers` knows. The list comes with the application (`userConfigurationLocations` of
//! `packages/ext/host/main/process-fence-profile.ts`) and is that of macOS, the only system with a fence. What is
//! protected stays closed in all of it.

use std::path::Path;

use codepuppy_contracts::entities::CanonicalDirectory;
use serde::{Deserialize, Serialize};

use crate::fingerprint::path_within;
use crate::protected::{ProtectedRoots, WriteStanding};

/// A place that is open for writing, by its absolute path.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OpenPlace {
    /// The folder and everything below it.
    Folder(String),
    /// This one file.
    File(String),
    /// What lies in the folder itself, and not what its folders hold.
    Entries(String),
    /// What has more to its name than this: `~/.local/lib/python` stands for `~/.local/lib/python3.14` and what
    /// is below it.
    NamePrefix(String),
}

impl OpenPlace {
    pub fn path(&self) -> &str {
        match self {
            Self::Folder(path) | Self::File(path) | Self::Entries(path) | Self::NamePrefix(path) => path,
        }
    }

    /// Whether `path`, a real path, is one of this place.
    pub fn holds(&self, path: &str) -> bool {
        match self {
            Self::Folder(own) => path_within(path, own),
            Self::File(own) => path == own,
            Self::Entries(own) => path
                .strip_prefix(own.as_str())
                .and_then(|rest| rest.strip_prefix('/'))
                .is_some_and(|name| !name.is_empty() && !name.contains('/')),
            Self::NamePrefix(own) => {
                path.strip_prefix(own.as_str()).is_some_and(|more| !more.is_empty() && !more.starts_with('/'))
            }
        }
    }

    /// Whether whoever writes here has a part in what is at `path`: it lies here, or something here lies in it, or a
    /// folder above it does and can be exchanged for another.
    pub fn reaches(&self, path: &str) -> bool {
        let mut above = Path::new(path).ancestors().filter_map(Path::to_str);
        path_within(self.path(), path) || above.any(|place| self.holds(place))
    }

    /// The same kind of place at `path`.
    #[must_use]
    pub fn at(&self, path: String) -> Self {
        match self {
            Self::Folder(_) => Self::Folder(path),
            Self::File(_) => Self::File(path),
            Self::Entries(_) => Self::Entries(path),
            Self::NamePrefix(_) => Self::NamePrefix(path),
        }
    }
}

/// What whoever runs in one fence writes without a question: the folders it was opened, and the free places.
#[derive(Clone, Copy, Debug)]
pub struct OpenWrites<'a> {
    pub writable: &'a [CanonicalDirectory],
    pub free: &'a [OpenPlace],
}

impl OpenWrites<'_> {
    /// Whether everything of `place` is open.
    pub fn opens(&self, place: &OpenPlace) -> bool {
        let lies_in = |folder: &str| crate::directory_fence::directory_path_covers(folder, place.path());
        let is_open = |free: &OpenPlace| matches!(free, OpenPlace::Folder(folder) if lies_in(folder)) || free == place;
        self.writable.iter().any(|folder| lies_in(folder.as_str())) || self.free.iter().any(is_open)
    }

    /// Whether a program in there may write `real`.
    pub fn may_write(&self, real: &Path) -> bool {
        let is_free = |real: &str| self.free.iter().any(|place| place.holds(real));
        real.to_str().is_none_or(|path| {
            self.writable.iter().any(|folder| crate::directory_fence::directory_path_covers(folder.as_str(), path))
                || is_free(path)
        })
    }
}

/// Domain verdict for a running engine's workspace write probe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteProbeVerdict {
    Writable,
    DeniedProtected,
    DeniedOutside,
    Unknown,
}

/// Domain verdict for what an approval would open on a write-scope target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteScopeVerdict {
    NoFence,
    Protected,
    Fixed,
    Writable,
    NoRight,
    NeedsApproval,
    Ineligible,
}

/// Resolved write-scope answer for one target (`verdict`, `opened_directory`, `is_new_path`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedWriteScope {
    pub verdict: WriteScopeVerdict,
    pub opened: Option<String>,
    pub is_new_path: bool,
}

/// The fence a running engine writes under: the roots its profile opens, and how often that changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteFence {
    pub revision: u64,
    pub writable: Vec<CanonicalDirectory>,
    /// What it writes beside them without a question.
    pub free: Vec<OpenPlace>,
}

impl WriteFence {
    /// What it leaves open.
    pub fn open(&self) -> OpenWrites<'_> {
        OpenWrites { writable: &self.writable, free: &self.free }
    }

    /// Whether `real` is one of the places nobody is asked about.
    pub fn is_free(&self, real: &str) -> bool {
        self.free.iter().any(|place| place.holds(real))
    }

    /// Whether what runs in it may have a part in what is at `place`: it writes there, in it, or at a folder above
    /// it, which can be exchanged for another then. So it is with a place whose parent `plan` cannot tell, too.
    pub fn reaches(&self, place: &Path, plan: impl FnOnce(&str) -> Option<String>) -> bool {
        let folder = place.parent().and_then(Path::to_str).and_then(plan);
        let Some((folder, name)) = folder.zip(place.file_name().and_then(|name| name.to_str())) else { return true };
        let real = format!("{}/{name}", folder.trim_end_matches('/'));
        let roots = self.writable.iter().map(|root| OpenPlace::Folder(root.as_str().to_owned()));
        roots.chain(self.free.iter().cloned()).any(|place| place.reaches(&real))
    }

    /// Judges a write probe from the active `fence`, the resolved `real` target path, and `protected`.
    pub fn probe_verdict(fence: Option<&Self>, real: Option<&str>, protected: &ProtectedRoots) -> WriteProbeVerdict {
        let standing = fence.zip(real).map(|(fence, real)| match protected.standing(real, &fence.writable) {
            WriteStanding::Protected => WriteStanding::Protected,
            _ if fence.is_free(real) => WriteStanding::Writable,
            other => other,
        });
        match standing {
            Some(WriteStanding::Writable) => WriteProbeVerdict::Writable,
            Some(WriteStanding::Protected) => WriteProbeVerdict::DeniedProtected,
            Some(WriteStanding::AroundProtected | WriteStanding::Outside) => WriteProbeVerdict::DeniedOutside,
            None => WriteProbeVerdict::Unknown,
        }
    }

    /// Judges what an approval would open for one write-scope target.
    pub fn scope_verdict(
        fence: Option<&Self>,
        real: Option<String>,
        directory: Option<String>,
        is_there: impl FnOnce(&str) -> bool,
        protected: &ProtectedRoots,
        may_write_any: impl FnOnce(&str, &str) -> bool,
    ) -> ResolvedWriteScope {
        let is_new_path = real.as_deref().is_some_and(|real| protected.opens_alone(real, is_there(real)));
        let opened = if is_new_path { real.clone() } else { directory };
        let verdict = match (fence, real.as_deref(), opened.as_deref()) {
            (None, ..) => WriteScopeVerdict::NoFence,
            (Some(fence), Some(real), Some(directory)) => match protected.standing(real, &fence.writable) {
                WriteStanding::Protected => WriteScopeVerdict::Protected,
                _ if fence.is_free(real) => WriteScopeVerdict::Fixed,
                WriteStanding::Writable => WriteScopeVerdict::Writable,
                _ if !may_write_any(directory, real) => WriteScopeVerdict::NoRight,
                WriteStanding::AroundProtected | WriteStanding::Outside if protected.may_open(directory) => {
                    WriteScopeVerdict::NeedsApproval
                }
                WriteStanding::AroundProtected | WriteStanding::Outside => WriteScopeVerdict::Ineligible,
            },
            (Some(_), ..) => WriteScopeVerdict::Ineligible,
        };
        ResolvedWriteScope { verdict, opened, is_new_path }
    }
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FreeWrite {
    /// Whether it is there or a tool makes it.
    Place(OpenPlace),
    /// The folder of a version manager, which is nobody else's to make.
    IfThere(String),
    /// These folders in each folder of `versions`: one version of Node, and what it is asked to install.
    EachVersion { versions: String, holds: &'static [&'static str] },
}

/// Where the tools of the user keep what is theirs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolHomes {
    pub home: String,
    /// `$XDG_CONFIG_HOME`, or `~/.config`.
    pub config: String,
    /// `$XDG_DATA_HOME`, or `~/.local/share`.
    pub data: String,
    /// `$BUN_INSTALL`, or `~/.bun`.
    pub bun: String,
    /// `$CARGO_HOME`, or `~/.cargo`.
    pub cargo: String,
    /// The prefixes of Homebrew, below which the Node it installs puts global packages.
    pub prefixes: Vec<String>,
}

/// The configuration files, by their names in the home.
const CONFIGURATION_FILES: [&str; 21] = [
    ".gitconfig",
    ".gitconfig.lock",
    ".zshenv",
    ".zprofile",
    ".zshrc",
    ".zlogin",
    ".zlogout",
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".bash_logout",
    ".profile",
    ".npmrc",
    ".yarnrc",
    ".yarnrc.yml",
    ".bunfig.toml",
    ".cargo/config",
    ".cargo/config.toml",
    ".pip/pip.conf",
    "Library/Application Support/go/env",
    "Library/Application Support/pip/pip.conf",
];
/// And those in the folder for configuration.
const CONFIGURED_FILES: [&str; 5] = ["git/config", "git/config.lock", "fish/config.fish", "pip/pip.conf", "uv/uv.toml"];
/// The files the shell and the usual tools of the user of `homes` are configured with.
pub fn configuration_files(homes: &ToolHomes) -> Vec<FreeWrite> {
    let ToolHomes { home, config, .. } = homes;
    let below = |folder: &str, name: &str| format!("{}/{name}", folder.trim_end_matches('/'));
    let own = CONFIGURATION_FILES.map(|name| OpenPlace::File(below(home, name)));
    let configured = CONFIGURED_FILES.map(|name| OpenPlace::File(below(config, name)));
    let places = own.into_iter().chain(configured).chain([OpenPlace::Folder(below(config, "fish/conf.d"))]);
    places.map(FreeWrite::Place).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Whoever may exchange a folder may exchange everything in it.
    #[test]
    fn a_place_reaches_what_lies_in_it_and_what_it_lies_in() {
        let own = |path: &str| path.to_owned();
        for (place, reached, other) in [
            (OpenPlace::Folder(own("/u/work")), ["/u/work", "/u/work/A.app", "/u"], "/u/works/A.app"),
            (OpenPlace::File(own("/u/A.app/x")), ["/u/A.app/x", "/u/A.app", "/u"], "/u/A.app/y"),
            (OpenPlace::Entries(own("/u/bin")), ["/u/bin/a", "/u/bin/A.app/deep", "/u/bin"], "/u/other"),
            (OpenPlace::NamePrefix(own("/u/py")), ["/u/py3", "/u/py3/A.app/deep", "/u"], "/u/other/py3"),
        ] {
            for path in reached {
                assert!(place.reaches(path), "{place:?}: {path}");
            }
            assert!(!place.reaches(other), "{place:?}: {other}");
        }
    }

    #[test]
    fn a_program_of_the_project_or_of_a_place_nobody_is_asked_about_is_open() {
        let writable = [CanonicalDirectory::new("/work").unwrap()];
        let fence = OpenWrites { writable: &writable, free: &[OpenPlace::Folder("/home/.local/bin".into())] };
        let open = ["/work/run", "/home/.local/bin/uvx", "/opt/homebrew/bin/uvx", "/workshop/run"];
        assert_eq!(open.map(|path| fence.may_write(Path::new(path))), [true, true, false, false]);
    }

    #[test]
    fn a_place_is_open_only_with_everything_in_it() {
        let writable = [CanonicalDirectory::new("/work").unwrap()];
        let free = [OpenPlace::Folder("/u/npm".into()), OpenPlace::Entries("/u/bin".into())];
        let fence = OpenWrites { writable: &writable, free: &free };
        for (place, is_open) in [
            (OpenPlace::Folder("/work/node_modules".into()), true),
            (OpenPlace::Folder("/u/npm/lib".into()), true),
            (OpenPlace::Entries("/u/bin".into()), true),
            (OpenPlace::Folder("/u/bin".into()), false),
            (OpenPlace::Folder("/u".into()), false),
        ] {
            assert_eq!(fence.opens(&place), is_open, "{place:?}");
        }
    }

    #[test]
    fn a_place_holds_what_is_its_own() {
        let path = || "/a/b".to_owned();
        for (place, holds, others) in [
            (OpenPlace::Folder(path()), &["/a/b", "/a/b/c/d"][..], &["/a", "/a/bc"][..]),
            (OpenPlace::File(path()), &["/a/b"], &["/a/b/c", "/a/bc"]),
            (OpenPlace::Entries(path()), &["/a/b/c"], &["/a/b", "/a/b/c/d", "/a/bc"]),
            (OpenPlace::NamePrefix(path()), &["/a/bc", "/a/bc/d"], &["/a/b", "/a/b/c", "/a"]),
        ] {
            assert!(holds.iter().all(|path| place.holds(path)), "{place:?}");
            assert!(!others.iter().any(|path| place.holds(path)), "{place:?}");
        }
    }

    #[test]
    fn write_fence_judges_reach_probes_and_scopes_with_protected_locations_and_free_places() {
        let work = CanonicalDirectory::new("/u/work").unwrap();
        let data = CanonicalDirectory::new("/u/data").unwrap();
        let home = CanonicalDirectory::new("/u").unwrap();
        let protected = ProtectedRoots::new(vec![data]).with_home(&home);
        let fence =
            WriteFence { revision: 3, writable: vec![work], free: vec![OpenPlace::File(String::from("/u/.npmrc"))] };
        let plan = |p: &str| p.starts_with('/').then(|| p.to_owned());

        assert!(fence.reaches(Path::new("/u/work/A.app"), plan));
        assert!(!fence.reaches(Path::new("/u/other/A.app"), plan));
        assert!(fence.reaches(Path::new("relative/A.app"), plan), "unresolvable place counts as potentially reached");

        assert_eq!(WriteFence::probe_verdict(None, Some("/u/work/a.txt"), &protected), WriteProbeVerdict::Unknown);
        assert_eq!(
            WriteFence::probe_verdict(Some(&fence), Some("/u/work/a.txt"), &protected),
            WriteProbeVerdict::Writable
        );
        assert_eq!(WriteFence::probe_verdict(Some(&fence), Some("/u/.npmrc"), &protected), WriteProbeVerdict::Writable);
        assert_eq!(
            WriteFence::probe_verdict(Some(&fence), Some("/u/data/state.json"), &protected),
            WriteProbeVerdict::DeniedProtected
        );
        assert_eq!(
            WriteFence::probe_verdict(Some(&fence), Some("/u/other/a.txt"), &protected),
            WriteProbeVerdict::DeniedOutside
        );

        let home_new = WriteFence::scope_verdict(
            Some(&fence),
            Some(String::from("/u/fresh")),
            Some(String::from("/u")),
            |_| false,
            &protected,
            |_, _| true,
        );
        assert_eq!(
            home_new,
            ResolvedWriteScope {
                verdict: WriteScopeVerdict::NeedsApproval,
                opened: Some(String::from("/u/fresh")),
                is_new_path: true,
            }
        );
        let no_right = WriteFence::scope_verdict(
            Some(&fence),
            Some(String::from("/sys/a.txt")),
            Some(String::from("/sys")),
            |_| false,
            &protected,
            |_, _| false,
        );
        assert_eq!(no_right.verdict, WriteScopeVerdict::NoRight);
    }
}
