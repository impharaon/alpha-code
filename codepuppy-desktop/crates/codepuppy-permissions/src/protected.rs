//! The one list of locations nobody the fence holds may write, and of the credential stores nobody it
//! holds may read either (configuration protection, credential protection).
//!
//! The fence profile, the refusal of a directory approval and the answer to a write probe all read
//! [`ProtectedRoots`], so a location is protected by adding it to that list and nowhere else. The names
//! of what lies in a data root come from its layout. A folder that only *holds* a protected location is an ordinary
//! folder: it may be approved, and what is protected in it stays closed. The home of the user and what holds that are
//! none: of the home an approval opens what is made right in it, and nothing else (BR-08).

use codepuppy_contracts::entities::CanonicalDirectory;

use crate::directory_fence::DirectoryTargetIdentity;
use crate::fingerprint::path_within;
use crate::free_writes::OpenPlace;

/// One protected location, by its absolute path.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProtectedLocation {
    /// The folder and everything below it.
    Subtree(String),
    /// Exactly this path.
    Entry(String),
    /// Every path that begins like this one: `~/.zcompdump` is also `~/.zcompdump-host-5.9.zwc`.
    NamePrefix(String),
}

impl ProtectedLocation {
    pub fn path(&self) -> &str {
        match self {
            Self::Subtree(path) | Self::Entry(path) | Self::NamePrefix(path) => path,
        }
    }

    /// Whether `path` is this location or lies in it.
    pub fn holds(&self, path: &str) -> bool {
        match self {
            Self::Subtree(own) | Self::Entry(own) => path_within(path, own),
            Self::NamePrefix(own) => path.replace('\\', "/").starts_with(&own.replace('\\', "/")),
        }
    }

    fn at(&self, path: String) -> Self {
        match self {
            Self::Subtree(_) => Self::Subtree(path),
            Self::Entry(_) => Self::Entry(path),
            Self::NamePrefix(_) => Self::NamePrefix(path),
        }
    }
}

type Kind = fn(String) -> ProtectedLocation;

/// What a home keeps that runs, or is read as configuration, outside the fence: an OpenCode the user
/// installed themselves (CF-8 to CF-10 of `process-fence-profile.ts`), what zsh runs as it starts
/// (W10 and W19) and the command of this application, installed or not. The history file of zsh is not
/// among them: a terminal writes it.
const CONFIGURATION_IN_HOME: [(Kind, &str); 7] = [
    (ProtectedLocation::Subtree, ".config/opencode"),
    (ProtectedLocation::Subtree, ".opencode"),
    (ProtectedLocation::Entry, "opencode.json"),
    (ProtectedLocation::Entry, "opencode.jsonc"),
    (ProtectedLocation::Subtree, ".zsh_sessions"),
    (ProtectedLocation::NamePrefix, ".zcompdump"),
    (ProtectedLocation::Entry, ".local/bin/codepuppy"),
];

/// The folder in a home the command that opens this application from a terminal is installed in, beside the
/// programs of the user.
pub const COMMAND_FOLDER_IN_HOME: &str = ".local/bin";

/// The folder of an engine's data the extension reads the tool policy from (`defaultPolicyBaseDir`).
pub const TOOL_POLICY_FOLDER: &str = "codepuppy-tool-policy";

fn below(root: &CanonicalDirectory, relative: &str) -> String {
    format!("{}/{relative}", root.as_str().trim_end_matches(['/', '\\']))
}

/// The protected locations of one host. `.git` internals are always among those no approval opens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProtectedRoots {
    /// The home of the user, by its real path.
    home: Option<CanonicalDirectory>,
    /// Data roots: closed, except where the fence opens the engine's own storage inside them.
    data_roots: Vec<CanonicalDirectory>,
    /// Closed whatever is opened around or in them.
    configuration: Vec<ProtectedLocation>,
    /// Closed for reading too.
    credentials: Vec<ProtectedLocation>,
}

impl ProtectedRoots {
    /// `data_roots` themselves.
    pub fn new(data_roots: Vec<CanonicalDirectory>) -> Self {
        Self { data_roots, ..Self::default() }
    }

    /// The same with the folders of every data root that stay closed even where the storage of its engine is
    /// open, by their paths below it: its `configuration`, and where it keeps `credentials`.
    #[must_use]
    pub fn with_stores(mut self, configuration: &[&str], credentials: &[&str]) -> Self {
        for root in &self.data_roots {
            let of = |name: &&str| ProtectedLocation::Subtree(below(root, name));
            self.configuration.extend(configuration.iter().map(of));
            self.credentials.extend(credentials.iter().map(of));
        }
        self
    }

