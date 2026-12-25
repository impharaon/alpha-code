//! The package managers of this computer, each once: which of its commands installs a program for the whole computer,
//! who runs that, where the program then lies, and what a user tells it by a variable. Whoever has to know something
//! about one reads it here: what an installation is (`installs`), what may run outside the fence (`installer`), what a
//! fence leaves open for them ([`usual_places`]), and where one puts what it installs (`destinations`).

use std::ffi::OsString;

use codepuppy_permissions::free_writes::{FreeWrite, OpenPlace, ToolHomes};

/// Who runs an installation the user agreed to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Runner {
    /// This process, outside the fence. What lies in its folders is run by everything on this computer, so nothing
    /// that runs in a fence may write there.
    Host,
    /// The shell itself, in the fence: its packages bring scripts of their own. Where it installs is open for it.
    Shell,
}

/// By what words a command of a manager installs for the whole computer.
#[derive(Clone, Copy, Debug)]
pub(super) enum Installs {
    /// One of these commands does.
    By(&'static [&'static str]),
    /// One of these does when it is told to work globally.
    Globally(&'static [&'static str]),
    /// This command of a group of commands does.
    Within(&'static str, &'static str),
    /// This one does with this option.
    With(&'static str, &'static str),
}

impl Installs {
    /// How many words say what to do, before those that name the packages.
    pub const fn verbs(self) -> usize {
        if matches!(self, Self::Within(..)) { 2 } else { 1 }
    }
}

/// A place in a folder.
#[derive(Clone, Copy, Debug)]
pub(super) enum Held {
    Folder(&'static str),
    File(&'static str),
    /// What lies in the folder itself.
    Entries,
    NamePrefix(&'static str),
}

impl Held {
    /// This place of `folder`.
    pub fn of(self, folder: &str) -> OpenPlace {
        let folder = folder.trim_end_matches('/');
        let at = |name: &str| if name.is_empty() { folder.to_owned() } else { format!("{folder}/{name}") };
        match self {
            Self::Folder(name) => OpenPlace::Folder(at(name)),
            Self::File(name) => OpenPlace::File(at(name)),
            Self::Entries => OpenPlace::Entries(at("")),
            Self::NamePrefix(name) => OpenPlace::NamePrefix(at(name)),
        }
    }
}

/// The folder a manager says it installs into.
#[derive(Clone, Copy, Debug)]
pub(super) struct Target {
    /// The command it says it by.
    pub asked: &'static [&'static str],
    /// What of the folder an installation writes.
    pub holds: &'static [Held],
    /// Where in it the programs are.
    pub programs: &'static str,
}

/// One package manager.
#[derive(Clone, Copy, Debug)]
pub(super) struct Manager {
    /// What its program is called, the name it goes by first.
    pub names: &'static [&'static str],
    pub runner: Runner,
    pub installs: Installs,
    /// Its flags of one letter. A word with one dash is several of them only when each letter is one: `-gD` is
    /// `-g -D`, but `-loglevel` an option of its own.
    pub flags: &'static str,
    /// The options whose value is the next word, which is then no command of it.
    pub valued: &'static [&'static str],
    /// `None` for one that nobody asks yet: a write it is refused is what asks for its folder.
    pub target: Option<Target>,
    /// Where it installs unless it is told otherwise, by folders of the home of the user.
    pub usual: &'static [(&'static str, &'static [Held])],
    /// What a user tells it by a variable: where it installs, or where it gets that from. Neither a secret nor the way
    /// to a program.
    pub told_by: &'static [&'static str],
}

const fn manager(names: &'static [&'static str], runner: Runner, installs: Installs) -> Manager {
    Manager { names, runner, installs, flags: "g", valued: &[], target: None, usual: &[], told_by: &[] }
}

/// What a prefix holds of the packages of npm.
const IN_PREFIX: [&str; 2] = ["lib/node_modules", "bin"];
const IN_FNM: [&str; 2] = ["installation/lib/node_modules", "installation/bin"];
const PREFIX: &[Held] = &[Held::Folder(IN_PREFIX[0]), Held::Folder(IN_PREFIX[1])];
const WHOLE: &[Held] = &[Held::Folder("")];

