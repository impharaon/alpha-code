//! The places the tools of the user write outside of every project without a question, for the fences of this
//! data root: the files they are configured with and where the package managers install unless they are told
//! otherwise, where each of them is, and the variables that keep the caches of the package managers in this data root
//! (BR-07, BR-09 and BR-10). Beside them the folders a card named for an installation, each open for that alone.
//!
//! What runs in a fence may write a place, and so put a link in its stead. A place therefore stays bound to where
//! it was when it was first seen: one that leads elsewhere by now is closed (`planWritableLocations`).

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome};
use codepuppy_permissions::free_writes::{FreeWrite, OpenPlace, ToolHomes, configuration_files};
use codepuppy_permissions::installs::AllowedInstall;
use codepuppy_permissions::protected::{COMMAND_FOLDER_IN_HOME, ProtectedRoots};
use codepuppy_platform::fence::real_path;
use codepuppy_platform::package_managers::{USUAL_DATA, cargo_caches, package_manager_variables, usual_places};
use codepuppy_platform::{FoundPlace, PlacesSought, find_place, user_folders, user_variable};
use codepuppy_storage::{read_raw, relative_path, write_durable};
use serde::{Deserialize, Serialize};

use super::PlatformWriteHardening;

/// The prefixes of Homebrew.
pub(super) const HOMEBREW: [&str; 2] = ["/opt/homebrew", "/usr/local"];
/// The places a fence opens beside the folders of the user, by their real paths.
#[derive(Debug, Default)]
pub(super) struct FreePlaces {
    /// Those nobody is asked about, and what has to be made on the way to one.
    pub places: Vec<OpenPlace>,
    /// The caches a tool keeps where it always did.
    pub caches: Vec<CanonicalDirectory>,
}

/// Where each place was when it was first seen, and what had to be made for it when it was last.
#[derive(Default, Serialize, Deserialize)]
struct Bindings {
    places: Vec<Binding>,
    /// Every real place that was ever open to an installation: what lies there may be anybody's. It allows nothing.
    #[serde(default)]
    installs: Vec<OpenPlace>,
    /// The installations somebody allowed for good.
    #[serde(default)]
    allowed: Vec<AllowedInstall>,
    /// The folders of programs that are on no PATH of the user, where the shells of the engines find them all the same.
    #[serde(default)]
    programs: Vec<String>,
}

/// Two may change them at once, and each binds what it is the first to see.
static BINDING: Mutex<()> = Mutex::new(());

/// What is bound in the data root of `layout`; `None` when it cannot be read.
fn bindings(layout: &ResolvedDataLayout) -> Option<Bindings> {
    match read_raw(layout.path(LayoutKey::WriteLocations)) {
        Ok(RawReadOutcome::Bytes(bytes)) => Some(serde_json::from_slice(&bytes).unwrap_or_default()),
        Ok(_) => Some(Bindings::default()),
        Err(_) => None,
    }
}

/// Keeps `bound` for the fences to come. Returns whether it is kept.
fn bind(layout: &ResolvedDataLayout, bound: &Bindings) -> bool {
    let path = layout.path(LayoutKey::WriteLocations);
    serde_json::to_vec(bound)
        .is_ok_and(|bytes| write_durable(path, &bytes, Confidentiality::Ordinary, &PlatformWriteHardening).is_ok())
}

/// The places `installs` stands for as they are now, when an approval may open each of them around what is `listed`
/// as protected for the user whose home is `home`. With them comes what has to be made on the way to one.
pub(super) fn places_for(installs: &[OpenPlace], listed: &ProtectedRoots, home: &Path) -> Option<Vec<OpenPlace>> {
    let home = home.to_str()?;
    let real_home = real_path(home).unwrap_or_else(|| home.to_owned());
    let mut open = Vec::new();
    for place in installs {
        let FoundPlace { real, missing, .. } =
            find_place(place).filter(|at| listed.may_be_free(&at.real, &real_home))?;
        open.extend(missing.into_iter().map(OpenPlace::File));
        open.push(real);
    }
    Some(open)
}

