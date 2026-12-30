//! Typed codecs and correlation for the sidecar message families (design §4.3, T11;
//! contracts `SidecarControlMessage`, `CodePuppySidecarInbound`, `ConnectorLaunchSidecarMessage`).
//!
//! Every message travels in one control frame built by [`PipeMultiplexer`]; the envelope header
//! owns the generation, the request id and the kind. The sidecar removes the four envelope
//! members (`v`, `generation`, `requestId`, `kind`) and hands the remaining body to the
//! TypeScript parser of its family. The body members differ per family:
//!
//! - Family 1 (`SidecarControlMessage`, host ⇄ sidecar lifecycle). The start, stop and
//!   credential commands carry the TypeScript `SidecarControlMessage` body verbatim, `type`
//!   included, so `parseSidecarCommand` (`packages/ext/host/main/sidecar-protocol.ts`) accepts
//!   it; the envelope kind stays the native routing name. The other family-1 messages still
//!   carry native bodies. The envelope `requestId` is the correlation id of requests such as the
//!   write probe.
//! - Family 2 (`codepuppy.*`) carries the TypeScript body verbatim, including its integer `id`
//!   and, where the TypeScript message has one, its `type`. Decoding checks that `id` equals the
//!   envelope `requestId` and `type` equals the envelope kind. The native-source sync reply has
//!   no `type` member (DESIGN-local-plugin-install §4.6); only its envelope kind names it.
//! - A few TypeScript messages have members of their own named like the envelope's: host code
//!   (`host-code.*`, `packages/schema/src/codepuppy-runtime-plugins.ts`) correlates by a string
//!   `requestId`, an installation, the question what became of one and a video name theirs so, and the
//!   network messages say the `generation` they are about. Each of these travels whole, as the single
//!   body member `message`, and the sidecar is handed exactly that. An integer `id` in it still is the
//!   envelope's.
//! - `codepuppy.execution.unfence` correlates by a string `id`. The envelope has an integer id of
//!   its own beside it, and the reply repeats the string exactly.
//! - Family 3 (connector launch and pinned files) carries the TypeScript body too, which names its generation as a
//!   string of its own (`sidecarGeneration`). What the host tells about a request before it answers it goes under
//!   the id of that request.
//! - Family 4 (the document tools) is like it, with a number for the generation.
//!
//! Requests the sidecar sends are admitted into an [`InboundRequestLedger`] and answered at most
//! once, by the generation that received them. No public type exposes an untyped JSON value.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

use codepuppy_contracts::entities::{
    CanonicalDirectory, EngineGeneration, HostCodeAttemptId, IdError, PackageId, ServerEndpoint,
};
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::pipe_frame::{ControlEnvelopeHeader, PipeFrame, PipeFrameError};
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, Sha256Hasher, sha256_prefixed};
use codepuppy_extensions::chat_install::AskedInstall;
use codepuppy_extensions::language_service::LanguageReport;
use codepuppy_extensions::own_plugin::Draft;
use codepuppy_models::suggestion_counts;
use codepuppy_permissions::egress_notice::EgressNotice;
use codepuppy_permissions::unfence::UnfenceRefusal;
use codepuppy_platform::HostTarget;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::connector_runtime::ConnectorNews;
use crate::multiplexer::{InboundControl, MuxError, PipeMultiplexer, scrub_diagnostic_line};

mod connectors;
mod documents;
mod execution;
mod hub;
mod launch;
mod listing;
mod packages;

pub(crate) use connectors::passes;
pub use connectors::{
    AppEndpoints, ComputerHostGrant, ConfiguredCommand, ConnectorApp, ConnectorLaunchFailure, ConnectorLaunchReply,
    ConnectorLaunchRequest, ConnectorLaunchState, ConnectorWay, ConnectorWayOut, ConnectorWays, ContainerStart,
    ContainerStarted, DockerFault, EgressEvidence, FirstPartyBinding, LaunchHolding, LaunchIdentity, LaunchSnapshot,
    PinnedFileDelivery, PinnedFileError, PinnedFileFailure, PinnedFileKey, PinnedFileProgress, PinnedFileRequest,
    PinnedFileSource, PreparationPhase, PreparationProgress, PreparationStage, RuntimeDependencies, WorkspaceFault,
};
pub use documents::{
    CheckAdmission, CheckRecord, DeferredCheckState, DeferredDocumentCheck, DocumentAnswer, DocumentArtifact,
    DocumentCaller, DocumentCheckReport, DocumentEnvironment, DocumentIssue, DocumentKind, DocumentNotice,
    DocumentPlace, DocumentPythonEnvironment, DocumentReader, DocumentRenderRequest, DocumentRequest,
    DocumentRuntimeStage, DocumentRuntimeState, DocumentUserFile, DocumentViewport, FormulaCheck, FormulaError,
    OfficeTrial, OfficeTrialFault, OfficeTrialOutcome, OfficeTrialReceipt, OfficeTrialRef, PageRender, RenderFault,
    UninspectedPage, UserFilesQuestion,
};
pub use execution::{
    CredentialsPublished, CredentialsReply, EngineReload, EngineSessionRef, FenceRevision, FenceRevisionAnswer,
    NetworkActivityReply, NetworkActivityReport, ReloadOutcome, ReloadReport, ToolPolicyWriteReply,
    ToolPolicyWriteRequest, UnfenceReply, UnfenceRequest,
};
pub use hub::{
    AuthorizationItem, Candidate, DiagnosticsReport, HubDiagnosticsReply, HubDiagnosticsRequest,
    HubInstallSubjectReply, HubRequestQuery, HubRequestRecord, HubRequestReply, InstallSubjectShown, InstalledNow,
    InstalledPart, MissingKey, PackageAuthorizationReply, PackageAuthorizationRequest, PackageDiagnosis, PackagePlace,
    PartDiagnosis, PartNotRunning, PlaceAsked, PlaceFault, Readiness, SearchResult, SourcesSearchReply,
    SourcesSearchRequest, UnmaskedSecret, WantedBy,
};
pub use launch::{
    BOOTSTRAP_VERSION, BootstrapInput, BootstrapPaths, BootstrapSwitches, CodePuppyBootstrap, DocumentBootstrap,
    EngineLaunch, ExtPluginPaths, FenceRuntime, LauncherEnvironment, LauncherPaths, LauncherPlatform, ModelTimeouts,
    PackageManagerEnvironment, PinnedArchive, PlatformBootstrap,
};
pub use listing::ListedPackage;
pub use packages::{
    ConnectorDeclaration, DynamicResources, HubInstallRef, HubInstallRefusal, HubInstallReply, HubInstallRequest,
    PackageFoldersQuestion, PackageLanguageOpen, PackageManagerAuthorization, PackageManagerCancelReason,
    PackageManagerControl, PackageManagerReply, RemoteSkill, RemoteSkillRef, RemoteSkillScope, SkillConsentAction,
    SkillConsentCommand, SkillConsentFailure, SkillConsentReply, SkillConsentRequest, SkillConsentResult, SkillFile,
    SkillFrontmatter, SkillMismatch, SkillObservation, SkillResources, VideoAction, VideoClip, VideoCloudRequest,
    VideoSensitivity, VideoUnderstandReply, VideoUnderstandRequest, WireBytes,
};

use connectors::{
    ConnectorLaunchBody, LaunchChangedBody, LaunchEndedBody, PinnedFileCancelBody, PinnedFileRequestBody,
};
use documents::{CheckAdmissionBody, DocumentCancelBody, DocumentRequestBody, TrialReceiptBody};
use execution::{
    EgressNoticeMessage, FenceRevisionAckBody, FenceRevisionFailedBody, NetworkActivityBody, NetworkAttachedMessage,
    NetworkSnapshotBody, ToolPolicyWriteBody,
};
use packages::{LanguageStatusBody, PackageManagerBody, SkillConsentBody};

