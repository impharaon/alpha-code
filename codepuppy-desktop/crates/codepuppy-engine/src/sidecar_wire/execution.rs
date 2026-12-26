//! What an engine and its host tell each other while it runs about its fence, about the credentials it
//! may use and about the calls that leave the fence (`packages/ext/host/shared/execution-wire.ts`,
//! `network-egress-wire.ts`, `packages/ext/host/main/sidecar-credentials.ts`).

use std::fmt;

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, SessionId};
use codepuppy_permissions::egress_documents::EgressSessionRef;
use codepuppy_permissions::egress_notice::{EgressNotice, EgressWord};
use codepuppy_permissions::network_activity::{RunningWork, WorkKind, WorkReport};
use codepuppy_permissions::tool_policy::{ToolPolicyPartition, ToolPolicyRecord};
use codepuppy_permissions::unfence::UnfenceRefusal;
use serde::{Deserialize, Serialize};

use super::{ControlType, CredentialsTable, HostCodeRequestId, WireError, kind};

/// `Number.MAX_SAFE_INTEGER`: the sidecar refuses a revision above it.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Whether the sidecar takes `revision`; it counts from 1.
pub(super) const fn is_revision(revision: u64) -> bool {
    1 <= revision && revision <= MAX_SAFE_INTEGER
}

// ── the fence of a running engine ───────────────────────────────────────────────────────────

/// A new fence for everything the engine starts from now on. What runs in it already keeps the one it
/// was started with.
#[derive(Clone, PartialEq, Eq)]
pub struct FenceRevision {
    /// Above every one this engine was sent before.
    pub revision: u64,
    /// The whole compiled Seatbelt profile.
    pub profile: String,
    /// The folders the user opened since the engine was started.
    pub granted: Vec<CanonicalDirectory>,
}

impl fmt::Debug for FenceRevision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FenceRevision({}, {} bytes, {:?})", self.revision, self.profile.len(), self.granted)
    }
}

/// `FenceRevisionCommand`: the sidecar takes exactly these members.
#[derive(Serialize)]
pub(super) struct FenceRevisionBody<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    revision: u64,
    profile: &'a str,
    granted: &'a [CanonicalDirectory],
}

impl FenceRevision {
    pub(super) fn body(&self) -> Result<FenceRevisionBody<'_>, WireError> {
        if !is_revision(self.revision) {
            return Err(WireError::InvalidField("fence revision"));
        }
        // An empty profile would be no fence at all.
        if self.profile.trim().is_empty() {
            return Err(WireError::InvalidField("fence profile"));
        }
        let Self { revision, profile, granted } = self;
        Ok(FenceRevisionBody { message_type: kind::FENCE_REVISION, revision: *revision, profile, granted })
    }
}

/// What the engine made of a [`FenceRevision`] (`FenceRevisionAck`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FenceRevisionAnswer {
    pub revision: u64,
    /// Why the engine goes on with the fence it had; `None` once the new one is in force.
    pub failure: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct FenceRevisionAckBody {
    pub revision: u64,
}

#[derive(Deserialize)]
pub(super) struct FenceRevisionFailedBody {
    pub revision: u64,
    pub detail: String,
}

// ── one call outside the fence ──────────────────────────────────────────────────────────────

/// A session as the engine's side names it (`SessionRef`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineSessionRef {
    /// The generation the host announced; 0 before it did.
    pub generation: u64,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    pub directory: String,
}

/// May this one call of a tool run outside the fence (`UnfenceRequest`)?
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct UnfenceRequest {
    /// Its own name for the question, which the answer repeats.
    pub id: HostCodeRequestId,
    pub session: EngineSessionRef,
    #[serde(rename = "messageID")]
    pub message_id: String,
    #[serde(rename = "callID")]
    pub call_id: String,
    /// As it was sent: a tool that never leaves the fence is refused, not left without an answer.
    pub tool: String,
}

/// The answer to an [`UnfenceRequest`], for that call and no other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnfenceReply(pub Result<(), UnfenceRefusal>);

/// `UnfenceReply` of `execution-wire.ts`.
#[derive(Serialize)]
pub(super) struct UnfenceReplyMessage<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    id: &'a HostCodeRequestId,
    granted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

impl UnfenceReply {
    pub(super) fn message<'a>(&self, id: &'a HostCodeRequestId) -> UnfenceReplyMessage<'a> {
        let reason = self.0.err().and_then(|refusal| match refusal {
            UnfenceRefusal::Automation => Some("automation"),
            UnfenceRefusal::Undeclared => Some("undeclared"),
            UnfenceRefusal::UnknownSession => Some("unknown-session"),
            // The sidecar knows no word for a tool it never asks for.
            UnfenceRefusal::OtherTool => None,
        });
        UnfenceReplyMessage { message_type: kind::UNFENCE_REPLY, id, granted: self.0.is_ok(), reason }
    }
}

// ── the tools and shells behind a connection ────────────────────────────────────────────────

/// What the extension says is running that may open a connection: one tool or shell that began or ended,
/// or all there are. It waits for the answer before that tool goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkActivityReport {
    pub seq: u64,
    pub work: WorkReport,
}

