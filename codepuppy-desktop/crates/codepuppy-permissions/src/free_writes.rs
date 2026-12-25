//! What the tools of a user write outside of every project without a question: where the package managers put
//! programs for the whole computer and for one version of Node (BR-09), what Cargo keeps in the user's home
//! (BR-07), and the files the shell and the usual tools are configured with (BR-10). The list comes with the
//! application (`resolvePackageManagerLocations` and `userConfigurationLocations` of
//! `packages/ext/host/main/process-fence-profile.ts`) and is that of macOS, the only system with a fence.
//! What is protected stays closed in all of it.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::fingerprint::path_within;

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
    /// `$BUN_INSTALL`, or `~/.bun`.
    pub bun: String,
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
/// The folders packages for the whole computer go to, beside those of a prefix.
const INSTALL_FOLDERS: [&str; 9] = [
    "Library/pnpm/global",
    "Library/pnpm/bin",
    "Library/pnpm/.tools",
    "go/bin",
    ".cargo/bin",
    ".config/yarn/global",
    ".yarn/bin",
    "Library/Python",
    ".local/share/uv/tools",
];
/// What a prefix holds of them.
const IN_PREFIX: [&str; 2] = ["lib/node_modules", "bin"];
/// The folders with one folder for each version of Node, and where the packages lie in one.
const VERSIONS: [(&str, &[&str]); 7] = [
    (".nvm/versions/node", &IN_PREFIX),
    ("Library/Application Support/fnm/node-versions", &IN_FNM),
    (".local/share/fnm/node-versions", &IN_FNM),
    (".fnm/node-versions", &IN_FNM),
    (".volta/tools/image/node", &IN_PREFIX),
    (".asdf/installs/nodejs", &IN_PREFIX),
    (".local/share/mise/installs/node", &IN_PREFIX),
];
const IN_FNM: [&str; 2] = ["installation/lib/node_modules", "installation/bin"];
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

/// The list for the user of `homes`.
pub fn free_writes(homes: &ToolHomes) -> Vec<FreeWrite> {
    let ToolHomes { home, config, bun, prefixes } = homes;
    let below = |folder: &str, name: &str| format!("{}/{name}", folder.trim_end_matches('/'));
    let mut places: Vec<OpenPlace> = Vec::new();
    places.extend(["install/global", "bin"].map(|name| OpenPlace::Folder(below(bun, name))));
    places.extend(INSTALL_FOLDERS.map(|name| OpenPlace::Folder(below(home, name))));
    // The programs pnpm installs lie in its home beside its store, which is not one of them.
    places.push(OpenPlace::Entries(below(home, "Library/pnpm")));
    places.extend([".cargo/.crates.toml", ".cargo/.crates2.json"].map(|name| OpenPlace::File(below(home, name))));
    let own = [".npm-global", ".local"].map(|name| below(home, name));
    for prefix in prefixes.iter().chain(&own) {
        places.extend(IN_PREFIX.map(|name| OpenPlace::Folder(below(prefix, name))));
    }
    places.push(OpenPlace::NamePrefix(below(home, ".local/lib/python")));
    places.extend(CONFIGURATION_FILES.map(|name| OpenPlace::File(below(home, name))));
    places.extend(CONFIGURED_FILES.map(|name| OpenPlace::File(below(config, name))));
    places.push(OpenPlace::Folder(below(config, "fish/conf.d")));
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

    use serde_json::Value;

    use super::*;

    /// What the released functions say of the same user (`tests/samples/sources.json`).
    fn released() -> Value {
        serde_json::from_str(include_str!("../../../tests/samples/free-writes.v1.json")).unwrap()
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
    fn the_places_are_those_of_the_released_client() {
        let released = released();
        let installs = released["globalInstall"].as_array().unwrap();
        let (existing, made): (Vec<_>, Vec<_>) =
            installs.iter().cloned().partition(|entry| entry["onlyIfExisting"] == true);
        let mut places = listed(&Value::Array(made), "value");
        places.extend(listed(&released["configuration"], "path"));
        let (mut own, mut of_managers) = (BTreeSet::new(), BTreeSet::new());
        for line in free_writes(&homes()) {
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
}