/// Envelope kinds of every message of the families.
pub mod kind {
    // Family 1, host → sidecar.
    pub const START: &str = "start";
    pub const FENCE_REVISION: &str = "fence-revision";
    pub const CREDENTIALS_SNAPSHOT: &str = "credentials.snapshot";
    pub const EGRESS_PROXY: &str = "egress-proxy";
    pub const CONNECTOR_WAYS: &str = "plugin-mcp-proxies";
    pub const WRITE_PROBE_RESULT: &str = "write-probe-result";
    pub const STOP: &str = "stop";
    pub const CREDENTIALS_REPLY: &str = "credentials.reply";
    // Family 1, sidecar → host.
    pub const FENCE_REVISION_ACK: &str = "fence-revision-ack";
    pub const FENCE_REVISION_FAILED: &str = "fence-revision-failed";
    pub const CREDENTIALS_REQUEST: &str = "credentials.request";
    pub const CREDENTIALS_UNAVAILABLE: &str = "credentials.unavailable";
    pub const CREDENTIALS_PUBLISHED: &str = "credentials.published";
    pub const READY: &str = "ready";
    pub const HEARTBEAT: &str = "engine.heartbeat";
    /// Only from an engine that has it, and only because `assets/pipe-parent-port.mjs` names it.
    pub const PERMISSION_STEP: &str = "engine.permission.v1";
    /// Reported synchronously by `assets/pipe-parent-port.mjs` when the engine starts a detached process group.
    pub const PROCESS_GROUP: &str = "engine.process-group";
    pub const WRITE_PROBE: &str = "write-probe";
    pub const FATAL_STARTUP_ERROR: &str = "fatal-startup-error";
    // Family 2.
    pub const HOST_CODE_BEGIN: &str = "host-code.begin";
    pub const HOST_CODE_BEGIN_REPLY: &str = "host-code.begin.reply";
    pub const HOST_CODE_SETTLE: &str = "host-code.settle";
    pub const HOST_CODE_SETTLE_REPLY: &str = "host-code.settle.reply";
    pub const HUB_VIEW_REQUEST: &str = "codepuppy.hub.view.request";
    pub const HUB_VIEW_REPLY: &str = "codepuppy.hub.view.reply";
    pub const HUB_STATUS_REQUEST: &str = "codepuppy.hub.status.request";
    pub const HUB_STATUS_REPLY: &str = "codepuppy.hub.status.reply";
    pub const HUB_INSTALL_SUBJECT_REQUEST: &str = "codepuppy.hub.install-subject.request";
    pub const HUB_INSTALL_SUBJECT_REPLY: &str = "codepuppy.hub.install-subject.reply";
    pub const HUB_REQUEST_REQUEST: &str = "codepuppy.hub.request.request";
    pub const HUB_REQUEST_REPLY: &str = "codepuppy.hub.request.reply";
    pub const HUB_DIAGNOSTICS_REQUEST: &str = "codepuppy.hub.diagnostics.request";
    pub const HUB_DIAGNOSTICS_REPLY: &str = "codepuppy.hub.diagnostics.reply";
    pub const SOURCES_SEARCH_REQUEST: &str = "codepuppy.sources.search.request";
    pub const SOURCES_SEARCH_REPLY: &str = "codepuppy.sources.search.reply";
    pub const PACKAGE_AUTHORIZATION_REQUEST: &str = "codepuppy.package.authorization.request";
    pub const PACKAGE_AUTHORIZATION_REPLY: &str = "codepuppy.package.authorization.reply";
    pub const WRITE_SCOPE_REQUEST: &str = "codepuppy.write-scope.request";
    pub const WRITE_SCOPE_REPLY: &str = "codepuppy.write-scope.reply";
    pub const PACKAGE_MANAGER_REQUEST: &str = "codepuppy.package-manager.request";
    pub const PACKAGE_MANAGER_REPLY: &str = "codepuppy.package-manager.reply";
    pub const CLOUD_ACCESS_GET: &str = "codepuppy.cloud.access.get";
    pub const CLOUD_ACCESS: &str = "codepuppy.cloud.access";
    pub const CLOUD_CALL: &str = "codepuppy.cloud.call";
    pub const CLOUD_CALL_REPLY: &str = "codepuppy.cloud.call.reply";
    pub const CLOUD_CALL_CANCEL: &str = "codepuppy.cloud.call.cancel";
    pub const CLOUD_RUN_READY: &str = "codepuppy.cloud.run-ready";
    pub const CLOUD_RUN_ADMISSION: &str = "codepuppy.cloud.run-admission";
    /// Whether a model somebody else than the user names counts in a chat. Answered by the engine's own adapter.
    pub const MODEL_SUGGESTION: &str = "codepuppy.model.suggestion.request";
    pub const MODEL_SUGGESTION_REPLY: &str = "codepuppy.model.suggestion.reply";
    pub const PACKAGE_SOURCE: &str = "codepuppy.package.source";
    /// Envelope-only: the body of this reply has no `type` member.
    pub const PACKAGE_SOURCE_REPLY: &str = "codepuppy.package.source.reply";
    pub const UNATTENDED_LIVE: &str = "codepuppy.unattended.live";
    pub const UNATTENDED_ACK: &str = "codepuppy.unattended.ack";
    pub const UNFENCE: &str = "codepuppy.execution.unfence";
    pub const UNFENCE_REPLY: &str = "codepuppy.execution.unfence.reply";
    pub const NETWORK_ATTACHED: &str = "codepuppy.network.attached";
    pub const NETWORK_ACTIVITY: &str = "codepuppy.network.activity";
    pub const NETWORK_NOTICE: &str = "codepuppy.network.notice";
    pub const NETWORK_SNAPSHOT: &str = "codepuppy.network.snapshot";
    /// Answers a [`NETWORK_ACTIVITY`] and a [`NETWORK_SNAPSHOT`].
    pub const NETWORK_ACTIVITY_REPLY: &str = "codepuppy.network.activity.reply";
    pub const TOOL_POLICY_WRITE: &str = "codepuppy.tool-policy.write.request";
    pub const TOOL_POLICY_WRITE_REPLY: &str = "codepuppy.tool-policy.write.reply";
    pub const RELOAD_REQUEST: &str = "codepuppy.reload.request";
    /// Answers a [`RELOAD_REQUEST`], more than once while it cannot be done.
    pub const RELOAD_REPORT: &str = "codepuppy.reload.report";
    pub const HUB_INSTALL_REQUEST: &str = "codepuppy.hub.install.request";
    pub const HUB_INSTALL_REPLY: &str = "codepuppy.hub.install.reply";
    pub const SKILL_CONSENT_REQUEST: &str = "codepuppy.skill-consent.request";
    pub const SKILL_CONSENT_REPLY: &str = "codepuppy.skill-consent.reply";
    pub const PACKAGE_LSP_OPEN: &str = "codepuppy.package.lsp.open";
    pub const PACKAGE_LSP_STATUS: &str = "codepuppy.package.lsp.status";
    pub const PACKAGE_LOCATION_READY: &str = "codepuppy.package.location.ready";
    pub const VIDEO_UNDERSTAND: &str = "codepuppy.video.understand";
    pub const VIDEO_UNDERSTAND_REPLY: &str = "codepuppy.video.understand.reply";
    // Family 3.
    pub const CONNECTOR_LAUNCH_REQUEST: &str = "codepuppy.connector-launch.request";
    pub const CONNECTOR_LAUNCH_REPLY: &str = "codepuppy.connector-launch.reply";
    pub const CONNECTOR_LAUNCH_CHANGED: &str = "codepuppy.connector-launch.changed";
    pub const END_EGRESS: &str = "codepuppy.connector-launch.end-egress";
    pub const EGRESS_EVIDENCE: &str = "codepuppy.connector-launch.egress-evidence";
    pub const CONTAINER_RELEASE: &str = "codepuppy.connector-launch.container-release";
    pub const COMPUTER_HOST_REVOKE: &str = "codepuppy.connector-launch.cua-host-revoke";
    pub const PINNED_FILE_ENSURE: &str = "codepuppy.pinned-file.ensure";
    pub const PINNED_FILE_CANCEL: &str = "codepuppy.pinned-file.cancel";
    pub const PINNED_FILE_PROGRESS: &str = "codepuppy.pinned-file.progress";
    pub const PINNED_FILE_RESULT: &str = "codepuppy.pinned-file.result";
    // Family 4.
    pub const DOCUMENT_REQUEST: &str = "codepuppy.document.host.request";
    pub const DOCUMENT_REPLY: &str = "codepuppy.document.host.reply";
    pub const DOCUMENT_CANCEL: &str = "codepuppy.document.host.cancel";
    pub const DOCUMENT_RUNTIME_CHANGED: &str = "codepuppy.document.runtime.changed";
    pub const DOCUMENT_VERIFY: &str = "codepuppy.document.runtime.verify";
    pub const DOCUMENT_VERIFY_CANCEL: &str = "codepuppy.document.runtime.verify.cancel";
    pub const DOCUMENT_VERIFY_RECEIPT: &str = "codepuppy.document.runtime.verify.receipt";
    pub const DOCUMENT_CHECK_READY: &str = "codepuppy.document.check-ready";
    pub const DOCUMENT_CHECK_ADMISSION: &str = "codepuppy.document.check-admission";
    // The connectors of the running engine (`packages/ext/host/main/mcp-runtime-message.ts`).
    pub const CONNECTOR_EVENT: &str = "codepuppy.mcp-runtime.event";
    pub const CONNECTOR_REQUEST: &str = "codepuppy.mcp-runtime.request";
    pub const CONNECTOR_REPLY: &str = "codepuppy.mcp-runtime.reply";
    pub const CONNECTOR_ABORT: &str = "codepuppy.mcp-runtime.abort";
    /// What the plugins of a chat hear of the user (`PackageSessionMessage`,
    /// `packages/ext/host/main/codepuppy-sidecar-messages.ts`).
    pub const PLUGIN_SESSION: &str = "codepuppy.plugin.session";
    /// They have done what they have for it, or it reached none. The body has no `type` member.
    pub const PLUGIN_SESSION_REPLY: &str = "codepuppy.plugin.session.reply";
}

/// Why a message could not be built, decoded or answered.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WireError {
    #[error(transparent)]
    Mux(#[from] MuxError),
    #[error(transparent)]
    Frame(#[from] PipeFrameError),
    #[error(transparent)]
    Ledger(#[from] LedgerError),
    #[error(transparent)]
    Start(#[from] StartRefusal),
    #[error("unknown control kind {0}")]
    UnknownKind(String),
    #[error("the {kind} body is malformed")]
    MalformedBody { kind: String },
    #[error("the body id {body} does not match the envelope request id {envelope}")]
    IdMismatch { envelope: u64, body: u64 },
    #[error("the body type {body:?} does not match the envelope kind {envelope}")]
    TypeMismatch { envelope: String, body: String },
    #[error("{0} is not supported by this codec yet")]
    Unsupported(&'static str),
    #[error("the field {0} is invalid")]
    InvalidField(&'static str),
    #[error("channel {0} is not an open stream")]
    StreamNotOpen(u32),
}

fn malformed(kind: &str) -> WireError {
    WireError::MalformedBody { kind: kind.to_owned() }
}

fn decode_body<B: DeserializeOwned>(kind: &str, payload: &[u8]) -> Result<B, WireError> {
    serde_json::from_slice(payload).map_err(|_| malformed(kind))
}

// ── Family 1: host → sidecar ────────────────────────────────────────────────────────────────

/// How a host contains the engine process.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ProcessFence {
    /// macOS: the engine runs under this compiled Seatbelt profile.
    Seatbelt { profile: String },
    /// Windows: the engine runs inside a Job Object.
    JobObject,
}

impl fmt::Debug for ProcessFence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Seatbelt { profile } => write!(f, "Seatbelt({} bytes)", profile.len()),
            Self::JobObject => f.write_str("JobObject"),
        }
    }
}

/// Why the host refuses to launch an engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StartRefusal {
    #[error("a fenced macOS engine needs a non-empty Seatbelt profile")]
    SeatbeltProfileMissing,
    #[error("a Seatbelt profile was given for a host that has no Seatbelt")]
    SeatbeltProfileOnNonMac,
    #[error("this host has no process fence and a fence is required")]
    FenceUnavailable,
    #[error("the listen address is invalid")]
    InvalidListenAddress,
    #[error("a Seatbelt-fenced engine needs the fence addon and the original proxy environment")]
    FenceRuntimeMissing,
    #[error("a fence runtime was given for an engine without a Seatbelt fence")]
    FenceRuntimeWithoutSeatbelt,
}

/// Inputs of one engine start.
#[derive(Clone, Debug)]
pub struct StartCommandInput {
    pub host_target: HostTarget,
    /// The permissions owner decided this engine must run fenced.
    pub fence_required: bool,
    pub seatbelt_profile: Option<String>,
    pub hostname: String,
    pub port: u16,
    pub password: Redacted<String>,
    pub credentials: CredentialsTable,
}

/// The start command. Only [`StartCommand::build`] makes one, and it refuses a fenced macOS
/// engine without a Seatbelt profile; encoding checks the same invariant again.
///
/// The sidecar accepts a start only with its launch documents ([`StartCommand::with_launch`]):
/// without them `parseSidecarCommand` classifies the frame as `invalid-start` and the sidecar
/// exits at once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartCommand {
    host_target: HostTarget,
    fence_required: bool,
    hostname: String,
    port: u16,
    password: Redacted<String>,
    fence: Option<ProcessFence>,
    credentials: CredentialsTable,
    launch: Option<EngineLaunch>,
}

/// The `type` member of the family-1 commands this codec writes in their TypeScript form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum ControlType {
    Start,
    Stop,
    Credentials,
}

/// `StartCommand.fence`: only a Seatbelt fence travels; a Job Object is applied by the host.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SeatbeltFenceWire<'a> {
    kind: &'static str,
    profile: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    addon_path: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    original_proxy_environment: Option<&'a BTreeMap<String, Redacted<String>>>,
}

/// The `StartCommand` body of `sidecar-protocol.ts`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StartBody<'a> {
    #[serde(rename = "type")]
    message_type: ControlType,
    hostname: &'a str,
    port: u16,
    password: &'a Redacted<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fence: Option<SeatbeltFenceWire<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bootstrap: Option<&'a CodePuppyBootstrap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    package_manager_environment: Option<&'a PackageManagerEnvironment>,
    #[serde(rename = "pluginMcpProxies", skip_serializing_if = "Option::is_none")]
    connector_ways: Option<&'a ConnectorWays>,
    credentials: &'a CredentialsTable,
}

fn plan_fence(
    host_target: HostTarget,
    fence_required: bool,
    profile: Option<&str>,
) -> Result<Option<ProcessFence>, StartRefusal> {
    let profile = profile.filter(|profile| !profile.trim().is_empty());
    match host_target {
        HostTarget::MacOs => match (fence_required, profile) {
            (true, None) => Err(StartRefusal::SeatbeltProfileMissing),
            (_, Some(profile)) => Ok(Some(ProcessFence::Seatbelt { profile: profile.to_owned() })),
            (false, None) => Ok(None),
        },
        HostTarget::Windows | HostTarget::Linux | HostTarget::Other if profile.is_some() => {
            Err(StartRefusal::SeatbeltProfileOnNonMac)
        }
        HostTarget::Windows => Ok(fence_required.then_some(ProcessFence::JobObject)),
        HostTarget::Linux | HostTarget::Other if fence_required => Err(StartRefusal::FenceUnavailable),
        HostTarget::Linux | HostTarget::Other => Ok(None),
    }
}

impl StartCommand {
    pub fn build(input: StartCommandInput) -> Result<StartCommand, StartRefusal> {
        if input.hostname.trim().is_empty() || input.hostname.chars().any(char::is_whitespace) || input.port == 0 {
            return Err(StartRefusal::InvalidListenAddress);
        }
        let fence = plan_fence(input.host_target, input.fence_required, input.seatbelt_profile.as_deref())?;
        Ok(StartCommand {
            host_target: input.host_target,
            fence_required: input.fence_required,
            hostname: input.hostname,
            port: input.port,
            password: input.password,
            fence,
            credentials: input.credentials,
            launch: None,
        })
    }

    /// The secret values this command carries.
    pub(crate) fn secrets(&self) -> impl Iterator<Item = &Redacted<String>> {
        let passes = self.launch.iter().flat_map(|launch| passes(&launch.connector_ways));
        std::iter::once(&self.password).chain(self.credentials.secrets()).chain(passes)
    }

    /// Attaches the launch documents. A Seatbelt fence needs a fence runtime; any other engine
    /// must not carry one.
    pub fn with_launch(mut self, launch: EngineLaunch) -> Result<StartCommand, StartRefusal> {
        let seatbelt = matches!(self.fence, Some(ProcessFence::Seatbelt { .. }));
        match (seatbelt, launch.fence_runtime.is_some()) {
            (true, false) => return Err(StartRefusal::FenceRuntimeMissing),
            (false, true) => return Err(StartRefusal::FenceRuntimeWithoutSeatbelt),
            _ => {}
        }
        self.launch = Some(launch);
        Ok(self)
    }

    pub fn fence(&self) -> Option<&ProcessFence> {
        self.fence.as_ref()
    }

    pub fn launch(&self) -> Option<&EngineLaunch> {
        self.launch.as_ref()
    }

    fn check_fence(&self) -> Result<(), StartRefusal> {
        let profile = match &self.fence {
            Some(ProcessFence::Seatbelt { profile }) => Some(profile.as_str()),
            _ => None,
        };
        let planned = plan_fence(self.host_target, self.fence_required, profile)?;
        if planned.as_ref() == self.fence.as_ref() { Ok(()) } else { Err(StartRefusal::SeatbeltProfileMissing) }
    }

