//! The production adapters that need nothing but this machine and the data root: preview
//! authorisation of workspace files, the directory-write identity re-check with its fence truth and
//! folder rules, the capability rules every remembered approval is saved in, and the port shims the
//! workspace and memory domains are assembled over.
//!
//! None of them decides a product rule: the preview domain decides what may open, the permissions
//! domain what a decision releases. These only resolve real paths, stat them and write the V1
//! documents the engine's fence and policy read.

use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path};
use std::sync::{Arc, Mutex, PoisonError};

use codepuppy_contracts::entities::{AccountId, ApprovalScope, CanonicalDirectory, PreviewResourceRef, WorkspaceId};
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{EpochFence, MutationFailure, ResourceLease, RevisionToken, UtcTimestamp};
use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};
use codepuppy_permissions::directory_fence::{
    DirectoryApprovalPorts, DirectoryStat, DirectoryStatFailure, DirectoryTargetIdentity, FenceGrantFailure,
};
use codepuppy_permissions::rules::{
    AccountPartition, CapabilityRule, CapabilityRulesDocument, PolicyPartition, WorkspacePartition,
};
use codepuppy_preview::{AuthorisedResource, ContentFacts, ExpectedIntegrity, ReadPlan, ResolvedLocation};
use codepuppy_storage::{PolicyDocument, PolicyJsonStores};
use codepuppy_workspace::{
    DomainError as WorkspaceError, MemoryCommitError, MemoryPorts, MemoryScope, MemoryService, WorkspaceFsPorts,
    WorkspaceService,
};
use serde::{Deserialize, Serialize};

/// The directory of every open workspace, as the host attached it. The preview adapter reads it on
/// whatever thread the preview domain asks from.
#[derive(Clone, Debug, Default)]
pub struct WorkspaceRoots(Arc<Mutex<BTreeMap<WorkspaceId, CanonicalDirectory>>>);

impl WorkspaceRoots {
    /// Replaces the open workspaces with `open`.
    pub fn replace(&self, open: impl IntoIterator<Item = (WorkspaceId, CanonicalDirectory)>) {
        let mut roots = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *roots = open.into_iter().collect();
    }

    pub fn directory(&self, workspace: &WorkspaceId) -> Option<CanonicalDirectory> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get(workspace).cloned()
    }

    /// Whether `directory` is the directory of an open workspace.
    pub fn is_open(&self, directory: &CanonicalDirectory) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).values().any(|open| open == directory)
    }
}

/// A relative path that stays below its root: no root, no `..`, no `.` segment.
fn stays_below(relative: &str) -> bool {
    let path = Path::new(relative);
    !relative.is_empty() && path.components().all(|component| matches!(component, Component::Normal(_)))
}

/// Authorises workspace files strictly contained in the real directory of their open workspace.
/// A symlink leading out of the workspace, a directory, or a file of a workspace that is not open
/// is refused. Cloud run artifacts, rich blocks and MCP views are the cloud and engine adapters'
/// to authorise; without them they are refused.
#[derive(Clone, Debug, Default)]
pub struct LocalPreviewAuthority {
    roots: WorkspaceRoots,
}

impl LocalPreviewAuthority {
    pub const fn new(roots: WorkspaceRoots) -> Self {
        Self { roots }
    }

    fn workspace_file(
        &self,
        workspace: &WorkspaceId,
        relative: &str,
        fence: &EpochFence,
    ) -> Result<AuthorisedResource, codepuppy_preview::DomainError> {
        let refused = codepuppy_preview::DomainError::NotAuthorised;
        let root = self.roots.directory(workspace).ok_or(refused.clone())?;
        if !stays_below(relative) {
            return Err(refused);
        }
        let contained = codepuppy_platform::contained_file(Path::new(root.as_str()), Path::new(relative))
            .map_err(|_| refused.clone())?;
        let (real_root, real) = (contained.root, contained.file);
        let root = CanonicalDirectory::new(real_root.to_string_lossy().into_owned()).map_err(|_| refused.clone())?;
        let real_path = real.to_string_lossy().into_owned();
        let name = real.file_name().map_or_else(|| relative.to_owned(), |name| name.to_string_lossy().into_owned());
        Ok(AuthorisedResource {
            fence: fence.clone(),
            location: Some(ResolvedLocation { root, real_path }),
            // A workspace file has no recorded digest: its bytes are shown as unverified.
            plan: ReadPlan::Bytes {
                facts: ContentFacts { name, ..ContentFacts::default() },
                integrity: ExpectedIntegrity {
                    total_bytes: Some(contained.bytes),
                    final_digest: None,
                    chunk_digests: Vec::new(),
                },
            },
        })
    }
}

