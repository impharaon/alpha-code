//! What an engine installation carries beside its entry for the connectors it runs: the launchers of those that
//! come as packages, and the declarations of its own, each with the files it needs.
//!
//! The engine is told where they are as it starts, and hears the very same again before it runs a package, once
//! every file of the launchers was found to be what was packed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_engine::sidecar_wire::{
    ConfiguredCommand, LauncherEnvironment, LauncherPaths, LauncherPlatform, PackageManagerEnvironment,
};
use codepuppy_extensions::admission::canonical_json;
use codepuppy_extensions::process::AppPlaces;
use codepuppy_platform::addon_runners::AddonRunners;
use codepuppy_platform::assets::holds_exactly;
use codepuppy_platform::network::file_address;
use codepuppy_platform::{PackedPrograms, host_target, own_folder};
use codepuppy_storage::{read_raw, relative_path};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::pinned_files::{EntryRecipe, PinnedFile, PinnedFiles};

const LAUNCHERS: &str = "connector-launchers";
/// Lists every file of the launchers with its digest, beside them.
const LAUNCHERS_LIST: &str = "runtime.json";
const OFFICE_PYTHON: &str = PackedPrograms::of(host_target()).office_python;
/// The connectors that come with the installation.
const DECLARATIONS: &str = "office-mcp/tools.json";
/// Below the connectors' own folder: where the pinned Python lies as `uv` looks for it, and what a connector of
/// the installation keeps.
const PYTHON_MIRROR: &str = "python-mirror";
const CACHES: &str = "first-party-cache";
/// Below the folder of the launchers: what the installations of extensions fetched.
const ADDONS: &str = "addons";

/// What stands for a place in the command of a declaration.
const RESOURCES: &str = "{codepuppyResources}";
const NODE: &str = "{codepuppyNode}";
const CACHE: &str = "{codepuppyCacheRoot}";
const WORKSPACE: &str = "{workspace}";

/// The launchers as they were packed.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackedLaunchers {
    schema_version: u32,
    platform: String,
    pin_set: String,
    files: BTreeMap<String, Sha256Digest>,
}

impl PackedLaunchers {
    fn is_for(&self) -> Option<LauncherPlatform> {
        let known = [LauncherPlatform::MacOsArm64, LauncherPlatform::WindowsX64];
        known.into_iter().find(|platform| platform.as_str() == self.platform)
    }
}

fn packed_in(resources: &Path) -> Option<PackedLaunchers> {
    read_json(&resources.join(LAUNCHERS).join(LAUNCHERS_LIST))
}

/// The computers the installation that carries `resources` is for.
pub(super) fn platform_of(resources: &Path) -> Option<LauncherPlatform> {
    packed_in(resources)?.is_for()
}

#[derive(Deserialize)]
struct Declarations {
    formats: BTreeMap<String, Declaration>,
}

/// A connector of the installation: how it is started, and the files it has prepared for it.
#[derive(Clone, Debug, Deserialize)]
struct Declaration {
    command: Vec<String>,
    #[serde(default)]
    recipe: Option<Value>,
}

/// The connector of the installation a running one is.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Declared {
    pub recipe: Vec<EntryRecipe>,
    /// Of the recipe as the engine names it.
    pub recipe_sha256: String,
}

/// The one Node of the installation, and the rest of it.
#[derive(Clone, Copy)]
pub(super) struct Installed<'a> {
    pub node: &'a Path,
    /// The folder everything it carries lies in.
    pub resources: &'a Path,
}

/// The services of one engine.
pub(super) struct Services {
    resources: PathBuf,
    data_root: CanonicalDirectory,
    launchers: LauncherEnvironment,
    packed: BTreeMap<String, Sha256Digest>,
    declarations: BTreeMap<String, Declaration>,
    python: PinnedFile,
    /// Whether the launchers are what was packed. They are read once.
    is_whole: OnceLock<bool>,
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let Ok(RawReadOutcome::Bytes(bytes)) = read_raw(path) else { return None };
    serde_json::from_slice(&bytes).ok()
}

