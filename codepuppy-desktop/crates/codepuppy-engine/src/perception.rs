//! Agent-perception materializer (ADR-015#prompts, ADR-052#package, T11; writer `engine-config-projection`).
//!
//! The model sees the harness through what the engine projection hands it. This module plans
//! four perception surfaces from typed inputs and writes the two that live in files:
//!
//! 1. the identity and behavior markdown, each under a UTF-8 byte budget (never truncated);
//! 2. the active instruction files and factory skill directories;
//! 3. the effective endpoint route and cloud-capability availability;
//! 4. the visible runtime plugins and connectors.
//!
//! The markdown is rendered by its owner and arrives here as text; this module neither writes
//! copy nor decides capabilities. All four surfaces feed one deterministic fingerprint: a
//! Location reload is needed only when it changes. Paths come from `codepuppy-storage` (G1).

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use codepuppy_contracts::entities::{CanonicalDirectory, ContentDigest};
use codepuppy_contracts::layout::{LayoutError, LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::primitives::MutationFailure;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_storage::{WriteHardening, read_raw, writable_path, write_durable};

/// A perception surface held to a byte budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PerceptionSurface {
    Identity,
    Behavior,
}

/// UTF-8 byte budgets of the markdown surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerceptionBudgets {
    pub identity_bytes: usize,
    pub behavior_bytes: usize,
}

/// Why a perception plan could not be made.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PerceptionError {
    #[error("the {surface:?} surface has {actual_bytes} bytes, over its {limit_bytes}-byte budget")]
    PerceptionBudgetExceeded { surface: PerceptionSurface, actual_bytes: usize, limit_bytes: usize },
    #[error("instruction file {0:?} is not an absolute normalised path")]
    InvalidInstructionPath(String),
    #[error("the runtime lists {0:?} twice")]
    DuplicateRuntimeEntry(String),
}

/// Which route endpoint requests take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EndpointRouteMode {
    Direct,
    Relay,
}

/// Whether CodePuppy's cloud tools are available to the model this generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CloudCapability {
    Ready,
    SignedOut,
    /// The kill switch removed CodePuppy's own web legs.
    KillSwitch,
}

/// Effective route and cloud availability (surface 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CapabilitySummary {
    pub endpoint_route: EndpointRouteMode,
    pub cloud: CloudCapability,
}

/// State of a connector the model may see.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ConnectorVisibility {
    Connected,
    Pending,
    Failed,
    Disabled,
}

/// A plugin loaded in the engine.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VisiblePlugin {
    pub id: String,
    pub content: Option<ContentDigest>,
}

/// A connector and the tools it contributes.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VisibleConnector {
    pub server: String,
    pub visibility: ConnectorVisibility,
    pub tools: Vec<String>,
}

/// Runtime plugins and connectors (surface 4).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeVisibility {
    pub plugins: Vec<VisiblePlugin>,
    pub connectors: Vec<VisibleConnector>,
}

/// Everything one perception plan is made from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PerceptionInputs {
    pub identity_markdown: String,
    pub behavior_markdown: String,
    pub instruction_files: Vec<String>,
    pub skill_directories: Vec<CanonicalDirectory>,
    pub capabilities: CapabilitySummary,
    pub runtime: RuntimeVisibility,
}

/// Exact, deterministic encoding of a plan. Two plans have equal fingerprints exactly when
/// every surface is equal; the bytes are compared, not a hash of them, so there are no
/// collisions.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PerceptionFingerprint(Vec<u8>);

impl fmt::Debug for PerceptionFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PerceptionFingerprint({} bytes)", self.0.len())
    }
}

/// Whether the engine Location must reload to see a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadDecision {
    Reload,
    Skip,
}

/// The planned perception surfaces, normalised.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PerceptionPlan {
    identity: Vec<u8>,
    behavior: Vec<u8>,
    instruction_files: Vec<String>,
    skill_directories: Vec<CanonicalDirectory>,
    capabilities: CapabilitySummary,
    runtime: RuntimeVisibility,
    fingerprint: PerceptionFingerprint,
}

impl PerceptionPlan {
    pub fn identity(&self) -> &[u8] {
        &self.identity
    }

    pub fn behavior(&self) -> &[u8] {
        &self.behavior
    }

    /// Instruction files, sorted and without duplicates.
    pub fn instruction_files(&self) -> &[String] {
        &self.instruction_files
    }

