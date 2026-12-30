//! Family 3: what the start of a connector asks its host and tells it, and the files the host fetches for
//! connectors. The bodies are the TypeScript ones (`packages/util/src/codepuppy-connector-launch.ts`); every one
//! of them names the generation of its engine as a string beside the envelope's own.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use codepuppy_contracts::entities::{EngineGeneration, IdError};
use codepuppy_contracts::primitives::Redacted;
use codepuppy_extensions::start::{Fetched, Obstacle, Start, StartId, StartState};
use codepuppy_platform::EgressOutcome;
use codepuppy_platform::proxy::proxy_variables;
use serde::{Deserialize, Serialize, Serializer};

use super::{LauncherEnvironment, WireError};

// ── one start of a connector ─────────────────────────────────────────────────────────────────

/// One attempt to start one server in one folder (`LaunchIdentity`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct LaunchIdentity {
    pub directory: String,
    pub server: String,
    pub attempt: String,
}

impl LaunchIdentity {
    pub(super) fn check(self) -> Result<Self, WireError> {
        let whole = Path::new(&self.directory).is_absolute() && !self.server.is_empty() && !self.attempt.is_empty();
        if whole { Ok(self) } else { Err(WireError::InvalidField("connector launch identity")) }
    }

    /// Where the engine keeps what it knows of this attempt, below the connectors' own folder
    /// (`connectorDiagnosticTranscript`).
    pub fn transcript(&self, runtime_root: &Path) -> std::path::PathBuf {
        let mut name = String::new();
        for byte in self.attempt.bytes() {
            // `encodeURIComponent`, and the dot too: a name of dots is a place.
            if byte.is_ascii_alphanumeric() || b"-_!~*'()".contains(&byte) {
                name.push(char::from(byte));
            } else {
                name.push_str(&format!("%{byte:02X}"));
            }
        }
        runtime_root.join("diagnostics").join(name).join("transcript.json")
    }

    /// What the pages know this attempt by.
    pub fn start(&self) -> StartId {
        let [folder, connector, attempt] = [&self.directory, &self.server, &self.attempt].map(String::clone);
        StartId { folder, connector, attempt }
    }
}

/// A container the engine wants started: the installed image with the words and variables behind it.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContainerStart {
    pub image: String,
    pub args: Vec<String>,
    pub environment: BTreeMap<String, String>,
}

impl fmt::Debug for ContainerStart {
    /// Its words may hold what the user keeps secret.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContainerStart").field("image", &self.image).finish_non_exhaustive()
    }
}

/// A Mac application by its bundle identifier (`ConnectorAppRef`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConnectorApp {
    pub bundle_id: String,
}

/// What the start of a connector asks (`ConnectorLaunchHostRequest`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ConnectorLaunchRequest {
    /// The launchers of the start command, once every file of them was found to be what was packed.
    ResolveAssets,
    /// The programs of the user the installed package says it needs.
    RuntimeDependencies { identity: LaunchIdentity },
    /// A way out of the fence whose connections are told apart from every other's.
    BeginEgress { identity: LaunchIdentity },
    /// Where the application listens now that the connector talks to.
    AppEndpoints { identity: LaunchIdentity, app: ConnectorApp },
    ContainerStart {
        identity: LaunchIdentity,
        start: ContainerStart,
        /// Somebody waits for it: a use in a chat, or the user's own test. The engine makes others by itself.
        asked: bool,
    },
    /// Leave for one start of the computer-use connector to call the host that operates the windows.
    CuaHostGrant { identity: LaunchIdentity },
}

impl ConnectorLaunchRequest {
    /// Whose start it is about.
    pub const fn identity(&self) -> Option<&LaunchIdentity> {
        match self {
            Self::ResolveAssets => None,
            Self::RuntimeDependencies { identity }
            | Self::BeginEgress { identity }
            | Self::AppEndpoints { identity, .. }
            | Self::ContainerStart { identity, .. }
            | Self::CuaHostGrant { identity } => Some(identity),
        }
    }
}

/// `{ type, id, sidecarGeneration, request }`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ConnectorLaunchBody {
    sidecar_generation: String,
    request: ConnectorLaunchRequest,
}

impl ConnectorLaunchBody {
    pub(super) fn check(self, generation: EngineGeneration) -> Result<ConnectorLaunchRequest, WireError> {
        same_generation(&self.sidecar_generation, generation)?;
        if let Some(identity) = self.request.identity() {
            identity.clone().check()?;
        }
        Ok(self.request)
    }
}