impl Services {
    /// Those of `installed` for an engine that works on `data_root` for the user whose home is `home`; `tools`
    /// are the variables of its package managers. `None` for an installation that carries no launchers.
    pub fn of(
        installed: Installed<'_>,
        files: &PinnedFiles,
        data_root: &CanonicalDirectory,
        home: &Path,
        tools: PackageManagerEnvironment,
    ) -> Option<Self> {
        let Installed { node, resources } = installed;
        let folder = resources.join(LAUNCHERS);
        let packed = packed_in(resources)?;
        let platform = packed.is_for()?;
        let python = files.listed()?.into_iter();
        let python = python.filter(|file| file.family == "python").find(|file| file.target == platform.as_str())?;
        if packed.schema_version != 1 {
            return None;
        }
        let declarations = read_json::<Declarations>(&resources.join(DECLARATIONS))?.formats;
        let runtime = Path::new(data_root.as_str()).join(relative_path(LayoutKey::ConnectorRuntime));
        let text = |path: PathBuf| path.into_os_string().into_string().ok();
        let caches = declarations.iter().filter(|(_, declared)| declared.command.iter().any(|word| word == CACHE));
        let caches = caches.map(|(id, _)| Some((id.clone(), text(runtime.join(CACHES).join(id))?)));
        let programs = PackedPrograms::of(platform.system());
        let cli = |name: &str| text(folder.join(programs.npm).join(name));
        let program = |name: &str| text(folder.join("uv").join(name));
        let paths = LauncherPaths {
            uv: program(programs.uv)?,
            uvx: program(programs.uvx)?,
            node: text(node.to_path_buf())?,
            npm_cli: cli("npm-cli.js")?,
            npx_cli: cli("npx-cli.js")?,
            runtime_root: text(runtime.clone())?,
        };
        let launchers = LauncherEnvironment::new(
            platform,
            &packed.pin_set,
            &paths,
            python.id.clone(),
            tools,
            environment(&runtime, &python, home)?,
            caches.collect::<Option<_>>()?,
        );
        Some(Self {
            resources: resources.to_path_buf(),
            data_root: data_root.clone(),
            launchers: launchers.ok()?,
            packed: packed.files,
            declarations,
            python,
            is_whole: OnceLock::new(),
        })
    }

    pub const fn launchers(&self) -> &LauncherEnvironment {
        &self.launchers
    }

    /// The folder everything the installation carries lies in.
    pub fn resources(&self) -> &Path {
        &self.resources
    }

    /// The launchers, once every file of them was read and found to be what was packed.
    pub fn checked(&self) -> Option<&LauncherEnvironment> {
        let folder = self.resources.join(LAUNCHERS);
        let is_whole = self.is_whole.get_or_init(|| holds_exactly(&folder, &self.packed, LAUNCHERS_LIST));
        is_whole.then_some(&self.launchers)
    }

    /// The same programs for the installation an extension declares, once they were found to be what was packed. What
    /// they load lies where no fence of this data root lets anybody write.
    pub fn addon_runners(&self) -> Option<AddonRunners> {
        let launchers = self.checked()?;
        let own = own_folder(&self.data_root, &format!("{}/{ADDONS}", relative_path(LayoutKey::ConnectorLaunchers)))?;
        Some(launchers.for_addons(Path::new(own.as_str())))
    }

    /// What `connector` is started with (`appPathBindings`), in the very words the engine knows it by.
    pub fn app_places(&self, connector: &str) -> AppPlaces {
        let text = |path: PathBuf| path.into_os_string().into_string().ok();
        // The one connector that is declared under another name than it runs by.
        let declared = if connector == "codepuppy-video" { "video" } else { connector };
        AppPlaces {
            node: Some(self.launchers.node().to_owned()),
            office_python: text(self.resources.join(OFFICE_PYTHON)),
            resources: text(self.resources.clone()),
            cache_root: self.launchers.cache_root(declared).map(str::to_owned),
        }
    }

