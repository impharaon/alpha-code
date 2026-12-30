//! Typed rows of the extensions ledger. Every closed column (`CHECK (... IN (...))`) is a closed enum
//! here; free-form documents (`manifest_json`, `record_json`, ...) stay the domain's bytes and are only
//! checked to be JSON before they are stored.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use codepuppy_contracts::entities::{
    CanonicalDirectory, ContentDigest, EngineGeneration, HostCodeAttemptId, InstallScope, PackageId, ProjectId,
};
use codepuppy_contracts::primitives::{Redacted, Sha256Digest, UtcTimestamp};
/// `components.kind`: the closed set the schema accepts.
pub use codepuppy_extensions::admission::LedgerEntryKind as LedgerComponentKind;
use codepuppy_extensions::definition::{DefinitionEntry, PackageDefinition, PackageTexts};
use codepuppy_extensions::facts::PackageFacts;
use codepuppy_extensions::host_code::HostCodeRuntime;
pub use codepuppy_extensions::key::PackageKey;
use codepuppy_extensions::key::counts_in;
use codepuppy_extensions::sources::newer::Here;
use codepuppy_extensions::supervisor::{AttemptPhase, BeginAttempt, TripReason};

use super::SealedSecrets;

/// Where a package row lives. A project row carries the project's key and its canonical folder.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LedgerScope {
    Global,
    Project { project: ProjectId, path: CanonicalDirectory },
}

impl LedgerScope {
    /// That of `scope`, whose project is the folder `path`. `None` where the two are not of one kind.
    pub fn of(scope: InstallScope, path: Option<CanonicalDirectory>) -> Option<Self> {
        match (scope, path) {
            (InstallScope::Global, None) => Some(Self::Global),
            (InstallScope::Project { project_id: project }, Some(path)) => Some(Self::Project { project, path }),
            (InstallScope::Global, Some(_)) | (InstallScope::Project { .. }, None) => None,
        }
    }

    /// That of `scope` where the project `here` is open. A package of a project goes there while it is, and never into
    /// another one.
    pub fn open_at(scope: InstallScope, here: Option<(ProjectId, CanonicalDirectory)>) -> Option<Self> {
        match (scope, here) {
            (InstallScope::Global, _) => Some(Self::Global),
            (InstallScope::Project { project_id }, Some((project, path))) if project == project_id => {
                Some(Self::Project { project, path })
            }
            (InstallScope::Project { .. }, _) => None,
        }
    }

    /// That of the project in `folder`, or of all of them without one. It has to be one of the `open` ones: only then the
    /// user has let this application into it.
    pub fn open_in(
        folder: Option<&CanonicalDirectory>,
        open: impl IntoIterator<Item = (ProjectId, CanonicalDirectory)>,
    ) -> Option<Self> {
        let Some(folder) = folder else { return Some(Self::Global) };
        let (project, path) = open.into_iter().find(|(_, open)| open == folder)?;
        Some(Self::Project { project, path })
    }

