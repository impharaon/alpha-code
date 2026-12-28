//! The places the tools of the user write outside of every project without a question, for the fences of this
//! data root: the files they are configured with and where the package managers install unless they are told
//! otherwise, where each of them is, and the variables that keep the caches of the package managers in this data root
//! (BR-07, BR-09 and BR-10). Beside them the folders a card named for an installation, each open for that alone.
//! Which of them are open is said by `codepuppy_permissions::write_locations`, and `codepuppy_storage` keeps it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_permissions::free_writes::{OpenPlace, ToolHomes};
use codepuppy_permissions::installs::opened_by_approval;
use codepuppy_permissions::protected::ProtectedRoots;
use codepuppy_permissions::write_locations::{FoundPlace, FreePlaces, WriteLocations};
use codepuppy_platform::fence::real_path;
use codepuppy_platform::package_managers::{self, cargo_home, seek_places};
pub(super) use codepuppy_platform::package_managers::{HOMEBREW, tool_homes};
use codepuppy_platform::{PlacesSought, find_place};
use codepuppy_storage::{WriteLocationsStore, relative_path};

use super::PlatformWriteHardening;

/// Where all of it is on record.
pub(super) fn locations(layout: &ResolvedDataLayout) -> WriteLocationsStore {
    WriteLocationsStore::new(layout, Arc::new(PlatformWriteHardening))
}

/// The places `installs` stands for as they are now, when an approval may open each of them around what is `listed`
/// as protected for the user whose home is `home`. With them comes what has to be made on the way to one.
pub(super) fn places_for(installs: &[OpenPlace], listed: &ProtectedRoots, home: &Path) -> Option<Vec<OpenPlace>> {
    let home = home.to_str()?;
    let real_home = real_path(home).unwrap_or_else(|| home.to_owned());
    opened_by_approval(installs.iter().map(find_place), listed, &real_home)
}

/// The places that were ever open in a fence.
pub(super) fn were_open(layout: &ResolvedDataLayout) -> Vec<OpenPlace> {
    locations(layout).read().unwrap_or_else(|_| WriteLocations::unknown()).were_open().to_vec()
}

/// Puts on record that `places` open for an installation. They may not where that is not kept.
pub(super) fn open(layout: &ResolvedDataLayout, places: &[OpenPlace]) -> bool {
    locations(layout).change(|known| known.let_write(places)).is_ok_and(|(_, is_kept)| is_kept)
}

/// Puts on record that everything in a fence may write `folders` from now on. Nobody is refused one because that is not
/// kept: it is tried again with the next one, and before the next command of a shell.
pub(super) fn record<'a>(layout: &ResolvedDataLayout, folders: impl IntoIterator<Item = &'a CanonicalDirectory>) {
    open(layout, &places_at(folders));
}

/// The same of what is `open` in the fence of an engine, which is `asked` to work under another one: what is new in that may
/// be open from now on, also when nobody hears of it.
pub(super) fn ask_for<'a>(
    layout: &ResolvedDataLayout,
    open: impl IntoIterator<Item = &'a CanonicalDirectory>,
    asked: impl IntoIterator<Item = &'a CanonicalDirectory>,
) {
    let (open, asked) = (places_at(open), places_at(asked));
    let asks = |known: &mut WriteLocations| {
        known.let_write(&open);
        known.ask_for(&asked);
    };
    locations(layout).change(asks).ok();
}

/// That engine said that it goes on with what it had.
pub(super) fn refused<'a>(layout: &ResolvedDataLayout, asked: impl IntoIterator<Item = &'a CanonicalDirectory>) {
    let asked = places_at(asked);
    locations(layout).change(|known| known.refused(&asked)).ok();
}

fn places_at<'a>(folders: impl IntoIterator<Item = &'a CanonicalDirectory>) -> Vec<OpenPlace> {
    folders.into_iter().map(|folder| OpenPlace::Folder(folder.as_str().to_owned())).collect()
}

/// The places of the tools of one user, which are being looked for.
pub(super) struct ToolPlaces {
    homes: ToolHomes,
    sought: PlacesSought,
}

impl ToolPlaces {
    /// Begins to look for them beside the caller.
    pub fn seek(homes: ToolHomes) -> Self {
        Self { sought: seek_places(&homes), homes }
    }

