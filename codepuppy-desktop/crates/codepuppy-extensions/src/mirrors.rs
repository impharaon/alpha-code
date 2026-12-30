//! Where a connector downloads its packages from while the application speaks Chinese. The registries of npm and of
//! Python are far from China, and copies of both are kept there: whoever starts a connector for the first time gets it
//! from those (`toMcpConfig` of `packages/ui-mac/src/renderer/extensions/use-extensions.ts`).
//!
//! A connector is told so in its variables, and only what nobody said yet: what the user gave it, and what they tell
//! their package managers on this computer, in a variable or in a file of settings, counts.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use codepuppy_contracts::primitives::Redacted;
use serde::Deserialize;
use serde_json::Value;

/// The list the released client reads as well.
const LIST: &str = include_str!("../../../../packages/ext/host/shared/cn-mirrors.v1.json");
/// Where the copy of npm sends whoever downloads a package.
const SENDS_ON_TO: &str = "https://cdn.npmmirror.com";

/// How the user tells a package manager where it downloads from. The variable counts over the files, so it is not set
/// where one of those says it.
struct Manager {
    /// The variable, by the name the list has and by the other one that says the same.
    told_by: &'static [&'static str],
    /// What names a file in the place of those the user has.
    file_by: &'static [&'static str],
    /// It takes the settings of the folder it works in as well, from there or from one around it.
    in_folder: Option<&'static str>,
    in_home: &'static [&'static str],
    /// In the folder for configuration.
    in_config: Option<&'static str>,
    /// That of the whole computer.
    of_all: Option<&'static str>,
    on_windows: Option<&'static str>,
    says_it: fn(&str) -> bool,
}

static MANAGERS: [Manager; 3] = [
    Manager {
        told_by: &["npm_config_registry", "NPM_CONFIG_REGISTRY"],
        file_by: &["npm_config_userconfig", "NPM_CONFIG_USERCONFIG"],
        in_folder: Some(".npmrc"),
        in_home: &[".npmrc"],
        in_config: None,
        of_all: None,
        on_windows: None,
        says_it: |text| has_line(text, &['='], |name| name.trim_matches(['"', '\'']) == "registry"),
    },
    Manager {
        told_by: &["PIP_INDEX_URL"],
        file_by: &["PIP_CONFIG_FILE"],
        in_folder: None,
        in_home: &[".pip/pip.conf", "Library/Application Support/pip/pip.conf"],
        in_config: Some("pip/pip.conf"),
        of_all: Some("/Library/Application Support/pip/pip.conf"),
        on_windows: Some("pip/pip.ini"),
        says_it: |text| {
            let plain = |name: &str| name.to_ascii_lowercase().replace('_', "-");
            has_line(text, &['=', ':'], |name| plain(name).trim_start_matches("--") == "index-url")
        },
    },
    Manager {
        told_by: &["UV_DEFAULT_INDEX", "UV_INDEX_URL"],
        file_by: &["UV_CONFIG_FILE"],
        // What it runs as a tool does not go by a project.
        in_folder: None,
        in_home: &[],
        in_config: Some("uv/uv.toml"),
        of_all: Some("/etc/uv/uv.toml"),
        on_windows: Some("uv/uv.toml"),
        says_it: has_index,
    },
];

/// Whether `text` sets what `is_it` knows by its name to something: a line for each, as npm and pip write them. The name ends
/// at the first of the `dividers`, which an address has as well.
fn has_line(text: &str, dividers: &[char], is_it: impl Fn(&str) -> bool) -> bool {
    let mut set = text.lines().filter_map(|line| line.split_once(dividers));
    set.any(|(name, value)| is_it(name.trim()) && !value.trim().is_empty())
}

/// Whether the settings `text` of uv name the index everything comes from that no other one has.
fn has_index(text: &str) -> bool {
    let Ok(settings) = toml::from_str::<toml::Table>(text) else { return false };
    let listed = settings.get("index").and_then(toml::Value::as_array).into_iter().flatten();
    settings.contains_key("index-url")
        || listed.into_iter().any(|index| index.get("default").and_then(toml::Value::as_bool) == Some(true))
}

/// What is looked at of the computer of a user for what they told their package managers.
pub struct OwnSettings<'a> {
    /// The folder a connector works in.
    pub folder: &'a Path,
    /// The variables it has of this computer.
    pub variable: &'a dyn Fn(&str) -> Option<String>,
    /// The text of a file, where there is one.
    pub file: &'a dyn Fn(&Path) -> Option<String>,
}

