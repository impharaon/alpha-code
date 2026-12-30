//! The launch documents a start command carries next to its listen address: the bootstrap
//! document (`CodePuppyBootstrap` v3 in `packages/util/src/codepuppy-bootstrap.ts`), the
//! package-manager environment (`PackageManagerEnvironment`) and, under a Seatbelt fence, the
//! fence runtime (`StartCommand.fence` in `packages/ext/host/main/sidecar-protocol.ts`).
//!
//! Every constructor applies the rules the TypeScript parsers apply (`parseCodePuppyBootstrap`,
//! `parsePackageManagerEnvironment`, `parseFence`), so a document this module builds is never
//! refused by the sidecar as `invalid-start`. Fields the bootstrap derives from another field
//! (`paths.database`, `paths.engineConfigDirectory`) are written from that field, so they cannot
//! disagree. The optional `cloudMcp` member is not modelled: the desktop host no longer writes it
//! (ADR-055).

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use codepuppy_contracts::entities::{EngineGeneration, EnginePurpose, ReleaseChannel};
use codepuppy_contracts::layout::EngineStoragePaths;
use codepuppy_contracts::primitives::Redacted;
use codepuppy_platform::HostTarget;
use codepuppy_platform::addon_runners::AddonRunners;
use serde::Serialize;

use super::{ConnectorWays, PinnedFileKey, WireError};

/// Bootstrap document version this codec writes (`CODEPUPPY_BOOTSTRAP_VERSION`).
pub const BOOTSTRAP_VERSION: u8 = 3;

/// Largest integer a JavaScript number holds exactly (`Number.MAX_SAFE_INTEGER`).
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// The in-memory session database name the bootstrap accepts instead of a path.
const MEMORY_DATABASE: &str = ":memory:";

/// An absolute path in the host's own path syntax (`path.isAbsolute` on the same host).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
struct AbsolutePath(String);

impl AbsolutePath {
    fn new(value: &str, field: &'static str) -> Result<Self, WireError> {
        if value.is_empty() || value.chars().any(char::is_control) || !Path::new(value).is_absolute() {
            return Err(WireError::InvalidField(field));
        }
        Ok(Self(value.to_owned()))
    }

    fn of(path: &Path, field: &'static str) -> Result<Self, WireError> {
        Self::new(path.to_str().ok_or(WireError::InvalidField(field))?, field)
    }
}

impl fmt::Debug for AbsolutePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.0)
    }
}

/// The session database: a file, or the in-memory database.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DatabasePath {
    File(AbsolutePath),
    Memory,
}

impl Serialize for DatabasePath {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::File(path) => serializer.serialize_str(&path.0),
            Self::Memory => serializer.serialize_str(MEMORY_DATABASE),
        }
    }
}

/// `EngineStoragePaths` checked the way the bootstrap parser checks it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageWire {
    data_home: AbsolutePath,
    cache_home: AbsolutePath,
    state_home: AbsolutePath,
    data: AbsolutePath,
    cache: AbsolutePath,
    state: AbsolutePath,
    database: DatabasePath,
    config: AbsolutePath,
}

impl StorageWire {
    fn new(paths: &EngineStoragePaths) -> Result<Self, WireError> {
        let at = |path: &Path, field| AbsolutePath::of(path, field);
        let database = if paths.database == Path::new(MEMORY_DATABASE) {
            DatabasePath::Memory
        } else {
            DatabasePath::File(at(&paths.database, "paths.engineStorage.database")?)
        };
        Ok(Self {
            data_home: at(&paths.data_home, "paths.engineStorage.dataHome")?,
            cache_home: at(&paths.cache_home, "paths.engineStorage.cacheHome")?,
            state_home: at(&paths.state_home, "paths.engineStorage.stateHome")?,
            data: at(&paths.data, "paths.engineStorage.data")?,
            cache: at(&paths.cache, "paths.engineStorage.cache")?,
            state: at(&paths.state, "paths.engineStorage.state")?,
            database,
            config: at(&paths.config, "paths.engineStorage.config")?,
        })
    }
}

/// The ext plugin and its bundled manifest; the bootstrap carries both or neither.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtPluginPaths {
    pub plugin: String,
    pub bundled_manifest: String,
}