    /// The same with what is protected in the user's `home`.
    #[must_use]
    pub fn with_home(mut self, home: &CanonicalDirectory) -> Self {
        self.configuration.extend(CONFIGURATION_IN_HOME.iter().map(|(kind, name)| kind(below(home, name))));
        self.home = Some(home.clone());
        self
    }

    /// The same with what of it lies in `config`, the folder the user names for settings in place of `.config` (CF-8).
    #[must_use]
    pub fn with_config(mut self, config: &CanonicalDirectory) -> Self {
        let in_config = |(kind, name): &(Kind, &str)| Some(kind(below(config, name.strip_prefix(".config/")?)));
        self.configuration.extend(CONFIGURATION_IN_HOME.iter().filter_map(in_config));
        self
    }

    /// The same with the files of this application in the user's `home` whose paths below it begin like one of
    /// `own`, where their folder `is_there`: the jobs by which the system starts it outside of every fence. A
    /// fence keeps the folders above what it protects from being made as well, and others keep theirs in it.
    #[must_use]
    pub fn with_own_files(
        mut self,
        home: &CanonicalDirectory,
        own: &[String],
        is_there: impl Fn(&str) -> bool,
    ) -> Self {
        let files = own.iter().map(|name| below(home, name));
        let kept = files.filter(|file| file.rsplit_once('/').is_some_and(|(folder, _)| is_there(folder)));
        self.configuration.extend(kept.map(ProtectedLocation::NamePrefix));
        self
    }

    /// The same with `folder`, which keeps credentials outside of every data root.
    #[must_use]
    pub fn with_credentials(mut self, folder: &CanonicalDirectory) -> Self {
        self.credentials.push(ProtectedLocation::Subtree(folder.as_str().to_owned()));
        self
    }

    /// The same with what the user runs outside of every fence of the Homebrew in `prefix`, where there is one
    /// (`is_there`) and its command really is `launcher`: that command, its library and the programs it
    /// installed (#2000). Others install theirs beside them.
    #[must_use]
    pub fn with_homebrew(mut self, prefix: &str, launcher: &str, is_there: impl Fn(&str) -> bool) -> Self {
        let library = format!("{}/Library/Homebrew", launcher.strip_suffix("/bin/brew").unwrap_or(prefix));
        if is_there(&format!("{library}/brew.sh")) {
            self.configuration.push(ProtectedLocation::Entry(format!("{prefix}/bin/brew")));
            let folders = [library, format!("{prefix}/Cellar"), format!("{prefix}/opt")];
            let folders = folders.into_iter().filter(|folder| is_there(folder));
            self.configuration.extend(folders.map(ProtectedLocation::Subtree));
        }
        self
    }

    /// The same with the tool policy in the engine's data folder `engine_data`, wherever that is.
    #[must_use]
    pub fn with_engine_data(mut self, engine_data: &CanonicalDirectory) -> Self {
        self.configuration.push(ProtectedLocation::Subtree(below(engine_data, TOOL_POLICY_FOLDER)));
        self
    }

    /// The same with every place each location is come by, as `led` says them: a fence matches real paths, and a link
    /// stays protected beside what it leads to, also one that lies between the two.
    #[must_use]
    pub fn followed(mut self, led: impl Fn(&str) -> Vec<String>) -> Self {
        for listed in [&mut self.configuration, &mut self.credentials] {
            let led: Vec<_> =
                listed.iter().flat_map(|own| led(own.path()).into_iter().map(|path| own.at(path))).collect();
            listed.extend(led);
            listed.sort_unstable();
            listed.dedup();
        }
        self
    }

    /// What a fence denies writing beside the data root itself.
    pub fn configuration(&self) -> &[ProtectedLocation] {
        &self.configuration
    }

    /// What a fence denies reading and writing.
    pub fn credentials(&self) -> &[ProtectedLocation] {
        &self.credentials
    }

    fn locations(&self) -> impl Iterator<Item = &ProtectedLocation> {
        self.configuration.iter().chain(&self.credentials)
    }

