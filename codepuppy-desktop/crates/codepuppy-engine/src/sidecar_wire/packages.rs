//! What an engine asks its host about packages, skills and videos, and what it is told of the files the
//! user opens (`packages/ext/host/main/codepuppy-sidecar-messages.ts`, `skill-consent-message.ts`,
//! `packages/ext/host/shared/video-understanding.ts`).

use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::{CanonicalDirectory, PackageId};
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, sha256_prefixed};
use codepuppy_extensions::language_service::{LanguageReport, LanguageState};
pub use codepuppy_platform::PackageStop as PackageManagerCancelReason;
use codepuppy_platform::package_managers::{Called, Destination, Landed};
use codepuppy_platform::{PackageLease, PlannedCommand};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{
    AskedInstall, CloudCallContext, CreatedPluginDraft, InstallSubjectScope, JsonDocument, WireError, kind, listed,
    made, scrub_diagnostic_line,
};

/// Bytes in a message, which is JSON: two hexadecimal digits each.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct WireBytes(pub Vec<u8>);

impl TryFrom<String> for WireBytes {
    type Error = WireError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let digit = |byte: &u8| char::from(*byte).to_digit(16).and_then(|digit| u8::try_from(digit).ok());
        let (pairs, []) = text.as_bytes().as_chunks::<2>() else { return Err(WireError::InvalidField("bytes")) };
        let bytes = pairs.iter().map(|[high, low]| Some(digit(high)? << 4 | digit(low)?));
        bytes.collect::<Option<_>>().map(Self).ok_or(WireError::InvalidField("bytes"))
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let digit = |half: u8| DIGITS.get(usize::from(half)).copied().map_or('0', char::from);
    bytes.iter().flat_map(|byte| [digit(byte >> 4), digit(byte & 15)]).collect()
}

// ── installing from a chat ──────────────────────────────────────────────────────────────────

/// What the user agreed to install.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum HubInstallRef {
    /// An entry of the catalog, or one of another source.
    Id { id: String },
    /// The user's own plugin.
    Created { draft: CreatedPluginDraft },
}

/// What a local connector says it needs of this computer (`ConnectorDeclarationV1`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectorDeclaration {
    #[serde(default)]
    pub loopback_ports: Option<Vec<u16>>,
    /// The grammar of these two is the kernel's.
    #[serde(default)]
    pub setup: Option<JsonDocument>,
    #[serde(default)]
    pub app_endpoints: Option<JsonDocument>,
}

impl ConnectorDeclaration {
    const MEMBERS: [&str; 3] = ["loopbackPorts", "setup", "appEndpoints"];

    /// What the call of a tool with `input` says of it.
    pub(super) fn of_call(input: &Value) -> Option<Self> {
        let said = Self::MEMBERS.iter().filter_map(|member| Some(((*member).to_owned(), input.get(*member)?.clone())));
        let said: Map<String, Value> = said.collect();
        if said.is_empty() { None } else { Self::deserialize(Value::Object(said)).ok() }
    }

    /// The same as a definition has it.
    pub(super) fn members(&self) -> Map<String, Value> {
        let document = |document: &Option<JsonDocument>| document.as_ref().map(|document| document.0.clone());
        let said =
            [self.loopback_ports.as_deref().map(Value::from), document(&self.setup), document(&self.app_endpoints)];
        Self::MEMBERS.iter().zip(said).filter_map(|(member, said)| Some(((*member).to_owned(), said?))).collect()
    }
}

/// Installs what an approval card showed (`HubInstallRequest`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubInstallRequest {
    /// The tool's own name for the installation, under which its progress is asked for.
    pub request_id: String,
    pub directory: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    pub agent: String,
    #[serde(rename = "ref")]
    pub subject: HubInstallRef,
    pub scope: InstallSubjectScope,
    /// The digest of what the card showed. Only that very thing is installed.
    #[serde(default)]
    pub shown: Option<String>,
    #[serde(default)]
    pub connector: Option<ConnectorDeclaration>,
}