/// The `paths` member as the host knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootstrapPaths {
    pub user_data: String,
    pub global_root: String,
    pub runtime_snapshot: Option<String>,
    /// Absent when the user configuration escape valves are set.
    pub user_config: Option<String>,
    pub initial_directory: String,
    pub engine_storage: EngineStoragePaths,
    pub standalone_config_directory: String,
    /// Absent: the sidecar installs no ext and refuses to report ready.
    pub ext: Option<ExtPluginPaths>,
    pub office_mcp_manifest: String,
}

/// The `platform` member. Credentials travel only as `{file:}` references to their files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformBootstrap {
    /// Absolute path of the platform model credential file.
    pub credential_file: String,
    pub model_proxy_base_url: Option<String>,
    pub direct_model_proxy_base_url: Option<String>,
    /// Absolute path of the route file.
    pub route_file: Option<String>,
    pub default_model_override: Option<String>,
}

/// The eight boolean switches of the bootstrap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapSwitches {
    pub models_disabled: bool,
    pub identity_disabled: bool,
    pub behavior_disabled: bool,
    pub prompt_rebrand_disabled: bool,
    pub automation_disabled: bool,
    pub readonly_disabled: bool,
    pub ecosystem_inherit: bool,
    pub ext_verbose: bool,
}

/// Model request timeouts, both in positive milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelTimeouts {
    pub headers_ms: u64,
    pub chunk_ms: u64,
}

/// Where the launchers of an installation are, and where they work (`LauncherEnvironment`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LauncherPaths {
    pub uv: String,
    pub uvx: String,
    pub node: String,
    pub npm_cli: String,
    pub npx_cli: String,
    /// The folder of the data root the packages of the connectors are prepared in.
    pub runtime_root: String,
}

/// The platforms launchers are packed for (`LauncherPlatform`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum LauncherPlatform {
    #[serde(rename = "darwin-arm64")]
    MacOsArm64,
    #[serde(rename = "win32-x64")]
    WindowsX64,
}

impl LauncherPlatform {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MacOsArm64 => "darwin-arm64",
            Self::WindowsX64 => "win32-x64",
        }
    }

    /// The system they run on.
    pub const fn system(self) -> HostTarget {
        match self {
            Self::MacOsArm64 => HostTarget::MacOs,
            Self::WindowsX64 => HostTarget::Windows,
        }
    }
}

/// The launchers that run the connectors which come as packages: uv, npm and the one Node of the installation.
/// The engine is told them as it starts and hears the very same again before it uses them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherEnvironment {
    platform: LauncherPlatform,
    pin_set: String,
    uv: AbsolutePath,
    uvx: AbsolutePath,
    node: AbsolutePath,
    npm_cli: AbsolutePath,
    npx_cli: AbsolutePath,
    runtime_root: AbsolutePath,
    python_file_id: PinnedFileKey,
    package_manager_env: PackageManagerEnvironment,
    environment: BTreeMap<String, String>,
    first_party_cache_roots: BTreeMap<String, AbsolutePath>,
}

impl LauncherEnvironment {
    /// `pin_set` names the versions the launchers were packed from. `cache_roots` are the folders of the
    /// connectors of this application that keep files of their own, by what the installation calls them.
    pub fn new(
        platform: LauncherPlatform,
        pin_set: &str,
        paths: &LauncherPaths,
        python: PinnedFileKey,
        package_manager_env: PackageManagerEnvironment,
        environment: BTreeMap<String, String>,
        cache_roots: BTreeMap<String, String>,
    ) -> Result<Self, WireError> {
        let at = |path: &str, field| AbsolutePath::new(path, field);
        if !is_sha256(pin_set) {
            return Err(WireError::InvalidField("launchers.pinSet"));
        }
        let of_platform = |rest: &str| !rest.is_empty() && !rest.contains('/');
        let python_of = format!("python/{}/", platform.as_str());
        if !python.as_str().strip_prefix(&python_of).is_some_and(of_platform) {
            return Err(WireError::InvalidField("launchers.pythonFileId"));
        }
        let plain = |name: &str| {
            !matches!(name, "" | "." | "..")
                && !name.contains(|c: char| c.is_control() || matches!(c, '/' | '\\' | ':'))
        };
        let cache_roots = cache_roots.into_iter().map(|(name, path)| {
            let field = "launchers.firstPartyCacheRoots";
            if plain(&name) { Ok((name, at(&path, field)?)) } else { Err(WireError::InvalidField(field)) }
        });
        Ok(Self {
            platform,
            pin_set: pin_set.to_owned(),
            uv: at(&paths.uv, "launchers.uv")?,
            uvx: at(&paths.uvx, "launchers.uvx")?,
            node: at(&paths.node, "launchers.node")?,
            npm_cli: at(&paths.npm_cli, "launchers.npmCli")?,
            npx_cli: at(&paths.npx_cli, "launchers.npxCli")?,
            runtime_root: at(&paths.runtime_root, "launchers.runtimeRoot")?,
            python_file_id: python,
            package_manager_env,
            environment,
            first_party_cache_roots: cache_roots.collect::<Result<_, _>>()?,
        })
    }