    /// Those that are open around what is `listed` as protected. Where a drive has not answered `limit` after
    /// the look began, each place is where it was when it was first seen, and what was missing then still is.
    pub fn open_in(self, layout: &ResolvedDataLayout, listed: &ProtectedRoots, limit: Duration) -> FreePlaces {
        self.open(self.sought.within(limit), layout, listed)
    }

    fn open(&self, found: Option<Vec<FoundPlace>>, layout: &ResolvedDataLayout, listed: &ProtectedRoots) -> FreePlaces {
        let ToolHomes { home, cargo, .. } = &self.homes;
        let real_home = real_path(home).unwrap_or_else(|| home.clone());
        let cargo = cargo_home(cargo);
        let seen = locations(layout).change(|known| known.look(found, &cargo, listed, &real_home));
        // Otherwise nobody knows now where they were.
        seen.map(|(seen, is_kept)| seen.open(is_kept)).unwrap_or_default()
    }
}

/// The variables that keep the caches of the package managers in the data root whose real folder is
/// `data_root`, for the tools of the user whose home is `home`.
pub(super) fn tool_variables(data_root: &CanonicalDirectory, home: &Path) -> Vec<(String, String)> {
    let caches = format!("{}/{}", data_root.as_str(), relative_path(LayoutKey::PackageManagers));
    package_managers::tool_variables(&caches, home)
}

/// The variable that tells the shells of an engine in which folders more they find programs, and is none of theirs.
const PROGRAM_FOLDERS: &str = "CODEPUPPY_PROGRAM_FOLDERS";