    /// Factory skill directories, sorted and without duplicates.
    pub fn skill_directories(&self) -> &[CanonicalDirectory] {
        &self.skill_directories
    }

    pub fn capabilities(&self) -> CapabilitySummary {
        self.capabilities
    }

    pub fn runtime(&self) -> &RuntimeVisibility {
        &self.runtime
    }

    pub fn fingerprint(&self) -> &PerceptionFingerprint {
        &self.fingerprint
    }

    /// `Reload` unless `applied` is the fingerprint of an equal plan.
    pub fn reload_decision(&self, applied: Option<&PerceptionFingerprint>) -> ReloadDecision {
        if applied == Some(&self.fingerprint) { ReloadDecision::Skip } else { ReloadDecision::Reload }
    }
}

fn budget(surface: PerceptionSurface, text: String, limit_bytes: usize) -> Result<Vec<u8>, PerceptionError> {
    let actual_bytes = text.len();
    if actual_bytes > limit_bytes {
        return Err(PerceptionError::PerceptionBudgetExceeded { surface, actual_bytes, limit_bytes });
    }
    Ok(text.into_bytes())
}

fn sorted_unique<T: Ord>(items: Vec<T>) -> Vec<T> {
    items.into_iter().collect::<BTreeSet<T>>().into_iter().collect()
}

/// Length-prefixed fields: a tag byte, a big-endian length, then the bytes.
#[derive(Default)]
struct Canon(Vec<u8>);

impl Canon {
    fn bytes(&mut self, tag: u8, bytes: &[u8]) {
        self.0.push(tag);
        self.0.extend_from_slice(&u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_be_bytes());
        self.0.extend_from_slice(bytes);
    }

    fn text(&mut self, tag: u8, text: &str) {
        self.bytes(tag, text.as_bytes());
    }

    fn count(&mut self, tag: u8, count: usize) {
        self.bytes(tag, &u64::try_from(count).unwrap_or(u64::MAX).to_be_bytes());
    }
}

fn fingerprint(plan: &PerceptionPlan) -> PerceptionFingerprint {
    let mut canon = Canon::default();
    canon.bytes(1, &plan.identity);
    canon.bytes(2, &plan.behavior);
    canon.count(3, plan.instruction_files.len());
    plan.instruction_files.iter().for_each(|file| canon.text(4, file));
    canon.count(5, plan.skill_directories.len());
    plan.skill_directories.iter().for_each(|dir| canon.text(6, dir.as_str()));
    let route = match plan.capabilities.endpoint_route {
        EndpointRouteMode::Direct => 0,
        EndpointRouteMode::Relay => 1,
    };
    let cloud = match plan.capabilities.cloud {
        CloudCapability::Ready => 0,
        CloudCapability::SignedOut => 1,
        CloudCapability::KillSwitch => 2,
    };
    canon.bytes(7, &[route, cloud]);
    canon.count(8, plan.runtime.plugins.len());
    for plugin in &plan.runtime.plugins {
        canon.text(9, &plugin.id);
        canon.bytes(10, plugin.content.as_ref().map_or(&[][..], |digest| digest.digest().as_bytes()));
    }
    canon.count(11, plan.runtime.connectors.len());
    for connector in &plan.runtime.connectors {
        canon.text(12, &connector.server);
        let visibility = match connector.visibility {
            ConnectorVisibility::Connected => 0,
            ConnectorVisibility::Pending => 1,
            ConnectorVisibility::Failed => 2,
            ConnectorVisibility::Disabled => 3,
        };
        canon.bytes(13, &[visibility]);
        canon.count(14, connector.tools.len());
        connector.tools.iter().for_each(|tool| canon.text(15, tool));
    }
    PerceptionFingerprint(canon.0)
}