    fn git_internal(path: &str) -> bool {
        let slashed = path.replace('\\', "/");
        let segments: Vec<&str> = slashed.split('/').collect();
        segments.iter().enumerate().any(|(index, segment)| {
            *segment == ".git" && segments.get(index + 1).is_none_or(|next| matches!(*next, "hooks" | "config"))
        })
    }

    /// Where `path`, a real path, stands under a fence that opens `writable`. The engine's own storage
    /// in the data root is writable; `.git` internals and every other protected location never are,
    /// whatever was opened around them.
    pub fn standing(&self, path: &str, writable: &[CanonicalDirectory]) -> WriteStanding {
        let nearest = |roots: &[CanonicalDirectory]| {
            roots.iter().map(CanonicalDirectory::as_str).filter(|root| path_within(path, root)).map(str::len).max()
        };
        let (open, closed) = (nearest(writable), nearest(&self.data_roots));
        let listed = self.locations().any(|location| location.holds(path));
        if Self::git_internal(path) || listed || (closed.is_some() && closed > open) {
            WriteStanding::Protected
        } else if open.is_some() {
            WriteStanding::Writable
        } else if self.is_around(path) {
            WriteStanding::AroundProtected
        } else {
            WriteStanding::Outside
        }
    }

    fn is_around(&self, path: &str) -> bool {
        let roots = self.data_roots.iter().map(CanonicalDirectory::as_str);
        roots.chain(self.locations().map(ProtectedLocation::path)).any(|own| path_within(own, path))
    }

    /// True when `target` itself is no approval's to open: it is flagged, is or lies in `.git` (the
    /// directory itself, `hooks`, `config`) or a protected location, or is the file system itself, which
    /// no fence can hold open. A folder that merely holds a protected location is not refused.
    pub fn protects(&self, target: &DirectoryTargetIdentity) -> bool {
        target.is_protected_subpath
            || Self::git_internal(&target.requested_path)
            || !self.may_open(target.canonical_dir.as_str())
    }

    /// Whether an approval may open the folder `dir` at all.
    pub fn may_open(&self, dir: &str) -> bool {
        let holds_home = self.home.as_ref().is_some_and(|home| path_within(home.as_str(), dir));
        self.standing(dir, &[]) != WriteStanding::Protected && !is_file_system(dir) && !holds_home
    }

    /// Whether `path`, a real path, lies in the home of the user itself and in no folder of it. As no approval opens
    /// the home, what is made there is opened as itself.
    pub fn is_right_in_home(&self, path: &str) -> bool {
        let folder = path.rsplit_once('/').map(|(folder, _)| folder);
        self.home.as_ref().is_some_and(|home| folder == Some(home.as_str().trim_end_matches('/')))
    }

    /// Whether an approval to write at `path`, a real path that `is_there` or not yet, opens that alone and not the
    /// folder it lies in.
    pub fn opens_alone(&self, path: &str, is_there: bool) -> bool {
        !is_there && self.is_right_in_home(path)
    }

    /// Whether `place`, a real place of the tools of the user whose real home is `home`, may be open without a
    /// question: one that a link led to the home, to a data root or to what is protected is not.
    pub fn may_be_free(&self, place: &OpenPlace, home: &str) -> bool {
        self.may_be_project(place.path(), home)
    }

    /// Whether the folder `dir`, a real path, is open for writing because the user, whose real home is `home`,
    /// opened it as a project. The home itself, a data root and whatever holds one of them are not, nor is what
    /// is protected (`child-process-write-fence` BR-06): there each folder is asked about.
    pub fn may_be_project(&self, dir: &str, home: &str) -> bool {
        let holds_data = self.data_roots.iter().any(|root| path_within(root.as_str(), dir));
        self.may_open(dir) && !path_within(home, dir) && !holds_data
    }

    /// Whether `directory` is a protected location or lies in one.
    pub fn closes(&self, directory: &CanonicalDirectory) -> bool {
        self.standing(directory.as_str(), &[]) == WriteStanding::Protected
    }
}

/// Whether `dir` is `/` or the root of a drive.
pub(crate) fn is_file_system(dir: &str) -> bool {
    let bare = dir.trim_end_matches(['/', '\\']);
    bare.is_empty() || (bare.len() == 2 && bare.ends_with(':'))
}

/// Where a path stands under the fence of a running engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WriteStanding {
    Writable,
    /// A protected location or inside one; no answer opens it.
    Protected,
    /// It holds a protected location. Approving it opens the rest of it.
    AroundProtected,
    /// The fence keeps it closed until the user grants it.
    Outside,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