/// `NetworkActivity` of `network-egress-wire.ts`.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum NetworkActivity {
    Tool {
        #[serde(rename = "invocationID")]
        invocation: String,
        #[serde(rename = "ref")]
        call: ToolRef,
        tool: String,
    },
    Shell {
        session: EgressSessionRef,
        #[serde(rename = "shellID")]
        shell: String,
    },
}

#[derive(Serialize, Deserialize)]
struct ToolRef {
    generation: u64,
    #[serde(rename = "sessionID")]
    session: SessionId,
    directory: CanonicalDirectory,
    #[serde(rename = "messageID")]
    message: MessageId,
    #[serde(rename = "callID")]
    call: String,
}

impl From<NetworkActivity> for RunningWork {
    fn from(activity: NetworkActivity) -> Self {
        match activity {
            NetworkActivity::Tool {
                invocation,
                tool,
                call: ToolRef { generation, session, directory, message, call },
            } => {
                let session = EgressSessionRef { generation, session, directory };
                Self::new(WorkKind::Tool { invocation, message, call, tool }, session)
            }
            NetworkActivity::Shell { session, shell } => Self::new(WorkKind::Shell(shell), session),
        }
    }
}

impl From<&RunningWork> for NetworkActivity {
    fn from(RunningWork { kind, session, .. }: &RunningWork) -> Self {
        let session = session.clone();
        match kind.clone() {
            WorkKind::Tool { invocation, message, call, tool } => {
                let EgressSessionRef { generation, session, directory } = session;
                Self::Tool { invocation, tool, call: ToolRef { generation, session, directory, message, call } }
            }
            WorkKind::Shell(shell) => Self::Shell { session, shell },
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum NetworkOp {
    Enter,
    Leave,
}

#[derive(Deserialize)]
pub(super) struct NetworkActivityBody {
    seq: u64,
    op: NetworkOp,
    activity: NetworkActivity,
}

#[derive(Deserialize)]
pub(super) struct NetworkSnapshotBody {
    seq: u64,
    activities: Vec<NetworkActivity>,
}

impl From<NetworkActivityBody> for NetworkActivityReport {
    fn from(NetworkActivityBody { seq, op, activity }: NetworkActivityBody) -> Self {
        let work = match op {
            NetworkOp::Enter => WorkReport::Began(activity.into()),
            NetworkOp::Leave => WorkReport::Ended(activity.into()),
        };
        Self { seq, work }
    }
}

impl From<NetworkSnapshotBody> for NetworkActivityReport {
    fn from(NetworkSnapshotBody { seq, activities }: NetworkSnapshotBody) -> Self {
        Self { seq, work: WorkReport::All(activities.into_iter().map(RunningWork::from).collect()) }
    }
}

/// Whether the report was taken (`NetworkActivityReply`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct NetworkActivityReply {
    pub seq: u64,
    pub ok: bool,
}

/// Tells the extension under which generation the host knows its engine. It asks for nothing that
/// depends on a session before it was told.
#[derive(Serialize)]
pub(super) struct NetworkAttachedMessage {
    #[serde(rename = "type")]
    pub message_type: &'static str,
    pub generation: u64,
}

/// `EgressNotice` of `network-egress-wire.ts`.
#[derive(Serialize)]
pub(super) struct EgressNoticeMessage<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    #[serde(rename = "requestID")]
    request: &'a str,
    destination: NoticeDestination<'a>,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<&'static str>,
    sessions: Vec<&'a EgressSessionRef>,
    activities: Vec<NetworkActivity>,
    /// Never known, and never claimed.
    attribution: &'static str,
}

#[derive(Serialize)]
struct NoticeDestination<'a> {
    host: &'a str,
    port: u16,
}

impl<'a> From<&'a EgressNotice> for EgressNoticeMessage<'a> {
    fn from(EgressNotice { request, destination, word, to }: &'a EgressNotice) -> Self {
        let (state, detail) = match word {
            EgressWord::Waiting => ("waiting", None),
            EgressWord::UserDenied => ("denied", Some("user-denied")),
            EgressWord::NonPublic => ("denied", Some("non-public")),
            EgressWord::ThisComputer => ("denied", Some("this-computer")),
            EgressWord::TimedOut => ("timed-out", None),
            EgressWord::Allowed => ("allowed", None),
        };
        let mut sessions: Vec<&EgressSessionRef> = Vec::new();
        for session in to.iter().map(RunningWork::session) {
            if !sessions.contains(&session) {
                sessions.push(session);
            }
        }
        Self {
            message_type: kind::NETWORK_NOTICE,
            request: request.as_str(),
            destination: NoticeDestination { host: destination.host(), port: destination.port() },
            state,
            detail,
            sessions,
            activities: to.iter().map(NetworkActivity::from).collect(),
            attribution: "unknown",
        }
    }
}

// ── credentials ─────────────────────────────────────────────────────────────────────────────