/// Plans the perception surfaces. Over-budget markdown is refused, never cut; lists are
/// sorted and deduplicated so the same facts always plan the same bytes.
pub fn plan_perception(
    inputs: PerceptionInputs,
    budgets: PerceptionBudgets,
) -> Result<PerceptionPlan, PerceptionError> {
    let identity = budget(PerceptionSurface::Identity, inputs.identity_markdown, budgets.identity_bytes)?;
    let behavior = budget(PerceptionSurface::Behavior, inputs.behavior_markdown, budgets.behavior_bytes)?;
    for file in &inputs.instruction_files {
        CanonicalDirectory::new(file.clone()).map_err(|_| PerceptionError::InvalidInstructionPath(file.clone()))?;
    }
    let mut seen = BTreeSet::new();
    for id in inputs.runtime.plugins.iter().map(|plugin| &plugin.id) {
        if !seen.insert(id.clone()) {
            return Err(PerceptionError::DuplicateRuntimeEntry(id.clone()));
        }
    }
    let mut seen = BTreeSet::new();
    for server in inputs.runtime.connectors.iter().map(|connector| &connector.server) {
        if !seen.insert(server.clone()) {
            return Err(PerceptionError::DuplicateRuntimeEntry(server.clone()));
        }
    }
    let connectors = inputs
        .runtime
        .connectors
        .into_iter()
        .map(|connector| VisibleConnector { tools: sorted_unique(connector.tools), ..connector })
        .collect();
    let mut plan = PerceptionPlan {
        identity,
        behavior,
        instruction_files: sorted_unique(inputs.instruction_files),
        skill_directories: sorted_unique(inputs.skill_directories),
        capabilities: inputs.capabilities,
        runtime: RuntimeVisibility {
            plugins: sorted_unique(inputs.runtime.plugins),
            connectors: sorted_unique(connectors),
        },
        fingerprint: PerceptionFingerprint(Vec::new()),
    };
    plan.fingerprint = fingerprint(&plan);
    Ok(plan)
}

/// Whether a materialized file changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileOutcome {
    Written,
    Unchanged,
}

/// Result of materializing one plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterializeReport {
    pub identity: FileOutcome,
    pub behavior: FileOutcome,
    pub reload: ReloadDecision,
}

/// Why a perception file was not written. The caller keeps its previous applied fingerprint,
/// so the next attempt writes again.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PerceptionWriteError {
    #[error("the {surface:?} file could not be read: {failure}")]
    Read { surface: PerceptionSurface, failure: StorageFailure },
    #[error("the {surface:?} file could not be written: {failure:?}")]
    Write { surface: PerceptionSurface, failure: MutationFailure<StorageFailure> },
}

/// The perception files of one data root.
#[derive(Clone)]
pub struct PerceptionFiles {
    identity: PathBuf,
    behavior: PathBuf,
    hardening: Arc<dyn WriteHardening>,
}

impl fmt::Debug for PerceptionFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PerceptionFiles")
            .field("identity", &self.identity)
            .field("behavior", &self.behavior)
            .finish_non_exhaustive()
    }
}

impl PerceptionFiles {
    /// Locates the files through the storage layout. Nothing is read or created.
    pub fn new(layout: &ResolvedDataLayout, hardening: Arc<dyn WriteHardening>) -> Result<Self, LayoutError> {
        Ok(Self {
            identity: writable_path(layout, LayoutKey::Identity)?.to_path_buf(),
            behavior: writable_path(layout, LayoutKey::Behavior)?.to_path_buf(),
            hardening,
        })
    }

    pub fn path(&self, surface: PerceptionSurface) -> &Path {
        match surface {
            PerceptionSurface::Identity => &self.identity,
            PerceptionSurface::Behavior => &self.behavior,
        }
    }

    fn write_if_changed(&self, surface: PerceptionSurface, bytes: &[u8]) -> Result<FileOutcome, PerceptionWriteError> {
        let path = self.path(surface);
        match read_raw(path) {
            Ok(RawReadOutcome::Bytes(current)) if current == bytes => return Ok(FileOutcome::Unchanged),
            Ok(_) => {}
            Err(failure) => return Err(PerceptionWriteError::Read { surface, failure }),
        }
        write_durable(path, bytes, Confidentiality::Ordinary, self.hardening.as_ref())
            .map_err(|failure| PerceptionWriteError::Write { surface, failure })?;
        Ok(FileOutcome::Written)
    }

    /// Writes the identity and behavior files that differ from the plan and reports whether
    /// the Location must reload, judged by the fingerprint the caller last applied.
    pub fn materialize(
        &self,
        plan: &PerceptionPlan,
        applied: Option<&PerceptionFingerprint>,
    ) -> Result<MaterializeReport, PerceptionWriteError> {
        let identity = self.write_if_changed(PerceptionSurface::Identity, &plan.identity)?;
        let behavior = self.write_if_changed(PerceptionSurface::Behavior, &plan.behavior)?;
        Ok(MaterializeReport { identity, behavior, reload: plan.reload_decision(applied) })
    }
}

#[cfg(test)]
mod tests;