    pub fn encode(&self, mux: &mut PipeMultiplexer) -> Result<PipeFrame, WireError> {
        self.check_fence()?;
        let runtime = self.launch.as_ref().and_then(|launch| launch.fence_runtime.as_ref());
        let fence = match &self.fence {
            Some(ProcessFence::Seatbelt { profile }) => Some(SeatbeltFenceWire {
                kind: "seatbelt",
                profile,
                addon_path: runtime.map(FenceRuntime::addon_path),
                original_proxy_environment: runtime.map(FenceRuntime::original_proxy_environment),
            }),
            Some(ProcessFence::JobObject) | None => None,
        };
        let body = StartBody {
            message_type: ControlType::Start,
            hostname: &self.hostname,
            port: self.port,
            password: &self.password,
            fence,
            bootstrap: self.launch.as_ref().map(|launch| &launch.bootstrap),
            package_manager_environment: self.launch.as_ref().map(|launch| &launch.package_manager_environment),
            connector_ways: self.launch.as_ref().map(|launch| &launch.connector_ways).filter(|ways| !ways.is_empty()),
            credentials: &self.credentials,
        };
        Ok(mux.notify(kind::START, &body)?)
    }
}

/// Who may receive one credential (`CodePuppyCredentialEntry.use`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CredentialUse {
    Inline,
    Package { key: String },
    Connector { server: String },
}

/// One credential, keyed by the resolved absolute path its `{file:}` references use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialRefEntry {
    key: String,
    value: Redacted<String>,
    usage: CredentialUse,
}

impl CredentialRefEntry {
    /// The key must be an absolute normalised path; package and connector uses name their
    /// receiver.
    pub fn new(key: impl Into<String>, value: Redacted<String>, usage: CredentialUse) -> Result<Self, WireError> {
        let key = key.into();
        CanonicalDirectory::new(key.clone()).map_err(|_| WireError::InvalidField("credential key"))?;
        let named = match &usage {
            CredentialUse::Inline => true,
            CredentialUse::Package { key: receiver } | CredentialUse::Connector { server: receiver } => {
                !receiver.is_empty()
            }
        };
        if !named {
            return Err(WireError::InvalidField("credential use"));
        }
        Ok(Self { key, value, usage })
    }

    pub fn key(&self) -> &str {
        &self.key
    }
}

/// The whole credential table handed to the engine (`{}` is valid).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CredentialsTable {
    entries: Vec<CredentialRefEntry>,
}

impl CredentialsTable {
    /// Two entries for one key are refused.
    pub fn new(entries: Vec<CredentialRefEntry>) -> Result<Self, WireError> {
        let mut seen = BTreeSet::new();
        if !entries.iter().all(|entry| seen.insert(entry.key.clone())) {
            return Err(WireError::InvalidField("duplicate credential key"));
        }
        Ok(Self { entries })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Tells this table from every other one without telling a value.
    pub fn digest(&self) -> Sha256Digest {
        let mut digest = Sha256Hasher::new();
        for CredentialRefEntry { key, value, usage } in &self.entries {
            let usage = format!("{usage:?}");
            // Of equal length each, so that no two tables read the same.
            for part in [key.as_str(), value.expose_secret(), usage.as_str()] {
                digest.update(Sha256Digest::hash_bytes(part.as_bytes()).as_bytes());
            }
        }
        digest.finalize()
    }

    /// The secret values, for keeping them out of what is retained or shown.
    pub(crate) fn secrets(&self) -> impl Iterator<Item = &Redacted<String>> {
        self.entries.iter().map(|entry| &entry.value)
    }
}

#[derive(Serialize)]
struct CredentialWire<'a> {
    value: &'a Redacted<String>,
    #[serde(rename = "use")]
    usage: &'a CredentialUse,
}

impl Serialize for CredentialsTable {
    /// The `CodePuppyCredentials` record form: `{ "<key>": { value, use } }`.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.entries.len()))?;
        for entry in &self.entries {
            map.serialize_entry(&entry.key, &CredentialWire { value: &entry.value, usage: &entry.usage })?;
        }
        map.end()
    }
}

/// A credential table pushed after a renewal; `revision` orders pushes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialsSnapshot {
    pub revision: u64,
    pub credentials: CredentialsTable,
}

/// The proxy the user has set up, for what leaves the fence (`originalProxyEnvironment` of
/// `execution-host.ts`). The fenced engine and everything else in its fence never hear of it: they leave
/// through the desktop's own policy proxy, and the port of this one is shut for them. Without a fence no
/// engine is given one of these, and the user's own proxy settings stay in force.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EgressProxyEnv {
    /// `None` for a user without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    proxy_url: Option<Redacted<String>>,
    bypass: Vec<String>,
}

impl EgressProxyEnv {
    pub fn new(proxy_url: Redacted<String>, bypass: Vec<String>) -> Result<Self, WireError> {
        let url = proxy_url.expose_secret();
        if url.is_empty() || url.chars().any(char::is_whitespace) {
            return Err(WireError::InvalidField("proxy url"));
        }
        if bypass.iter().any(|host| host.is_empty() || host.chars().any(char::is_whitespace)) {
            return Err(WireError::InvalidField("proxy bypass"));
        }
        Ok(Self { proxy_url: Some(proxy_url), bypass })
    }

    pub(crate) fn secrets(&self) -> impl Iterator<Item = &Redacted<String>> {
        self.proxy_url.iter()
    }
}

/// The `credentials` push of `sidecar-credentials.ts`: `{ type, revision, credentials }`.
#[derive(Serialize)]
struct CredentialsPushBody<'a> {
    #[serde(rename = "type")]
    message_type: ControlType,
    revision: u64,
    credentials: &'a CredentialsTable,
}

/// `{ "type": "stop" }` (`SidecarStopCommand`). The host keeps its own stop deadline; the
/// command carries no other member.
#[derive(Serialize)]
struct StopBody {
    #[serde(rename = "type")]
    message_type: ControlType,
}

/// Outcome of a workspace write probe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WriteProbeOutcome {
    Writable,
    Denied,
    Unknown,
}

/// Reply to a [`WorkspaceWriteProbe`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceWriteProbeReply {
    pub outcome: WriteProbeOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// What the host tells an engine without waiting for an answer to that very message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostNotice {
    /// Answered by a [`FenceRevisionAnswer`] that names the revision.
    FenceRevision(FenceRevision),
    /// A credential table pushed after a renewal; the revision must be positive.
    Credentials(CredentialsSnapshot),
    /// Holds for what leaves the fence from here on.
    EgressProxy(EgressProxyEnv),
    /// All the ways to connectors on this computer there are from here on, each time with a higher revision.
    ConnectorWays {
        revision: u64,
        ways: ConnectorWays,
    },
    /// The host knows this engine from here on, under the generation of the pipe.
    NetworkAttached,
    /// What became of a connection nobody had allowed, for the assistant to read.
    Egress(EgressNotice),
    /// See [`EngineReload`].
    Reload(EngineReload),
    PackageLanguageOpen(PackageLanguageOpen),
    /// What became of a connection of a connector that starts.
    EgressEvidence(EgressEvidence),
    Document(DocumentNotice),
    /// Nobody waits any more for the answer to the request of this id about a connector.
    ConnectorGivenUp {
        request: u64,
    },
    /// Answered by a [`SidecarInbound::CloudRunAdmitted`] that names it.
    CloudRunReady(CloudRunReady),
    /// Close the engine and exit.
    Stop,
}

impl HostNotice {
    pub fn encode(&self, mux: &mut PipeMultiplexer) -> Result<PipeFrame, WireError> {
        Ok(match self {
            Self::FenceRevision(revision) => mux.notify(kind::FENCE_REVISION, &revision.body()?)?,
            Self::Credentials(snapshot) => {
                if !execution::is_revision(snapshot.revision) {
                    return Err(WireError::InvalidField("credentials revision"));
                }
                let body = CredentialsPushBody {
                    message_type: ControlType::Credentials,
                    revision: snapshot.revision,
                    credentials: &snapshot.credentials,
                };
                mux.notify(kind::CREDENTIALS_SNAPSHOT, &body)?
            }
            Self::EgressProxy(body) => mux.notify(kind::EGRESS_PROXY, body)?,
            Self::ConnectorWays { revision, ways } => {
                #[derive(Serialize)]
                struct Ways<'a> {
                    revision: u64,
                    bindings: &'a ConnectorWays,
                }
                mux.notify(kind::CONNECTOR_WAYS, &Ways { revision: *revision, bindings: ways })?
            }
            Self::NetworkAttached => {
                let generation = mux.generation().ok_or(LedgerError::NoGeneration)?.get();
                let message = NetworkAttachedMessage { message_type: kind::NETWORK_ATTACHED, generation };
                mux.notify(kind::NETWORK_ATTACHED, &Whole { message })?
            }
            Self::Egress(notice) => mux.notify(kind::NETWORK_NOTICE, &EgressNoticeMessage::from(notice))?,
            Self::Reload(reload) => mux.notify(kind::RELOAD_REQUEST, &Whole { message: reload.message() })?,
            Self::PackageLanguageOpen(open) => mux.notify(kind::PACKAGE_LSP_OPEN, &open.body())?,
            Self::EgressEvidence(evidence) => {
                let generation = mux.generation().ok_or(LedgerError::NoGeneration)?;
                mux.notify(kind::EGRESS_EVIDENCE, &evidence.body(generation))?
            }
            Self::Document(notice) => {
                let generation = mux.generation().ok_or(LedgerError::NoGeneration)?;
                mux.notify(notice.kind(), &notice.body(generation))?
            }
            Self::ConnectorGivenUp { request } => {
                #[derive(Serialize)]
                struct GivenUp {
                    #[serde(rename = "type")]
                    message_type: &'static str,
                    id: u64,
                }
                mux.notify(kind::CONNECTOR_ABORT, &GivenUp { message_type: kind::CONNECTOR_ABORT, id: *request })?
            }
            Self::CloudRunReady(run) => {
                mux.notify(kind::CLOUD_RUN_READY, &CloudRunReadyBody { message_type: kind::CLOUD_RUN_READY, run })?
            }
            Self::Stop => mux.notify(kind::STOP, &StopBody { message_type: ControlType::Stop })?,
        })
    }
}

// ── Family 1: sidecar → host ────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarReady {
    pub listen_url: ServerEndpoint,
    pub engine_version: String,
    pub runtime: EngineRuntime,
}

/// What a running engine says it runs in and is, from the inside.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineRuntime {
    /// The version of its Node.
    pub node: String,
    /// The program of its process.
    pub program: PathBuf,
    /// Which build of a packaged engine it is.
    pub build: Option<EngineBuild>,
}

/// One build of the packaged engine, and through what it asks models.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineBuild {
    pub build_id: String,
    pub sdk_mode: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineHeartbeat {
    pub monotonic_ms: u64,
    pub active_turns: u32,
    /// The plugins it would not run in some folder, as it is now.
    #[serde(default, deserialize_with = "readable")]
    pub refusals: Vec<PluginRefusal>,
    /// The published list of packages it goes by, as it was told last; `None` where it can read none.
    #[serde(default, deserialize_with = "counted")]
    pub revision: Option<u64>,
}

/// A plugin the engine did not run in `directory`, and why (`RuntimePluginRefusal` of
/// `packages/schema/src/codepuppy-runtime-plugins.ts`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginRefusal {
    pub package_id: PackageId,
    pub scope_key: String,
    pub entry_id: String,
    /// The folder by the engine's name for it.
    pub directory: String,
    pub code: HostCodeError,
}

/// What can be read of a list. A sign of life is one whatever else it brings.
fn readable<'de, D: Deserializer<'de>, T: DeserializeOwned>(from: D) -> Result<Vec<T>, D::Error> {
    let all = match Value::deserialize(from)? {
        Value::Array(all) => all,
        _ => Vec::new(),
    };
    Ok(all.into_iter().filter_map(|one| serde_json::from_value(one).ok()).collect())
}

fn counted<'de, D: Deserializer<'de>>(from: D) -> Result<Option<u64>, D::Error> {
    Ok(Value::deserialize(from)?.as_u64())
}

/// Whether what a step's tools rest on still held from an earlier step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionCache {
    Hit,
    /// Something had changed, and it was put together again.
    Miss,
    /// The policy's rules were not in place; the tools were judged for this step alone.
    Bypass,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionOutcome {
    Ok,
    Cancelled,
    Failed,
}

/// `engine.permission.v1` (`packages/util/src/codepuppy-permission-timing.ts`): how long the engine took, by
/// its own clock, to put together which tools the model may see and use in one model step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionStep {
    /// The envelope's.
    pub request_id: u64,
    pub step_id: String,
    pub duration_us: u64,
    pub cache: PermissionCache,
    pub outcome: PermissionOutcome,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionStepBody {
    step_id: String,
    duration_us: u64,
    cache_result: PermissionCache,
    outcome: PermissionOutcome,
}