/// [`PROGRAM_FOLDERS`] with those that installations left on no PATH of the user, when there are any.
pub(super) fn program_folders(layout: &ResolvedDataLayout) -> Option<(String, String)> {
    let known = locations(layout).read().ok()?;
    let all = std::env::join_paths(known.programs()).ok()?.into_string().ok()?;
    (!all.is_empty()).then(|| (PROGRAM_FOLDERS.to_owned(), all))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io::Read;
    use std::path::PathBuf;

    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout};
    use codepuppy_platform::fence::led_through;
    use codepuppy_platform::{
        FenceTarget, HostTarget, ManagedChild, ProcessSpec, compile_seatbelt_profile, host_target,
    };

    use super::super::local::{FOLDERS_ANSWER, data_root_fence_of};
    use super::super::terminals::tests::sh;
    use super::*;

    /// A home with some tools in it and a data root, beside the test itself: every fence leaves the system's
    /// temporary folders open.
    struct Bench {
        base: String,
        homes: ToolHomes,
        layout: ResolvedDataLayout,
    }

    impl Bench {
        fn new() -> Self {
            let beside = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
            let made = sh(
                r#"cd "$1" && cd "$(mktemp -d ./cp-places.XXXXXX)" && mkdir home data brew && cd home &&
                mkdir -p dotfiles .nvm/versions/node/v24 .volta/bin .cargo .local/bin .ssh Library &&
                printf kept >dotfiles/zshrc && ln -s dotfiles/zshrc .zshrc && printf kept >.npmrc &&
                printf kept >.ssh/config && printf kept >.local/bin/codepuppy && printf kept >.cargo/credentials.toml &&
                ln -s credentials.toml .cargo/.global-cache-journal && ln -s nowhere .yarnrc &&
                cd ../brew && mkdir -p bin opt Cellar/node/bin Homebrew/bin Homebrew/Library/Homebrew &&
                printf kept >Homebrew/bin/brew && ln -s ../Homebrew/bin/brew bin/brew &&
                printf kept >Homebrew/Library/Homebrew/brew.sh && printf kept >Cellar/node/bin/node &&
                ln -s ../Cellar/node/bin/node bin/node && cd .. && pwd -P"#,
                &beside,
            );
            let base = made.trim_end().to_owned();
            assert!(base.contains("/cp-places."), "{base:?}");
            let own = |name: &str| format!("{base}/{name}");
            let root = DataRoot::new(PathBuf::from(own("data"))).unwrap();
            let layout = codepuppy_storage::resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root });
            let homes = ToolHomes {
                home: own("home"),
                config: own("home/.config"),
                data: own("home/.local/share"),
                bun: own("home/.bun"),
                cargo: own("home/.cargo"),
                prefixes: vec![own("brew")],
            };
            Self { homes, layout: layout.unwrap(), base }
        }

        /// The profile of a fence made now around the folders `granted`, with the Homebrew of this user as one of
        /// its own.
        fn fence(&self, granted: &[&str]) -> String {
            let dir = |name: &str| CanonicalDirectory::new(format!("{}/{name}", self.base)).unwrap();
            let granted: Vec<_> = granted.iter().map(|name| dir(name)).collect();
            let home = Path::new(&self.homes.home);
            let mut spec =
                data_root_fence_of(&self.layout, &granted, dir("data"), dir("scratch"), Some(home), None).unwrap();
            let brew = &self.homes.prefixes[0];
            let there = codepuppy_platform::fence::is_there;
            let listed = ProtectedRoots::new(vec![dir("data")]);
            let listed = listed.with_homebrew(brew, &real_path(&format!("{brew}/bin/brew")).unwrap(), there);
            let listed = listed.followed(led_through);
            let open = ToolPlaces::seek(self.homes.clone()).open_in(&self.layout, &listed, FOLDERS_ANSWER);
            spec.free_places.extend(open.places);
            spec.writable_roots.extend(open.caches);
            spec.protected.extend(listed.configuration().iter().map(FenceTarget::from));
            compile_seatbelt_profile(&spec).unwrap().text
        }

        /// Runs `line` of `sh` in the base folder under `profile`, with `names` as its arguments.
        fn run(&self, profile: &str, line: &str, names: &[&str]) -> String {
            let spec = ProcessSpec::new("/usr/bin/sandbox-exec", &self.base).arg("-p").arg(profile);
            let spec =
                names.iter().fold(spec.arg("/bin/sh").arg("-c").arg(line).arg("sh"), |spec, name| spec.arg(name));
            let mut child = ManagedChild::spawn(&spec.inherit_env(&["PATH"])).unwrap();
            let mut printed = String::new();
            child.take_stdout().unwrap().read_to_string(&mut printed).unwrap();
            printed
        }

        /// Those of `names` that a process under `profile` writes, with the folders that are missing.
        fn written(&self, profile: &str, names: &[&str]) -> Vec<String> {
            let line = r#"for name; do
                (mkdir -p "$(dirname "$name")" && echo x >>"$name") 2>/dev/null && echo "$name"
            done"#;
            self.run(profile, line, names).lines().map(str::to_owned).collect()
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            sh("rm -rf \"$1\"", Path::new(&self.base));
        }
    }

    /// Whether a fence can be entered here: only macOS has one, and not from within another.
    fn has_sandboxes() -> bool {
        if host_target() != HostTarget::MacOs {
            return false;
        }
        let line = "/usr/bin/sandbox-exec -p '(version 1)(allow default)' /bin/echo in 2>/dev/null";
        sh(line, Path::new("/")).starts_with("in")
    }

    /// BR-07, BR-09 and BR-10, a case for each place, and beside each what is not part of it.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "only macOS has this fence")]
    fn the_tools_of_the_user_write_what_is_theirs_and_nothing_beside_it() {
        assert!(has_sandboxes(), "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)");
        let bench = Bench::new();
        let open = [
            "data/package-managers/npm/cache/_cacache/x",
            "data/package-managers/go/build/00/x",
            "home/.cargo/registry/index/x",
            "home/.cargo/git/db/x",
            "home/.cargo/.package-cache",
            "home/.cargo/.package-cache-mutate",
            "home/.cargo/.global-cache",
            "home/.bun/install/global/node_modules/x",
            "home/.bun/bin/x",
            "home/Library/pnpm/global/5/x",
            "home/Library/pnpm/bin/x",
            "home/Library/pnpm/.tools/x",
            "home/Library/pnpm/tsc",
            "home/go/bin/gopls",
            "home/.cargo/bin/rg",
            "home/.cargo/.crates.toml",
            "home/.cargo/.crates2.json",
            "home/.config/yarn/global/x",
            "home/.yarn/bin/x",
            "brew/lib/node_modules/x/index.js",
            "brew/bin/x",
            "home/.npm-global/lib/node_modules/x/index.js",
            "home/.npm-global/bin/x",
            "home/.local/lib/node_modules/x/index.js",
            "home/.local/bin/x",
            "home/.nvm/versions/node/v24/lib/node_modules/x/index.js",
            "home/.nvm/versions/node/v24/bin/x",
            "home/.volta/bin/x",
            "home/Library/Python/3.9/bin/x",
            "home/.local/lib/python3.14/site-packages/x",
            "home/.local/share/uv/tools/x/bin/x",
            "home/.gitconfig",
            "home/.gitconfig.lock",
            "home/.zshenv",
            "home/.zprofile",
            "home/.zshrc",
            "home/.zlogin",
            "home/.zlogout",
            "home/.bashrc",
            "home/.bash_profile",
            "home/.bash_login",
            "home/.bash_logout",
            "home/.profile",
            "home/.npmrc",
            "home/.yarnrc.yml",
            "home/.bunfig.toml",
            "home/.cargo/config",
            "home/.cargo/config.toml",
            "home/.config/git/config",
            "home/.config/git/config.lock",
            "home/.config/fish/config.fish",
            "home/.config/fish/conf.d/x.fish",
            "home/.config/pip/pip.conf",
            "home/.pip/pip.conf",
            "home/.config/uv/uv.toml",
            "home/Library/Application Support/go/env",
            "home/Library/Application Support/pip/pip.conf",
        ];
        let closed = [
            "data/settings.json",
            "data/state/fence/write-locations.json",
            "home/.cargo/credentials.toml",
            "home/.cargo/env",
            // It leads to what Cargo signs in with, and the next one nowhere.
            "home/.cargo/.global-cache-journal",
            "home/.yarnrc",
            "home/Library/pnpm/store/v10/x",
            "home/go/pkg/x",
            "home/.nvm/nvm.sh",
            "home/.nvm/versions/node/v24/include/x",
            // There is no such version manager here.
            "home/.asdf/shims/x",
            "home/.volta/log/x",
            "home/.local/bin/codepuppy",
            "home/.local/lib/x",
            "home/.config/opencode/opencode.json",
            "home/.config/fish/functions/x.fish",
            "home/.zcompdump",
            "home/.zsh_sessions/x",
            "home/.ssh/config",
            "home/Documents/x",
            "home/x",
            "brew/bin/brew",
            "brew/bin/node",
            "brew/Homebrew/bin/brew",
            "brew/Homebrew/Library/Homebrew/x.rb",
            "brew/Cellar/node/x",
            "brew/opt/x",
            "brew/etc/x",
        ];
        let profile = bench.fence(&[]);
        let names: Vec<_> = open.into_iter().chain(closed).collect();
        assert_eq!(bench.written(&profile, &names), open);
        assert_eq!(sh("tail -n 1 \"$1/home/dotfiles/zshrc\"", Path::new(&bench.base)).trim_end(), "keptx");
    }

    /// Settings kept in a repository are often reached by a link that says which of them are in use (4-O5).
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "only macOS has this fence")]
    fn no_link_on_the_way_to_protected_settings_gives_way_to_another() {
        assert!(has_sandboxes(), "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)");
        let bench = Bench::new();
        sh(
            r#"cd "$1/home" && mkdir -p dotfiles/v1/opencode dotfiles/other/opencode && ln -s v1 dotfiles/active &&
            ln -s dotfiles/active .config"#,
            Path::new(&bench.base),
        );
        let profile = bench.fence(&["home/dotfiles"]);
        let replace =
            "cd home/dotfiles && { ln -sfn other active; mv active gone; rm active; } 2>/dev/null; readlink active";
        assert_eq!(bench.run(&profile, replace, &[]), "v1\n");
        let names = ["home/dotfiles/v1/opencode/x", "home/.config/opencode/x", "home/dotfiles/v1/x", "home/dotfiles/x"];
        assert_eq!(bench.written(&profile, &names), names[2..]);
    }

    /// Its command runs outside of every fence, and what it installed is run by everybody.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "only macOS has this fence")]
    fn homebrew_stays_as_it_is_also_in_a_prefix_the_user_opened() {
        assert!(has_sandboxes(), "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)");
        let bench = Bench::new();
        for granted in [&[][..], &["brew"]] {
            let profile = bench.fence(granted);
            let replace =
                "rm -f brew/bin/brew 2>/dev/null && echo gone; mv brew/bin brew/bim 2>/dev/null && echo moved";
            assert_eq!(bench.run(&profile, replace, &[]), "", "{granted:?}");
            let closed =
                ["brew/bin/brew", "brew/bin/node", "brew/Homebrew/Library/Homebrew/x", "brew/Cellar/x", "brew/opt/x"];
            assert!(bench.written(&profile, &closed).is_empty(), "{granted:?}");
            assert_eq!(bench.written(&profile, &["brew/etc/x"]).is_empty(), granted.is_empty());
            assert_eq!(bench.written(&profile, &["brew/bin/tool"]).len(), 1);
        }
    }

    /// What runs in a fence can put a link where a free place was; the next fence does not follow it.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "only macOS has this fence")]
    fn a_place_that_leads_elsewhere_than_it_did_is_closed() {
        assert!(has_sandboxes(), "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)");
        let bench = Bench::new();
        let first = bench.fence(&[]);
        let lay = "rm home/.npmrc && ln -s .ssh/config home/.npmrc && mkdir -p home/.yarn &&
            ln -s ../Documents home/.yarn/bin && echo laid";
        assert_eq!(bench.run(&first, lay, &[]).trim_end(), "laid");
        sh("mkdir \"$1/home/Documents\"", Path::new(&bench.base));
        let names = ["home/.npmrc", "home/.yarn/bin/x", "home/.gitconfig"];
        assert_eq!(bench.written(&bench.fence(&[]), &names), ["home/.gitconfig"]);
        assert_eq!(sh("cat \"$1/home/.ssh/config\"", Path::new(&bench.base)), "kept");
        // It is where it was again.
        sh("cd \"$1/home\" && rm .npmrc && printf kept >.npmrc", Path::new(&bench.base));
        assert_eq!(bench.written(&bench.fence(&[]), &names), ["home/.npmrc", "home/.gitconfig"]);
    }

    /// The disk was full as the place was first looked at. What ran in that fence says nothing of where it is.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "only macOS has this fence")]
    fn nothing_can_be_laid_on_the_way_to_a_place_that_could_not_be_put_on_record() {
        assert!(has_sandboxes(), "this case did not run: sandbox-exec cannot be used here (inside another sandbox?)");
        let bench = Bench::new();
        let base = Path::new(&bench.base);
        sh("mkdir \"$1/home/OtherRepo\" && chmod 500 \"$1/data\"", base);
        let unkept = bench.fence(&[]);
        sh("chmod 700 \"$1/data\"", base);
        let laid = bench.run(&unkept, "ln -s OtherRepo home/go 2>/dev/null && echo laid", &[]);
        let names = ["home/OtherRepo/bin/x", "home/go/bin/x"];
        let written = bench.written(&bench.fence(&[]), &names);
        assert_eq!((laid.as_str(), written), ("", vec![names[1].to_owned()]));
    }

    /// Nobody is refused a place because its drive takes long, and none is open that nobody could tell again.
    #[test]
    fn a_place_that_does_not_answer_is_where_it_was() {
        if host_target() != HostTarget::MacOs {
            return;
        }
        let bench = Bench::new();
        let listed = ProtectedRoots::new(vec![CanonicalDirectory::new(format!("{}/data", bench.base)).unwrap()]);
        let tools = ToolPlaces::seek(bench.homes.clone());
        let found = tools.sought.within(Duration::from_secs(20));
        assert!(found.is_some());
        let of = |open: FreePlaces| -> Vec<String> {
            let places = open.places.iter().map(|place| place.path().to_owned());
            places.chain(open.caches.iter().map(|cache| cache.as_str().to_owned())).collect()
        };
        let base = Path::new(&bench.base);
        assert!(of(tools.open(None, &bench.layout, &listed)).is_empty(), "nobody has seen them");
        sh("chmod 500 \"$1/data\"", base);
        let unsaved = of(tools.open(found.clone(), &bench.layout, &listed));
        assert!(!unsaved.contains(&format!("{}/home/dotfiles/zshrc", bench.base)), "{unsaved:?}");
        sh("chmod 700 \"$1/data\"", base);
        let seen = of(tools.open(found, &bench.layout, &listed));
        let silent = of(tools.open(None, &bench.layout, &listed));
        // With them what has to be made on the way to one.
        for name in ["dotfiles/zshrc", ".cargo/registry", ".yarn/bin", ".yarn"] {
            assert!(silent.contains(&format!("{}/home/{name}", bench.base)), "{name}: {silent:?}");
        }
        assert_eq!(silent, seen);
    }
}