    /// The Node that runs the connectors of this application.
    pub fn node(&self) -> &str {
        &self.node.0
    }

    pub fn runtime_root(&self) -> &Path {
        Path::new(&self.runtime_root.0)
    }

    pub const fn python(&self) -> &PinnedFileKey {
        &self.python_file_id
    }

    pub const fn platform(&self) -> LauncherPlatform {
        self.platform
    }

    /// The variables every program of a connector gets.
    pub const fn environment(&self) -> &BTreeMap<String, String> {
        &self.environment
    }

    /// The same programs for the installation an extension declares, which runs outside the fence. `own` is the folder
    /// they keep in what they load.
    pub fn for_addons(&self, own: &Path) -> AddonRunners {
        AddonRunners {
            uvx: Path::new(&self.uvx.0).to_path_buf(),
            node: Path::new(&self.node.0).to_path_buf(),
            npx_cli: Path::new(&self.npx_cli.0).to_path_buf(),
            python: self.environment.get("UV_PYTHON").cloned(),
            own: own.to_path_buf(),
        }
    }

    /// The folder the connector called `name` keeps its files in.
    pub fn cache_root(&self, name: &str) -> Option<&str> {
        self.first_party_cache_roots.get(name).map(|path| path.0.as_str())
    }
}

/// A file of the manifest of an installation that the document tools may ask for (`PinnedFiles["files"][number]`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PinnedArchive {
    pub id: PinnedFileKey,
    pub family: &'static str,
    pub target: LauncherPlatform,
    pub version: String,
    pub origin_url: String,
    pub sha256: String,
    pub bytes: u64,
    pub provenance_url: String,
}

/// What the document tools work with (`DocumentBootstrap`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentBootstrap {
    python: AbsolutePath,
    assets: AbsolutePath,
    templates: AbsolutePath,
    document_runtime_root: AbsolutePath,
    verify: AbsolutePath,
    render: AbsolutePath,
    recalculate: AbsolutePath,
    libreoffice: Vec<PinnedArchive>,
}

impl DocumentBootstrap {
    /// `python` runs the document tools, `assets` holds their templates and fonts, `runtime` the scripts that
    /// check, draw and calculate; `runtime_root` is the folder of the data root they work in.
    pub fn new(
        python: &Path,
        assets: &Path,
        runtime: &Path,
        runtime_root: &Path,
        libreoffice: Vec<PinnedArchive>,
    ) -> Result<Self, WireError> {
        let https = |url: &str| url.starts_with("https://");
        let whole = |pin: &PinnedArchive| {
            let of_target = format!("libreoffice/{}/", pin.target.as_str());
            pin.family == "libreoffice"
                && pin.id.as_str().strip_prefix(&of_target).is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
                && !pin.version.is_empty()
                && https(&pin.origin_url)
                && https(&pin.provenance_url)
                && is_sha256(&pin.sha256)
                && positive_safe(pin.bytes, "documents.libreoffice").is_ok()
        };
        if !libreoffice.iter().all(whole) {
            return Err(WireError::InvalidField("documents.libreoffice"));
        }
        Ok(Self {
            python: AbsolutePath::of(python, "documents.python")?,
            assets: AbsolutePath::of(assets, "documents.assets")?,
            templates: AbsolutePath::of(&assets.join("templates"), "documents.templates")?,
            document_runtime_root: AbsolutePath::of(runtime_root, "documents.documentRuntimeRoot")?,
            verify: AbsolutePath::of(&runtime.join("verify_runtime.py"), "documents.verify")?,
            render: AbsolutePath::of(&runtime.join("render_document.py"), "documents.render")?,
            recalculate: AbsolutePath::of(&runtime.join("recalculate_document.py"), "documents.recalculate")?,
            libreoffice,
        })
    }
}