impl HubInstallRequest {
    pub fn asked(&self) -> AskedInstall<'_> {
        match &self.subject {
            HubInstallRef::Id { id } => listed(id, self.connector.as_ref()),
            HubInstallRef::Created { draft } => made(draft, self.connector.as_ref()),
        }
    }

    /// The folder of the project it is for; `None` for all of them.
    pub fn project(&self) -> Result<Option<CanonicalDirectory>, HubInstallRefusal> {
        match self.scope {
            InstallSubjectScope::AllProjects => Ok(None),
            InstallSubjectScope::ThisProject => {
                CanonicalDirectory::new(self.directory.clone()).map(Some).map_err(|_| HubInstallRefusal::Invalid)
            }
        }
    }

    pub(super) fn check(self) -> Result<Self, WireError> {
        let named = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-');
        let id = self.request_id.as_bytes();
        if !(8..=64).contains(&id.len()) || !id.iter().copied().all(named) {
            return Err(WireError::InvalidField("install request id"));
        }
        if self.shown.as_ref().is_some_and(|shown| shown.is_empty() || shown.len() > 128) {
            return Err(WireError::InvalidField("shown install subject"));
        }
        let ports = self.connector.as_ref().and_then(|connector| connector.loopback_ports.as_deref());
        if ports.is_some_and(|ports| ports.is_empty() || ports.contains(&0)) {
            return Err(WireError::InvalidField("loopback ports"));
        }
        Ok(self)
    }
}

/// Why nothing is installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HubInstallRefusal {
    Invalid,
    Unavailable,
}

/// The answer to a [`HubInstallRequest`]: whether the host took it on. How it goes is asked for later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum HubInstallReply {
    Accepted { accepted: bool },
    Refused { error: HubInstallRefusal },
}

impl HubInstallReply {
    pub const ACCEPTED: Self = Self::Accepted { accepted: true };

    pub const fn refused(error: HubInstallRefusal) -> Self {
        Self::Refused { error }
    }
}

// ── the skills of a connector ───────────────────────────────────────────────────────────────

/// Whom a connector serves.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RemoteSkillScope {
    Global,
    Project {
        #[serde(rename = "projectKey")]
        project_key: String,
    },
}

/// One skill a connector offers (`RemoteSkillRef`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSkillRef {
    pub scope: RemoteSkillScope,
    pub server_key: String,
    pub uri: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SkillFrontmatter {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SkillFile {
    pub uri: String,
    #[serde(with = "sha256_prefixed")]
    pub digest: Sha256Digest,
    pub size: u64,
}

/// The files of a skill: listed with their digests, or found out as they are read.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum SkillResources {
    Listed(Vec<SkillFile>),
    Dynamic(DynamicResources),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum DynamicResources {
    #[serde(rename = "dynamic")]
    Dynamic,
}

/// A skill as its connector describes it (`McpSkill`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct RemoteSkill {
    pub uri: String,
    pub frontmatter: SkillFrontmatter,
    pub resources: SkillResources,
}

/// What of a skill contradicted the consent for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkillMismatch {
    ContentMismatch,
    FrontmatterMismatch,
}

/// What the engine saw of a skill. The consent for one without listed files is bound to the bytes of its
/// root file, from which the host works out every digest itself.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillObservation {
    pub entry: RemoteSkill,
    #[serde(default)]
    pub skill_md_bytes: Option<WireBytes>,
}

/// What the engine may ask about the user's consent to a skill (`EngineSkillConsentCommand`). Giving it
/// is the user's alone and no command of the engine's.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum SkillConsentCommand {
    Observe {
        #[serde(rename = "ref")]
        skill: RemoteSkillRef,
        server_name: String,
        observation: SkillObservation,
    },
    Read {
        #[serde(rename = "ref")]
        skill: RemoteSkillRef,
        server_name: String,
        #[serde(default)]
        entry: Option<RemoteSkill>,
    },
    Invalidate {
        #[serde(rename = "ref")]
        skill: RemoteSkillRef,
        server_name: String,
        reason: SkillMismatch,
    },
}