impl codepuppy_preview::Ports for LocalPreviewAuthority {
    fn authorise(
        &self,
        resource: &PreviewResourceRef,
        fence: &EpochFence,
    ) -> Result<AuthorisedResource, codepuppy_preview::DomainError> {
        match resource {
            PreviewResourceRef::WorkspaceFile { workspace_id, relative_path } => {
                self.workspace_file(workspace_id, relative_path, fence)
            }
            _ => Err(codepuppy_preview::DomainError::NotAuthorised),
        }
    }
}

/// The largest workspace file a preview reads.
pub const MAX_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;
/// Bytes per chunk a preview read delivers.
const PREVIEW_CHUNK_BYTES: usize = 64 * 1024;

/// Why a preview read of a workspace file delivered nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PreviewReadFailure {
    #[error("the read was not for a workspace file the preview domain authorised")]
    NotAWorkspaceFile,
    #[error("the file is no longer the one that was authorised")]
    Moved,
    #[error("the file is larger than a preview reads")]
    TooLarge,
    #[error("the file could not be read")]
    Unreadable,
}

/// Reads the bytes of the workspace file `grant` authorised, in chunks. The file is resolved again
/// first: if it no longer resolves to the authorised real path inside its workspace (it was
/// replaced by a link, moved or deleted since), nothing is read.
pub fn read_workspace_file(grant: &codepuppy_preview::ReadGrant) -> Result<Vec<Vec<u8>>, PreviewReadFailure> {
    let PreviewResourceRef::WorkspaceFile { relative_path, .. } = &grant.resource else {
        return Err(PreviewReadFailure::NotAWorkspaceFile);
    };
    let location = grant.location.as_ref().ok_or(PreviewReadFailure::NotAWorkspaceFile)?;
    if !stays_below(relative_path) {
        return Err(PreviewReadFailure::NotAWorkspaceFile);
    }
    let contained = codepuppy_platform::contained_file(Path::new(location.root.as_str()), Path::new(relative_path))
        .map_err(|_| PreviewReadFailure::Moved)?;
    if contained.file != Path::new(&location.real_path) {
        return Err(PreviewReadFailure::Moved);
    }
    if contained.bytes > MAX_PREVIEW_BYTES {
        return Err(PreviewReadFailure::TooLarge);
    }
    let bytes = match codepuppy_storage::read_raw(&contained.file) {
        Ok(codepuppy_contracts::storage::RawReadOutcome::Bytes(bytes)) => bytes,
        // Deleted between the check and the read.
        Ok(codepuppy_contracts::storage::RawReadOutcome::Missing) => return Err(PreviewReadFailure::Moved),
        Err(_) => return Err(PreviewReadFailure::Unreadable),
    };
    if bytes.len() as u64 > MAX_PREVIEW_BYTES {
        return Err(PreviewReadFailure::TooLarge);
    }
    Ok(bytes.chunks(PREVIEW_CHUNK_BYTES).map(<[u8]>::to_vec).collect())
}