/// Has `change` change what is bound, and keeps it when that says so. Returns whether everything is kept.
fn rebind(layout: &ResolvedDataLayout, change: impl FnOnce(&mut Bindings) -> bool) -> bool {
    let _one = BINDING.lock().unwrap_or_else(PoisonError::into_inner);
    bindings(layout).is_some_and(|mut bound| !change(&mut bound) || bind(layout, &bound))
}

/// Adds those of `more` to `all` that are not there. Returns whether there were any.
fn added<T: PartialEq + Clone>(all: &mut Vec<T>, more: &[T]) -> bool {
    let before = all.len();
    more.iter().for_each(|one| {
        if !all.contains(one) {
            all.push(one.clone());
        }
    });
    all.len() > before
}

/// The places that were ever open to an installation.
pub(super) fn were_open(layout: &ResolvedDataLayout) -> Vec<OpenPlace> {
    bindings(layout).map(|bound| bound.installs).unwrap_or_default()
}

/// Notes that `places` open for an installation. They may not where that cannot be kept: what is brought there would
/// be taken for a program nobody could have changed.
pub(super) fn open(layout: &ResolvedDataLayout, places: &[OpenPlace]) -> bool {
    rebind(layout, |bound| added(&mut bound.installs, places))
}

/// Notes that `install` is allowed for good, in place of the same one with other folders. One that cannot be kept has
/// its folders asked about again.
pub(super) fn allow_for_good(layout: &ResolvedDataLayout, install: AllowedInstall) {
    rebind(layout, |bound| {
        let is_known = bound.allowed.contains(&install);
        bound.allowed.retain(|known| !known.is_that_of(&install));
        bound.allowed.push(install);
        !is_known
    });
}

/// Whether what is asked about now is what was allowed for good, and goes where its card said.
pub(super) fn is_allowed_for_good(layout: &ResolvedDataLayout, now: &AllowedInstall) -> bool {
    bindings(layout).is_some_and(|bound| bound.allowed.iter().any(|known| known.covers(now)))
}

/// Notes that the shells of the engines find the programs of `folder`, also of the engines to come.
pub(super) fn find_programs_in(layout: &ResolvedDataLayout, folder: String) {
    rebind(layout, |bound| added(&mut bound.programs, &[folder]));
}

#[derive(Clone, Serialize, Deserialize)]
struct Binding {
    listed: OpenPlace,
    real: OpenPlace,
    missing: Vec<String>,
}

/// Where the tools of the user whose home is `home` keep what is theirs.
pub(super) fn tool_homes(home: &Path) -> Option<ToolHomes> {
    let told = user_folders();
    let or = |told: Option<PathBuf>, usual: &str| {
        told.unwrap_or_else(|| home.join(usual)).into_os_string().into_string().ok()
    };
    Some(ToolHomes {
        home: home.to_str()?.to_owned(),
        config: or(told.config, ".config")?,
        data: or(told.data, USUAL_DATA)?,
        bun: or(told.bun.or_else(|| Some(told.cache?.join(".bun"))), ".bun")?,
        cargo: or(told.cargo, ".cargo")?,
        prefixes: HOMEBREW.map(str::to_owned).to_vec(),
    })
}

/// The places of the tools of one user, which are being looked for.
pub(super) struct ToolPlaces {
    homes: ToolHomes,
    sought: PlacesSought,
}

impl ToolPlaces {
    /// Begins to look for them beside the caller.
    pub fn seek(homes: ToolHomes) -> Self {
        let looked_at = cargo_caches(&homes.cargo).into_iter().chain(kept_by_cargo(&homes.cargo));
        let own = configuration_files(&homes).into_iter().chain(usual_places(&homes));
        let list = own.chain(looked_at.map(FreeWrite::Place)).collect();
        let above = [homes.config.clone(), format!("{}/{COMMAND_FOLDER_IN_HOME}", homes.home)];
        Self { sought: PlacesSought::begin(&homes.home, above, list), homes }
    }