impl SkillConsentCommand {
    fn is_whole(&self) -> bool {
        let named = |skill: &RemoteSkillRef, server: &str| {
            let project = !matches!(&skill.scope, RemoteSkillScope::Project { project_key } if project_key.is_empty());
            project && !skill.server_key.is_empty() && !skill.uri.is_empty() && !server.is_empty()
        };
        let of = |entry: &RemoteSkill, skill: &RemoteSkillRef| {
            let files = match &entry.resources {
                SkillResources::Listed(files) => files.iter().all(|file| !file.uri.is_empty()),
                SkillResources::Dynamic(_) => true,
            };
            entry.uri == skill.uri && !entry.frontmatter.name.is_empty() && files
        };
        match self {
            Self::Observe { skill, server_name, observation: SkillObservation { entry, skill_md_bytes } } => {
                let bytes = matches!(entry.resources, SkillResources::Listed(_)) || skill_md_bytes.is_some();
                named(skill, server_name) && of(entry, skill) && bytes
            }
            Self::Read { skill, server_name, entry } => {
                named(skill, server_name) && entry.as_ref().is_none_or(|entry| of(entry, skill))
            }
            Self::Invalidate { skill, server_name, .. } => named(skill, server_name),
        }
    }
}

/// `codepuppy.skill-consent.request`. A command that is none is still answered, never taken for a yes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillConsentRequest {
    pub command: Option<SkillConsentCommand>,
}

#[derive(Deserialize)]
pub(super) struct SkillConsentBody {
    #[serde(default)]
    command: Option<JsonDocument>,
}

impl From<SkillConsentBody> for SkillConsentRequest {
    fn from(body: SkillConsentBody) -> Self {
        let command = body.command.and_then(|command| serde_json::from_value(command.0).ok());
        Self { command: command.filter(SkillConsentCommand::is_whole) }
    }
}

/// Which command an answer is to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkillConsentAction {
    Observe,
    Read,
    Invalidate,
}

/// Why there is no answer about a skill.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkillConsentFailure {
    ContentChanged,
    StoreUnavailable,
    ConnectionChanged,
    ResourceUnavailable,
    IntegrityError,
}

/// `SkillConsentReply`. The state of a consent belongs to the extensions domain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum SkillConsentResult {
    Known { ok: bool, action: SkillConsentAction, consent: JsonDocument, revision: u64 },
    Failed { ok: bool, reason: SkillConsentFailure },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SkillConsentReply {
    reply: SkillConsentResult,
}

impl SkillConsentReply {
    pub const fn known(action: SkillConsentAction, consent: JsonDocument, revision: u64) -> Self {
        Self { reply: SkillConsentResult::Known { ok: true, action, consent, revision } }
    }

    pub const fn failed(reason: SkillConsentFailure) -> Self {
        Self { reply: SkillConsentResult::Failed { ok: false, reason } }
    }
}

// ── the package managers of a shell command ─────────────────────────────────────────────────

/// The shell command whose package managers the engine wants run outside of its fence
/// (`PackageManagerAuthorization`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackageManagerAuthorization {
    #[serde(rename = "shellID")]
    pub shell_id: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    #[serde(rename = "messageID")]
    pub message_id: String,
    #[serde(rename = "callID")]
    pub call_id: String,
    pub command: String,
    pub cwd: String,
    pub shell: String,
    /// Always true: a command outside the fence needs nobody to run anything for it.
    pub fenced: bool,
    /// The words of every single command the user was asked about.
    pub approved_commands: Vec<Vec<String>>,
    /// What of the command may leave the fence, as the engine reads it. The host looks for itself whether the command
    /// says so.
    pub plan: Vec<PlannedCommand>,
}

/// The commands of a shell call that nobody sees a card for, of which the engine asks what folders they install into,
/// update or remove from (`PackageFoldersQuestion`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackageFoldersQuestion {
    #[serde(rename = "sessionID")]
    pub session_id: String,
    #[serde(rename = "messageID")]
    pub message_id: String,
    #[serde(rename = "callID")]
    pub call_id: String,
    /// Each single command, as the request of the engine names it.
    pub commands: Vec<String>,
    pub cwd: String,
    /// The user switched the running of commands on themselves: that is their word also for the folder their own
    /// settings install into.
    #[serde(default)]
    pub switched_on: bool,
    /// They allowed the installations among the commands for good, and that rule stands.
    #[serde(default)]
    pub allowed_for_good: bool,
    /// The calls of this session that were allowed to do the same, and did not get it done.
    #[serde(default)]
    pub again: Vec<EarlierCall>,
}