pub(super) fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Everything the host decides for one bootstrap document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootstrapInput {
    pub purpose: EnginePurpose,
    pub paths: BootstrapPaths,
    pub registry_channel: Option<ReleaseChannel>,
    pub filewatcher: bool,
    pub platform: PlatformBootstrap,
    pub web_search_kill_switch: bool,
    pub factory_skill_dirs: Vec<String>,
    /// `acct:<64 lowercase hex>`; absent is the anonymous partition.
    pub policy_account: Option<String>,
    pub permission_ask_timeout_ms: Option<u64>,
    /// The loopback port of the egress proxy (macOS only).
    pub egress_proxy_port: Option<u16>,
    pub switches: BootstrapSwitches,
    /// The host's sidecar generation; absent means the engine is not run by the desktop host.
    pub sidecar_generation: Option<EngineGeneration>,
    pub model_timeouts: Option<ModelTimeouts>,
    pub memory_inject_disabled: bool,
    /// Absent: the installation carries none, and package connectors run what the user has.
    pub launchers: Option<LauncherEnvironment>,
    /// Absent: the installation carries no document tools.
    pub documents: Option<DocumentBootstrap>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct PathsWire {
    user_data: AbsolutePath,
    global_root: AbsolutePath,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime_snapshot: Option<AbsolutePath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_config: Option<AbsolutePath>,
    initial_directory: AbsolutePath,
    /// Always `engine_storage.database`.
    database: DatabasePath,
    /// Always `engine_storage.config`.
    engine_config_directory: AbsolutePath,
    engine_storage: StorageWire,
    standalone_config_directory: AbsolutePath,
    #[serde(skip_serializing_if = "Option::is_none")]
    ext_plugin: Option<AbsolutePath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ext_bundled_manifest: Option<AbsolutePath>,
    office_mcp_manifest: AbsolutePath,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct EngineWire {
    models_fetch: bool,
    filewatcher: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlatformWire {
    credential_ref: String,
    #[serde(rename = "modelProxyBaseURL", skip_serializing_if = "Option::is_none")]
    model_proxy_base_url: Option<String>,
    #[serde(rename = "directModelProxyBaseURL", skip_serializing_if = "Option::is_none")]
    direct_model_proxy_base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    route_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    default_model_override: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct WebSearchWire {
    kill_switch: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct SkillsWire {
    factory_dirs: Vec<AbsolutePath>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct PolicyWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    account: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct PermissionWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    ask_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct NetworkWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    egress_proxy: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct MemoryWire {
    inject_disabled: bool,
}

/// Where the user writes the remote connectors of their own. For this application that is the file at
/// `paths.userConfig`, which nothing inside the fence can write, and there is no other place for them. An engine that is
/// not told so leaves out every one it finds there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct OwnConnectorsWire {
    in_user_config: bool,
}

/// A bootstrap document the sidecar's `parseCodePuppyBootstrap` accepts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodePuppyBootstrap {
    v: u8,
    purpose: EnginePurpose,
    paths: PathsWire,
    #[serde(skip_serializing_if = "Option::is_none")]
    registry_channel: Option<ReleaseChannel>,
    engine: EngineWire,
    platform: PlatformWire,
    web_search: WebSearchWire,
    skills: SkillsWire,
    policy: PolicyWire,
    permission: PermissionWire,
    network: NetworkWire,
    switches: BootstrapSwitches,
    #[serde(skip_serializing_if = "Option::is_none")]
    sidecar_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    documents: Option<DocumentBootstrap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    launchers: Option<LauncherEnvironment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_timeouts: Option<ModelTimeouts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory: Option<MemoryWire>,
    own_connectors: OwnConnectorsWire,
}

/// `{file:<absolute path>}` (`/^\{file:[^}]+\}$/`).
fn file_ref(path: &str, field: &'static str) -> Result<String, WireError> {
    let path = AbsolutePath::new(path, field)?;
    if path.0.contains('}') {
        return Err(WireError::InvalidField(field));
    }
    Ok(format!("{{file:{}}}", path.0))
}

fn positive_safe(value: u64, field: &'static str) -> Result<u64, WireError> {
    if value == 0 || value > MAX_SAFE_INTEGER { Err(WireError::InvalidField(field)) } else { Ok(value) }
}

/// An `isCredentialFreeUrl` URL: https, or http on a loopback host; no user information,
/// query or fragment.
fn credential_free_url(raw: &str, field: &'static str) -> Result<String, WireError> {
    let refuse = WireError::InvalidField(field);
    if raw.is_empty() || raw.chars().any(|c| c.is_control() || c.is_whitespace()) || raw.contains(['?', '#']) {
        return Err(refuse);
    }
    let (https, rest) = if let Some(rest) = raw.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = raw.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(refuse);
    };
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err(refuse);
    }
    let host = if authority.starts_with('[') {
        authority.split_inclusive(']').next().unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    let loopback = host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]";
    if !https && !loopback {
        return Err(refuse);
    }
    Ok(raw.to_owned())
}

fn account(value: &str) -> Result<String, WireError> {
    let hex = value.strip_prefix("acct:").unwrap_or_default();
    if !is_sha256(hex) {
        return Err(WireError::InvalidField("policy.account"));
    }
    Ok(value.to_owned())
}

fn optional<T>(value: Option<&str>, check: impl FnOnce(&str) -> Result<T, WireError>) -> Result<Option<T>, WireError> {
    value.map(check).transpose()
}

impl CodePuppyBootstrap {
    pub fn new(input: BootstrapInput) -> Result<Self, WireError> {
        let BootstrapInput {
            purpose,
            paths,
            registry_channel,
            filewatcher,
            platform,
            web_search_kill_switch,
            factory_skill_dirs,
            policy_account,
            permission_ask_timeout_ms,
            egress_proxy_port,
            switches,
            sidecar_generation,
            model_timeouts,
            memory_inject_disabled,
            launchers,
            documents,
        } = input;
        let storage = StorageWire::new(&paths.engine_storage)?;
        let (ext_plugin, ext_bundled_manifest) = match &paths.ext {
            Some(ext) => (
                Some(AbsolutePath::new(&ext.plugin, "paths.extPlugin")?),
                Some(AbsolutePath::new(&ext.bundled_manifest, "paths.extBundledManifest")?),
            ),
            None => (None, None),
        };
        let paths = PathsWire {
            user_data: AbsolutePath::new(&paths.user_data, "paths.userData")?,
            global_root: AbsolutePath::new(&paths.global_root, "paths.globalRoot")?,
            runtime_snapshot: optional(paths.runtime_snapshot.as_deref(), |path| {
                AbsolutePath::new(path, "paths.runtimeSnapshot")
            })?,
            user_config: optional(paths.user_config.as_deref(), |path| AbsolutePath::new(path, "paths.userConfig"))?,
            initial_directory: AbsolutePath::new(&paths.initial_directory, "paths.initialDirectory")?,
            database: storage.database.clone(),
            engine_config_directory: storage.config.clone(),
            engine_storage: storage,
            standalone_config_directory: AbsolutePath::new(
                &paths.standalone_config_directory,
                "paths.standaloneConfigDirectory",
            )?,
            ext_plugin,
            ext_bundled_manifest,
            office_mcp_manifest: AbsolutePath::new(&paths.office_mcp_manifest, "paths.officeMcpManifest")?,
        };
        let platform = PlatformWire {
            credential_ref: file_ref(&platform.credential_file, "platform.credentialRef")?,
            model_proxy_base_url: optional(platform.model_proxy_base_url.as_deref(), |url| {
                credential_free_url(url, "platform.modelProxyBaseURL")
            })?,
            direct_model_proxy_base_url: optional(platform.direct_model_proxy_base_url.as_deref(), |url| {
                credential_free_url(url, "platform.directModelProxyBaseURL")
            })?,
            route_ref: optional(platform.route_file.as_deref(), |path| file_ref(path, "platform.routeRef"))?,
            default_model_override: optional(platform.default_model_override.as_deref(), |model| {
                if model.is_empty() {
                    Err(WireError::InvalidField("platform.defaultModelOverride"))
                } else {
                    Ok(model.to_owned())
                }
            })?,
        };
        let factory_dirs = factory_skill_dirs
            .iter()
            .map(|dir| AbsolutePath::new(dir, "skills.factoryDirs"))
            .collect::<Result<Vec<_>, _>>()?;
        let sidecar_generation = sidecar_generation
            .map(|generation| generation.get())
            .map(|generation| {
                if generation > MAX_SAFE_INTEGER {
                    Err(WireError::InvalidField("sidecarGeneration"))
                } else {
                    Ok(generation)
                }
            })
            .transpose()?;
        let model_timeouts = model_timeouts
            .map(|timeouts| {
                Ok::<_, WireError>(ModelTimeouts {
                    headers_ms: positive_safe(timeouts.headers_ms, "modelTimeouts.headersMs")?,
                    chunk_ms: positive_safe(timeouts.chunk_ms, "modelTimeouts.chunkMs")?,
                })
            })
            .transpose()?;
        Ok(Self {
            v: BOOTSTRAP_VERSION,
            purpose,
            paths,
            registry_channel,
            engine: EngineWire { models_fetch: false, filewatcher },
            platform,
            web_search: WebSearchWire { kill_switch: web_search_kill_switch },
            skills: SkillsWire { factory_dirs },
            policy: PolicyWire { account: optional(policy_account.as_deref(), account)? },
            permission: PermissionWire {
                ask_timeout_ms: permission_ask_timeout_ms
                    .map(|ms| positive_safe(ms, "permission.askTimeoutMs"))
                    .transpose()?,
            },
            network: NetworkWire { egress_proxy: egress_proxy_port.map(|port| format!("http://127.0.0.1:{port}")) },
            switches,
            sidecar_generation,
            documents,
            launchers,
            model_timeouts,
            memory: memory_inject_disabled.then_some(MemoryWire { inject_disabled: true }),
            own_connectors: OwnConnectorsWire { in_user_config: true },
        })
    }

    pub fn purpose(&self) -> EnginePurpose {
        self.purpose
    }
}

/// Package-manager cache and home directories the engine's tools use: variable name to
/// absolute path (`parsePackageManagerEnvironment`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PackageManagerEnvironment(BTreeMap<String, AbsolutePath>);

impl PackageManagerEnvironment {
    pub fn new(entries: BTreeMap<String, String>) -> Result<Self, WireError> {
        let is_name = |name: &str| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        entries
            .into_iter()
            .map(|(name, path)| {
                if !is_name(&name) {
                    return Err(WireError::InvalidField("package manager environment name"));
                }
                Ok((name, AbsolutePath::new(&path, "package manager environment path")?))
            })
            .collect::<Result<BTreeMap<_, _>, _>>()
            .map(Self)
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(name, path)| (name.as_str(), path.0.as_str()))
    }
}

/// What a Seatbelt-fenced sidecar needs to apply its fence: the native fence addon and the
/// proxy environment as it was before the egress proxy replaced it. Proxy values may carry
/// credentials and are never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct FenceRuntime {
    addon_path: AbsolutePath,
    original_proxy_environment: BTreeMap<String, Redacted<String>>,
}