/// The credentials that count now, for an engine that loads its configuration (`credentials` with an
/// `id`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CredentialsReply {
    Current(CredentialsTable),
    /// They cannot be told. The engine then loads without any, never with those it had before.
    Unavailable,
}

/// Named like a pushed table; its `id` tells the two apart.
#[derive(Serialize)]
pub(super) struct CredentialsReplyMessage<'a> {
    #[serde(rename = "type")]
    message_type: ControlType,
    id: u64,
    #[serde(flatten)]
    body: CredentialsReplyBody<'a>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum CredentialsReplyBody<'a> {
    Current { credentials: &'a CredentialsTable },
    Unavailable { error: &'static str },
}

impl CredentialsReply {
    pub(super) fn message(&self, id: u64) -> CredentialsReplyMessage<'_> {
        let body = match self {
            Self::Current(credentials) => CredentialsReplyBody::Current { credentials },
            Self::Unavailable => CredentialsReplyBody::Unavailable { error: "credential table unavailable" },
        };
        CredentialsReplyMessage { message_type: ControlType::Credentials, id, body }
    }
}

/// The extension works by a table that was pushed: that one and every earlier one are settled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct CredentialsPublished {
    pub revision: u64,
}

/// Asks the engine to load its configuration again as soon as nothing runs in it (`ReloadRequestMessage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EngineReload {
    /// It had to load without credentials, and has the table of this revision now.
    Credentials { revision: u64 },
    /// What is installed, or what the user changed about its own abilities, is not what it loaded any more.
    Packages { change: u64 },
}

/// How the extension did what an [`EngineReload`] asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReloadReport {
    pub request: EngineReload,
    pub outcome: ReloadOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReloadOutcome {
    Reloaded,
    /// It tries again a few times by itself.
    Failed,
    /// Something runs in it.
    Waiting,
}

#[derive(Deserialize)]
pub(super) struct ReloadReportBody {
    generation: u64,
    outcome: ReloadOutcome,
}

impl From<ReloadReportBody> for ReloadReport {
    fn from(body: ReloadReportBody) -> Self {
        Self { request: EngineReload::of(body.generation), outcome: body.outcome }
    }
}

#[derive(Serialize)]
pub(super) struct ReloadRequestMessage {
    #[serde(rename = "type")]
    message_type: &'static str,
    generation: u64,
    origin: &'static str,
    scope: &'static str,
    items: [(); 0],
    reason: &'static str,
}

impl EngineReload {
    /// The number the extension tells the requests by. It takes two of one number for the same, so those for the
    /// packages are above any revision.
    const PACKAGES: u64 = 1 << 32;

    const fn generation(self) -> u64 {
        match self {
            Self::Credentials { revision } => revision,
            Self::Packages { change } => Self::PACKAGES + change,
        }
    }

    const fn of(generation: u64) -> Self {
        match generation.checked_sub(Self::PACKAGES) {
            Some(change) => Self::Packages { change },
            None => Self::Credentials { revision: generation },
        }
    }

    pub(super) fn message(self) -> ReloadRequestMessage {
        let (origin, reason) = match self {
            Self::Credentials { .. } => ("credential-recovery", "credential recovery"),
            Self::Packages { .. } => ("ledger-commit", "package ledger committed"),
        };
        let (message_type, generation) = (kind::RELOAD_REQUEST, self.generation());
        ReloadRequestMessage { message_type, generation, origin, scope: "global", items: [], reason }
    }
}

// ── the user's tool settings ────────────────────────────────────────────────────────────────

/// The extension wants the user's tool settings written, which it cannot do from inside the fence
/// (`ToolPolicyWriteRequest`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolPolicyWriteRequest {
    /// All records of one document, which takes the place of the one there is.
    Save { partition: ToolPolicyPartition, records: Vec<ToolPolicyRecord> },
    /// Puts a broken document aside, so that the defaults count again.
    Reset { partition: ToolPolicyPartition },
    /// Nothing the extension could read again. It is told so, and nothing is written.
    Malformed,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub(super) enum ToolPolicyWriteBody {
    Save { partition: ToolPolicyPartition, records: Vec<ToolPolicyRecord> },
    Reset { partition: ToolPolicyPartition },
}

impl From<ToolPolicyWriteBody> for ToolPolicyWriteRequest {
    fn from(body: ToolPolicyWriteBody) -> Self {
        match body {
            ToolPolicyWriteBody::Save { partition, records } => Self::Save { partition, records },
            ToolPolicyWriteBody::Reset { partition } => Self::Reset { partition },
        }
    }
}

/// What became of a [`ToolPolicyWriteRequest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ToolPolicyWriteReply {
    Written {
        ok: bool,
        /// Where a broken document was put.
        #[serde(skip_serializing_if = "Option::is_none")]
        backup: Option<String>,
    },
    /// The document there was still counts.
    Failed { error: String },
}

impl ToolPolicyWriteReply {
    pub const fn written(backup: Option<String>) -> Self {
        Self::Written { ok: true, backup }
    }

    pub fn failed(error: impl Into<String>) -> Self {
        Self::Failed { error: error.into() }
    }
}