fn same_generation(named: &str, generation: EngineGeneration) -> Result<(), WireError> {
    if named == generation.get().to_string() { Ok(()) } else { Err(WireError::InvalidField("sidecarGeneration")) }
}

/// The programs an installed package needs: those that are there, and those that are not
/// (`RuntimeDependencyFacts`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeDependencies {
    pub runtime_dep: Vec<String>,
    pub executables: BTreeMap<String, String>,
    pub missing: Vec<String>,
}

/// Where a program of the user listens on this computer (`AppEndpointsV1`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppEndpoints {
    pub loopback_ports: Vec<u16>,
    pub unix_sockets: Vec<String>,
}

/// How one start calls the host of the computer driver, and the token it shows there (`CuaHostGrantV1`).
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerHostGrant {
    endpoint: String,
    token: String,
    unix_sockets: Vec<String>,
}

impl ComputerHostGrant {
    /// The host listens on the socket `path`; `token` is 64 lowercase hexadecimal digits.
    pub fn on_socket(path: &Path, token: &Redacted<String>) -> Result<Self, WireError> {
        let invalid = || WireError::InvalidField("computer host grant");
        let socket = path.to_str().filter(|_| path.is_absolute()).ok_or_else(invalid)?.to_owned();
        let token = token.expose_secret();
        if !super::launch::is_sha256(token) {
            return Err(invalid());
        }
        Ok(Self { endpoint: format!("unix://{socket}"), token: token.clone(), unix_sockets: vec![socket] })
    }
}

impl fmt::Debug for ComputerHostGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComputerHostGrant").field("endpoint", &self.endpoint).finish_non_exhaustive()
    }
}

/// The variables that send one start of a connector through the loopback proxy, with a credential of its own.
/// Without a proxy there are none, and it leaves as everything else of this computer does.
#[derive(Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorWayOut {
    proxy_environment: BTreeMap<&'static str, String>,
}

impl ConnectorWayOut {
    pub fn through(port: u16, credential: &Redacted<String>) -> Self {
        Self { proxy_environment: proxy_variables(port, Some(credential)).into_iter().collect() }
    }
}

impl fmt::Debug for ConnectorWayOut {
    /// Every one of them shows the credential.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ConnectorWayOut({:?})", self.proxy_environment.keys().collect::<Vec<_>>())
    }
}

/// How the engine reaches one connector on this computer, which its fence keeps it from otherwise (`McpProxyBinding` of
/// `packages/util/src/codepuppy-plugin-mcp.ts`): that one address, by a pass which only the requests to it show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorWay {
    pub package_id: String,
    pub entry_id: String,
    pub generation: String,
    pub definition_digest: String,
    /// As the engine has it from the configuration: it goes this way for no other.
    pub server_url: Redacted<String>,
    pub proxy_url: String,
    pub proxy_authorization: Redacted<String>,
}

/// Each by the name the engine has for the connector.
pub type ConnectorWays = BTreeMap<String, [ConnectorWay; 1]>;

/// What the engine shows on `ways`, for keeping it out of what is retained or shown.
pub(crate) fn passes(ways: &ConnectorWays) -> impl Iterator<Item = &Redacted<String>> {
    ways.values().flatten().map(|way| &way.proxy_authorization)
}

/// A container that runs, and the stream its messages travel on (`ContainerStartedV1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ContainerStarted {
    pub key: String,
}

/// The host's answer to a [`ConnectorLaunchRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectorLaunchReply {
    Assets(Box<LauncherEnvironment>),
    Dependencies(RuntimeDependencies),
    WayOut(ConnectorWayOut),
    AppEndpoints(AppEndpoints),
    /// The stream is one the host opened just before.
    Container {
        started: ContainerStarted,
        channel_id: u32,
    },
    ComputerHost(ComputerHostGrant),
    /// Why there is none, in one line.
    Failed(String),
}