/// The policy partition a persistent approval scope is saved in, under `account`.
pub fn partition_of(scope: &ApprovalScope, account: Option<&AccountId>) -> Option<PolicyPartition> {
    let workspace = match scope {
        ApprovalScope::Project { project_id, .. } => WorkspacePartition::Project { project_id: project_id.clone() },
        ApprovalScope::User => WorkspacePartition::UserGlobal,
        ApprovalScope::Once | ApprovalScope::Session => return None,
    };
    let account = match account {
        Some(account_id) => AccountPartition::Account { account_id: account_id.clone() },
        None => AccountPartition::Anonymous,
    };
    Some(PolicyPartition { account, workspace })
}

/// Saves `rules` in `partition` of the V1 capability rules document, in the bytes V1 writes. A
/// document this build cannot read is never overwritten; a rule the document cannot state is
/// refused before anything is written.
pub fn persist_rules(
    stores: &PolicyJsonStores,
    partition: &PolicyPartition,
    rules: Vec<CapabilityRule>,
) -> Result<(), MutationFailure<StorageFailure>> {
    let refused = || MutationFailure::definite(StorageFailure::Other);
    let mut document = match stores.read(PolicyDocument::CapabilityRules).map_err(MutationFailure::definite)? {
        RawReadOutcome::Missing => CapabilityRulesDocument::default(),
        RawReadOutcome::Bytes(bytes) => CapabilityRulesDocument::decode(&bytes).map_err(|_| refused())?,
    };
    for rule in rules {
        document.upsert(partition, rule).map_err(|_| refused())?;
    }
    let bytes = document.encode().map_err(|_| refused())?;
    stores.commit(PolicyDocument::CapabilityRules, &bytes)
}

/// One writable location of the fence truth (`WritableLocationTruth` in
/// `process-fence-workspaces.ts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WritableLocation {
    source_path: String,
    target_path: String,
    kind: LocationKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LocationKind {
    Directory,
    File,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WritableLocations {
    v: u32,
    entries: Vec<WritableLocation>,
}

const WRITE_LOCATIONS_VERSION: u32 = 1;

/// Adds `directory` to the fence's writable locations (`state/fence/write-locations.json`), which
/// only the desktop writes and the engine's fence planner reads at its next revision. A truth this
/// build cannot read is never overwritten.
fn add_write_location(
    stores: &PolicyJsonStores,
    directory: &CanonicalDirectory,
) -> Result<(), MutationFailure<FenceGrantFailure>> {
    let refused = || MutationFailure::definite(FenceGrantFailure::Refused);
    let mut truth = match stores.read(PolicyDocument::WriteLocations).map_err(|_| refused())? {
        RawReadOutcome::Missing => WritableLocations { v: WRITE_LOCATIONS_VERSION, entries: Vec::new() },
        RawReadOutcome::Bytes(bytes) => match serde_json::from_slice::<WritableLocations>(&bytes) {
            Ok(truth) if truth.v == WRITE_LOCATIONS_VERSION => truth,
            _ => return Err(refused()),
        },
    };
    let path = directory.as_str().to_owned();
    let known = truth.entries.iter().any(|entry| entry.source_path == path && entry.kind == LocationKind::Directory);
    if known {
        return Ok(());
    }
    truth.entries.push(WritableLocation {
        source_path: path.clone(),
        target_path: path,
        kind: LocationKind::Directory,
    });
    let mut bytes = serde_json::to_vec_pretty(&truth).map_err(|_| refused())?;
    bytes.push(b'\n');
    stores.commit(PolicyDocument::WriteLocations, &bytes).map_err(|failure| match failure {
        MutationFailure::Definite { .. } => refused(),
        MutationFailure::Ambiguous { correlation_id, cause } => MutationFailure::Ambiguous { correlation_id, cause },
    })
}

/// What a stat of `path` found now, as the permissions domain compares it.
pub fn stat_directory(path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
    match codepuppy_platform::directory_identity(Path::new(path)) {
        Ok(identity) => {
            let canonical_dir = CanonicalDirectory::new(identity.canonical.to_string_lossy().into_owned())
                .map_err(|_| DirectoryStatFailure::Unreadable)?;
            Ok(DirectoryStat { canonical_dir, device_id: identity.device, inode_id: identity.inode })
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(DirectoryStatFailure::Missing),
        Err(_) => Err(DirectoryStatFailure::Unreadable),
    }
}

/// The identity a directory-write card shows: the path the engine asked for, the real directory it
/// resolves to and its `(device, inode)` now. `None` when it cannot be identified.
pub fn identify_directory(requested_path: &str) -> Option<DirectoryTargetIdentity> {
    let stat = stat_directory(requested_path).ok()?;
    Some(DirectoryTargetIdentity {
        requested_path: requested_path.to_owned(),
        canonical_dir: stat.canonical_dir,
        device_id: stat.device_id,
        inode_id: stat.inode_id,
        is_protected_subpath: false,
    })
}

/// The directory-write ports of one decision: the real re-stat, the fence truth and the folder rule
/// saved in the deciding account's partition.
pub struct LocalDirectoryApprovals<'a> {
    pub stores: &'a PolicyJsonStores,
    pub account: Option<AccountId>,
}

impl DirectoryApprovalPorts for LocalDirectoryApprovals<'_> {
    fn restat(&self, requested_path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
        stat_directory(requested_path)
    }

    fn grant_fence_directory(
        &self,
        directory: &CanonicalDirectory,
        _fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        add_write_location(self.stores, directory)
    }

    fn persist_folder_rule(
        &self,
        scope: &ApprovalScope,
        rule: &CapabilityRule,
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let partition =
            partition_of(scope, self.account.as_ref()).ok_or(MutationFailure::definite(StorageFailure::Other))?;
        persist_rules(self.stores, &partition, vec![rule.clone()])
    }
}