/// A call of the session that asks.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EarlierCall {
    #[serde(rename = "messageID")]
    pub message_id: String,
    #[serde(rename = "callID")]
    pub call_id: String,
}

/// `PackageManagerControl`: the engine asks before every shell command in its fence whether the host
/// runs the package managers of that command, and says how the command goes.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum PackageManagerControl {
    Folders {
        input: Box<PackageFoldersQuestion>,
    },
    Authorize {
        input: Box<PackageManagerAuthorization>,
    },
    Bind {
        #[serde(rename = "executionID")]
        execution_id: String,
        pid: u32,
    },
    Finish {
        #[serde(rename = "executionID")]
        execution_id: String,
    },
    Cancel {
        #[serde(rename = "executionID")]
        execution_id: String,
        reason: PackageManagerCancelReason,
    },
}

#[derive(Deserialize)]
pub(super) struct PackageManagerBody {
    request: PackageManagerControl,
}

impl PackageManagerBody {
    pub(super) fn check(self) -> Result<PackageManagerControl, WireError> {
        let whole = match &self.request {
            PackageManagerControl::Folders { input } => {
                [&input.session_id, &input.message_id, &input.call_id].iter().all(|name| !name.is_empty())
                    && Path::new(&input.cwd).is_absolute()
            }
            PackageManagerControl::Authorize { input } => {
                input.fenced
                    && [&input.shell_id, &input.session_id, &input.message_id, &input.call_id, &input.cwd, &input.shell]
                        .iter()
                        .all(|text| !text.is_empty())
                    && input.approved_commands.iter().all(|words| !words.is_empty())
                    && input.plan.iter().all(|command| {
                        !command.node_id.is_empty() && !command.program.is_empty() && command.cwd.is_absolute()
                    })
            }
            PackageManagerControl::Bind { execution_id, pid } => !execution_id.is_empty() && *pid > 0,
            PackageManagerControl::Finish { execution_id } | PackageManagerControl::Cancel { execution_id, .. } => {
                !execution_id.is_empty()
            }
        };
        if whole { Ok(self.request) } else { Err(super::malformed(kind::PACKAGE_MANAGER_REQUEST)) }
    }
}

/// One package manager the host runs for a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct PackageManagerNode {
    #[serde(rename = "nodeID")]
    node_id: String,
}

/// What the shell reads from a descriptor of its own and no other process sees.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ShellPrivateInput {
    /// 3 to 9.
    fd: u8,
    /// Hexadecimal digits.
    data: Redacted<String>,
}

impl ShellPrivateInput {
    fn new(fd: u8, data: &[u8]) -> Result<Self, WireError> {
        if !(3..=9).contains(&fd) {
            return Err(WireError::InvalidField("private input descriptor"));
        }
        Ok(Self { fd, data: Redacted::new(hex(data)) })
    }
}

impl Serialize for ShellPrivateInput {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Wire<'a> {
            fd: u8,
            data: &'a Redacted<String>,
        }
        Wire { fd: self.fd, data: &self.data }.serialize(serializer)
    }
}

/// What the engine writes the command it asked about anew with (`PackageManagerHelperLease`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct PackageManagerLease {
    #[serde(rename = "executionID")]
    execution_id: String,
    nodes: Vec<PackageManagerNode>,
    helper_service: String,
    helper: String,
    shell_private_input: ShellPrivateInput,
    /// The host waits for its end, also without a node.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    awaited: bool,
    /// The profile this one command runs under, when it is another than that of the engine.
    #[serde(skip_serializing_if = "Option::is_none")]
    fence: Option<String>,
}

/// What came of an installation of the command (`PackageInstallOutcome`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallOutcome {
    manager: String,
    /// Where its programs are.
    folder: PathBuf,
    /// Whether the user may write there.
    is_theirs: bool,
    found: Vec<String>,
    hidden: Vec<String>,
    shadowed: Vec<Shadowed>,
    /// Whether it stayed in the fence, where it cannot work.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    fenced: bool,
}