/// Longest name of a step that is taken; the engine's are message ids.
const MAX_STEP_ID: usize = 128;

impl PermissionStepBody {
    /// A step id is a bare name: no text, path or anything else someone wrote.
    fn check(self, request_id: u64) -> Result<PermissionStep, WireError> {
        let Self { step_id, duration_us, cache_result: cache, outcome } = self;
        let bare = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
        if step_id.is_empty() || step_id.len() > MAX_STEP_ID || !step_id.bytes().all(bare) {
            return Err(WireError::InvalidField("stepId"));
        }
        Ok(PermissionStep { request_id, step_id, duration_us, cache, outcome })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceWriteProbe {
    pub directory: CanonicalDirectory,
    pub target_path: String,
}

/// The engine could not start. The message is scrubbed of credentials when decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FatalStartupError {
    pub code: String,
    pub message: String,
}

#[derive(Deserialize)]
struct FatalStartupBody {
    code: String,
    message: String,
}

// ── Family 2: `codepuppy.*` integer-id messages ─────────────────────────────────────────────

/// The digest a host-code attempt is bound to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum HostCodeDigest {
    Pinned {
        #[serde(rename = "runtimeDigest", with = "sha256_prefixed")]
        runtime_digest: Sha256Digest,
    },
    Observed {
        #[serde(rename = "entryDigest", with = "sha256_prefixed")]
        entry_digest: Sha256Digest,
    },
}

/// The string correlation id of one host-code request (`requestId`) or of one
/// [`UnfenceRequest`] (`id`), a UUID in practice. A reply echoes it exactly.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HostCodeRequestId(String);

impl HostCodeRequestId {
    /// Longest accepted id, in bytes.
    pub const MAX_BYTES: usize = 128;

    pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        if value.is_empty() {
            return Err(IdError::Empty);
        }
        if value.len() > Self::MAX_BYTES {
            return Err(IdError::TooLong { max: Self::MAX_BYTES });
        }
        if value.chars().any(char::is_control) {
            return Err(IdError::ControlCharacter);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for HostCodeRequestId {
    type Error = IdError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<HostCodeRequestId> for String {
    fn from(value: HostCodeRequestId) -> Self {
        value.0
    }
}

impl fmt::Debug for HostCodeRequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HostCodeRequestId({:?})", self.0)
    }
}

/// `HostCodeBeginRequest` without its `type`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCodeBeginRequest {
    pub request_id: HostCodeRequestId,
    pub package_id: PackageId,
    pub scope_key: String,
    pub entry_id: String,
    pub directory: CanonicalDirectory,
    pub digest: HostCodeDigest,
}

/// Why a host-code attempt was not admitted (`HostCodeError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostCodeError {
    UnknownPreview,
    SourceChanged,
    ProjectChanged,
    RevisionChanged,
    ConsentRequired,
    ManagedInstallRequired,
    PolicyDenied,
    ProjectUntrusted,
    IntegrityMismatch,
    AbiIncompatible,
    PathEscape,
    ReservedId,
    Quarantined,
    RuntimeUnavailable,
    TransactionFailed,
}

impl HostCodeError {
    /// Whether the package is held back: the user did not agree to it, or its code broke. That the host knows by itself;
    /// anything else keeps an engine from code that may run.
    pub const fn is_held(self) -> bool {
        matches!(self, Self::ConsentRequired | Self::ProjectUntrusted | Self::Quarantined)
    }
}

/// Reply to a [`HostCodeBeginRequest`]: admitted with an attempt id, or refused with a reason.
/// On the wire it is the `result` of `HostCodeBeginReply`: `{ ok: true, attemptId }` or
/// `{ ok: false, code }`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostCodeBeginReply {
    Admitted(HostCodeAttemptId),
    Refused(HostCodeError),
}

#[derive(Serialize)]
#[serde(untagged)]
enum HostCodeBeginResultWire<'a> {
    Admitted {
        ok: bool,
        #[serde(rename = "attemptId")]
        attempt_id: &'a HostCodeAttemptId,
    },
    Refused {
        ok: bool,
        code: HostCodeError,
    },
}

impl HostCodeBeginReply {
    pub fn admitted(attempt_id: HostCodeAttemptId) -> Self {
        Self::Admitted(attempt_id)
    }

    pub fn refused(reason: HostCodeError) -> Self {
        Self::Refused(reason)
    }

    pub fn attempt_id(&self) -> Option<&HostCodeAttemptId> {
        match self {
            Self::Admitted(attempt_id) => Some(attempt_id),
            Self::Refused(_) => None,
        }
    }

    pub fn reason(&self) -> Option<HostCodeError> {
        match self {
            Self::Admitted(_) => None,
            Self::Refused(reason) => Some(*reason),
        }
    }

    fn result(&self) -> HostCodeBeginResultWire<'_> {
        match self {
            Self::Admitted(attempt_id) => HostCodeBeginResultWire::Admitted { ok: true, attempt_id },
            Self::Refused(code) => HostCodeBeginResultWire::Refused { ok: false, code: *code },
        }
    }
}

/// Why a host-code load failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HostCodeLoadFailure {
    LoadFailed,
    ReservedId,
}

/// The outcome a host-code attempt reports (`HostCodeOutcome`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "phase", rename_all = "kebab-case")]
pub enum HostCodeOutcome {
    SetupComplete,
    LoadFailed {
        reason: HostCodeLoadFailure,
        #[serde(default)]
        detail: Option<String>,
    },
}

/// `HostCodeSettle` without its `type`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCodeSettleRequest {
    pub request_id: HostCodeRequestId,
    pub attempt_id: HostCodeAttemptId,
    #[serde(flatten)]
    pub outcome: HostCodeOutcome,
}

/// Reply to a [`HostCodeSettleRequest`]: `ok` is whether the outcome was recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostCodeSettleReply {
    pub ok: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct HubViewRequest {
    pub directory: String,
    #[serde(rename = "sessionID", default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
}

/// Installation scope of a hub row; absent for a catalog row that is not installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HubRowScope {
    Global,
    Project,
}

/// State word of a hub row (§2.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HubStateWord {
    NotInstalled,
    Installed,
    ReloadPending,
    Available,
}