    /// The pinned Python `uv` installs from: where it looks for it, below the data root.
    pub fn python_mirror(&self, file: &PinnedFile) -> Option<PathBuf> {
        let mirror = Path::new(relative_path(LayoutKey::ConnectorRuntime)).join(PYTHON_MIRROR);
        (*file == self.python).then(|| Some(mirror.join(build_of(file)?).join(file.name()?)))?
    }

    /// The connector of the installation `entry` starts, whatever it is called.
    pub fn declared(&self, entry: &ConfiguredCommand) -> Option<Declared> {
        let starts = |(id, declared): &(&String, &Declaration)| self.starts(id, &declared.command, &entry.command);
        let (_, Declaration { recipe, .. }) = self.declarations.iter().find(starts)?;
        let recipe = recipe.clone().unwrap_or_else(|| json!([]));
        let named = canonical_json(&json!({ "kind": "codepuppy-pinned-entry-recipe", "recipe": recipe }));
        Some(Declared {
            recipe_sha256: Sha256Digest::hash_bytes(named.as_bytes()).to_hex(),
            recipe: serde_json::from_value(recipe).ok()?,
        })
    }

    /// Whether `command` is `declared` with every place filled in (`commandMatchesTemplate`).
    fn starts(&self, id: &str, declared: &[String], command: &[String]) -> bool {
        let Some(resources) = self.resources.to_str() else { return false };
        let is_folder = |word: &str| {
            let path = Path::new(word);
            path.is_absolute() && !path.components().any(|part| part == std::path::Component::ParentDir)
        };
        let is = |(declared, word): (&String, &String)| match declared.as_str() {
            NODE => word == self.launchers.node(),
            CACHE => Some(word.as_str()) == self.launchers.cache_root(id),
            WORKSPACE => word == WORKSPACE || is_folder(word),
            other => *word == other.replace(RESOURCES, resources),
        };
        declared.len() == command.len() && declared.iter().zip(command).all(is)
    }
}

/// The build of `python-build-standalone` a pinned Python is from, by which `uv` finds it.
fn build_of(python: &PinnedFile) -> Option<&str> {
    let build = python.origin_url.rsplit('/').nth(1)?;
    (build.len() == 8 && build.bytes().all(|byte| byte.is_ascii_digit())).then_some(build)
}

/// What every program of a connector is told: that `uv` uses the pinned Python and fetches none, and folders of
/// its own for what it keeps. The state of the user's own applications stays where they keep it, since a
/// connector finds the one it works with there (`describeLauncherEnvironment`).
fn environment(runtime: &Path, python: &PinnedFile, home: &Path) -> Option<BTreeMap<String, String>> {
    let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|state| state.is_absolute());
    let state = state.unwrap_or_else(|| home.join(".local/state"));
    let at = |path: &str| runtime.join(path).into_os_string().into_string().ok();
    let temporary = at("tmp")?;
    let variables = [
        ("UV_PYTHON", python.version.clone()),
        ("UV_PYTHON_CPYTHON_BUILD", build_of(python)?.to_owned()),
        ("UV_PYTHON_PREFERENCE", String::from("only-managed")),
        ("UV_PYTHON_DOWNLOADS", String::from("manual")),
        ("UV_PYTHON_INSTALL_BIN", String::from("false")),
        ("UV_PYTHON_BIN_DIR", at("uv/python-bin")?),
        ("UV_PYTHON_INSTALL_MIRROR", file_address(&runtime.join(PYTHON_MIRROR))?),
        ("TMPDIR", temporary.clone()),
        ("TMP", temporary.clone()),
        ("TEMP", temporary),
        ("XDG_CACHE_HOME", at("caches")?),
        ("XDG_DATA_HOME", at("data")?),
        ("XDG_STATE_HOME", state.into_os_string().into_string().ok()?),
    ];
    Some(variables.map(|(name, value)| (name.to_owned(), value)).into())
}