/// What the user's own settings of npm say with variables of this computer.
pub struct NamedByUser {
    /// Where those settings are.
    pub file: PathBuf,
    /// The settings that name one, with another name for it.
    pub lines: String,
    /// What the variables say, by these names.
    pub variables: BTreeMap<String, Redacted<String>>,
}

/// `line` with the name `other` has for each variable it names (`env-replace.js` of npm); `None` where it names none.
fn renamed(line: &str, mut other: impl FnMut(&str) -> Option<String>) -> Option<String> {
    let (mut said, mut rest, mut names_one) = (String::new(), line, false);
    while let Some((before, inner)) = rest.split_once("${") {
        let Some((name, after)) = inner.split_once('}') else { break };
        let (plain, or_nothing) = name.strip_suffix('?').map_or((name, ""), |plain| (plain, "?"));
        let other = if before.ends_with('\\') { None } else { other(plain) };
        names_one |= other.is_some();
        said += &format!("{before}${{{}{or_nothing}}}", other.as_deref().unwrap_or(plain));
        rest = after;
    }
    names_one.then(|| said + rest)
}

impl OwnSettings<'_> {
    fn first(&self, names: &[&str]) -> Option<String> {
        names.iter().find_map(|name| (self.variable)(name))
    }

    /// What the user's own settings of npm say with variables of this computer, each called `alias` with a number: other
    /// settings npm reads, as those of a package from a repository, cannot name one then. `None` where they name none.
    pub fn named_to_npm(&self, alias: &str) -> Option<NamedByUser> {
        let [npm, ..] = &MANAGERS;
        let in_home = || Some(PathBuf::from(self.first(&["HOME"])?).join(".npmrc"));
        let file = self.first(npm.file_by).map(PathBuf::from).or_else(in_home)?;
        let text = (self.file)(&file)?;
        let mut variables = BTreeMap::new();
        let mut other = |name: &str| {
            let (says, other) = ((self.variable)(name)?, format!("{alias}-{}", variables.len()));
            variables.insert(other.clone(), Redacted::new(says));
            Some(other)
        };
        let settings = text.lines().filter(|line| !line.trim_start().starts_with(['#', ';']));
        let settings: Vec<_> = settings.map(|line| (line, renamed(line, &mut other))).collect();
        // One with several values is told as a whole.
        let key = |line: &str| line.split_once('=').map(|(key, _)| key.trim().to_owned());
        let named: BTreeSet<_> =
            settings.iter().filter(|(_, other)| other.is_some()).map(|(line, _)| key(line)).collect();
        let lines = settings.iter().filter(|(line, _)| named.contains(&key(line)));
        let lines: Vec<_> = lines.map(|(line, other)| other.as_deref().unwrap_or(line)).collect();
        (!lines.is_empty()).then(|| NamedByUser { file, lines: lines.join("\n"), variables })
    }

    /// The files `of` takes its settings from.
    fn files(&self, of: &Manager) -> Vec<PathBuf> {
        let home = self.first(&["HOME"]).map(PathBuf::from);
        let configured = self.first(&["XDG_CONFIG_HOME"]).map(PathBuf::from);
        let config = configured.or_else(|| home.as_ref().map(|home| home.join(".config")));
        let below = |root: &Option<PathBuf>, name: &str| root.as_ref().map(|root| root.join(name));
        let own = self.first(of.file_by).map_or_else(
            || {
                let in_home = of.in_home.iter().filter_map(|name| below(&home, name));
                let in_config = of.in_config.and_then(|name| below(&config, name));
                let on_windows =
                    of.on_windows.and_then(|name| below(&self.first(&["APPDATA"]).map(PathBuf::from), name));
                in_home.chain(in_config).chain(on_windows).collect()
            },
            |named| vec![PathBuf::from(named)],
        );
        let around = of.in_folder.into_iter().flat_map(|name| self.folder.ancestors().map(move |at| at.join(name)));
        own.into_iter().chain(around).chain(of.of_all.iter().map(PathBuf::from)).collect()
    }

    fn say(&self, of: &Manager) -> bool {
        let says = |file: &PathBuf| (self.file)(file).is_some_and(|text| (of.says_it)(&text));
        self.first(of.told_by).is_some() || self.files(of).iter().any(says)
    }
}

/// The copies, each by the variable that has a package manager ask it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct DownloadMirrors {
    environment: BTreeMap<String, String>,
}

/// The one the variable `name` is for.
fn manager_of(name: &str) -> Option<&'static Manager> {
    MANAGERS.iter().find(|manager| manager.told_by.contains(&name))
}

