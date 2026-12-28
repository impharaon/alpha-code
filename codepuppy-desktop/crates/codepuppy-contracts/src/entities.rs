//! The 16 operable entity groups shared across modules (design §4.1, architecture.json
//! `entities`). Identifiers are distinct types per domain so they cannot be swapped.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::primitives::{Sha256Digest, sha256_prefixed};

/// Validation failure for a textual identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IdError {
    #[error("identifier is empty")]
    Empty,
    #[error("identifier exceeds {max} bytes")]
    TooLong { max: usize },
    #[error("identifier contains a control character")]
    ControlCharacter,
    #[error("identifier does not match its required form")]
    Malformed,
}

/// Longest accepted textual identifier, in bytes.
pub const MAX_ID_BYTES: usize = 1024;

fn validate_id(value: &str) -> Result<(), IdError> {
    if value.is_empty() {
        return Err(IdError::Empty);
    }
    if value.len() > MAX_ID_BYTES {
        return Err(IdError::TooLong { max: MAX_ID_BYTES });
    }
    if value.chars().any(char::is_control) {
        return Err(IdError::ControlCharacter);
    }
    Ok(())
}

macro_rules! string_id {
    ($($(#[$meta:meta])* $name:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
                let value = value.into();
                validate_id(&value)?;
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({:?})", stringify!($name), self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    )+};
}

macro_rules! counter_id {
    ($($(#[$meta:meta])* $name:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(u64);

        impl $name {
            pub const fn new(value: u64) -> Self {
                Self(value)
            }

            pub const fn get(&self) -> u64 {
                self.0
            }

            /// The following value; saturates instead of wrapping.
            pub const fn next(&self) -> Self {
                Self(self.0.saturating_add(1))
            }
        }
    )+};
}

macro_rules! digest_id {
    ($($(#[$meta:meta])* $name:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(#[serde(with = "sha256_prefixed")] Sha256Digest);

        impl $name {
            pub const fn new(digest: Sha256Digest) -> Self {
                Self(digest)
            }

            pub const fn digest(&self) -> &Sha256Digest {
                &self.0
            }
        }
    )+};
}

// ── channel-layout ───────────────────────────────────────────────────────────────────────
// `BuildChannel` and `DataRootLayout` live in `crate::layout` and are re-exported here.
pub use crate::layout::{BuildChannel, DataRootLayout};

// ── account-identity ─────────────────────────────────────────────────────────────────────
string_id! {
    /// Stable account identity issued by the account service.
    AccountId;
}
counter_id! {
    /// Increments on every sign-in, sign-out or account switch; stale receipts are dropped.
    AccountEpoch;
}

/// Credential purpose of a cloud request (`CloudAuth` union).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloudAuthMode {
    PlatformAccess,
    ArchiveAccess,
    None,
}

// ── server-connection ────────────────────────────────────────────────────────────────────
counter_id! {
    /// Generation of one engine process or connection; restarts increment it.
    EngineGeneration;
}

/// What an engine process serves. There is one: conversations and automation runs share the primary engine
/// (U-28), which tells the runs apart by their sessions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EnginePurpose {
    Interactive,
}

impl EnginePurpose {
    pub const ALL: [EnginePurpose; 1] = [EnginePurpose::Interactive];
}

string_id! {
    /// Normalised server endpoint (origin plus optional base path).
    ServerEndpoint;
}

/// Who started and therefore stops a server.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ServerOwner {
    Managed,
    External,
    Wsl { distro: String },
}

/// Identity of one server connection: endpoint, owner and engine generation.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConnectionKey {
    pub endpoint: ServerEndpoint,
    pub owner: ServerOwner,
    pub generation: EngineGeneration,
}

// ── window-navigation ────────────────────────────────────────────────────────────────────
counter_id! {
    /// Window identity within one application instance.
    WindowId;
}

/// Top-level mode of a window (ADR-056).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SurfaceMode {
    Chat,
    Extensions,
    Automations,
    Settings,
}

/// Whether a window region can currently receive input and show native views.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OcclusionState {
    Visible,
    Occluded,
    Minimized,
    Hidden,
}

// ── workspace-identity ───────────────────────────────────────────────────────────────────
string_id! {
    ProjectId;
    WorkspaceId;
}