#[derive(Serialize)]
#[serde(untagged)]
enum LaunchValue<'a> {
    Assets(&'a LauncherEnvironment),
    Dependencies(&'a RuntimeDependencies),
    WayOut(&'a ConnectorWayOut),
    AppEndpoints(&'a AppEndpoints),
    Container(&'a ContainerStarted),
    ComputerHost(&'a ComputerHostGrant),
}

/// Names the stream that comes with the message; the entry gets it as a transferred port.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StreamName {
    channel_id: u32,
}

/// The members of `codepuppy.connector-launch.reply` beside its `type` and `id`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ConnectorLaunchReplyBody<'a> {
    sidecar_generation: String,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<LaunchValue<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<StreamName>,
}

impl ConnectorLaunchReply {
    /// What this answers `of` a request that asked for something else is no answer.
    pub(super) fn body(&self, generation: EngineGeneration) -> ConnectorLaunchReplyBody<'_> {
        let (value, detail) = match self {
            Self::Assets(launchers) => (Some(LaunchValue::Assets(launchers)), None),
            Self::Dependencies(facts) => (Some(LaunchValue::Dependencies(facts)), None),
            Self::WayOut(way_out) => (Some(LaunchValue::WayOut(way_out)), None),
            Self::AppEndpoints(endpoints) => (Some(LaunchValue::AppEndpoints(endpoints)), None),
            Self::Container { started, .. } => (Some(LaunchValue::Container(started)), None),
            Self::ComputerHost(grant) => (Some(LaunchValue::ComputerHost(grant)), None),
            Self::Failed(detail) => (None, Some(detail.as_str())),
        };
        let stream = match self {
            Self::Container { channel_id, .. } => Some(StreamName { channel_id: *channel_id }),
            _ => None,
        };
        ConnectorLaunchReplyBody {
            sidecar_generation: generation.get().to_string(),
            ok: value.is_some(),
            value,
            detail,
            stream,
        }
    }
}

// ── how a start goes ─────────────────────────────────────────────────────────────────────────

/// Why a connector did not start (`ConnectorLaunchFailure`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ConnectorLaunchFailure {
    Download {
        detail: String,
    },
    /// The user did not let it out to there.
    Egress {
        host: String,
        port: u16,
    },
    Secret {
        fields: Vec<String>,
        #[serde(rename = "packageId", skip_serializing_if = "Option::is_none")]
        package_id: Option<String>,
    },
    Auth {
        service: String,
    },
    Workspace {
        reason: WorkspaceFault,
    },
    /// A program of the user is not there.
    Dependency {
        program: String,
    },
    Docker {
        state: DockerFault,
    },
    Unknown {
        detail: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspaceFault {
    Missing,
    NotGit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DockerFault {
    NotInstalled,
    NotRunning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreparationStage {
    Launcher,
    Python,
    Packages,
}

/// How far a stage is; `total` is absent while nobody knows it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "unit", rename_all = "kebab-case")]
pub enum PreparationProgress {
    Bytes { completed: u64, total: Option<u64> },
    Packages { completed: u64, total: Option<u64> },
    Activity { detail: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "phase", rename_all = "kebab-case")]
pub enum ConnectorLaunchState {
    Preparing { stage: PreparationStage, progress: PreparationProgress },
    Connecting,
    Connected,
    Disabled,
    Failed { failure: ConnectorLaunchFailure, diagnostic: String },
}

/// Where one start stands (`LaunchSnapshot`). A later one of the same start has a larger `sequence`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchSnapshot {
    pub identity: LaunchIdentity,
    sidecar_generation: String,
    pub sequence: u64,
    pub state: ConnectorLaunchState,
}

impl LaunchSnapshot {
    /// What it says of the start, for the user.
    pub fn start(&self) -> Start {
        let state = match &self.state {
            ConnectorLaunchState::Preparing { progress, .. } => StartState::Preparing(match *progress {
                PreparationProgress::Bytes { completed, total } => Some(Fetched::Bytes(completed, total)),
                PreparationProgress::Packages { completed, total } => Some(Fetched::Packages(completed, total)),
                PreparationProgress::Activity { .. } => None,
            }),
            ConnectorLaunchState::Connecting => StartState::Connecting,
            ConnectorLaunchState::Connected => StartState::Connected,
            ConnectorLaunchState::Disabled => StartState::Over,
            ConnectorLaunchState::Failed { failure, .. } => StartState::Stopped(failure.into()),
        };
        Start::new(self.identity.start(), state)
    }
}

impl From<&ConnectorLaunchFailure> for Obstacle {
    fn from(failure: &ConnectorLaunchFailure) -> Self {
        match failure {
            ConnectorLaunchFailure::Download { detail } => Self::NotDownloaded(detail.clone()),
            ConnectorLaunchFailure::Egress { host, port } => Self::NotLetOut { host: host.clone(), port: *port },
            ConnectorLaunchFailure::Secret { fields, .. } => Self::KeysMissing(fields.clone()),
            ConnectorLaunchFailure::Auth { service } => Self::SignIn(service.clone()),
            ConnectorLaunchFailure::Workspace { reason: WorkspaceFault::Missing } => Self::FolderMissing,
            ConnectorLaunchFailure::Workspace { reason: WorkspaceFault::NotGit } => Self::FolderNoRepository,
            ConnectorLaunchFailure::Dependency { program } => Self::ProgramMissing(program.clone()),
            ConnectorLaunchFailure::Docker { state: DockerFault::NotInstalled } => Self::DockerMissing,
            ConnectorLaunchFailure::Docker { state: DockerFault::NotRunning } => Self::DockerStopped,
            ConnectorLaunchFailure::Unknown { detail } => Self::Unknown(detail.clone()),
        }
    }
}

/// `{ type, snapshot }`: the only message whose generation is inside.
#[derive(Deserialize)]
pub(super) struct LaunchChangedBody {
    snapshot: LaunchSnapshot,
}

impl LaunchChangedBody {
    pub(super) fn check(self, generation: EngineGeneration) -> Result<LaunchSnapshot, WireError> {
        same_generation(&self.snapshot.sidecar_generation, generation)?;
        self.snapshot.identity.clone().check()?;
        Ok(self.snapshot)
    }
}

/// `{ type, sidecarGeneration, identity }` of what ended.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LaunchEndedBody {
    sidecar_generation: String,
    identity: LaunchIdentity,
}

impl LaunchEndedBody {
    pub(super) fn check(self, generation: EngineGeneration) -> Result<LaunchIdentity, WireError> {
        same_generation(&self.sidecar_generation, generation)?;
        self.identity.check()
    }
}

/// What a start gave back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchHolding {
    /// Its way out of the fence.
    Egress,
    Container,
    /// Its leave to call the host of the computer driver.
    ComputerHost,
}

/// One decided connection of a start (`ConnectorEgressEvidence`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EgressEvidence {
    pub identity: LaunchIdentity,
    pub host: String,
    pub port: u16,
    #[serde(serialize_with = "outcome")]
    pub outcome: EgressOutcome,
}

#[allow(clippy::trivially_copy_pass_by_ref, reason = "serde hands a reference over")]
fn outcome<S: Serializer>(outcome: &EgressOutcome, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(match outcome {
        EgressOutcome::Refused => "refused",
        EgressOutcome::Granted => "granted",
        EgressOutcome::NotAsked => "not-asked",
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct EgressEvidenceBody<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    sidecar_generation: String,
    evidence: &'a EgressEvidence,
}

impl EgressEvidence {
    pub(super) fn body(&self, generation: EngineGeneration) -> EgressEvidenceBody<'_> {
        EgressEvidenceBody {
            message_type: super::kind::EGRESS_EVIDENCE,
            sidecar_generation: generation.get().to_string(),
            evidence: self,
        }
    }
}

// ── pinned files ─────────────────────────────────────────────────────────────────────────────

/// The name of a file in the manifest of an installation, such as `speech-model/any/silero-vad`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PinnedFileKey(String);

impl PinnedFileKey {
    pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        if value.is_empty() {
            return Err(IdError::Empty);
        }
        let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '@');
        let named = |part: &str| !part.is_empty() && !part.starts_with('.') && part.chars().all(allowed);
        if !value.split('/').all(named) {
            return Err(IdError::Malformed);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PinnedFileKey {
    type Error = IdError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<PinnedFileKey> for String {
    fn from(value: PinnedFileKey) -> Self {
        value.0
    }
}

/// How the connector was configured that asks for the unpacked content of a file (`FirstPartyConfiguredEntry`).
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfiguredCommand {
    #[serde(rename = "type")]
    _kind: LocalKind,
    pub command: Vec<String>,
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
    #[serde(default)]
    pub cwd: Option<String>,
}

impl fmt::Debug for ConfiguredCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfiguredCommand").field("program", &self.command.first()).finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LocalKind {
    Local,
}

/// Which running connector of this application a file is unpacked for (`ManagedFirstPartyBinding`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FirstPartyBinding {
    pub identity: LaunchIdentity,
    sidecar_generation: String,
    pub entry: ConfiguredCommand,
    /// Of the declaration the installation ships for it, and of the files it names there.
    pub declaration_sha256: String,
    pub recipe_sha256: String,
}

/// A file the engine needs, or its unpacked content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedFileRequest {
    pub file: PinnedFileKey,
    pub entry_for: Option<Box<FirstPartyBinding>>,
}

/// `{ type, id, sidecarGeneration, fileId, entryFor? }`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PinnedFileRequestBody {
    sidecar_generation: String,
    file_id: PinnedFileKey,
    #[serde(default)]
    entry_for: Option<Box<FirstPartyBinding>>,
}