impl DownloadMirrors {
    /// Those for an application that speaks `language`.
    pub fn of(language: &str) -> Option<&'static Self> {
        static IN_CHINA: LazyLock<Option<DownloadMirrors>> = LazyLock::new(|| serde_json::from_str(LIST).ok());
        IN_CHINA.as_ref().filter(|_| language == "zh")
    }

    /// Whether the connector `entry` is one that downloads: a program on this computer. What the application brings
    /// itself (`is_bundled`) is all there, and so is what an image holds.
    pub(crate) fn serve(entry: &Value, is_bundled: bool) -> bool {
        !is_bundled && entry.get("command").is_some() && entry.get("container").is_none()
    }

    /// Those of managers the user told nothing of it on this computer.
    pub fn left_open_by(&self, user: &OwnSettings<'_>) -> Self {
        let is_open = |name: &str| !manager_of(name).is_some_and(|manager| user.say(manager));
        let left = self.environment.iter().filter(|(name, _)| is_open(name));
        Self { environment: left.map(|(name, address)| (name.clone(), address.clone())).collect() }
    }

    /// Tells a connector of them in its `environment`, where that does not say it itself.
    pub fn tell(&self, environment: &mut BTreeMap<String, String>) {
        for (name, address) in &self.environment {
            let is_told = |manager: &Manager| manager.told_by.iter().any(|name| environment.contains_key(*name));
            if !manager_of(name).is_some_and(is_told) {
                environment.insert(name.clone(), address.clone());
            }
        }
    }

    /// Everywhere a download goes then.
    pub(crate) fn addresses(&self) -> impl Iterator<Item = &str> {
        self.environment.values().map(String::as_str).chain([SENDS_ON_TO])
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    const NPM: (&str, &str) = ("npm_config_registry", "https://registry.npmmirror.com");
    const PIP: (&str, &str) = ("PIP_INDEX_URL", "https://pypi.tuna.tsinghua.edu.cn/simple");
    const UV: (&str, &str) = ("UV_DEFAULT_INDEX", PIP.1);

    /// What a connector that is told `own` is told in all, on a computer that says nothing of it.
    fn told(own: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut environment = own.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect();
        DownloadMirrors::of("zh").unwrap().tell(&mut environment);
        environment.into_iter().collect()
    }

    fn all(of: &[(&str, &str)]) -> Vec<(String, String)> {
        of.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect()
    }

    /// What is left of them for the connectors that work in `/work/shop` on a computer with these variables and files.
    fn left(variables: &[(&str, &str)], files: &[(&str, &str)]) -> Vec<(String, String)> {
        let of = |all: &[(&str, &str)], name: &str| {
            all.iter().find(|(known, _)| *known == name).map(|(_, value)| (*value).to_owned())
        };
        let user = OwnSettings {
            folder: Path::new("/work/shop"),
            variable: &|name| of(&[&[("HOME", "/u")], variables].concat(), name),
            file: &|path| of(files, path.to_str()?),
        };
        DownloadMirrors::of("zh").unwrap().left_open_by(&user).environment.into_iter().collect()
    }

    #[test]
    fn an_application_that_speaks_chinese_has_connectors_download_in_china() {
        assert_eq!(told(&[]), all(&[PIP, UV, NPM]));
        assert_eq!(told(&[("KEY", "FAKE-1")]), all(&[("KEY", "FAKE-1"), PIP, UV, NPM]));
        assert_eq!(DownloadMirrors::of("en"), None);
        let of = &DownloadMirrors::of("zh").unwrap().environment;
        assert!(of.keys().all(|name| manager_of(name).is_some()), "of each is known how the user says it");
    }

    #[test]
    fn what_the_user_says_of_a_package_manager_counts() {
        let own = |name| [(name, "https://own.example")];
        // The connector was given it, by either name.
        assert_eq!(told(&own(NPM.0)), all(&[PIP, UV, (NPM.0, "https://own.example")]));
        assert_eq!(told(&own("NPM_CONFIG_REGISTRY")), all(&[own("NPM_CONFIG_REGISTRY")[0], PIP, UV]));
        assert_eq!(told(&own("UV_INDEX_URL")), all(&[PIP, own("UV_INDEX_URL")[0], NPM]));
        // It has it from the computer, where nothing is said over that.
        for (said, open) in [
            (NPM.0, [PIP, UV]),
            ("NPM_CONFIG_REGISTRY", [PIP, UV]),
            (PIP.0, [UV, NPM]),
            (UV.0, [PIP, NPM]),
            ("UV_INDEX_URL", [PIP, NPM]),
        ] {
            assert_eq!(left(&own(said), &[]), all(&open), "{said}");
        }
        assert_eq!(left(&[], &[]), all(&[PIP, UV, NPM]));
    }

    /// The files are those npm, pip and uv say in their manuals that they read, and each line is taken as `pip config list`
    /// and `npm config get` take it: pip ends a name at the first `:` or `=`, npm at the first `=` alone.
    #[test]
    fn what_a_package_manager_is_set_to_counts() {
        const REGISTRY: &str = "//own.example/:_authToken=FAKE-1\nregistry = https://own.example/\n";
        const INDEX_URL: &str = "[global]\ntimeout = 60\nindex-url = https://own.example/simple\n";
        const DEFAULT_INDEX: &str = "[[index]]\nurl = \"https://own.example/simple\"\ndefault = true\n";
        for (file, text, open) in [
            ("/u/.npmrc", REGISTRY, [PIP, UV]),
            ("/u/.npmrc", "\"registry\"=\"https://own.example/npm/?channel=stable\"", [PIP, UV]),
            ("/work/shop/.npmrc", REGISTRY, [PIP, UV]),
            ("/work/.npmrc", REGISTRY, [PIP, UV]),
            ("/u/.pip/pip.conf", INDEX_URL, [UV, NPM]),
            ("/u/Library/Application Support/pip/pip.conf", INDEX_URL, [UV, NPM]),
            ("/u/.config/pip/pip.conf", "[install]\nindex_url: https://own.example/simple", [UV, NPM]),
            ("/u/.config/pip/pip.conf", "[global]\nindex-url: https://own.example/simple?channel=stable", [UV, NPM]),
            ("/u/.config/pip/pip.conf", "[global]\n--Index_URL=https://own.example:8443/simple", [UV, NPM]),
            ("/Library/Application Support/pip/pip.conf", INDEX_URL, [UV, NPM]),
            ("/u/.config/uv/uv.toml", DEFAULT_INDEX, [PIP, NPM]),
            ("/u/.config/uv/uv.toml", "index-url = \"https://own.example/simple?channel=stable\"", [PIP, NPM]),
            ("/etc/uv/uv.toml", DEFAULT_INDEX, [PIP, NPM]),
        ] {
            assert_eq!(left(&[], &[(file, text)]), all(&open), "{file}");
        }
        // Another place for them, which counts in the place of the user's own.
        let elsewhere = [("XDG_CONFIG_HOME", "/conf"), ("APPDATA", "C:/roaming")];
        assert_eq!(left(&elsewhere, &[("/conf/uv/uv.toml", DEFAULT_INDEX)]), all(&[PIP, NPM]));
        assert_eq!(left(&elsewhere, &[("C:/roaming/pip/pip.ini", INDEX_URL)]), all(&[UV, NPM]));
        assert_eq!(left(&elsewhere, &[("/u/.config/uv/uv.toml", DEFAULT_INDEX)]), all(&[PIP, UV, NPM]));
        let named = [("NPM_CONFIG_USERCONFIG", "/own/npmrc")];
        assert_eq!(left(&named, &[("/own/npmrc", REGISTRY)]), all(&[PIP, UV]));
        assert_eq!(left(&named, &[("/u/.npmrc", REGISTRY)]), all(&[PIP, UV, NPM]));
        // They say something else, or it is not theirs.
        for (file, text) in [
            ("/u/.npmrc", "@acme:registry=https://own.example/\n; registry=https://own.example/\nregistry=\n"),
            ("/u/.npmrc", "registry: https://own.example/"),
            ("/work/shop/uv.toml", DEFAULT_INDEX),
            ("/u/.config/uv/uv.toml", "[[index]]\nurl = \"https://own.example/simple\""),
            ("/u/.config/uv/uv.toml", "[pip]\nindex-url = \"https://own.example/simple\""),
            ("/u/.config/uv/uv.toml", "index-url = "),
            ("/u/.config/pip/pip.conf", "[global]\nextra-index-url = https://own.example/simple"),
        ] {
            assert_eq!(left(&[], &[(file, text)]), all(&[PIP, UV, NPM]), "{file}: {text}");
        }
    }

    #[test]
    fn what_has_everything_it_needs_downloads_nothing() {
        let program = json!({ "command": [["npx"], ["-y"], ["notes-mcp"]] });
        assert!(DownloadMirrors::serve(&program, false));
        assert!(!DownloadMirrors::serve(&program, true), "it came with the application");
        let contained = json!({ "command": [["docker"], ["run"]], "container": { "image": "notes" } });
        assert!(!DownloadMirrors::serve(&contained, false));
        assert!(!DownloadMirrors::serve(&json!({ "url": ["https://a.example/mcp"] }), false));
    }
}