    /// Those that are open around what is `listed` as protected. Where a drive has not answered `limit` after
    /// the look began, each place is where it was when it was first seen, and what was missing then still is.
    pub fn open_in(self, layout: &ResolvedDataLayout, listed: &ProtectedRoots, limit: Duration) -> FreePlaces {
        self.open(self.sought.within(limit), layout, listed)
    }

    fn open(&self, found: Option<Vec<FoundPlace>>, layout: &ResolvedDataLayout, listed: &ProtectedRoots) -> FreePlaces {
        let _one = BINDING.lock().unwrap_or_else(PoisonError::into_inner);
        // Otherwise nobody knows now where they were.
        let Some(mut bound) = bindings(layout) else { return FreePlaces::default() };
        let found = found.unwrap_or_else(|| {
            let known = bound.places.iter().cloned();
            known.map(|Binding { listed, real, missing }| FoundPlace { listed, real, missing }).collect()
        });
        let ToolHomes { home, cargo, .. } = &self.homes;
        let (caches, kept) = (cargo_caches(cargo), kept_by_cargo(cargo));
        let real_home = real_path(home).unwrap_or_else(|| home.clone());
        let in_cargo = found.iter().filter(|place| place.listed.path().starts_with(&format!("{cargo}/")));
        let in_cargo = in_cargo.filter(|place| !caches.contains(&place.listed)).map(|place| &place.real);
        let of_cargo: Vec<PathBuf> = in_cargo.map(|real| PathBuf::from(real.path())).collect();
        // The caches lie beside what must not be reached through one of them.
        let leads_astray = |cache: &Path| of_cargo.iter().any(|own| own.starts_with(cache) || cache.starts_with(own));

        let (mut seen, mut was_made, mut open) = (Vec::new(), false, FreePlaces::default());
        for FoundPlace { listed: place, real, missing } in found {
            let is_cache = caches.contains(&place);
            let is_closed = kept.contains(&place) || is_cache && leads_astray(Path::new(real.path()));
            if is_closed || !listed.may_be_free(&real, &real_home) {
                continue;
            }
            match bound.places.iter_mut().find(|binding| binding.listed == place) {
                Some(binding) if binding.real != real => continue,
                Some(binding) => {
                    was_made |= binding.missing != missing;
                    binding.missing.clone_from(&missing);
                }
                None => seen.push(Binding { listed: place, real: real.clone(), missing: missing.clone() }),
            }
            open.places.extend(missing.into_iter().map(OpenPlace::File));
            if is_cache {
                open.caches.extend(CanonicalDirectory::new(real.path().to_owned()));
            } else {
                open.places.push(real);
            }
        }
        if seen.is_empty() && !was_made {
            return open;
        }
        let new: Vec<_> = seen.iter().map(|binding| binding.real.clone()).collect();
        bound.places.extend(seen);
        if !bind(layout, &bound) {
            // Nobody would know the next time where these were.
            open.places.retain(|place| !new.contains(place));
            open.caches.retain(|cache| !new.iter().any(|place| place.path() == cache.as_str()));
        }
        open
    }
}

/// What Cargo signs in with, which had no ending once, and what a shell reads of it. A cache that leads there is
/// none.
fn kept_by_cargo(cargo: &str) -> [OpenPlace; 3] {
    let signs_in = "credentials.toml";
    let kept = [signs_in.trim_end_matches(".toml"), signs_in, "env"];
    kept.map(|name| OpenPlace::File(format!("{cargo}/{name}")))
}

/// The variables that keep the caches of the package managers in the data root whose real folder is
/// `data_root`, for the tools of the user whose home is `home`.
pub(super) fn tool_variables(data_root: &CanonicalDirectory, home: &Path) -> Vec<(String, String)> {
    let Some(homes) = tool_homes(home) else { return Vec::new() };
    let caches = format!("{}/{}", data_root.as_str(), relative_path(LayoutKey::PackageManagers));
    let is_told = |name: &str| user_variable(name).is_some_and(|value| !value.is_empty());
    package_manager_variables(&caches, &homes, go_programs(&homes).as_deref(), is_told)
}