const BREW: Manager = Manager {
    // Switches, and where it gets what it installs. A command may set these for it too.
    told_by: &[
        "HOMEBREW_BOTTLE_DOMAIN",
        "HOMEBREW_API_DOMAIN",
        "HOMEBREW_NO_AUTO_UPDATE",
        "HOMEBREW_NO_INSTALL_CLEANUP",
        "HOMEBREW_NO_ANALYTICS",
        "HOMEBREW_NO_ENV_HINTS",
    ],
    ..manager(&["brew"], Runner::Host, Installs::By(&["install", "instal", "reinstall"]))
};
const NPM: Manager = Manager {
    flags: "adqsncfgLlmpCSBDEOPHhvwy",
    valued: &[
        "--location",
        "-L",
        "--prefix",
        "-C",
        "--registry",
        "-reg",
        "--cache",
        "--userconfig",
        "--globalconfig",
        "--workspace",
        "-w",
        "--loglevel",
        "--tag",
        "--omit",
        "--include",
        "--install-strategy",
    ],
    // With what a package brings to read, which npm links there and gives up without.
    target: Some(Target {
        asked: &["prefix", "-g"],
        holds: &[PREFIX[0], PREFIX[1], Held::Folder("share/man")],
        programs: "bin",
    }),
    usual: &[(".npm-global", PREFIX), (".local", PREFIX)],
    told_by: &["NPM_CONFIG_PREFIX", "npm_config_prefix", "NPM_CONFIG_REGISTRY", "npm_config_registry"],
    ..manager(
        &["npm"],
        Runner::Shell,
        Installs::Globally(&[
            "install", "i", "in", "ins", "inst", "insta", "instal", "isnt", "isnta", "isntal", "isntall", "add",
        ]),
    )
};
const PNPM: Manager = Manager {
    flags: "gDPOErwsCFhvy",
    valued: &["--dir", "-C", "--filter", "-F", "--registry", "--store-dir", "--config-dir", "--loglevel", "--reporter"],
    // The programs it installs lie in its home beside its store, which is not one of them.
    usual: &[("Library/pnpm", &[Held::Folder("global"), Held::Folder("bin"), Held::Folder(".tools"), Held::Entries])],
    ..manager(&["pnpm"], Runner::Shell, Installs::Globally(&["add", "install", "i"]))
};
const YARN: Manager = Manager {
    valued: &["--cwd", "--registry", "--cache-folder", "--modules-folder", "--global-folder", "--prefix"],
    usual: &[(".config/yarn/global", WHOLE), (".yarn/bin", WHOLE)],
    ..manager(&["yarn"], Runner::Shell, Installs::Within("global", "add"))
};
const BUN: Manager = Manager {
    flags: "gdDEyfphc",
    valued: &["--cwd", "--registry", "--cache-dir", "--config", "-c", "--backend"],
    ..manager(&["bun"], Runner::Shell, Installs::Globally(&["add", "install", "i"]))
};
const PIP: Manager = Manager {
    valued: &[
        "--proxy",
        "--cert",
        "--client-cert",
        "--cache-dir",
        "--log",
        "--timeout",
        "--retries",
        "--exists-action",
        "--python",
    ],
    usual: &[("Library/Python", WHOLE), (".local/lib", &[Held::NamePrefix("python")])],
    ..manager(&["pip", "pip3"], Runner::Shell, Installs::With("install", "--user"))
};
const UV: Manager = Manager {
    valued: &["--directory", "--project", "--cache-dir", "--python", "-p", "--config-file", "--color"],
    usual: &[(".local/share/uv/tools", WHOLE)],
    ..manager(&["uv"], Runner::Shell, Installs::Within("tool", "install"))
};
const PIPX: Manager = manager(&["pipx"], Runner::Host, Installs::By(&["install", "ensurepath"]));
const GO: Manager =
    Manager { usual: &[("go/bin", WHOLE)], ..manager(&["go"], Runner::Shell, Installs::By(&["install"])) };
const CARGO: Manager = Manager {
    usual: &[(".cargo", &[Held::Folder("bin"), Held::File(".crates.toml"), Held::File(".crates2.json")])],
    ..manager(&["cargo"], Runner::Shell, Installs::By(&["install"]))
};
const GEM: Manager = manager(&["gem"], Runner::Host, Installs::By(&["install"]));
const PORT: Manager = manager(&["port"], Runner::Host, Installs::By(&["install"]));
const MAS: Manager = manager(&["mas"], Runner::Host, Installs::By(&["install"]));

const MANAGERS: [&Manager; 13] = [&BREW, &NPM, &PNPM, &YARN, &BUN, &PIP, &PIPX, &UV, &CARGO, &GO, &GEM, &PORT, &MAS];

impl Manager {
    /// The one whose program is called `name`.
    pub fn called(name: &str) -> Option<&'static Self> {
        MANAGERS.into_iter().find(|manager| manager.names.contains(&name))
    }

    /// The name it goes by.
    pub fn name(&self) -> &'static str {
        self.names.first().copied().unwrap_or_default()
    }
}

/// What a command may set for brew that runs outside the fence.
pub(super) const fn told_to_brew() -> &'static [&'static str] {
    BREW.told_by
}

