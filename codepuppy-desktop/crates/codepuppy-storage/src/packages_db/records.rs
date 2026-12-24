//! Typed rows of the extensions ledger. Every closed column (`CHECK (... IN (...))`) is a closed enum
//! here; free-form documents (`manifest_json`, `record_json`, ...) stay the domain's bytes and are only
//! checked to be JSON before they are stored.

use std::collections::BTreeMap;
use std::sync::Arc;

use codepuppy_contracts::entities::{
    CanonicalDirectory, ContentDigest, EngineGeneration, HostCodeAttemptId, InstallScope, PackageId, ProjectId,
};
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, UtcTimestamp};
use codepuppy_extensions::definition::PackageTexts;
use codepuppy_extensions::facts::PackageFacts;

/// Where a package row lives. A project row carries the project's key and its canonical folder.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LedgerScope {
    Global,
    Project { project: ProjectId, path: CanonicalDirectory },
}

impl LedgerScope {
    pub(super) const fn kind(&self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project { .. } => "project",
        }
    }

    pub(super) fn key(&self) -> &str {
        match self {
            Self::Global => "",
            Self::Project { project, .. } => project.as_str(),
        }
    }

    pub(super) fn path(&self) -> Option<&str> {
        match self {
            Self::Global => None,
            Self::Project { path, .. } => Some(path.as_str()),
        }
    }

    /// The contract scope of this row.
    pub fn install_scope(&self) -> InstallScope {
        match self {
            Self::Global => InstallScope::Global,
            Self::Project { project, .. } => InstallScope::Project { project_id: project.clone() },
        }
    }
}

/// `(scope, scope_key)` columns of a contract scope.
pub(super) fn scope_columns(scope: &InstallScope) -> (&'static str, &str) {
    match scope {
        InstallScope::Global => ("global", ""),
        InstallScope::Project { project_id } => ("project", project_id.as_str()),
    }
}

/// How a package's files are present: a content-addressed copy, or a link to a folder the user owns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Materialization {
    Copy { content: ContentDigest },
    Link { root: CanonicalDirectory },
}

/// `desired_state` of a package row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DesiredState {
    Enabled,
    Disabled,
}

impl DesiredState {
    pub(super) const fn column(self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
        }
    }

    pub(super) const fn from_enabled(enabled: bool) -> Self {
        if enabled { Self::Enabled } else { Self::Disabled }
    }
}

/// `components.kind`: the closed set the schema accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LedgerComponentKind {
    Skill,
    Agent,
    Command,
    Mcp,
    Hook,
    Lsp,
    Monitor,
    OutputStyle,
    /// Host code that runs inside the engine process (needs `policy_resources_json`).
    HostPlugin,
    Cloud,
}

impl LedgerComponentKind {
    pub const ALL: [LedgerComponentKind; 10] = [
        Self::Skill,
        Self::Agent,
        Self::Command,
        Self::Mcp,
        Self::Hook,
        Self::Lsp,
        Self::Monitor,
        Self::OutputStyle,
        Self::HostPlugin,
        Self::Cloud,
    ];

    pub(super) const fn column(self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::Agent => "agent",
            Self::Command => "command",
            Self::Mcp => "mcp",
            Self::Hook => "hook",
            Self::Lsp => "lsp",
            Self::Monitor => "monitor",
            Self::OutputStyle => "output-style",
            Self::HostPlugin => "opencode-plugin",
            Self::Cloud => "cloud",
        }
    }

    pub(super) fn from_column(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.column() == text)
    }
}

/// One component a package contributes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentRecord {
    pub kind: LedgerComponentKind,
    pub name: String,
    pub entry_id: String,
    pub component_digest: Sha256Digest,
    pub enabled: bool,
    /// Required exactly for [`LedgerComponentKind::HostPlugin`] (schema check).
    pub policy_resources_json: Option<String>,
    /// Isolated runtime tree of a host plugin, if it has one.
    pub runtime: Option<ContentDigest>,
}

/// A capability the user granted when installing. `host-code` must name its source key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantRecord {
    pub capability: String,
    pub source_key: Option<String>,
}

/// What the user set for an installed package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageConfig {
    /// The JSON text of every option that was set, by its key.
    pub options: BTreeMap<String, String>,
    /// The credentials that were entered, by the id the definition gives each.
    pub secrets: BTreeMap<String, Redacted<String>>,
}

/// Everything one install or update commits for a package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageInstall {
    pub package_id: PackageId,
    pub scope: LedgerScope,
    /// The validated package definition, as JSON.
    pub manifest_json: String,
    pub manifest_digest: Sha256Digest,
    pub materialization: Materialization,
    pub desired_state: DesiredState,
    pub source_key: Option<String>,
    pub install_metadata_json: Option<String>,
    /// Seeded by the application rather than installed by the user.
    pub preinstalled: bool,
    pub components: Vec<ComponentRecord>,
    pub grants: Vec<GrantRecord>,
}

/// A package row's identity: its id in a scope.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PackageKey {
    pub id: PackageId,
    pub scope: InstallScope,
}

/// A committed component as read back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerComponent {
    pub kind: LedgerComponentKind,
    pub name: String,
    pub entry_id: String,
    pub enabled: bool,
}

/// A committed package as read back. Only committed rows are ever visible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerPackage {
    pub key: PackageKey,
    pub project_path: Option<CanonicalDirectory>,
    pub manifest_digest: Sha256Digest,
    pub content: Option<ContentDigest>,
    pub generation: u64,
    pub previous_digest: Option<Sha256Digest>,
    pub enabled: bool,
    pub preinstalled: bool,
    /// What its definition calls it; `None` for a definition without a name.
    pub texts: Option<PackageTexts>,
    /// What its definition tells of it and its parts.
    pub facts: Arc<PackageFacts>,
    /// Whether it came from the catalog or with the app.
    pub is_from_catalog: bool,
    pub components: Vec<LedgerComponent>,
}