/// The variable that tells the shells of an engine in which folders more they find programs, and is none of theirs.
const PROGRAM_FOLDERS: &str = "CODEPUPPY_PROGRAM_FOLDERS";

/// [`PROGRAM_FOLDERS`] with those that installations left on no PATH of the user, when there are any.
pub(super) fn program_folders(layout: &ResolvedDataLayout) -> Option<(String, String)> {
    let folders = bindings(layout)?.programs;
    let all = std::env::join_paths(folders).ok()?.into_string().ok()?;
    (!all.is_empty()).then(|| (PROGRAM_FOLDERS.to_owned(), all))
}

/// Where Go puts the programs it installs, as `go env` finds it: `None` when the user told it, which it goes by
/// itself then. The variables of the user, which every tool gets, count before the file Go keeps its own in.
fn go_programs(homes: &ToolHomes) -> Option<String> {
    let set = |name: &str| user_variable(name)?.into_string().ok().filter(|value| !value.is_empty());
    let file = set("GOENV").unwrap_or_else(|| format!("{}/Library/Application Support/go/env", homes.home));
    let written = match read_raw(Path::new(&file)) {
        Ok(RawReadOutcome::Bytes(bytes)) => String::from_utf8(bytes).unwrap_or_default(),
        _ => String::new(),
    };
    go_programs_of(set, &written, &homes.home)
}

fn go_programs_of(set: impl Fn(&str) -> Option<String>, written: &str, home: &str) -> Option<String> {
    let in_file = |name: &str| {
        let value = written.lines().find_map(|line| line.trim().strip_prefix(name)?.strip_prefix('='))?;
        Some(value.to_owned()).filter(|value| !value.is_empty())
    };
    let told = |name: &str| set(name).or_else(|| in_file(name));
    if told("GOBIN").is_some() {
        return None;
    }
    let first = told("GOPATH").and_then(|path| path.split(':').next().map(str::to_owned));
    let path = first.filter(|path| Path::new(path).is_absolute()).unwrap_or_else(|| format!("{home}/go"));
    Some(format!("{path}/bin"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::io::Read;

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
    fn the_tools_of_the_user_write_what_is_theirs_and_nothing_beside_it() {
        if !has_sandboxes() {
            return eprintln!("sandbox-exec is unavailable here (nested sandbox); skipping the kernel check");
        }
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
    fn no_link_on_the_way_to_protected_settings_gives_way_to_another() {
        if !has_sandboxes() {
            return eprintln!("sandbox-exec is unavailable here (nested sandbox); skipping the kernel check");
        }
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
    fn homebrew_stays_as_it_is_also_in_a_prefix_the_user_opened() {
        if !has_sandboxes() {
            return eprintln!("sandbox-exec is unavailable here (nested sandbox); skipping the kernel check");
        }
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
    fn a_place_that_leads_elsewhere_than_it_did_is_closed() {
        if !has_sandboxes() {
            return eprintln!("sandbox-exec is unavailable here (nested sandbox); skipping the kernel check");
        }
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

    #[test]
    fn go_is_told_where_its_programs_go_only_where_the_user_has_not() {
        let of = |set: &[(&str, &str)], written: &str| {
            let set = |name: &str| set.iter().find(|(own, _)| *own == name).map(|(_, value)| (*value).to_owned());
            go_programs_of(set, written, "/Users/a")
        };
        assert_eq!(of(&[], "").as_deref(), Some("/Users/a/go/bin"));
        assert_eq!(of(&[("GOPATH", "/work/go:/other")], "GOPATH=/file").as_deref(), Some("/work/go/bin"));
        assert_eq!(of(&[], "GOPROXY=direct\nGOPATH=/file\n").as_deref(), Some("/file/bin"));
        assert_eq!(of(&[], "GOPATH=relative").as_deref(), Some("/Users/a/go/bin"));
        assert_eq!(of(&[("GOBIN", "/own")], ""), None);
        assert_eq!(of(&[], "GOBIN=/own"), None);
        assert_eq!(of(&[], "GOBIN=").as_deref(), Some("/Users/a/go/bin"));
    }
}