impl PinnedFileRequestBody {
    pub(super) fn check(self, generation: EngineGeneration) -> Result<PinnedFileRequest, WireError> {
        same_generation(&self.sidecar_generation, generation)?;
        if let Some(binding) = &self.entry_for {
            same_generation(&binding.sidecar_generation, generation)?;
            binding.identity.clone().check()?;
        }
        Ok(PinnedFileRequest { file: self.file_id, entry_for: self.entry_for })
    }
}

/// `{ type, id, sidecarGeneration }`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PinnedFileCancelBody {
    sidecar_generation: String,
}

impl PinnedFileCancelBody {
    pub(super) fn check(&self, generation: EngineGeneration) -> Result<(), WireError> {
        same_generation(&self.sidecar_generation, generation)
    }
}

/// Where a file came from this time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PinnedFileSource {
    Cache,
    Relay,
    Origin,
}

/// What became of a request for a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PinnedFileError {
    UnknownFile,
    Network,
    Integrity,
    Disk,
    Cancelled,
}

/// What stood in the way (`DownloadFailureEvidence`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PinnedFileFailure {
    Connect { detail: String },
    Timeout { detail: String },
    Http { status: u16, detail: String },
    Resolution { detail: String },
    Integrity { detail: String },
    Disk { detail: String },
    Other { detail: String },
}