/// A normalised absolute directory: no empty, `.` or `..` segments and no trailing separator. A
/// Windows network directory is written as Windows writes it, `\\server\share` with any folders
/// below it.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CanonicalDirectory(String);

impl CanonicalDirectory {
    pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        validate_id(&value)?;
        let normalized = value.replace('\\', "/");
        if let Some(unc) = value.strip_prefix(r"\\").and(normalized.get(2..)) {
            // `\\server\share[\folder…]`. A `?` or `.` in the server's place is a device or verbatim
            // path, which names no directory of a server.
            let segments: Vec<&str> = unc.split('/').collect();
            let malformed = segments.len() < 2
                || segments.first() == Some(&"?")
                || segments.iter().any(|segment| segment.is_empty() || *segment == "." || *segment == "..");
            return if malformed { Err(IdError::Malformed) } else { Ok(Self(value)) };
        }
        let body = if let Some(rest) = normalized.strip_prefix('/') {
            rest
        } else {
            let mut chars = normalized.chars();
            match (chars.next(), chars.next(), chars.next()) {
                (Some(drive), Some(':'), Some('/')) if drive.is_ascii_alphabetic() => normalized.get(3..).unwrap_or(""),
                _ => return Err(IdError::Malformed),
            }
        };
        if body.is_empty() {
            return Ok(Self(value));
        }
        if body.split('/').any(|segment| segment.is_empty() || segment == "." || segment == "..") {
            return Err(IdError::Malformed);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CanonicalDirectory {
    type Error = IdError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<CanonicalDirectory> for String {
    fn from(value: CanonicalDirectory) -> Self {
        value.0
    }
}

impl fmt::Debug for CanonicalDirectory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CanonicalDirectory({:?})", self.0)
    }
}

/// Mapping between a WSL distribution path and the host path, kept with its distro.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WslPathMapping {
    pub distro: String,
    pub linux_path: String,
    pub host_path: CanonicalDirectory,
}

// ── session-turn ─────────────────────────────────────────────────────────────────────────
string_id! {
    SessionId;
    MessageId;
    PartId;
    TurnId;
    InboxItemId;
    /// Id of a question a model or connector asks (the engine's `frm_…`).
    ElicitationRequestId;
}
pub use crate::session::PromptDelivery;

// ── model-identity ───────────────────────────────────────────────────────────────────────
pub use crate::models::{ModelId, ModelKey, ModelSource, ProviderId, ReasoningVariantId};

// ── tool-identity ────────────────────────────────────────────────────────────────────────
string_id! {
    /// Canonical tool identity key (ADR-041).
    CanonicalToolId;
}

/// Where a tool was registered (ADR-041 `ToolIdentitySource`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolOrigin {
    Builtin,
    BuiltinV2,
    Plugin,
    Mcp,
    Host,
}

/// Evidence that a tool is supplied by CodePuppy itself.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ToolAuthority {
    NotAsserted,
    CodepuppyCloud {
        #[serde(rename = "bindingId")]
        binding_id: String,
        #[serde(rename = "evidenceDigest", with = "sha256_prefixed")]
        evidence_digest: Sha256Digest,
    },
    CodepuppyBundled {
        #[serde(rename = "bindingId")]
        binding_id: String,
        #[serde(rename = "evidenceDigest", with = "sha256_prefixed")]
        evidence_digest: Sha256Digest,
    },
}

/// Where a tool executes.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ToolLocation {
    Local,
    Remote { host: String },
}

/// Rule-based risk of a tool call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RiskClassification {
    Low,
    Mid,
    High,
}

// ── approval-grant ───────────────────────────────────────────────────────────────────────
string_id! {
    ApprovalRequestId;
    DecisionId;
}
digest_id! {
    /// Fingerprint of the exact facts shown to the user for one approval request.
    PermissionFingerprint;
}

/// How far an approval reaches.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ApprovalScope {
    Once,
    Session,
    Project {
        #[serde(rename = "projectId")]
        project_id: ProjectId,
        #[serde(rename = "workspaceKey")]
        workspace_key: String,
    },
    User,
}