/// Machine reason of a hub row's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HubReasonCode {
    Disabled,
    ReloadWaiting,
    ReloadFailed,
    NotLoaded,
    CloudConnection,
    CloudTools,
    CloudPolicy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HubStateReason {
    pub code: HubReasonCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubViewRow {
    pub id: String,
    pub scope: Option<HubRowScope>,
    pub name: String,
    pub kind: String,
    pub display_name: String,
    pub description: String,
    pub installed: bool,
    pub enabled: bool,
    pub state: HubStateWord,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_reason: Option<HubStateReason>,
    /// `none`, `secret:<VAR,…>` or `platform-login`: variable names only, never values.
    pub authorization: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HubView {
    pub directory: String,
    pub rows: Vec<HubViewRow>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum HubViewReply {
    View { view: HubView },
    Failed { error: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubStatusRequest {
    pub directory: String,
    #[serde(default)]
    pub package_id: Option<String>,
    /// Which kind of component to report on, every kind when absent. On the pipe `kind` is the
    /// envelope's and names the message, so the bridge sends the message's own as `filterKind`.
    #[serde(default, rename = "filterKind")]
    pub kind: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StatusObservation {
    Current,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubStatusItem {
    pub package_id: String,
    pub scope_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub state: String,
    pub actions: Vec<String>,
    pub operation: String,
    pub observation: StatusObservation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum HubStatusReply {
    Items { items: Vec<HubStatusItem> },
    Failed { error: String },
}

/// Where an install card installs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstallSubjectScope {
    AllProjects,
    ThisProject,
}

/// One file of the user's own plugin draft.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftFile {
    pub path: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedPluginDraft {
    pub search_id: String,
    pub name: String,
    pub description: String,
    pub files: Vec<DraftFile>,
}

/// What an install card asks about: a catalog or source reference, or the user's own draft.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum InstallSubjectRef {
    Reference(String),
    Created(CreatedDraftRef),
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CreatedDraftRef {
    Created { draft: CreatedPluginDraft },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct HubInstallSubjectRequest {
    #[serde(rename = "ref")]
    pub subject: InstallSubjectRef,
    #[serde(default)]
    pub scope: Option<InstallSubjectScope>,
    #[serde(default)]
    pub directory: Option<String>,
    /// What the assistant says of its connector. The catalog knows that of its packages itself.
    #[serde(default)]
    pub connector: Option<ConnectorDeclaration>,
}

/// The package `id` names, whose connector needs what `connector` says.
fn listed<'a>(id: &'a str, connector: Option<&ConnectorDeclaration>) -> AskedInstall<'a> {
    AskedInstall::Listed { id, needs: connector.map(ConnectorDeclaration::members).unwrap_or_default() }
}

/// The same for what the assistant made as `draft` says.
fn made<'a>(draft: &'a CreatedPluginDraft, connector: Option<&ConnectorDeclaration>) -> AskedInstall<'a> {
    let files = draft.files.iter().map(|file| (file.path.clone(), file.text.clone()));
    let made = Draft {
        name: draft.name.clone(),
        description: draft.description.clone(),
        files: files.collect(),
        needs: connector.map(ConnectorDeclaration::members).unwrap_or_default(),
    };
    AskedInstall::Made { search: &draft.search_id, draft: made }
}

impl HubInstallSubjectRequest {
    /// What a call with `input` is about, of the tool that installs or of the one that makes a plugin.
    pub(crate) fn of_call(input: &Value) -> Option<Self> {
        let text = |field: &str| input.get(field).and_then(Value::as_str);
        let subject = if let Some(id) = text("id") {
            InstallSubjectRef::Reference(id.to_owned())
        } else {
            let draft = CreatedPluginDraft::deserialize(input).ok()?;
            InstallSubjectRef::Created(CreatedDraftRef::Created { draft })
        };
        let scope = match text("scope") {
            Some("this-project") => InstallSubjectScope::ThisProject,
            _ => InstallSubjectScope::AllProjects,
        };
        let connector = ConnectorDeclaration::of_call(input);
        Some(Self { subject, scope: Some(scope), directory: None, connector })
    }

    pub fn asked(&self) -> AskedInstall<'_> {
        match &self.subject {
            InstallSubjectRef::Reference(id) => listed(id, self.connector.as_ref()),
            InstallSubjectRef::Created(CreatedDraftRef::Created { draft }) => made(draft, self.connector.as_ref()),
        }
    }

    /// The folder of the project it is for; `None` for all of them, and where nobody knows which folder that is.
    pub fn project(&self) -> Option<CanonicalDirectory> {
        let folder = self.directory.as_ref().filter(|_| self.scope == Some(InstallSubjectScope::ThisProject));
        folder.and_then(|folder| CanonicalDirectory::new(folder.clone()).ok())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum InstallSubjectFailure {
    #[serde(rename = "unknown_entry")]
    UnknownEntry,
    #[serde(rename = "unavailable")]
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DirectoryAccess {
    Read,
    Write,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryAccessTarget {
    pub absolute: String,
    pub directory: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct WriteScopeRequest {
    pub access: DirectoryAccess,
    pub targets: Vec<DirectoryAccessTarget>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WriteScopeOutcome {
    Fixed,
    Writable,
    NeedsApproval,
    Ineligible,
    /// The system does not let this user write there, so nothing they allow opens it.
    NoRight,
    Protected,
    NoFence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WriteApprovalKind {
    Directory,
    NewPath,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteScopeTarget {
    pub absolute: String,
    pub outcome: WriteScopeOutcome,
    pub real_directory: String,
    pub kind: WriteApprovalKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum WriteScopeUnavailable {
    #[serde(rename = "unavailable")]
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum WriteScopeResult {
    Resolved { revision: u64, targets: Vec<WriteScopeTarget> },
    Failed { error: WriteScopeUnavailable },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WriteScopeReply {
    pub result: WriteScopeResult,
}

/// Cloud readiness (`CloudAccessStateV1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloudAccessState {
    Ready,
    Recovering,
    LoggedOut,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CloudAccessReply {
    pub state: CloudAccessState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// Native cloud tools main executes (`CloudCallTool`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudCallTool {
    CloudWebSearch,
    CloudWebFetch,
    CloudVision,
    CloudImageGenerate,
    CloudVideoUnderstand,
    CloudDecide,
    CloudAccountStatus,
    CloudDispatch,
    CloudStatus,
    CloudCancel,
}

impl CloudCallTool {
    /// Whether the engine waits for minutes for what the tool makes. It gives up what only asks how something is, or has
    /// it begin or end, within half a minute (`BRIDGE_TIMEOUT_MS` of `packages/ext/src/cloud-tools.ts`).
    pub const fn takes_minutes(self) -> bool {
        match self {
            Self::CloudWebSearch
            | Self::CloudWebFetch
            | Self::CloudVision
            | Self::CloudImageGenerate
            | Self::CloudVideoUnderstand
            | Self::CloudDecide => true,
            Self::CloudAccountStatus | Self::CloudDispatch | Self::CloudStatus | Self::CloudCancel => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CloudCallContext {
    pub directory: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    pub agent: String,
    #[serde(rename = "callID")]
    pub call_id: String,
    #[serde(rename = "messageID")]
    pub message_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CloudCallRequest {
    pub call: CloudCallContext,
    pub tool: CloudCallTool,
    pub input: JsonDocument,
}

/// The files of a cloud task a chat ordered are on this computer (`CloudRunReady`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRunReady {
    /// The folder of the chat, as the engine calls it.
    pub directory: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    pub run_id: String,
    /// Where the files are.
    pub dir: String,
    /// Each of them, from there on.
    pub files: Vec<String>,
}

#[derive(Serialize)]
struct CloudRunReadyBody<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    run: &'a CloudRunReady,
}

/// What an engine says to a [`CloudRunReady`] (`CloudRunAdmission`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRunAdmission {
    pub directory: String,
    pub run_id: String,
    pub status: CloudRunStanding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloudRunStanding {
    /// The chat goes on with it, now or when it is free.
    Admitted,
    /// The chat is gone.
    Missing,
    /// The engine does not work in that folder, or could not say.
    Elsewhere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudFailureNext {
    CodepuppyAccess,
    CloudAccountStatus,
    None,
}

/// Whether the cloud ran and charged a failed tool call (`codepuppy-cloud` decision, I-46).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloudCallCertainty {
    NotRun,
    ChargedUnsaved,
    RanResultLost,
    OutcomeUnknown,
}

/// A cloud tool failure as the platform returned it (`CloudToolFailureV1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CloudToolFailure {
    ok: bool,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub certainty: Option<CloudCallCertainty>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowance: Option<JsonDocument>,
    pub next: CloudFailureNext,
}

impl CloudToolFailure {
    pub fn new(code: impl Into<String>, message: impl Into<String>, next: CloudFailureNext) -> Self {
        Self {
            ok: false,
            code: code.into(),
            message: message.into(),
            certainty: None,
            retryable: None,
            request_id: None,
            allowance: None,
            next,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum CloudCallReply {
    Succeeded {
        ok: bool,
        output: JsonDocument,
    },
    Failed {
        ok: bool,
        failure: CloudToolFailure,
        #[serde(skip_serializing_if = "Option::is_none")]
        status: Option<u16>,
    },
}

impl CloudCallReply {
    pub fn succeeded(output: JsonDocument) -> Self {
        Self::Succeeded { ok: true, output }
    }

    pub fn failed(failure: CloudToolFailure, status: Option<u16>) -> Self {
        Self::Failed { ok: false, failure, status }
    }
}

/// Kind of a native file source (`NativeFileKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeFileKind {
    Skill,
    Agent,
    Command,
    Mcp,
    Plugin,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeFileSource {
    pub file: String,
    pub kind: NativeFileKind,
    pub entry: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub target: Option<String>,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesiredState {
    Enabled,
    Disabled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeFileState {
    pub file: String,
    pub kind: NativeFileKind,
    pub entry: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub target: Option<String>,
    pub desired_state: DesiredState,
    pub removed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum SyncOperation {
    Sync,
}

/// `syncNativeSources`: the native file sources ext found in this Location's generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeFileSync {
    pub directory: String,
    pub sources: Vec<NativeFileSource>,
}

#[derive(Deserialize)]
struct NativeFileSyncBody {
    operation: SyncOperation,
    directory: String,
    sources: Vec<NativeFileSource>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeFileSyncFailure {
    WriteFailed,
    Unavailable,
}

/// Reply to a [`NativeFileSync`]: the binding states, or why they could not be recorded. On
/// the wire this body has no `type` member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeFileSyncReply {
    Recorded { states: Vec<NativeFileState> },
    Failed { code: NativeFileSyncFailure, message: String },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeFileSyncReplyWire {
    id: u64,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    states: Option<Vec<NativeFileState>>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    code: Option<NativeFileSyncFailure>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    message: Option<String>,
}

impl NativeFileSyncReply {
    fn to_wire(&self, id: u64) -> NativeFileSyncReplyWire {
        match self {
            Self::Recorded { states } => {
                NativeFileSyncReplyWire { id, ok: true, states: Some(states.clone()), code: None, message: None }
            }
            Self::Failed { code, message } => NativeFileSyncReplyWire {
                id,
                ok: false,
                states: None,
                code: Some(*code),
                message: Some(message.clone()),
            },
        }
    }

    /// Decodes the untyped reply object `{ id, ok, states }` / `{ id, ok: false, code, message }`
    /// and returns its id with the reply. Any other member, or a mix of both shapes, is refused.
    pub fn decode(body: &[u8]) -> Result<(u64, NativeFileSyncReply), WireError> {
        let wire: NativeFileSyncReplyWire =
            serde_json::from_slice(body).map_err(|_| malformed(kind::PACKAGE_SOURCE_REPLY))?;
        let reply = match wire {
            NativeFileSyncReplyWire { ok: true, states: Some(states), code: None, message: None, .. } => {
                NativeFileSyncReply::Recorded { states }
            }
            NativeFileSyncReplyWire { ok: false, states: None, code: Some(code), message: Some(message), .. } => {
                NativeFileSyncReply::Failed { code, message }
            }
            _ => return Err(malformed(kind::PACKAGE_SOURCE_REPLY)),
        };
        Ok((wire.id, reply))
    }
}

/// One unattended session in the live list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UnattendedSession {
    #[serde(rename = "sessionID")]
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(rename = "promptID")]
    pub prompt_id: String,
}

/// The full unattended list main pushes; only an ack of this exact `(seq, nonce)` counts for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnattendedLive {
    pub seq: u64,
    pub nonce: String,
    pub sessions: Vec<UnattendedSession>,
}

#[derive(Serialize)]
struct UnattendedLiveBody<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    seq: u64,
    nonce: &'a str,
    sessions: &'a [UnattendedSession],
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct UnattendedAck {
    pub seq: u64,
    pub nonce: String,
}

/// The folder an engine has opened, by the engine's own name for it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct FolderReady {
    pub directory: String,
}

/// Why an unattended ack was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum UnattendedAckError {
    #[error("no unattended list has been published")]
    NothingPublished,
    #[error("the ack is for list {acked}, but the newest that was published is {newest}")]
    Unknown { acked: u64, newest: u64 },
    #[error("the ack nonce does not match the list it names")]
    NonceMismatch,
    #[error("nobody waits for an ack of list {acked}")]
    Settled { acked: u64 },
}

/// Correlates the unattended lists main publishes with the acks ext returns. Each list waits for its
/// own ack, whatever was published after it (`codepuppy-unattended.ts`): ext answers them in turn, so
/// the ack of one may arrive once the next is on its way.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnattendedLedger {
    /// The newest list that was published; lists count from 1.
    newest: u64,
    /// The nonce of every list that still waits for its ack.
    pending: BTreeMap<u64, String>,
}

impl UnattendedLedger {
    /// Publishes the next list under `nonce`, minted fresh by the caller for every list.
    pub fn publish(
        &mut self,
        mux: &mut PipeMultiplexer,
        nonce: String,
        sessions: Vec<UnattendedSession>,
    ) -> Result<(UnattendedLive, PipeFrame), WireError> {
        if nonce.is_empty() {
            return Err(WireError::InvalidField("unattended nonce"));
        }
        let seq = self.newest.saturating_add(1);
        let body = UnattendedLiveBody { message_type: kind::UNATTENDED_LIVE, seq, nonce: &nonce, sessions: &sessions };
        let frame = mux.notify(kind::UNATTENDED_LIVE, &body)?;
        self.newest = seq;
        self.pending.insert(seq, nonce.clone());
        Ok((UnattendedLive { seq, nonce, sessions }, frame))
    }

    /// Settles the list `ack` names.
    pub fn accept_ack(&mut self, ack: &UnattendedAck) -> Result<(), UnattendedAckError> {
        if self.newest == 0 {
            return Err(UnattendedAckError::NothingPublished);
        }
        if ack.seq > self.newest {
            return Err(UnattendedAckError::Unknown { acked: ack.seq, newest: self.newest });
        }
        match self.pending.get(&ack.seq) {
            None => Err(UnattendedAckError::Settled { acked: ack.seq }),
            Some(nonce) if *nonce != ack.nonce => Err(UnattendedAckError::NonceMismatch),
            Some(_) => {
                self.pending.remove(&ack.seq);
                Ok(())
            }
        }
    }

    /// Whether list `seq` still waits for its ack.
    pub fn is_pending(&self, seq: u64) -> bool {
        self.pending.contains_key(&seq)
    }

    /// Nobody waits for the ack of list `seq` any more.
    pub fn forget(&mut self, seq: u64) {
        self.pending.remove(&seq);
    }
}

// ── Opaque JSON documents ───────────────────────────────────────────────────────────────────

/// A JSON document whose shape belongs to another owner (a tool's input or output). It is
/// carried verbatim and only exposed as text.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JsonDocument(Value);

impl JsonDocument {
    pub fn from_json_text(text: &str) -> Result<Self, WireError> {
        serde_json::from_str(text).map(Self).map_err(|_| WireError::InvalidField("json document"))
    }

    pub fn to_json_text(&self) -> String {
        self.0.to_string()
    }

    /// Reads it as what its owner says it is.
    pub fn read_as<T: DeserializeOwned>(&self) -> Option<T> {
        T::deserialize(&self.0).ok()
    }

    pub(crate) fn of(value: &Value) -> Self {
        Self(value.clone())
    }
}

impl fmt::Debug for JsonDocument {
    /// Tool inputs and outputs may carry user data and are not printed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JsonDocument(..)")
    }
}

// ── Inbound decoding ────────────────────────────────────────────────────────────────────────

/// Sidecar requests the host answers; the method fixes which reply is accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RequestMethod {
    WriteProbe,
    HostCodeBegin,
    HostCodeSettle,
    HubView,
    HubStatus,
    HubInstallSubject,
    HubRequest,
    HubDiagnostics,
    SourcesSearch,
    PackageAuthorization,
    WriteScope,
    PackageManager,
    CloudAccess,
    CloudCall,
    PackageSource,
    ConnectorLaunch,
    PinnedFile,
    Document,
    Credentials,
    Unfence,
    NetworkActivity,
    ToolPolicyWrite,
    HubInstall,
    SkillConsent,
    VideoUnderstand,
}

/// A message from the sidecar, typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidecarInbound {
    Ready(SidecarReady),
    Heartbeat(EngineHeartbeat),
    WriteProbe(WorkspaceWriteProbe),
    FatalStartup(FatalStartupError),
    HostCodeBegin(HostCodeBeginRequest),
    HostCodeSettle(HostCodeSettleRequest),
    HubView(HubViewRequest),
    HubStatus(HubStatusRequest),
    HubInstallSubject(HubInstallSubjectRequest),
    /// What became of an install a tool asked for.
    HubRequest(HubRequestQuery),
    HubDiagnostics(HubDiagnosticsRequest),
    SourcesSearch(SourcesSearchRequest),
    PackageAuthorization(PackageAuthorizationRequest),
    WriteScope(WriteScopeRequest),
    PackageManager(PackageManagerControl),
    CloudAccess,
    CloudCall(CloudCallRequest),
    /// Nobody waits any more for the [`Self::CloudCall`] of this frame id.
    CloudCallCancelled {
        request: u64,
    },
    /// Whether a chat goes on with the cloud task the engine was told of.
    CloudRunAdmitted(CloudRunAdmission),
    PackageSource(NativeFileSync),
    UnattendedAck(UnattendedAck),
    ConnectorLaunch(ConnectorLaunchRequest),
    /// Where the start of a connector stands.
    LaunchChanged(Box<LaunchSnapshot>),
    /// A start gave back what it held.
    LaunchEnded {
        holding: LaunchHolding,
        identity: LaunchIdentity,
    },
    PinnedFile(PinnedFileRequest),
    /// Nobody waits any more for the file asked for by the request of this id.
    PinnedFileCancelled {
        request: u64,
    },
    Document(DocumentRequest),
    /// Nobody waits any more for the answer to the [`Self::Document`] of this id.
    DocumentCancelled {
        request: u64,
    },
    /// What became of the office program the engine tried out.
    OfficeTried(Box<OfficeTrialReceipt>),
    /// Whether a chat goes on with the check the engine was told of.
    CheckAdmitted {
        location: DocumentPlace,
        admission: CheckAdmission,
    },
    /// The engine loads its configuration and wants the credentials that count now.
    Credentials,
    /// It got none in time and loaded without.
    CredentialsUnavailable,
    CredentialsPublished(CredentialsPublished),
    Reloaded(ReloadReport),
    FenceRevised(FenceRevisionAnswer),
    /// The engine has opened a folder and works in it: its packages' connectors can be added there.
    FolderReady(FolderReady),
    /// How a language service of a package does.
    LanguageService(LanguageReport),
    Unfence(UnfenceRequest),
    NetworkActivity(NetworkActivityReport),
    ToolPolicyWrite(ToolPolicyWriteRequest),
    HubInstall(Box<HubInstallRequest>),
    SkillConsent(Box<SkillConsentRequest>),
    VideoUnderstand(Box<VideoUnderstandRequest>),
    /// What happened at the connectors.
    Connectors(Box<ConnectorNews>),
}

impl SidecarInbound {
    /// Whether the engine waits for minutes for the answer, as something is fetched, drawn or made for that first. It gives
    /// up every other question within seconds (`packages/ext/src/hub-bridge.ts`).
    pub fn takes_minutes(&self) -> bool {
        match self {
            Self::PinnedFile(_) | Self::Document(_) => true,
            Self::CloudCall(asked) => asked.tool.takes_minutes(),
            Self::ConnectorLaunch(asked) => matches!(asked, ConnectorLaunchRequest::ContainerStart { .. }),
            Self::VideoUnderstand(asked) => {
                matches!(asked.action, VideoAction::Start { .. } | VideoAction::Prepare { .. })
            }
            _ => false,
        }
    }

    /// The method of a message that expects a reply.
    pub fn method(&self) -> Option<RequestMethod> {
        Some(match self {
            Self::WriteProbe(_) => RequestMethod::WriteProbe,
            Self::HostCodeBegin(_) => RequestMethod::HostCodeBegin,
            Self::HostCodeSettle(_) => RequestMethod::HostCodeSettle,
            Self::HubView(_) => RequestMethod::HubView,
            Self::HubStatus(_) => RequestMethod::HubStatus,
            Self::HubInstallSubject(_) => RequestMethod::HubInstallSubject,
            Self::HubRequest(_) => RequestMethod::HubRequest,
            Self::HubDiagnostics(_) => RequestMethod::HubDiagnostics,
            Self::SourcesSearch(_) => RequestMethod::SourcesSearch,
            Self::PackageAuthorization(_) => RequestMethod::PackageAuthorization,
            Self::WriteScope(_) => RequestMethod::WriteScope,
            Self::PackageManager(_) => RequestMethod::PackageManager,
            Self::CloudAccess => RequestMethod::CloudAccess,
            Self::CloudCall(_) => RequestMethod::CloudCall,
            Self::PackageSource(_) => RequestMethod::PackageSource,
            Self::ConnectorLaunch(_) => RequestMethod::ConnectorLaunch,
            Self::PinnedFile(_) => RequestMethod::PinnedFile,
            Self::Document(_) => RequestMethod::Document,
            Self::Credentials => RequestMethod::Credentials,
            Self::Unfence(_) => RequestMethod::Unfence,
            Self::NetworkActivity(_) => RequestMethod::NetworkActivity,
            Self::ToolPolicyWrite(_) => RequestMethod::ToolPolicyWrite,
            Self::HubInstall(_) => RequestMethod::HubInstall,
            Self::SkillConsent(_) => RequestMethod::SkillConsent,
            Self::VideoUnderstand(_) => RequestMethod::VideoUnderstand,
            Self::Ready(_)
            | Self::Heartbeat(_)
            | Self::FatalStartup(_)
            | Self::UnattendedAck(_)
            | Self::LaunchChanged(_)
            | Self::LaunchEnded { .. }
            | Self::PinnedFileCancelled { .. }
            | Self::DocumentCancelled { .. }
            | Self::CloudCallCancelled { .. }
            | Self::OfficeTried(_)
            | Self::CloudRunAdmitted(_)
            | Self::CheckAdmitted { .. }
            | Self::CredentialsUnavailable
            | Self::CredentialsPublished(_)
            | Self::Reloaded(_)
            | Self::FenceRevised(_)
            | Self::FolderReady(_)
            | Self::Connectors(_)
            | Self::LanguageService(_) => return None,
        })
    }
}

/// A decoded sidecar message with its envelope identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedInbound {
    pub generation: EngineGeneration,
    pub request_id: u64,
    pub message: SidecarInbound,
}

#[derive(Deserialize)]
struct Family2Header {
    #[serde(rename = "type", default)]
    message_type: Option<String>,
    id: u64,
}

/// The body of a message that travels whole: the TypeScript message under `message`.
#[derive(Serialize, Deserialize)]
struct Whole<M> {
    message: M,
}

/// A message without an integer id.
#[derive(Deserialize)]
struct TypeHeader {
    #[serde(rename = "type", default)]
    message_type: Option<String>,
}

fn check_type(control: &InboundControl, body_type: Option<String>) -> Result<(), WireError> {
    match body_type {
        Some(body) if body != control.kind => Err(WireError::TypeMismatch { envelope: control.kind.clone(), body }),
        _ => Ok(()),
    }
}

/// Decodes a message that travels whole and has no integer id, after its `type` was checked against the
/// envelope kind.
fn named_whole<M: DeserializeOwned>(control: &InboundControl) -> Result<M, WireError> {
    let Whole { message } = decode_body::<Whole<TypeHeader>>(&control.kind, &control.payload)?;
    let body_type = message.message_type.ok_or_else(|| malformed(&control.kind))?;
    check_type(control, Some(body_type))?;
    Ok(decode_body::<Whole<M>>(&control.kind, &control.payload)?.message)
}

fn check_header(control: &InboundControl, header: Family2Header) -> Result<(), WireError> {
    if header.id != control.request_id {
        return Err(WireError::IdMismatch { envelope: control.request_id, body: header.id });
    }
    check_type(control, header.message_type)
}

/// Checks the TypeScript `id`/`type` members against the envelope and decodes the body.
fn family2<B: DeserializeOwned>(control: &InboundControl) -> Result<B, WireError> {
    check_header(control, decode_body(&control.kind, &control.payload)?)?;
    decode_body(&control.kind, &control.payload)
}

/// [`family2`] for a message that travels whole.
fn whole<B: DeserializeOwned>(control: &InboundControl) -> Result<B, WireError> {
    check_header(control, decode_body::<Whole<Family2Header>>(&control.kind, &control.payload)?.message)?;
    Ok(decode_body::<Whole<B>>(&control.kind, &control.payload)?.message)
}

/// Checks the `type` of a message that has no integer id, and decodes the body.
fn uncorrelated<B: DeserializeOwned>(control: &InboundControl) -> Result<B, WireError> {
    let header: TypeHeader = decode_body(&control.kind, &control.payload)?;
    check_type(control, header.message_type)?;
    decode_body(&control.kind, &control.payload)
}

/// Decodes one inbound control message. Unknown kinds and malformed bodies are typed errors.
pub fn decode_inbound(control: &InboundControl) -> Result<DecodedInbound, WireError> {
    // The envelope was validated when the frame was read; parse again so a hand-built
    // `InboundControl` cannot carry a payload whose header disagrees with its fields.
    let header = ControlEnvelopeHeader::parse(&control.payload)?;
    if header.request_id != control.request_id || header.kind != control.kind {
        return Err(malformed(&control.kind));
    }
    let payload = control.payload.as_slice();
    let kind = control.kind.as_str();
    let message = match kind {
        kind::READY => SidecarInbound::Ready(decode_body(kind, payload)?),
        kind::HEARTBEAT => SidecarInbound::Heartbeat(decode_body(kind, payload)?),
        kind::WRITE_PROBE => SidecarInbound::WriteProbe(decode_body(kind, payload)?),
        kind::FATAL_STARTUP_ERROR => {
            let body: FatalStartupBody = decode_body(kind, payload)?;
            SidecarInbound::FatalStartup(FatalStartupError {
                code: body.code,
                message: scrub_diagnostic_line(&body.message),
            })
        }
        kind::HOST_CODE_BEGIN => SidecarInbound::HostCodeBegin(named_whole(control)?),
        kind::HOST_CODE_SETTLE => {
            let mut request: HostCodeSettleRequest = named_whole(control)?;
            if let HostCodeOutcome::LoadFailed { detail: Some(detail), .. } = &mut request.outcome {
                *detail = scrub_diagnostic_line(detail);
            }
            SidecarInbound::HostCodeSettle(request)
        }
        kind::HUB_VIEW_REQUEST => SidecarInbound::HubView(family2(control)?),
        kind::HUB_STATUS_REQUEST => SidecarInbound::HubStatus(family2(control)?),
        kind::HUB_INSTALL_SUBJECT_REQUEST => SidecarInbound::HubInstallSubject(family2(control)?),
        kind::HUB_REQUEST_REQUEST => SidecarInbound::HubRequest(whole(control)?),
        kind::HUB_DIAGNOSTICS_REQUEST => SidecarInbound::HubDiagnostics(family2(control)?),
        kind::SOURCES_SEARCH_REQUEST => SidecarInbound::SourcesSearch(family2(control)?),
        kind::PACKAGE_AUTHORIZATION_REQUEST => SidecarInbound::PackageAuthorization(family2(control)?),
        kind::WRITE_SCOPE_REQUEST => SidecarInbound::WriteScope(family2(control)?),
        kind::PACKAGE_MANAGER_REQUEST => {
            SidecarInbound::PackageManager(family2::<PackageManagerBody>(control)?.check()?)
        }
        kind::CLOUD_ACCESS_GET => {
            let _: NoBodyIn = family2(control)?;
            SidecarInbound::CloudAccess
        }
        kind::CLOUD_CALL => SidecarInbound::CloudCall(family2(control)?),
        kind::CLOUD_CALL_CANCEL => {
            let _: NoBodyIn = family2(control)?;
            SidecarInbound::CloudCallCancelled { request: control.request_id }
        }
        kind::CLOUD_RUN_ADMISSION => SidecarInbound::CloudRunAdmitted(uncorrelated(control)?),
        kind::PACKAGE_SOURCE => {
            let body: NativeFileSyncBody = family2(control)?;
            let SyncOperation::Sync = body.operation;
            SidecarInbound::PackageSource(NativeFileSync { directory: body.directory, sources: body.sources })
        }
        kind::UNATTENDED_ACK => SidecarInbound::UnattendedAck(uncorrelated(control)?),
        kind::CREDENTIALS_REQUEST => {
            let _: NoBodyIn = family2(control)?;
            SidecarInbound::Credentials
        }
        kind::CREDENTIALS_UNAVAILABLE => {
            let _: NoBodyIn = family2(control)?;
            SidecarInbound::CredentialsUnavailable
        }
        kind::CREDENTIALS_PUBLISHED => SidecarInbound::CredentialsPublished(uncorrelated(control)?),
        kind::RELOAD_REPORT => SidecarInbound::Reloaded(named_whole::<execution::ReloadReportBody>(control)?.into()),
        kind::FENCE_REVISION_ACK => {
            let FenceRevisionAckBody { revision } = uncorrelated(control)?;
            SidecarInbound::FenceRevised(FenceRevisionAnswer { revision, failure: None })
        }
        kind::FENCE_REVISION_FAILED => {
            let FenceRevisionFailedBody { revision, detail } = uncorrelated(control)?;
            let failure = Some(scrub_diagnostic_line(&detail));
            SidecarInbound::FenceRevised(FenceRevisionAnswer { revision, failure })
        }
        kind::PACKAGE_LOCATION_READY => SidecarInbound::FolderReady(uncorrelated(control)?),
        kind::CONNECTOR_EVENT => {
            #[derive(Deserialize)]
            struct ConnectorEventBody {
                event: ConnectorNews,
            }
            SidecarInbound::Connectors(Box::new(uncorrelated::<ConnectorEventBody>(control)?.event))
        }
        kind::PACKAGE_LSP_STATUS => {
            SidecarInbound::LanguageService(uncorrelated::<LanguageStatusBody>(control)?.into())
        }
        kind::UNFENCE => SidecarInbound::Unfence(uncorrelated(control)?),
        kind::NETWORK_ACTIVITY => SidecarInbound::NetworkActivity(family2::<NetworkActivityBody>(control)?.into()),
        kind::NETWORK_SNAPSHOT => SidecarInbound::NetworkActivity(whole::<NetworkSnapshotBody>(control)?.into()),
        kind::TOOL_POLICY_WRITE => {
            // Refused in words: the extension waits for whoever holds the settings page open.
            let body: JsonDocument = family2(control)?;
            let asked = serde_json::from_value::<ToolPolicyWriteBody>(body.0);
            SidecarInbound::ToolPolicyWrite(asked.map_or(ToolPolicyWriteRequest::Malformed, Into::into))
        }
        kind::HUB_INSTALL_REQUEST => {
            SidecarInbound::HubInstall(Box::new(whole::<HubInstallRequest>(control)?.check()?))
        }
        kind::SKILL_CONSENT_REQUEST => {
            SidecarInbound::SkillConsent(Box::new(family2::<SkillConsentBody>(control)?.into()))
        }
        kind::VIDEO_UNDERSTAND => {
            SidecarInbound::VideoUnderstand(Box::new(whole::<VideoUnderstandRequest>(control)?.check()?))
        }
        kind::CONNECTOR_LAUNCH_REQUEST => {
            SidecarInbound::ConnectorLaunch(family2::<ConnectorLaunchBody>(control)?.check(control.generation)?)
        }
        kind::CONNECTOR_LAUNCH_CHANGED => SidecarInbound::LaunchChanged(Box::new(
            uncorrelated::<LaunchChangedBody>(control)?.check(control.generation)?,
        )),
        kind::END_EGRESS | kind::CONTAINER_RELEASE | kind::COMPUTER_HOST_REVOKE => {
            let holding = match kind {
                kind::END_EGRESS => LaunchHolding::Egress,
                kind::CONTAINER_RELEASE => LaunchHolding::Container,
                _ => LaunchHolding::ComputerHost,
            };
            let identity = uncorrelated::<LaunchEndedBody>(control)?.check(control.generation)?;
            SidecarInbound::LaunchEnded { holding, identity }
        }
        kind::PINNED_FILE_ENSURE => {
            SidecarInbound::PinnedFile(family2::<PinnedFileRequestBody>(control)?.check(control.generation)?)
        }
        kind::PINNED_FILE_CANCEL => {
            family2::<PinnedFileCancelBody>(control)?.check(control.generation)?;
            SidecarInbound::PinnedFileCancelled { request: control.request_id }
        }
        kind::DOCUMENT_REQUEST => {
            SidecarInbound::Document(family2::<DocumentRequestBody>(control)?.check(control.generation)?)
        }
        kind::DOCUMENT_CANCEL => {
            family2::<DocumentCancelBody>(control)?.check(control.generation)?;
            SidecarInbound::DocumentCancelled { request: control.request_id }
        }
        kind::DOCUMENT_VERIFY_RECEIPT => {
            let receipt = uncorrelated::<TrialReceiptBody>(control)?.check(control.generation)?;
            SidecarInbound::OfficeTried(Box::new(receipt))
        }
        kind::DOCUMENT_CHECK_ADMISSION => {
            let (location, admission) = uncorrelated::<CheckAdmissionBody>(control)?.check(control.generation)?;
            SidecarInbound::CheckAdmitted { location, admission }
        }
        other => return Err(WireError::UnknownKind(other.to_owned())),
    };
    Ok(DecodedInbound { generation: control.generation, request_id: control.request_id, message })
}

/// Decodes the one diagnostic an engine may send, [`kind::PERMISSION_STEP`]. It is no message of the three
/// families: nothing the engine does or asks for depends on it.
pub fn decode_permission_step(control: &InboundControl) -> Result<PermissionStep, WireError> {
    family2::<PermissionStepBody>(control)?.check(control.request_id)
}

/// One child start or exit event reported synchronously by `assets/pipe-parent-port.mjs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessGroupNotice {
    Start { pid: u32, pgid: Option<u32> },
    Exit { pid: u32 },
}

#[derive(Deserialize)]
struct ProcessGroupBody {
    pid: Option<u32>,
    pgid: Option<u32>,
    event: Option<String>,
}

/// Decodes a child start or exit notice reported by `assets/pipe-parent-port.mjs`.
pub fn decode_process_group(control: &InboundControl) -> Result<ProcessGroupNotice, WireError> {
    let body: ProcessGroupBody = decode_body(&control.kind, &control.payload)?;
    match body.event.as_deref() {
        Some("exit") => {
            let pid = body.pid.filter(|&p| p > 0).ok_or(WireError::InvalidField("pid"))?;
            Ok(ProcessGroupNotice::Exit { pid })
        }
        Some("start") | None => {
            let pgid = body.pgid.filter(|&g| g > 0);
            let pid = body.pid.filter(|&p| p > 0).or(pgid).ok_or(WireError::InvalidField("pid"))?;
            Ok(ProcessGroupNotice::Start { pid, pgid })
        }
        Some(_) => Err(WireError::InvalidField("event")),
    }
}

/// The providers of the model the chat runs on and of the one that was named for it.
#[derive(Deserialize)]
struct ModelSuggestionBody {
    chat: ProviderId,
    named: ProviderId,
}

#[derive(Serialize)]
struct ModelSuggestionReply {
    counts: bool,
}

/// Answers a [`kind::MODEL_SUGGESTION`] with the rule of the models domain. The rule knows nothing that changes, so
/// no host is asked.
pub fn answer_model_suggestion(mux: &mut PipeMultiplexer, control: &InboundControl) -> Result<PipeFrame, WireError> {
    let ModelSuggestionBody { chat, named } = family2(control)?;
    let body = &ModelSuggestionReply { counts: suggestion_counts(&chat, &named) };
    let message_type = kind::MODEL_SUGGESTION_REPLY;
    let out = Family2Out { message_type, id: control.request_id, body };
    Ok(mux.reply(control.generation, control.request_id, message_type, &out)?)
}

#[derive(Deserialize)]
struct NoBodyIn {}

// ── Inbound request ledger ──────────────────────────────────────────────────────────────────

/// Why a sidecar request could not be admitted or answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LedgerError {
    #[error("no engine generation is attached to the ledger")]
    NoGeneration,
    #[error("request {request_id} came from generation {request}, the current one is {current}")]
    StaleGeneration { request_id: u64, request: u64, current: u64 },
    #[error("request {0} is already awaiting a reply")]
    DuplicateRequest(u64),
    #[error("request {0} reuses the correlation id of a request still awaiting a reply")]
    DuplicateCorrelation(u64),
    #[error("request {0} is not awaiting a reply (never admitted or already answered)")]
    UnknownRequest(u64),
    #[error("request {request_id} expects a {expected:?} reply, not {actual:?}")]
    MethodMismatch { request_id: u64, expected: RequestMethod, actual: RequestMethod },
    #[error("the message expects no reply")]
    NotARequest,
}

/// Proof that one sidecar request was admitted; spent by the reply.
#[derive(Debug, PartialEq, Eq)]
pub struct ReplyTicket {
    generation: EngineGeneration,
    request_id: u64,
    method: RequestMethod,
    /// The string correlation id the reply must echo.
    correlation: Option<HostCodeRequestId>,
}

impl ReplyTicket {
    pub fn correlation(&self) -> Option<&HostCodeRequestId> {
        self.correlation.as_ref()
    }

    pub const fn request_id(&self) -> u64 {
        self.request_id
    }

    pub fn method(&self) -> RequestMethod {
        self.method
    }

    pub fn generation(&self) -> EngineGeneration {
        self.generation
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct OpenRequest {
    method: RequestMethod,
    correlation: Option<HostCodeRequestId>,
}

/// Sidecar requests awaiting the host's reply, by request id, for the current generation.
/// Requests that have a string correlation id keep it too, and no two open requests share one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InboundRequestLedger {
    generation: Option<EngineGeneration>,
    open: BTreeMap<u64, OpenRequest>,
}

impl InboundRequestLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Moves to `generation`; requests of the previous generation can no longer be answered
    /// and are returned.
    pub fn begin_generation(&mut self, generation: EngineGeneration) -> Vec<(u64, RequestMethod)> {
        self.generation = Some(generation);
        std::mem::take(&mut self.open).into_iter().map(|(id, open)| (id, open.method)).collect()
    }

    pub fn awaiting(&self) -> usize {
        self.open.len()
    }

    fn fence(&self, request_id: u64, generation: EngineGeneration) -> Result<(), LedgerError> {
        let current = self.generation.ok_or(LedgerError::NoGeneration)?;
        if generation != current {
            return Err(LedgerError::StaleGeneration { request_id, request: generation.get(), current: current.get() });
        }
        Ok(())
    }

    /// Admits a decoded sidecar request. A second request with an id that is still awaiting a
    /// reply, or a request of another generation, is refused.
    pub fn admit(&mut self, inbound: &DecodedInbound) -> Result<ReplyTicket, LedgerError> {
        let method = inbound.message.method().ok_or(LedgerError::NotARequest)?;
        self.fence(inbound.request_id, inbound.generation)?;
        if self.open.contains_key(&inbound.request_id) {
            return Err(LedgerError::DuplicateRequest(inbound.request_id));
        }
        let correlation = match &inbound.message {
            SidecarInbound::HostCodeBegin(request) => Some(request.request_id.clone()),
            SidecarInbound::HostCodeSettle(request) => Some(request.request_id.clone()),
            SidecarInbound::Unfence(request) => Some(request.id.clone()),
            _ => None,
        };
        if correlation.is_some() && self.open.values().any(|open| open.correlation == correlation) {
            return Err(LedgerError::DuplicateCorrelation(inbound.request_id));
        }
        self.open.insert(inbound.request_id, OpenRequest { method, correlation: correlation.clone() });
        Ok(ReplyTicket { generation: inbound.generation, request_id: inbound.request_id, method, correlation })
    }

    /// Whether the request of `ticket` still waits for an answer of `method`.
    fn awaits(&self, ticket: &ReplyTicket, method: RequestMethod) -> Result<(), LedgerError> {
        self.fence(ticket.request_id, ticket.generation)?;
        let open = self.open.get(&ticket.request_id).ok_or(LedgerError::UnknownRequest(ticket.request_id))?;
        if open.method != method || ticket.method != method {
            return Err(LedgerError::MethodMismatch {
                request_id: ticket.request_id,
                expected: open.method,
                actual: method,
            });
        }
        if open.correlation != ticket.correlation {
            return Err(LedgerError::UnknownRequest(ticket.request_id));
        }
        Ok(())
    }

    /// Releases the ticket's request and returns the correlation id its reply must echo.
    fn settle(
        &mut self,
        ticket: &ReplyTicket,
        method: RequestMethod,
    ) -> Result<Option<HostCodeRequestId>, LedgerError> {
        self.awaits(ticket, method)?;
        Ok(self.open.remove(&ticket.request_id).and_then(|open| open.correlation))
    }
}

const NOT_SERVED: &str = "this host does not serve the request";

/// A host reply to one sidecar request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostReply {
    WriteProbe(WorkspaceWriteProbeReply),
    HostCodeBegin(HostCodeBeginReply),
    HostCodeSettle(HostCodeSettleReply),
    HubView(HubViewReply),
    HubStatus(HubStatusReply),
    HubInstallSubject(HubInstallSubjectReply),
    HubRequest(HubRequestReply),
    HubDiagnostics(HubDiagnosticsReply),
    SourcesSearch(SourcesSearchReply),
    PackageAuthorization(PackageAuthorizationReply),
    WriteScope(WriteScopeReply),
    PackageManager(PackageManagerReply),
    CloudAccess(CloudAccessReply),
    CloudCall(CloudCallReply),
    PackageSource(NativeFileSyncReply),
    ConnectorLaunch(ConnectorLaunchReply),
    PinnedFile(PinnedFileDelivery),
    Document(DocumentAnswer),
    Credentials(CredentialsReply),
    Unfence(UnfenceReply),
    NetworkActivity(NetworkActivityReply),
    ToolPolicyWrite(ToolPolicyWriteReply),
    HubInstall(HubInstallReply),
    SkillConsent(SkillConsentReply),
    VideoUnderstand(VideoUnderstandReply),
}

impl HostReply {
    pub fn method(&self) -> RequestMethod {
        match self {
            Self::WriteProbe(_) => RequestMethod::WriteProbe,
            Self::HostCodeBegin(_) => RequestMethod::HostCodeBegin,
            Self::HostCodeSettle(_) => RequestMethod::HostCodeSettle,
            Self::HubView(_) => RequestMethod::HubView,
            Self::HubStatus(_) => RequestMethod::HubStatus,
            Self::HubInstallSubject(_) => RequestMethod::HubInstallSubject,
            Self::HubRequest(_) => RequestMethod::HubRequest,
            Self::HubDiagnostics(_) => RequestMethod::HubDiagnostics,
            Self::SourcesSearch(_) => RequestMethod::SourcesSearch,
            Self::PackageAuthorization(_) => RequestMethod::PackageAuthorization,
            Self::WriteScope(_) => RequestMethod::WriteScope,
            Self::PackageManager(_) => RequestMethod::PackageManager,
            Self::CloudAccess(_) => RequestMethod::CloudAccess,
            Self::CloudCall(_) => RequestMethod::CloudCall,
            Self::PackageSource(_) => RequestMethod::PackageSource,
            Self::ConnectorLaunch(_) => RequestMethod::ConnectorLaunch,
            Self::PinnedFile(_) => RequestMethod::PinnedFile,
            Self::Document(_) => RequestMethod::Document,
            Self::Credentials(_) => RequestMethod::Credentials,
            Self::Unfence(_) => RequestMethod::Unfence,
            Self::NetworkActivity(_) => RequestMethod::NetworkActivity,
            Self::ToolPolicyWrite(_) => RequestMethod::ToolPolicyWrite,
            Self::HubInstall(_) => RequestMethod::HubInstall,
            Self::SkillConsent(_) => RequestMethod::SkillConsent,
            Self::VideoUnderstand(_) => RequestMethod::VideoUnderstand,
        }
    }

    /// What an engine is told that asks for what nobody can answer (before the host took over, or once it is gone): that,
    /// in the words of the answer it waits for, so it never waits for one that will not come and nothing is reported as
    /// done. `None` for what is no question.
    pub fn not_served(message: &SidecarInbound) -> Option<Self> {
        let error = || NOT_SERVED.to_owned();
        Some(match message {
            SidecarInbound::WriteProbe(_) => Self::WriteProbe(WorkspaceWriteProbeReply {
                outcome: WriteProbeOutcome::Unknown,
                detail: Some(error()),
            }),
            SidecarInbound::HostCodeBegin(_) => {
                Self::HostCodeBegin(HostCodeBeginReply::refused(HostCodeError::RuntimeUnavailable))
            }
            SidecarInbound::HostCodeSettle(_) => Self::HostCodeSettle(HostCodeSettleReply { ok: false }),
            SidecarInbound::HubView(_) => Self::HubView(HubViewReply::Failed { error: error() }),
            SidecarInbound::HubStatus(_) => Self::HubStatus(HubStatusReply::Failed { error: error() }),
            SidecarInbound::HubRequest(_) => Self::HubRequest(HubRequestReply::Failed { error: error() }),
            SidecarInbound::HubDiagnostics(_) => Self::HubDiagnostics(HubDiagnosticsReply::Failed { error: error() }),
            SidecarInbound::SourcesSearch(_) => Self::SourcesSearch(SourcesSearchReply::Failed { error: error() }),
            SidecarInbound::PackageAuthorization(_) => {
                Self::PackageAuthorization(PackageAuthorizationReply::failed(error()))
            }
            SidecarInbound::HubInstallSubject(_) => {
                Self::HubInstallSubject(HubInstallSubjectReply::failed(InstallSubjectFailure::Unavailable))
            }
            SidecarInbound::WriteScope(_) => Self::WriteScope(WriteScopeReply {
                result: WriteScopeResult::Failed { error: WriteScopeUnavailable::Unavailable },
            }),
            SidecarInbound::PackageManager(_) => Self::PackageManager(PackageManagerReply::UNAVAILABLE),
            SidecarInbound::CloudAccess => {
                Self::CloudAccess(CloudAccessReply { state: CloudAccessState::LoggedOut, host: None })
            }
            SidecarInbound::CloudCall(_) => Self::CloudCall(CloudCallReply::failed(
                CloudToolFailure::new("unavailable", NOT_SERVED, CloudFailureNext::None),
                None,
            )),
            SidecarInbound::PackageSource(_) => Self::PackageSource(NativeFileSyncReply::Failed {
                code: NativeFileSyncFailure::Unavailable,
                message: error(),
            }),
            SidecarInbound::PinnedFile(_) => Self::PinnedFile(PinnedFileDelivery::Failed {
                error: PinnedFileError::UnknownFile,
                failure: Some(PinnedFileFailure::Other { detail: error() }),
            }),
            SidecarInbound::ConnectorLaunch(_) => Self::ConnectorLaunch(ConnectorLaunchReply::Failed(error())),
            SidecarInbound::Document(_) => Self::Document(DocumentAnswer::Failed(error())),
            SidecarInbound::Credentials => Self::Credentials(CredentialsReply::Unavailable),
            // Whatever nobody knows stays in the fence.
            SidecarInbound::Unfence(_) => Self::Unfence(UnfenceReply(Err(UnfenceRefusal::UnknownSession))),
            SidecarInbound::NetworkActivity(report) => {
                Self::NetworkActivity(NetworkActivityReply { seq: report.seq, ok: false })
            }
            SidecarInbound::ToolPolicyWrite(_) => Self::ToolPolicyWrite(ToolPolicyWriteReply::failed(NOT_SERVED)),
            SidecarInbound::HubInstall(_) => Self::HubInstall(HubInstallReply::refused(HubInstallRefusal::Unavailable)),
            SidecarInbound::SkillConsent(_) => {
                Self::SkillConsent(SkillConsentReply::failed(SkillConsentFailure::StoreUnavailable))
            }
            SidecarInbound::VideoUnderstand(_) => Self::VideoUnderstand(VideoUnderstandReply::failed("unavailable")),
            SidecarInbound::Ready(_)
            | SidecarInbound::Heartbeat(_)
            | SidecarInbound::FatalStartup(_)
            | SidecarInbound::UnattendedAck(_)
            | SidecarInbound::CredentialsUnavailable
            | SidecarInbound::CredentialsPublished(_)
            | SidecarInbound::Reloaded(_)
            | SidecarInbound::FenceRevised(_)
            | SidecarInbound::FolderReady(_)
            | SidecarInbound::Connectors(_)
            | SidecarInbound::LanguageService(_)
            | SidecarInbound::LaunchChanged(_)
            | SidecarInbound::LaunchEnded { .. }
            | SidecarInbound::PinnedFileCancelled { .. }
            | SidecarInbound::DocumentCancelled { .. }
            | SidecarInbound::CloudCallCancelled { .. }
            | SidecarInbound::CloudRunAdmitted(_)
            | SidecarInbound::OfficeTried(_)
            | SidecarInbound::CheckAdmitted { .. } => return None,
        })
    }
}

/// The TypeScript reply body: `type` (when it has one), `id`, then the reply's members.
#[derive(Serialize)]
struct Family2Out<'a, B: Serialize> {
    #[serde(rename = "type")]
    message_type: &'a str,
    id: u64,
    #[serde(flatten)]
    body: &'a B,
}

/// `HostCodeBeginReply` of `codepuppy-runtime-plugins.ts`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HostCodeBeginReplyMessage<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    request_id: &'a HostCodeRequestId,
    result: HostCodeBeginResultWire<'a>,
}

/// The settle reply `server.ts` posts: `{ type, requestId, ok }`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HostCodeSettleReplyMessage<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    request_id: &'a HostCodeRequestId,
    ok: bool,
}

fn family2_reply<B: Serialize>(
    mux: &mut PipeMultiplexer,
    ticket: &ReplyTicket,
    reply_kind: &str,
    body: &B,
) -> Result<PipeFrame, WireError> {
    let out = Family2Out { message_type: reply_kind, id: ticket.request_id, body };
    Ok(mux.reply(ticket.generation, ticket.request_id, reply_kind, &out)?)
}

/// Tells how the request of `ticket` for a file goes on, which stays unanswered.
pub fn send_progress(
    mux: &mut PipeMultiplexer,
    ledger: &InboundRequestLedger,
    ticket: &ReplyTicket,
    progress: &PinnedFileProgress,
) -> Result<PipeFrame, WireError> {
    ledger.awaits(ticket, RequestMethod::PinnedFile)?;
    family2_reply(mux, ticket, kind::PINNED_FILE_PROGRESS, &progress.body(ticket.generation))
}

/// Answers one admitted sidecar request. The ledger refuses a reply to an unknown or already
/// answered request, to a request of another generation, or of the wrong method; the
/// multiplexer refuses a reply once the generation has moved on.
pub fn send_reply(
    mux: &mut PipeMultiplexer,
    ledger: &mut InboundRequestLedger,
    ticket: ReplyTicket,
    reply: &HostReply,
) -> Result<PipeFrame, WireError> {
    if mux.generation() != Some(ticket.generation) {
        return Err(WireError::Ledger(LedgerError::StaleGeneration {
            request_id: ticket.request_id,
            request: ticket.generation.get(),
            current: mux.generation().map_or(0, |generation| generation.get()),
        }));
    }
    let correlation = ledger.settle(&ticket, reply.method())?;
    let (generation, id) = (ticket.generation, ticket.request_id);
    let correlation_id = || correlation.as_ref().ok_or(WireError::InvalidField("string correlation id"));
    match reply {
        HostReply::WriteProbe(body) => Ok(mux.reply(generation, id, kind::WRITE_PROBE_RESULT, body)?),
        HostReply::HostCodeBegin(body) => {
            let message = HostCodeBeginReplyMessage {
                message_type: kind::HOST_CODE_BEGIN_REPLY,
                request_id: correlation_id()?,
                result: body.result(),
            };
            Ok(mux.reply(generation, id, kind::HOST_CODE_BEGIN_REPLY, &Whole { message })?)
        }
        HostReply::HostCodeSettle(body) => {
            let message = HostCodeSettleReplyMessage {
                message_type: kind::HOST_CODE_SETTLE_REPLY,
                request_id: correlation_id()?,
                ok: body.ok,
            };
            Ok(mux.reply(generation, id, kind::HOST_CODE_SETTLE_REPLY, &Whole { message })?)
        }
        HostReply::HubView(body) => family2_reply(mux, &ticket, kind::HUB_VIEW_REPLY, body),
        HostReply::HubStatus(body) => family2_reply(mux, &ticket, kind::HUB_STATUS_REPLY, body),
        HostReply::HubInstallSubject(body) => family2_reply(mux, &ticket, kind::HUB_INSTALL_SUBJECT_REPLY, body),
        HostReply::HubRequest(body) => family2_reply(mux, &ticket, kind::HUB_REQUEST_REPLY, body),
        HostReply::HubDiagnostics(body) => family2_reply(mux, &ticket, kind::HUB_DIAGNOSTICS_REPLY, body),
        HostReply::SourcesSearch(body) => family2_reply(mux, &ticket, kind::SOURCES_SEARCH_REPLY, body),
        HostReply::PackageAuthorization(body) => family2_reply(mux, &ticket, kind::PACKAGE_AUTHORIZATION_REPLY, body),
        HostReply::WriteScope(body) => family2_reply(mux, &ticket, kind::WRITE_SCOPE_REPLY, body),
        HostReply::PackageManager(body) => family2_reply(mux, &ticket, kind::PACKAGE_MANAGER_REPLY, body),
        HostReply::CloudAccess(body) => family2_reply(mux, &ticket, kind::CLOUD_ACCESS, body),
        HostReply::CloudCall(body) => family2_reply(mux, &ticket, kind::CLOUD_CALL_REPLY, body),
        HostReply::PackageSource(body) => {
            Ok(mux.reply(generation, id, kind::PACKAGE_SOURCE_REPLY, &body.to_wire(id))?)
        }
        HostReply::ConnectorLaunch(reply) => {
            family2_reply(mux, &ticket, kind::CONNECTOR_LAUNCH_REPLY, &reply.body(generation))
        }
        HostReply::PinnedFile(delivery) => {
            family2_reply(mux, &ticket, kind::PINNED_FILE_RESULT, &delivery.body(generation))
        }
        HostReply::Document(answer) => family2_reply(mux, &ticket, kind::DOCUMENT_REPLY, &answer.body(generation)),
        HostReply::Credentials(reply) => {
            let message = reply.message(ticket.request_id);
            Ok(mux.reply(ticket.generation, ticket.request_id, kind::CREDENTIALS_REPLY, &message)?)
        }
        HostReply::Unfence(reply) => {
            Ok(mux.reply(generation, id, kind::UNFENCE_REPLY, &reply.message(correlation_id()?))?)
        }
        HostReply::NetworkActivity(body) => family2_reply(mux, &ticket, kind::NETWORK_ACTIVITY_REPLY, body),
        HostReply::ToolPolicyWrite(body) => family2_reply(mux, &ticket, kind::TOOL_POLICY_WRITE_REPLY, body),
        HostReply::HubInstall(body) => family2_reply(mux, &ticket, kind::HUB_INSTALL_REPLY, body),
        HostReply::SkillConsent(body) => family2_reply(mux, &ticket, kind::SKILL_CONSENT_REPLY, body),
        HostReply::VideoUnderstand(body) => {
            let message = Family2Out { message_type: kind::VIDEO_UNDERSTAND_REPLY, id, body };
            Ok(mux.reply(generation, id, kind::VIDEO_UNDERSTAND_REPLY, &Whole { message })?)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