    /// The folder of the one project it is about; `None` for all of them.
    pub const fn project_path(&self) -> Option<&CanonicalDirectory> {
        match self {
            Self::Global => None,
            Self::Project { path, .. } => Some(path),
        }
    }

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
        self.project_path().map(CanonicalDirectory::as_str)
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

/// The content digest a committed package is identified by (its content tree, or its manifest
/// digest for a linked package without a copied tree).
pub fn content_of(package: &LedgerPackage) -> ContentDigest {
    package.content.unwrap_or_else(|| ContentDigest::new(package.manifest_digest))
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

impl ComponentRecord {
    /// The parts of `definition` as they are installed, all of them on: each under the one of `names` at its place, or
    /// else as its author calls it, with the sealed `runtime` of its code.
    pub fn all_of(definition: &PackageDefinition, names: Vec<String>, runtime: Option<&HostCodeRuntime>) -> Vec<Self> {
        let names = names.into_iter().map(Some).chain(std::iter::repeat(None));
        let part = |(entry, name): (&DefinitionEntry, Option<String>)| Self {
            kind: entry.kind,
            name: name.unwrap_or_else(|| entry.name.clone()),
            entry_id: entry.id.clone(),
            component_digest: definition.digest,
            enabled: true,
            policy_resources_json: None,
            runtime: runtime.filter(|_| entry.kind == LedgerComponentKind::HostPlugin).map(|runtime| runtime.digest),
        };
        definition.entries.iter().zip(names).map(part).collect()
    }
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

/// A [`PackageConfig`] as a change of the ledger takes it: its credentials are sealed by then, so that no change waits
/// for the key store of the system ([`SecretSealPlan`](super::SecretSealPlan)).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SealedConfig {
    /// The JSON text of every option that was set, by its key.
    pub options: BTreeMap<String, String>,
    pub secrets: SealedSecrets,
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
    /// How it stands for whoever looks for something newer: the catalogue has the version `offered`, or has it no more.
    pub fn beside<'a>(&'a self, offered: Option<&'a str>, is_withdrawn: bool) -> Here<'a> {
        let Self { key, manifest_digest: manifest, facts, is_from_catalog, .. } = self;
        Here { key, manifest, facts, is_from_catalog: *is_from_catalog, offered, is_withdrawn }
    }

    /// The extensions domain's view of this committed row. A linked package has no content copy and
    /// is identified by its manifest digest.
    pub fn installed_package(&self) -> codepuppy_extensions::InstalledPackage {
        codepuppy_extensions::InstalledPackage {
            id: self.key.id.clone(),
            scope: self.key.scope.clone(),
            content: self.content.unwrap_or_else(|| ContentDigest::new(self.manifest_digest)),
            files: self.facts.files.clone(),
            enabled: self.enabled,
        }
    }

    /// Whether it is on, with any of its parts.
    pub fn is_on(&self) -> bool {
        self.enabled && (self.components.is_empty() || self.components.iter().any(|part| part.enabled))
    }

    /// Whether the part `entry` of it is switched on.
    pub fn has_on(&self, entry: &str) -> bool {
        self.components.iter().any(|part| part.entry_id == entry && part.enabled)
    }

    /// Whether code of it runs inside the engine.
    pub fn runs_code(&self) -> bool {
        self.components.iter().any(|part| part.kind == LedgerComponentKind::HostPlugin)
    }

    /// Whether it counts in the folder an engine calls `directory`.
    pub fn counts_at(&self, directory: &str) -> bool {
        let project = self.project_path.as_ref();
        project.is_none() || CanonicalDirectory::new(directory).is_ok_and(|folder| counts_in(project, &folder))
    }

    /// What the engine calls its connectors.
    pub fn connectors(&self) -> BTreeSet<String> {
        let connectors = self.components.iter().filter(|part| part.kind == LedgerComponentKind::Mcp);
        connectors.map(|part| part.name.clone()).collect()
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

impl From<AttemptPhase> for HostCodePhase {
    fn from(phase: AttemptPhase) -> Self {
        match phase {
            AttemptPhase::Importing => Self::Importing,
            AttemptPhase::Active => Self::Active,
            AttemptPhase::Healthy => Self::Healthy,
            AttemptPhase::PlannedStop => Self::PlannedStop,
            AttemptPhase::Failed { .. } => Self::Failed,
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

impl HostCodeAttemptRecord {
    /// What the supervisor is told of it.
    pub fn begun(&self) -> BeginAttempt {
        BeginAttempt {
            attempt_id: self.attempt.clone(),
            package: self.package.clone(),
            generation: self.generation,
            started_at: self.started_at,
        }
    }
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

/// `components.trip_reason` (the schema's closed set). In which way the engine went is not kept.
pub(super) const fn trip_column(reason: TripReason) -> &'static str {
    match reason {
        TripReason::ImportCrash => "load-failed",
        TripReason::ReservedId => "reserved-id",
        TripReason::HandshakeTimeout => "startup-stall",
        TripReason::HeartbeatStall => "heartbeat-lost",
        TripReason::IncompleteStart => "incomplete-start",
        TripReason::UncaughtException | TripReason::SidecarUnexpectedExit | TripReason::RepeatedCrashThreshold => {
            "engine-exit"
        }
    }
}

pub(super) fn trip_from_column(text: &str) -> Option<TripReason> {
    let kept = [
        TripReason::ImportCrash,
        TripReason::ReservedId,
        TripReason::HandshakeTimeout,
        TripReason::HeartbeatStall,
        TripReason::IncompleteStart,
        TripReason::SidecarUnexpectedExit,
    ];
    kept.into_iter().find(|reason| trip_column(*reason) == text)
}