/// Durable receipt of one approval decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalReceipt {
    pub decision_id: DecisionId,
    pub request_id: ApprovalRequestId,
    pub fingerprint: PermissionFingerprint,
    pub scope: ApprovalScope,
    pub decided_at: crate::primitives::UtcTimestamp,
    pub fence: crate::primitives::EpochFence,
}

// ── package-component ────────────────────────────────────────────────────────────────────
string_id! {
    PackageId;
    HostCodeAttemptId;
}

/// Where a package is installed.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum InstallScope {
    Global,
    Project {
        #[serde(rename = "projectId")]
        project_id: ProjectId,
    },
}

/// Component kinds a package can contribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComponentKind {
    Skill,
    Agent,
    Command,
    Mcp,
    Plugin,
    Hook,
    Monitor,
    Lsp,
    OutputStyle,
    Cloud,
}

digest_id! {
    /// Digest of installed package content.
    ContentDigest;
}

// ── automation-run ───────────────────────────────────────────────────────────────────────
string_id! {
    AutomationId;
    AutomationRunId;
}

/// Reference to the prompt staged for one automation run before it is steered.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedPromptRef {
    pub run_id: AutomationRunId,
    pub session_id: SessionId,
    pub message_id: MessageId,
}

// ── cloud-artifact ───────────────────────────────────────────────────────────────────────
string_id! {
    CloudJobId;
    CloudScheduleId;
    RequestId;
    ArtifactId;
}

/// Reopenable preview source (ADR-058 `PreviewSource`), never a transient view handle.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PreviewResourceRef {
    WorkspaceFile {
        #[serde(rename = "workspaceId")]
        workspace_id: WorkspaceId,
        #[serde(rename = "relativePath")]
        relative_path: String,
    },
    RunArtifact {
        #[serde(rename = "jobId")]
        job_id: CloudJobId,
        #[serde(rename = "artifactId")]
        artifact_id: ArtifactId,
    },
    McpAppView {
        #[serde(rename = "viewId")]
        view_id: McpAppViewId,
    },
    RichBlock {
        #[serde(rename = "messageId")]
        message_id: MessageId,
        #[serde(rename = "partId")]
        part_id: PartId,
    },
    /// A block of an answer by itself, as it was when it was opened. Whoever opened it keeps its text.
    AnswerBlock {
        /// The words after its fence: its language, and what else is said there.
        info: String,
        #[serde(rename = "contentHash")]
        digest: Sha256Digest,
    },
}

/// One call of a tool of a connector in a chat: the step itself, or one of those the script of a step made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorCallRef {
    /// What the engine calls this very call. What goes on after it is told by that.
    pub call_id: String,
    /// What the engine calls the connector.
    pub connector: String,
    pub tool: String,
    /// What the connector shows the result in, if it has something for that.
    pub view: Option<ConnectorViewRef>,
}

/// A view of a connector: which one it is of, and what that one calls it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ConnectorViewRef {
    /// Of this very connector as it was set up then, whatever goes by its name now.
    pub server_key: String,
    pub resource_uri: String,
}

// ── web-carrier ──────────────────────────────────────────────────────────────────────────
/// The four closed isolated web surface profiles (E1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WebSurfaceProfile {
    WalletSession,
    McpAppSandbox,
    HtmlPreviewSandbox,
    OffscreenHtmlCapture,
}

impl WebSurfaceProfile {
    pub const ALL: [WebSurfaceProfile; 4] = [
        WebSurfaceProfile::WalletSession,
        WebSurfaceProfile::McpAppSandbox,
        WebSurfaceProfile::HtmlPreviewSandbox,
        WebSurfaceProfile::OffscreenHtmlCapture,
    ];
}

string_id! {
    McpAppViewId;
}

// ── release-signing ──────────────────────────────────────────────────────────────────────
/// Distribution channel of a release manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReleaseChannel {
    Stable,
    Preview,
    Dev,
}

string_id! {
    SigningKeyId;
}
digest_id! {
    ArtifactDigest;
}

// ── ui-command-i18n ──────────────────────────────────────────────────────────────────────
string_id! {
    /// Closed command identifier used by menus, shortcuts and buttons.
    CommandId;
    /// Typed message key resolved by the UI catalog.
    I18nKey;
}