// ── workspace and memory assembly ─────────────────────────────────────────────────────

/// Memory storage behind one trait object, so the service is the same type whichever store the
/// composition root chose.
pub struct MemoryPortsBox(pub Box<dyn MemoryPorts>);

impl MemoryPorts for MemoryPortsBox {
    fn read_memory(&self, scope: &MemoryScope) -> Result<RawReadOutcome, StorageFailure> {
        self.0.read_memory(scope)
    }

    fn commit_memory(
        &self,
        scope: &MemoryScope,
        expected: Option<&RevisionToken>,
        bytes: &[u8],
    ) -> Result<(), MutationFailure<MemoryCommitError>> {
        self.0.commit_memory(scope, expected, bytes)
    }
}

/// Workspace identity as this build resolves it: a directory names a workspace only when it is
/// already a canonical absolute path. Nothing is read from the disk, so a link spelled
/// differently opens its own workspace until the platform resolves real paths; and no resource
/// lease is taken yet, so there is nothing to release.
#[derive(Clone, Copy, Debug, Default)]
pub struct LexicalWorkspaces;

impl WorkspaceFsPorts for LexicalWorkspaces {
    fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
        CanonicalDirectory::new(raw).map_err(|_| StorageFailure::NotAFile)
    }
}

impl codepuppy_workspace::Ports for LexicalWorkspaces {
    fn release_lease(&self, _lease: &ResourceLease) -> Result<(), WorkspaceError> {
        Ok(())
    }
}

/// The workspace registry of one desktop host.
pub type DesktopWorkspaces = WorkspaceService<LexicalWorkspaces>;

/// The host clock handed to services that take a clock by value.
#[derive(Clone)]
pub struct SharedClock(pub Arc<dyn ClockPort>);

impl ClockPort for SharedClock {
    fn now_utc(&self) -> UtcTimestamp {
        self.0.now_utc()
    }

    fn monotonic(&self) -> MonotonicInstant {
        self.0.monotonic()
    }
}

/// The memory domain of one desktop host.
pub type DesktopMemory = MemoryService<MemoryPortsBox, SharedClock>;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_that_stay_below_their_root_are_relative() {
        assert!(stays_below("src/report.rs"));
        for refused in ["", "../etc/passwd", "/etc/passwd", "src/../../x", "./src"] {
            assert!(!stays_below(refused), "{refused}");
        }
    }
}