/// The host's answer to a [`PinnedFileRequest`] (`PinnedFileDelivery`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinnedFileDelivery {
    /// Checked byte for byte against the manifest, or unpacked from a file that was.
    Delivered {
        path: String,
        via: PinnedFileSource,
    },
    Failed {
        error: PinnedFileError,
        failure: Option<PinnedFileFailure>,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
enum DeliveryResult<'a> {
    Delivered { ok: bool, path: &'a str, via: PinnedFileSource },
    Failed { ok: bool, error: PinnedFileError },
}

#[derive(Serialize)]
struct DeliveryWire<'a> {
    result: DeliveryResult<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<&'a PinnedFileFailure>,
}

/// The members of `codepuppy.pinned-file.result` beside its `type` and `id`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PinnedFileResultBody<'a> {
    sidecar_generation: String,
    delivery: DeliveryWire<'a>,
}

impl PinnedFileDelivery {
    pub(super) fn body(&self, generation: EngineGeneration) -> PinnedFileResultBody<'_> {
        let delivery = match self {
            Self::Delivered { path, via } => {
                DeliveryWire { result: DeliveryResult::Delivered { ok: true, path, via: *via }, failure: None }
            }
            Self::Failed { error, failure } => {
                DeliveryWire { result: DeliveryResult::Failed { ok: false, error: *error }, failure: failure.as_ref() }
            }
        };
        PinnedFileResultBody { sidecar_generation: generation.get().to_string(), delivery }
    }
}

/// What the host does with a file it unpacks for a connector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreparationPhase {
    Download,
    Unpack,
    Verify,
    Ready,
    Failed,
    Cancelled,
}

/// How a request for a file goes on before it is answered (`PinnedFileProgress`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinnedFileProgress {
    /// Of a file. `total` is more than nothing.
    Received { received: u64, total: u64 },
    /// Of its content.
    Preparation {
        file: PinnedFileKey,
        phase: PreparationPhase,
        /// Counts what is said about one request.
        sequence: u64,
        /// Bytes of the file that are here, and all of them; while it is fetched.
        received: Option<(u64, u64)>,
        fault: Option<(PinnedFileError, Option<PinnedFileFailure>)>,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreparationWire<'a> {
    id: &'a PinnedFileKey,
    phase: PreparationPhase,
    sequence: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    received_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<PinnedFileError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<&'a PinnedFileFailure>,
}

/// The members of `codepuppy.pinned-file.progress` beside its `type` and `id`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PinnedFileProgressBody<'a> {
    sidecar_generation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    received: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preparation: Option<PreparationWire<'a>>,
}

impl PinnedFileProgress {
    pub(super) fn body(&self, generation: EngineGeneration) -> PinnedFileProgressBody<'_> {
        let sidecar_generation = generation.get().to_string();
        match self {
            Self::Received { received, total } => PinnedFileProgressBody {
                sidecar_generation,
                received: Some(*received),
                total: Some(*total),
                preparation: None,
            },
            Self::Preparation { file, phase, sequence, received, fault } => PinnedFileProgressBody {
                sidecar_generation,
                received: None,
                total: None,
                preparation: Some(PreparationWire {
                    id: file,
                    phase: *phase,
                    sequence: *sequence,
                    received_bytes: received.map(|(received, _)| received),
                    total_bytes: received.map(|(_, total)| total),
                    error: fault.as_ref().map(|(error, _)| *error),
                    failure: fault.as_ref().and_then(|(_, failure)| failure.as_ref()),
                }),
            },
        }
    }
}