/// Stable accessibility and test key of the form `domain/control`.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct A11yNodeKey(String);

impl A11yNodeKey {
    pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        validate_id(&value)?;
        match value.split_once('/') {
            Some((domain, control)) if !domain.is_empty() && !control.is_empty() => Ok(Self(value)),
            _ => Err(IdError::Malformed),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for A11yNodeKey {
    type Error = IdError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<A11yNodeKey> for String {
    fn from(value: A11yNodeKey) -> Self {
        value.0
    }
}

impl fmt::Debug for A11yNodeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "A11yNodeKey({:?})", self.0)
    }
}

// ── concurrency-token ────────────────────────────────────────────────────────────────────
pub use crate::primitives::{EpochFence, RevisionToken};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn string_ids_reject_empty_control_and_oversized_values() {
        assert_eq!(SessionId::new(""), Err(IdError::Empty));
        assert_eq!(SessionId::new("a\nb"), Err(IdError::ControlCharacter));
        assert_eq!(SessionId::new("x".repeat(MAX_ID_BYTES + 1)), Err(IdError::TooLong { max: MAX_ID_BYTES }));
        let id = SessionId::new("ses_01").unwrap();
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"ses_01\"");
        assert!(serde_json::from_str::<SessionId>("\"\"").is_err());
    }

    #[test]
    fn canonical_directory_requires_normalised_absolute_paths() {
        assert!(CanonicalDirectory::new("/Users/a/project").is_ok());
        assert!(CanonicalDirectory::new("/").is_ok());
        assert!(CanonicalDirectory::new("C:\\work\\repo").is_ok());
        assert!(CanonicalDirectory::new("relative/path").is_err());
        assert!(CanonicalDirectory::new("/a/../b").is_err());
        assert!(CanonicalDirectory::new("/a/./b").is_err());
        assert!(CanonicalDirectory::new("/a/b/").is_err());
    }

    #[test]
    fn canonical_directory_admits_a_windows_share_and_no_other_double_separator() {
        for share in [r"\\server\share", r"\\server\share\team\repo", r"\\10.0.0.4\work", r"\\server\share/team"] {
            let directory = CanonicalDirectory::new(share).unwrap();
            assert_eq!(directory.as_str(), share, "kept as written");
        }
        for refused in [
            r"\\",
            r"\\server",
            r"\\server\",
            r"\\server\share\",
            r"\\server\\share",
            r"\\\server\share",
            r"\\server\share\..\other",
            r"\\server\share\.",
            r"\\?\C:\work",
            r"\\?\UNC\server\share",
            r"\\.\pipe\name",
            "//server/share",
            "//foo",
        ] {
            assert_eq!(CanonicalDirectory::new(refused), Err(IdError::Malformed), "{refused}");
        }
    }

    #[test]
    fn a11y_keys_use_the_domain_control_form() {
        assert!(A11yNodeKey::new("models/picker").is_ok());
        assert!(A11yNodeKey::new("picker").is_err());
        assert!(A11yNodeKey::new("/picker").is_err());
    }

    #[test]
    fn tool_authority_wire_form_matches_adr041() {
        let digest = Sha256Digest::from_bytes([0xab; 32]);
        let authority = ToolAuthority::CodepuppyCloud {
            binding_id: String::from("native:codepuppy-cloud"),
            evidence_digest: digest,
        };
        let json = serde_json::to_string(&authority).unwrap();
        assert_eq!(
            json,
            format!(
                r#"{{"kind":"codepuppy-cloud","bindingId":"native:codepuppy-cloud","evidenceDigest":"sha256:{}"}}"#,
                "ab".repeat(32)
            )
        );
        let back: ToolAuthority = serde_json::from_str(&json).unwrap();
        assert_eq!(back, authority);
        assert_eq!(serde_json::to_string(&ToolAuthority::NotAsserted).unwrap(), r#"{"kind":"not-asserted"}"#);
    }

    #[test]
    fn counters_saturate_instead_of_wrapping() {
        assert_eq!(AccountEpoch::new(u64::MAX).next(), AccountEpoch::new(u64::MAX));
        assert_eq!(EngineGeneration::new(1).next(), EngineGeneration::new(2));
    }
}