/// What a user tells them by variables, which `ambient` reads: where one installs, and where it gets that from. An
/// address with a password in it is left out.
pub fn told_by_the_user(ambient: impl Fn(&str) -> Option<OsString>) -> Vec<(&'static str, OsString)> {
    let is_plain = |value: &OsString| {
        let value = value.to_string_lossy();
        let host = value.split_once("://").and_then(|(_, rest)| rest.split('/').next());
        host.is_none_or(|host| !host.contains('@'))
    };
    let names = MANAGERS.into_iter().flat_map(|manager| manager.told_by);
    names.filter_map(|name| Some((*name, ambient(name).filter(is_plain)?))).collect()
}

/// The folders with one folder for each version of Node, and where in one of them npm installs.
const VERSIONS: [(&str, &[&str]); 7] = [
    (".nvm/versions/node", &IN_PREFIX),
    ("Library/Application Support/fnm/node-versions", &IN_FNM),
    (".local/share/fnm/node-versions", &IN_FNM),
    (".fnm/node-versions", &IN_FNM),
    (".volta/tools/image/node", &IN_PREFIX),
    (".asdf/installs/nodejs", &IN_PREFIX),
    (".local/share/mise/installs/node", &IN_PREFIX),
];
/// What a version manager keeps beside its versions.
const VERSION_MANAGERS: [&str; 9] = [
    ".volta/tools/image/packages",
    ".volta/tools/user/packages",
    ".volta/tools/user/bins",
    ".volta/tools/shared",
    ".volta/bin",
    ".volta/tmp",
    ".volta/log",
    ".asdf/shims",
    ".local/share/mise/shims",
];
/// Where bun installs in its own folder.
const IN_BUN: [Held; 2] = [Held::Folder("install/global"), Held::Folder("bin")];

/// Where they install unless they are told otherwise, which is open in every fence (BR-09). The list comes with the
/// application (`resolvePackageManagerLocations` of `packages/ext/host/main/process-fence-profile.ts`) and is that of
/// macOS, the only system with a fence. Where one of them says it installs elsewhere, that is opened for the one
/// installation the user agreed to.
pub fn usual_places(homes: &ToolHomes) -> Vec<FreeWrite> {
    let ToolHomes { home, config, bun, prefixes } = homes;
    let below = |folder: &str, name: &str| format!("{}/{name}", folder.trim_end_matches('/'));
    let of = |folder: String, holds: &'static [Held]| holds.iter().map(move |held| held.of(&folder));
    let mut places: Vec<OpenPlace> = of(bun.clone(), &IN_BUN).collect();
    let usual = MANAGERS.into_iter().flat_map(|manager| manager.usual);
    places.extend(usual.flat_map(|(folder, holds)| of(below(home, folder), holds)));
    places.extend(prefixes.iter().flat_map(|prefix| of(prefix.clone(), PREFIX)));
    let versions = VERSIONS.map(|(folder, holds)| (below(home, folder), holds));
    let versions = versions.into_iter().chain([(below(config, "nvm/versions/node"), &IN_PREFIX[..])]);
    let versions = versions.map(|(versions, holds)| FreeWrite::EachVersion { versions, holds });
    let managers = VERSION_MANAGERS.map(|name| FreeWrite::IfThere(below(home, name)));
    places.into_iter().map(FreeWrite::Place).chain(managers).chain(versions).collect()
}

/// What Cargo writes in the user's home while it builds a project: it keeps its cache there, so that the
/// user's configuration, mirrors and credentials apply.
pub fn cargo_caches(home: &str) -> Vec<OpenPlace> {
    let in_cargo = |name: &str| format!("{}/.cargo/{name}", home.trim_end_matches('/'));
    let folders = ["registry", "git"].map(|name| OpenPlace::Folder(in_cargo(name)));
    let files = [".package-cache", ".package-cache-mutate", ".global-cache", ".global-cache-journal"];
    folders.into_iter().chain(files.map(|name| OpenPlace::File(in_cargo(name)))).collect()
}