/// A program whose name calls the one `by`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Shadowed {
    name: String,
    by: PathBuf,
}

impl From<Landed> for InstallOutcome {
    fn from(landed: Landed) -> Self {
        let Landed { destination, folder, programs, is_kept: fenced } = landed;
        let Destination { manager, is_theirs, .. } = destination;
        let mut told =
            Self { manager, folder, is_theirs, found: Vec::new(), hidden: Vec::new(), shadowed: Vec::new(), fenced };
        for (name, called) in programs {
            match called {
                Called::ByItsName => told.found.push(name),
                Called::ByItsPath => told.hidden.push(name),
                Called::AnotherOne(by) => told.shadowed.push(Shadowed { name, by }),
            }
        }
        told
    }
}

/// Reply to a [`PackageManagerControl`]. The engine waits twenty seconds for a host that says nothing;
/// told [`Self::UNAVAILABLE`] it runs the command as it is, in its fence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PackageManagerReply {
    result: PackageManagerResult,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
enum PackageManagerResult {
    Served {
        ok: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        lease: Option<Box<PackageManagerLease>>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        installs: Vec<InstallOutcome>,
        /// What the user is asked about before the command runs.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        folders: Vec<String>,
    },
    Refused {
        ok: bool,
        error: &'static str,
    },
}

impl PackageManagerReply {
    pub const UNAVAILABLE: Self = Self { result: PackageManagerResult::Refused { ok: false, error: "unavailable" } };
    /// The host noted what it was told.
    pub const NOTED: Self = Self::served(None, Vec::new(), Vec::new());

    const fn served(
        lease: Option<Box<PackageManagerLease>>,
        installs: Vec<InstallOutcome>,
        folders: Vec<String>,
    ) -> Self {
        Self { result: PackageManagerResult::Served { ok: true, lease, installs, folders } }
    }

    /// The commands write in `folders`, which nobody has agreed to yet.
    pub const fn need(folders: Vec<String>) -> Self {
        Self::served(None, Vec::new(), folders)
    }

    /// The command has ended, and this came of its installations.
    pub fn finished(installs: Vec<Landed>) -> Self {
        Self::served(None, installs.into_iter().map(InstallOutcome::from).collect(), Vec::new())
    }

    /// The host runs the package managers of the command that was asked about. What it does not run stays in the
    /// fence, which is `fence` for this command when there is one.
    pub fn leased(lease: PackageLease, fence: Option<String>) -> Result<Self, WireError> {
        /// The descriptor a shell reads the proofs from (`packageManagerExecutionSource`).
        const PROOFS: u8 = 3;
        let PackageLease { execution_id, nodes, awaited, helper_service, helper, proofs } = lease;
        let lease = PackageManagerLease {
            execution_id,
            nodes: nodes.into_iter().map(|node_id| PackageManagerNode { node_id }).collect(),
            helper_service,
            helper: helper.into_os_string().into_string().map_err(|_| WireError::InvalidField("helper"))?,
            shell_private_input: ShellPrivateInput::new(PROOFS, proofs.expose_secret().as_bytes())?,
            awaited,
            fence,
        };
        Ok(Self::served(Some(Box::new(lease)), Vec::new(), Vec::new()))
    }
}

// ── videos ──────────────────────────────────────────────────────────────────────────────────

/// The part of a video the engine cut out, below the folder of the chat.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VideoClip {
    pub relative_path: String,
    pub sha256: String,
    pub bytes: u64,
    pub mime: String,
}

/// What the user calls the file, for the question whether it may leave this computer.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VideoSensitivity {
    pub original_name: String,
    #[serde(default)]
    pub original_relative_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VideoCloudRequest {
    pub source_id: String,
    /// `VideoUnderstandingInputV1`, whose shape is the platform's.
    pub input: JsonDocument,
    pub clip: VideoClip,
    pub sensitivity: VideoSensitivity,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum VideoAction {
    Start { request: Box<VideoCloudRequest> },
    Query { request_id: String },
    Cancel { request_id: String },
    Prepare { request_id: String, request: Box<VideoCloudRequest> },
}

/// `VideoBridgeRequest`: asks the platform about a video, on behalf of one tool call.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct VideoUnderstandRequest {
    pub call: CloudCallContext,
    #[serde(flatten)]
    pub action: VideoAction,
}