impl LedgerPackage {
    /// The extensions domain's view of this committed row. A linked package has no content copy and
    /// is identified by its manifest digest.
    pub fn installed_package(&self) -> codepuppy_extensions::InstalledPackage {
        codepuppy_extensions::InstalledPackage {
            id: self.key.id.clone(),
            scope: self.key.scope.clone(),
            content: self.content.unwrap_or_else(|| ContentDigest::new(self.manifest_digest)),
            enabled: self.enabled,
        }
    }
}

/// The user's decision about one project's own extensions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrustDecision {
    Trusted,
    Denied,
}

impl TrustDecision {
    pub(crate) const fn column(self) -> &'static str {
        match self {
            Self::Trusted => "trusted",
            Self::Denied => "denied",
        }
    }

    pub(super) fn from_column(text: &str) -> Option<Self> {
        match text {
            "trusted" => Some(Self::Trusted),
            "denied" => Some(Self::Denied),
            _ => None,
        }
    }
}

/// One `project_trust` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectTrustRecord {
    pub project: ProjectId,
    pub path: CanonicalDirectory,
    pub decision: TrustDecision,
    /// Version of the prompt the user answered; a newer prompt asks again.
    pub prompt_version: u32,
    pub decided_at: UtcTimestamp,
}

/// Scope of a remote MCP skill consent. Standalone servers need no package, so there is no package key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ConsentScope {
    Global,
    Project(ProjectId),
}

impl ConsentScope {
    pub(super) fn columns(&self) -> (&'static str, &str) {
        match self {
            Self::Global => ("global", ""),
            Self::Project(project) => ("project", project.as_str()),
        }
    }
}

/// Identity of one remote skill a server offers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SkillConsentKey {
    pub scope: ConsentScope,
    pub server_key: String,
    pub skill_id: String,
}

/// One `connections` row: the connector authorization record is the domain's JSON document (local app
/// endpoints, container connectors, OAuth bindings); it survives removal of the package bound to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionRecord {
    pub connection_id: String,
    /// The package the record is bound to, if any.
    pub package: Option<PackageKey>,
    pub record_json: String,
}

/// `host_code_attempts.phase`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostCodePhase {
    Importing,
    Active,
    Healthy,
    PlannedStop,
    Failed,
}

impl HostCodePhase {
    pub(super) const fn column(self) -> &'static str {
        match self {
            Self::Importing => "importing",
            Self::Active => "active",
            Self::Healthy => "healthy",
            Self::PlannedStop => "planned-stop",
            Self::Failed => "failed",
        }
    }
}

/// One host-code attempt of an installed package's entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostCodeAttemptRecord {
    pub attempt: HostCodeAttemptId,
    pub package: PackageKey,
    pub entry_id: String,
    pub directory: CanonicalDirectory,
    pub generation: EngineGeneration,
    pub runtime: ContentDigest,
    pub started_at: UtcTimestamp,
    pub phase: HostCodePhase,
}

/// The signed catalog target a `channel:*` document points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelTarget {
    pub catalog_version: String,
    pub sha256: Sha256Digest,
}

/// Durable high-water mark of one verified catalog trust document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelStateRecord {
    pub document: String,
    pub sequence: u64,
    pub sha256: Sha256Digest,
    pub expires: UtcTimestamp,
    pub verified_at: UtcTimestamp,
    /// Present exactly for `channel:*` documents (schema check).
    pub target: Option<ChannelTarget>,
}

/// What recording a verified channel document did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelUpdate {
    /// The mark advanced (or was first recorded).
    Advanced,
    /// The same signed bytes were verified again; the first durable receipt is kept.
    Unchanged,
}

/// `components.trip_reason`: why a package's host code was quarantined (the schema's closed set).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostCodeTripReason {
    LoadFailed,
    EngineExit,
    StartupStall,
    HeartbeatLost,
    IncompleteStart,
    ReservedId,
}

impl HostCodeTripReason {
    pub const ALL: [HostCodeTripReason; 6] = [
        Self::LoadFailed,
        Self::EngineExit,
        Self::StartupStall,
        Self::HeartbeatLost,
        Self::IncompleteStart,
        Self::ReservedId,
    ];

    pub(super) const fn column(self) -> &'static str {
        match self {
            Self::LoadFailed => "load-failed",
            Self::EngineExit => "engine-exit",
            Self::StartupStall => "startup-stall",
            Self::HeartbeatLost => "heartbeat-lost",
            Self::IncompleteStart => "incomplete-start",
            Self::ReservedId => "reserved-id",
        }
    }

    pub(super) fn from_column(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.column() == text)
    }
}

/// Quarantines the host code of one installed package: its host plugin components are tripped and
/// disabled, and the named attempts that were still live are marked failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostCodeQuarantine {
    pub package: PackageKey,
    pub reason: HostCodeTripReason,
    /// Attempts of this package the failure ends; other packages' attempts are never touched.
    pub attempts: Vec<HostCodeAttemptId>,
    pub at: UtcTimestamp,
}

/// A package whose host code is quarantined, as read back after a restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuarantinedPackage {
    pub package: PackageKey,
    pub reason: HostCodeTripReason,
    pub tripped_at: UtcTimestamp,
    /// Crashes counted on its host plugin components so far.
    pub crash_count: u32,
}