/// The variables that send the caches of the package managers to `caches`, a folder of this application, and
/// what they install for the whole computer to where the user has it: `home`, `bun`, and `go_bin`, which is
/// `None` where the user told Go themselves.
pub fn package_manager_variables(caches: &str, homes: &ToolHomes, go_bin: Option<&str>) -> Vec<(String, String)> {
    let cache = |name: &str| format!("{}/{name}", caches.trim_end_matches('/'));
    let named = |name: &str, path: String| (name.to_owned(), path);
    let mut variables = vec![
        named("BUN_INSTALL", homes.bun.clone()),
        named("BUN_INSTALL_CACHE_DIR", cache("bun/install-cache")),
        named("BUN_RUNTIME_TRANSPILER_CACHE_PATH", cache("bun/transpiler-cache")),
        named("PNPM_HOME", format!("{}/Library/pnpm", homes.home)),
        named("YARN_CACHE_FOLDER", cache("yarn/cache")),
        named("YARN_GLOBAL_FOLDER", cache("yarn/berry")),
        named("npm_config_cache", cache("npm/cache")),
        named("PIP_CACHE_DIR", cache("pip/cache")),
        named("UV_CACHE_DIR", cache("uv/cache")),
        named("UV_PYTHON_INSTALL_DIR", cache("uv/python")),
        // It keeps what it checked of a module there too.
        named("GOPATH", cache("go/gopath")),
        named("GOMODCACHE", cache("go/mod")),
        named("GOCACHE", cache("go/build")),
        named("CARGO_INSTALL_ROOT", format!("{}/.cargo", homes.home)),
    ];
    // pnpm reads them under both names, by its version.
    for folder in ["pnpm/store", "pnpm/cache", "pnpm/state"] {
        let name = folder.trim_start_matches("pnpm/");
        let of = |prefix| named(&format!("{prefix}_config_{name}_dir"), cache(folder));
        variables.extend(["pnpm", "npm"].map(of));
    }
    variables.extend(go_bin.map(|folder| named("GOBIN", folder.to_owned())));
    variables
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use codepuppy_permissions::free_writes::configuration_files;
    use serde_json::Value;

    use super::*;

    /// What the released functions say of the same user (`tests/samples/sources.json`).
    fn released() -> Value {
        serde_json::from_str(include_str!("../../../../tests/samples/free-writes.v1.json")).unwrap()
    }

    fn homes() -> ToolHomes {
        let own = |name: &str| format!("/Users/u/{name}");
        let prefixes = ["/opt/homebrew", "/usr/local"].map(str::to_owned).to_vec();
        ToolHomes { home: "/Users/u".to_owned(), config: own(".config"), bun: own(".bun"), prefixes }
    }

    /// The kind and the path or expression of a place, as the released list has them.
    fn rule(place: &OpenPlace) -> (String, String) {
        let escaped = |path: &str| path.replace('.', "\\.");
        let (kind, value) = match place {
            OpenPlace::Folder(path) => ("subpath", path.clone()),
            OpenPlace::File(path) => ("literal", path.clone()),
            OpenPlace::Entries(path) => ("regex", format!("^{}/[^/]+$", escaped(path))),
            OpenPlace::NamePrefix(path) => ("regex", format!("^{}[^/]+(/.*)?$", escaped(path))),
        };
        (kind.to_owned(), value)
    }

    fn listed(entries: &Value, path: &str) -> BTreeSet<(String, String)> {
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        entries.as_array().unwrap().iter().map(|entry| (text(&entry["kind"]), text(&entry[path]))).collect()
    }

    #[test]
    fn the_places_are_those_of_the_released_client() {
        let released = released();
        let installs = released["globalInstall"].as_array().unwrap();
        let (existing, made): (Vec<_>, Vec<_>) =
            installs.iter().cloned().partition(|entry| entry["onlyIfExisting"] == true);
        let mut places = listed(&Value::Array(made), "value");
        places.extend(listed(&released["configuration"], "path"));
        let (mut own, mut of_managers) = (BTreeSet::new(), BTreeSet::new());
        for line in configuration_files(&homes()).into_iter().chain(usual_places(&homes())) {
            match line {
                FreeWrite::Place(place) => assert!(own.insert(rule(&place)), "{place:?} is listed twice"),
                FreeWrite::IfThere(folder) => assert!(of_managers.insert(rule(&OpenPlace::Folder(folder)))),
                FreeWrite::EachVersion { versions, holds } => {
                    let each = versions.replace('.', "\\.");
                    let within = if *holds == IN_FNM { "installation/" } else { "" };
                    assert!(holds.iter().map(|held| held.strip_prefix(within).unwrap()).eq(IN_PREFIX));
                    let value = format!("^{each}/[^/]+/{within}(lib/node_modules|bin)(/.*)?$");
                    assert!(of_managers.insert(("regex".to_owned(), value)));
                }
            }
        }
        assert_eq!(own, places);
        assert_eq!(of_managers, listed(&Value::Array(existing), "value"));
        let in_home = listed(&released["cache"], "value").into_iter().filter(|(_, path)| !path.starts_with("/data/"));
        assert_eq!(cargo_caches("/Users/u").iter().map(rule).collect::<BTreeSet<_>>(), in_home.collect());
    }

    #[test]
    fn the_variables_are_those_of_the_released_client() {
        let variables = package_manager_variables("/data/package-managers", &homes(), Some("/Users/u/go/bin"));
        let own: BTreeMap<_, _> = variables.iter().cloned().collect();
        assert_eq!(own.len(), variables.len());
        assert_eq!(serde_json::to_value(own).unwrap(), released()["env"]);
        let told = package_manager_variables("/data/package-managers", &homes(), None);
        assert!(!told.iter().any(|(name, _)| name == "GOBIN"));
    }
}