impl FenceRuntime {
    /// An unset variable is simply absent from `original_proxy_environment`.
    pub fn new(
        addon_path: &str,
        original_proxy_environment: BTreeMap<String, Redacted<String>>,
    ) -> Result<Self, WireError> {
        if original_proxy_environment.keys().any(String::is_empty) {
            return Err(WireError::InvalidField("fence.originalProxyEnvironment"));
        }
        Ok(Self { addon_path: AbsolutePath::new(addon_path, "fence.addonPath")?, original_proxy_environment })
    }

    pub(super) fn addon_path(&self) -> &str {
        &self.addon_path.0
    }

    pub(super) fn original_proxy_environment(&self) -> &BTreeMap<String, Redacted<String>> {
        &self.original_proxy_environment
    }
}

impl fmt::Debug for FenceRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FenceRuntime")
            .field("addon_path", &self.addon_path)
            .field("proxy_variables", &self.original_proxy_environment.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// The launch documents of one engine start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineLaunch {
    pub bootstrap: CodePuppyBootstrap,
    pub package_manager_environment: PackageManagerEnvironment,
    /// To the connectors on this computer that are in its configuration.
    pub connector_ways: ConnectorWays,
    /// Required with a Seatbelt fence and refused without one.
    pub fence_runtime: Option<FenceRuntime>,
}