impl VideoUnderstandRequest {
    pub(super) fn check(self) -> Result<Self, WireError> {
        let CloudCallContext { directory, session_id, agent, call_id, message_id } = &self.call;
        let mut whole = [directory, session_id, agent, call_id, message_id].iter().all(|text| !text.is_empty());
        let clip_of = |request: &VideoCloudRequest| {
            let VideoCloudRequest { source_id, clip, sensitivity, .. } = request;
            clip.bytes > 0
                && [source_id, &clip.relative_path, &clip.sha256, &clip.mime, &sensitivity.original_name]
                    .iter()
                    .all(|text| !text.is_empty())
        };
        whole &= match &self.action {
            VideoAction::Start { request } => clip_of(request),
            VideoAction::Query { request_id } | VideoAction::Cancel { request_id } => !request_id.is_empty(),
            VideoAction::Prepare { request_id, request } => !request_id.is_empty() && clip_of(request),
        };
        if whole { Ok(self) } else { Err(super::malformed(kind::VIDEO_UNDERSTAND)) }
    }
}

/// `VideoBridgeReply`. How far the platform is belongs to the cloud domain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum VideoUnderstandReply {
    Known {
        ok: bool,
        #[serde(rename = "requestId")]
        request_id: String,
        state: JsonDocument,
    },
    Failed {
        ok: bool,
        error: String,
    },
}

impl VideoUnderstandReply {
    pub fn known(request_id: impl Into<String>, state: JsonDocument) -> Self {
        Self::Known { ok: true, request_id: request_id.into(), state }
    }

    pub fn failed(error: impl Into<String>) -> Self {
        Self::Failed { ok: false, error: error.into() }
    }
}

// ── the files the user opens ────────────────────────────────────────────────────────────────

/// The user opened a file of a project, so the language server for it may start
/// (`PackageLanguageOpenMessage`). It says which one and nothing of what is in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageLanguageOpen {
    project_root: String,
    file_uri: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PackageLanguageOpenBody<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    project_root: &'a str,
    file_uri: &'a str,
}

impl PackageLanguageOpen {
    /// `file_uri` is a `file://` address.
    pub fn new(project_root: impl Into<String>, file_uri: impl Into<String>) -> Result<Self, WireError> {
        let (project_root, file_uri) = (project_root.into(), file_uri.into());
        if project_root.is_empty() || !file_uri.starts_with("file://") {
            return Err(WireError::InvalidField("opened file"));
        }
        Ok(Self { project_root, file_uri })
    }

    pub(super) fn body(&self) -> PackageLanguageOpenBody<'_> {
        let Self { project_root, file_uri } = self;
        PackageLanguageOpenBody { message_type: kind::PACKAGE_LSP_OPEN, project_root, file_uri }
    }
}

/// How a language service of a package does (`PackageLanguageStatusMessage`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LanguageStatusBody {
    package_id: PackageId,
    entry_id: String,
    source_name: String,
    #[serde(with = "sha256_prefixed")]
    tree_digest: Sha256Digest,
    state: LanguageStatus,
    /// The program that is missing, or what went wrong.
    #[serde(default)]
    detail: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum LanguageStatus {
    Enabled,
    DependencyMissing,
    StartError,
    ProtocolError,
    DiagnosticsReady,
}

impl From<LanguageStatusBody> for LanguageReport {
    fn from(body: LanguageStatusBody) -> Self {
        let detail = scrub_diagnostic_line(&body.detail);
        let state = match body.state {
            LanguageStatus::Enabled => LanguageState::On,
            LanguageStatus::DependencyMissing => LanguageState::NoProgram(detail),
            LanguageStatus::StartError => LanguageState::NotStarted(detail),
            LanguageStatus::ProtocolError => LanguageState::NotUnderstood(detail),
            LanguageStatus::DiagnosticsReady => LanguageState::Works,
        };
        let LanguageStatusBody { package_id: package, entry_id: entry, source_name: name, tree_digest: digest, .. } =
            body;
        Self { package, digest, entry, name, state }
    }
}
