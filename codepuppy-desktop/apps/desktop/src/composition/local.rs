//! The production adapters that need nothing but this machine and the data root: preview
//! authorisation of workspace files, the directory-write identity re-check with its fence truth and
//! folder rules, the capability rules every remembered approval is saved in, the files a running
//! engine reads its memories from, and the port shims the workspace and memory domains are assembled
//! over.
//!
//! None of them decides a product rule: the preview domain decides what may open, the permissions
//! domain what a decision releases. These only resolve real paths, stat them and write the V1
//! documents the engine's fence and policy read.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use codepuppy_contracts::entities::{
    AccountId, ApprovalScope, CanonicalDirectory, PreviewResourceRef, ProjectId, ServerOwner, WorkspaceId,
};
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{
    EpochFence, MutationFailure, ResourceLease, RevisionToken, Sha256Digest, UtcTimestamp,
};
use codepuppy_contracts::settings::MemorySettings;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_engine::PermissionRules;
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};
use codepuppy_permissions::directory_fence::{
    DirectoryApprovalPorts, DirectoryStat, DirectoryStatFailure, DirectoryTargetIdentity, FenceGrantFailure,
};
use codepuppy_permissions::fingerprint::ApprovalFacts;
use codepuppy_permissions::rules::{
    AccountPartition, CapabilityRule, CapabilityRulesDocument, ExecutionContext, GovernanceMaterialized, LayerView,
    PolicyInputs, PolicyPartition, PolicySelector, PolicyVerdict, RuleEffect, TierMode, WorkspacePartition, evaluate,
};
use codepuppy_platform::{
    FencePolicySpec, FenceTarget, PlatformPreviewReader, PtyError, PtySessionHandle, PtySupervisor,
};
use codepuppy_preview::{AuthorisedResource, ContentFacts, ExpectedIntegrity, ReadPlan, ResolvedLocation};
use codepuppy_settings::SettingsService;
use codepuppy_storage::{PolicyDocument, PolicyJsonStores, read_raw, relative_path, write_durable};
use codepuppy_workspace::{
    DirectoryRequest, DomainError as WorkspaceError, IdentityOptions, MEMORY_CONTEXT_DEFAULT_ITEMS, MEMORY_CONTEXT_DIR,
    MEMORY_CONTEXT_LIMIT_FILE, MemoryCommitError, MemoryContextKey, MemoryPorts, MemoryScope, MemoryService,
    WorkspaceFsPorts, WorkspaceService, memory_context_limit, resolve_location,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{PlatformWriteHardening, SettingsPortsBox};
use crate::application::approval_desk::EngineRequest;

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

/// The largest workspace file a preview of this host reads.
pub const MAX_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;

/// The reader of the workspace files [`LocalPreviewAuthority`] authorises.
pub fn workspace_file_reader() -> PlatformPreviewReader {
    PlatformPreviewReader::default().with_ceiling(MAX_PREVIEW_BYTES)
}

/// Whose rules those of the signed-in `account` are: the name the host saves them under, and the one an
/// engine is told as it starts and looks them up by. The id itself is personal and stays with the host.
pub fn policy_account(account: &AccountId) -> Option<AccountPartition> {
    let name = format!("acct:{}", Sha256Digest::hash_bytes(account.as_str().as_bytes()).to_hex());
    // A name of this form is always an id. If it were not, nothing is saved as if nobody was signed in.
    AccountId::new(name).ok().map(|account_id| AccountPartition::Account { account_id })
}

/// The policy partition a persistent approval scope is saved in, under `account`.
pub fn partition_of(scope: &ApprovalScope, account: Option<&AccountId>) -> Option<PolicyPartition> {
    let workspace = match scope {
        ApprovalScope::Project { project_id, .. } => WorkspacePartition::Project { project_id: project_id.clone() },
        ApprovalScope::User => WorkspacePartition::UserGlobal,
        ApprovalScope::Once | ApprovalScope::Session => return None,
    };
    let account = match account {
        Some(account) => policy_account(account)?,
        None => AccountPartition::Anonymous,
    };
    Some(PolicyPartition { account, workspace })
}

/// Whether the user allowed the call `facts` state for good in `partition`. A document this build
/// cannot read allows nothing: the user is asked.
pub fn is_remembered(stores: &PolicyJsonStores, partition: &PolicyPartition, facts: &ApprovalFacts) -> bool {
    let Ok(RawReadOutcome::Bytes(bytes)) = stores.read(PolicyDocument::CapabilityRules) else { return false };
    CapabilityRulesDocument::decode(&bytes).is_ok_and(|document| document.remembers(partition, facts))
}

/// Whether the permissions domain lets the call `facts` state run without a card once the user has
/// permissions approved automatically, under what is saved now for its `project` and for the `user` and
/// under the rules of the user's own configuration, which are written for what the engine `asked`.
/// A refusal, an ask rule and a document this build cannot read leave the call to the user.
pub fn passes_unasked(
    stores: &PolicyJsonStores,
    project: Option<&PolicyPartition>,
    user: Option<&PolicyPartition>,
    facts: &ApprovalFacts,
    asked: &EngineRequest,
) -> bool {
    let document = match stores.read(PolicyDocument::CapabilityRules) {
        Ok(RawReadOutcome::Missing) => Some(CapabilityRulesDocument::default()),
        Ok(RawReadOutcome::Bytes(bytes)) => CapabilityRulesDocument::decode(&bytes).ok(),
        Err(_) => None,
    };
    let mut own = own_rules(stores);
    let governance = governance(stores, own.as_mut());
    let resources: Vec<_> = asked.resources.iter().map(String::as_str).collect();
    let held_back = own.as_ref().map(|own| {
        let effect = own.hold_back(&asked.action, &resources).or(asked.by_rule.then_some(RuleEffect::Ask));
        let selector = PolicySelector::Tool(facts.canonical_tool_id.clone());
        effect.map(|effect| CapabilityRule { selector, effect, binding_evidence_digest: None })
    });
    // They hold in every project, so what is saved for one does not lift them.
    let rules_of = |partition: Option<&PolicyPartition>| {
        let saved = partition.zip(document.as_ref()).map(|(partition, document)| document.rules_for(partition));
        saved.into_iter().flatten().chain(held_back.clone().flatten()).collect::<Vec<_>>()
    };
    let (project, user) = (rules_of(project), rules_of(user));
    let known = document.is_some() && held_back.is_some();
    let layer = |rules| if known { LayerView::Rules(rules) } else { LayerView::Quarantined };
    let inputs = PolicyInputs {
        governance: &governance,
        session: &[],
        project: layer(&project),
        user: layer(&user),
        tier: TierMode::AutoApprove,
        context: ExecutionContext::Interactive,
    };
    matches!(evaluate(facts, &inputs).verdict, PolicyVerdict::Allow(_))
}

/// The permission rules the user wrote in their `config.jsonc`; `None` when it is there and cannot be
/// read, so nobody knows what they want to be asked about.
fn own_rules(stores: &PolicyJsonStores) -> Option<PermissionRules> {
    // The documents of one data root lie where its layout has them.
    let governance = stores.path(PolicyDocument::GovernanceMaterialized);
    let depth = Path::new(relative_path(LayoutKey::GovernanceMaterialized)).components().count();
    let config = governance.ancestors().nth(depth)?.join(relative_path(LayoutKey::Config));
    match read_raw(&config) {
        Ok(RawReadOutcome::Missing) => Some(PermissionRules::default()),
        Ok(RawReadOutcome::Bytes(bytes)) => PermissionRules::of_config(&bytes).ok(),
        Err(_) => None,
    }
}

/// The managed layer of this data root. The document that exists today only hides, disables and
/// rewrites built-in agents, skills and commands, which the engine itself carries out
/// (`projectBuiltinPolicy` in `packages/ui-mac/src/main/codepuppy-builtin-policy.ts`): it sets no
/// ceiling for approvals, and the permission rules it gives an agent join those of the user in `rules`.
/// One that says anything else, or says it in another form, is not understood, so it refuses.
fn governance(stores: &PolicyJsonStores, rules: Option<&mut PermissionRules>) -> GovernanceMaterialized {
    let bytes = match stores.read(PolicyDocument::GovernanceMaterialized) {
        Ok(RawReadOutcome::Missing) => return GovernanceMaterialized::Unmanaged,
        Ok(RawReadOutcome::Bytes(bytes)) => bytes,
        Err(_) => return GovernanceMaterialized::Unreadable,
    };
    let mut unused = PermissionRules::default();
    let rules = rules.unwrap_or(&mut unused);
    let understood = serde_json::from_slice::<Value>(&bytes).is_ok_and(|document| is_builtin_policy(&document))
        && rules.add_governed_agents(&bytes).is_ok();
    if understood { GovernanceMaterialized::Unmanaged } else { GovernanceMaterialized::Unreadable }
}

/// A member a document may have, and whether a value is of its form.
type Member = (&'static str, fn(&Value) -> bool);

/// Whether `value` is an object with no other members than `known`, each of its form.
fn has_only(value: &Value, known: &[Member]) -> bool {
    value.as_object().is_some_and(|record| {
        record.iter().all(|(key, value)| known.iter().any(|(name, valid)| name == key && valid(value)))
    })
}

/// Whether `value` is an object whose every member has this form.
fn each(value: &Value, valid: fn(&Value) -> bool) -> bool {
    value.as_object().is_some_and(|record| record.values().all(valid))
}

/// Whether `value` is the document [`governance`] knows, member for member as `materializeEdits` writes it.
fn is_builtin_policy(value: &Value) -> bool {
    const REQUIRED: [&str; 2] = ["keys", "document"];
    fn path(value: &Value) -> bool {
        value.as_array().is_some_and(|path| path.iter().all(Value::is_string))
    }
    fn on(value: &Value) -> bool {
        value == &Value::Bool(true)
    }
    fn positive(value: &Value) -> bool {
        value.as_u64().is_some_and(|number| number > 0)
    }
    fn verdict(value: &Value) -> bool {
        value == "allow" || value == "deny"
    }
    fn agent(value: &Value) -> bool {
        let fields: [Member; 10] = [
            ("hidden", on),
            ("disable", on),
            ("prompt", Value::is_string),
            ("model", Value::is_string),
            ("description", Value::is_string),
            ("variant", Value::is_string),
            ("color", Value::is_string),
            ("temperature", Value::is_number),
            ("steps", positive),
            ("permission", Value::is_object),
        ];
        has_only(value, &fields)
    }
    fn command(value: &Value) -> bool {
        value.get("template").is_some()
            && has_only(value, &[("template", Value::is_string), ("description", Value::is_string)])
    }
    fn permission(value: &Value) -> bool {
        has_only(value, &[("skill", |skills| each(skills, verdict))])
    }
    fn document(value: &Value) -> bool {
        let agents: fn(&Value) -> bool = |agents| each(agents, agent);
        has_only(value, &[("agent", agents), ("command", |all| each(all, command)), ("permission", permission)])
    }
    REQUIRED.iter().all(|name| value.get(name).is_some())
        && has_only(
            value,
            &[("keys", |keys| keys.as_array().is_some_and(|keys| keys.iter().all(path))), ("document", document)],
        )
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

/// The system's temporary folders, which the engine, a shell and the tools they run write (rows W11
/// and W12 of `packages/ui-mac/src/main/process-fence-profile.ts`).
const TEMPORARY_ROOTS: [&str; 2] = ["/private/tmp", "/private/var/folders"];

/// The fence everything that works for the user in this data root starts from: it writes `scratch`,
/// the temporary folders and what the user granted. The data root, whose real folder is
/// `data_root`, stays read-only and its credential files are out of reach (ADR-051#sandbox). There
/// is no way to the network in it yet.
pub(super) fn data_root_fence(
    layout: &ResolvedDataLayout,
    policy: &PolicyJsonStores,
    data_root: CanonicalDirectory,
    scratch: CanonicalDirectory,
) -> Option<FencePolicySpec> {
    let temporary = TEMPORARY_ROOTS.into_iter().map(CanonicalDirectory::new);
    let mut writable_roots = temporary.collect::<Result<Vec<_>, _>>().ok()?;
    writable_roots.extend(granted_write_locations(policy));
    let credentials = layout.path(LayoutKey::Credentials);
    let credentials = credentials.strip_prefix(layout.root()).unwrap_or(credentials);
    let credentials = Path::new(data_root.as_str()).join(credentials).to_str()?.to_owned();
    Some(FencePolicySpec {
        writable_roots,
        engine_storage: Vec::new(),
        scratch,
        protected: Vec::new(),
        desktop_data_root: Some(data_root),
        credential_stores: vec![FenceTarget::Subtree(credentials)],
        loopback_egress_proxy_port: None,
        unix_sockets: Vec::new(),
    })
}

/// The directories the fence truth lets the engine write, each only while its path still is the real
/// directory it named. A truth that cannot be read grants nothing.
fn granted_write_locations(stores: &PolicyJsonStores) -> Vec<CanonicalDirectory> {
    let Ok(RawReadOutcome::Bytes(bytes)) = stores.read(PolicyDocument::WriteLocations) else { return Vec::new() };
    let truth = serde_json::from_slice::<WritableLocations>(&bytes).ok();
    let entries = truth.filter(|truth| truth.v == WRITE_LOCATIONS_VERSION).map(|truth| truth.entries);
    let directories = entries.into_iter().flatten().filter(|entry| entry.kind == LocationKind::Directory);
    directories
        .filter_map(|entry| {
            let found = stat_directory(&entry.target_path).ok()?.canonical_dir;
            (found.as_str() == entry.target_path).then_some(found)
        })
        .collect()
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

/// Workspace identity from the spelling alone: a directory names a workspace only when it is already
/// a canonical absolute path. Nothing is read from the disk, so a link spelled differently opens its
/// own workspace. Tests and replays without real directories use it.
#[derive(Clone, Copy, Debug, Default)]
pub struct LexicalWorkspaces;

impl WorkspaceFsPorts for LexicalWorkspaces {
    fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
        CanonicalDirectory::new(raw).map_err(|_| StorageFailure::NotAFile)
    }
}

/// How long what runs in a terminal has to end by itself once the terminal closed.
const TERMINAL_GRACE: Duration = Duration::from_secs(2);

/// What the workspace registry of a host asks outside itself: how a directory is named, and the end
/// of the terminal session under a lease that was released.
#[derive(Clone)]
pub struct HostWorkspaces {
    pub folders: Arc<dyn WorkspaceFsPorts>,
    /// `None` while no terminal can run: a lease then holds nothing outside the registry.
    pub pty: Option<Arc<dyn PtySupervisor>>,
}

impl WorkspaceFsPorts for HostWorkspaces {
    fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
        self.folders.resolve_realpath(raw)
    }
}

impl codepuppy_workspace::Ports for HostWorkspaces {
    /// Never waits for the session to end. One that could not be released stays the supervisor's,
    /// which ends it with the application.
    fn release_lease(&self, lease: &ResourceLease) -> Result<(), WorkspaceError> {
        let Some(pty) = &self.pty else { return Ok(()) };
        match pty.release(PtySessionHandle::from(lease), TERMINAL_GRACE) {
            // Nothing ever ran under the lease, or its session is gone already.
            Ok(()) | Err(PtyError::UnknownSession) => Ok(()),
            Err(PtyError::Spawn(_) | PtyError::Io(_)) => Err(WorkspaceError::ReleaseFailed),
        }
    }
}

/// The workspace registry of one desktop host.
pub type DesktopWorkspaces = WorkspaceService<HostWorkspaces>;

/// The registration source the models domain reads, shared so the domain can be rebuilt over it.
pub struct SharedRegistration(pub Arc<dyn RegistrationSource>);

impl RegistrationSource for SharedRegistration {
    fn snapshot(&self) -> Result<EngineModelsSnapshot, CatalogError> {
        self.0.snapshot()
    }
}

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

/// What decides which memories are carried besides the memory itself.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CarriedUnder {
    settings: MemorySettings,
    open: Vec<(ProjectId, CanonicalDirectory)>,
}

/// Stored memories, each at the revision it had when it was read; one that could not be read has none.
type ReadMemories = Vec<(MemoryScope, Option<RevisionToken>)>;

/// The files a running engine reads its memories from before every model call: what is written here
/// holds from its next one, without a restart (engine:ADR-045#injection). They are only ever a copy
/// of what the memory domain stores, as far as the user's settings let it into a conversation.
pub struct MemoryContext {
    folder: PathBuf,
    settings: Arc<SettingsService<SettingsPortsBox>>,
    memory: Arc<DesktopMemory>,
    workspaces: Arc<DesktopWorkspaces>,
    /// What the files were last asked to follow. Held only to compare, never while the disk is used.
    followed: Mutex<Option<CarriedUnder>>,
    /// The stored memories the files were made of. `None` while the files may not say what is stored.
    /// Held only to look or to replace.
    made_of: Mutex<Option<ReadMemories>>,
    /// Held for a whole refresh: the last one to run reads everything after every earlier one.
    writing: Mutex<()>,
}

impl MemoryContext {
    /// The files of the data root `root`. Nothing is read or written until [`Self::refresh`].
    pub fn new(
        root: &Path,
        settings: Arc<SettingsService<SettingsPortsBox>>,
        memory: Arc<DesktopMemory>,
        workspaces: Arc<DesktopWorkspaces>,
    ) -> Self {
        let folder = root.join(MEMORY_CONTEXT_DIR);
        let (followed, made_of, writing) = (Mutex::default(), Mutex::default(), Mutex::default());
        Self { folder, settings, memory, workspaces, followed, made_of, writing }
    }

    /// `None` while the settings cannot be read: what the user wants is not known, so the files stay.
    fn now(&self) -> Option<CarriedUnder> {
        let settings = self.settings.shared_snapshot().ui.as_ref()?.value.memory.clone();
        let open = self.workspaces.snapshot().open;
        Some(CarriedUnder { settings, open: open.into_iter().map(|open| (open.project, open.directory)).collect() })
    }

    /// Whether the settings or the open projects changed since the last refresh or the last time this
    /// was asked: the caller refreshes then. Reads no file.
    pub fn take_due(&self) -> bool {
        let Some(now) = self.now() else { return false };
        let mut followed = self.followed.lock().unwrap_or_else(PoisonError::into_inner);
        if followed.as_ref() == Some(&now) {
            return false;
        }
        *followed = Some(now);
        true
    }

    /// [`Self::refresh`], unless every memory in the files is stored as it was when they were made of it.
    /// The user edits and removes those in other programs too, where nobody tells of it. Off the frame
    /// only.
    pub fn refresh_if_edited(&self) -> Result<(), MutationFailure<StorageFailure>> {
        let made_of = self.made_of.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let as_it_was = |(scope, at): &(MemoryScope, _)| self.memory.stored_revision(scope).ok() == *at;
        if made_of.is_some_and(|made_of| made_of.iter().all(as_it_was)) { Ok(()) } else { self.refresh() }
    }

    /// Brings the files up to date with the memory and the settings as they are now. A file that says
    /// so already is not written again, and a data root with nothing to carry gets none. One that
    /// cannot be written keeps no other from being brought up to date. Off the frame only.
    pub fn refresh(&self) -> Result<(), MutationFailure<StorageFailure>> {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(now) = self.now() else { return Ok(()) };
        *self.followed.lock().unwrap_or_else(PoisonError::into_inner) = Some(now.clone());
        // Until all of it worked the files are not known to say what is stored.
        let made_of = |of| *self.made_of.lock().unwrap_or_else(PoisonError::into_inner) = of;
        made_of(None);
        let mut read = ReadMemories::new();
        let written = self.written_before()?;
        let mut scopes = BTreeMap::from([(MemoryContextKey::user_private(), Some(MemoryScope::UserPrivate))]);
        let open = now.open.into_iter();
        scopes
            .extend(open.map(|(id, folder)| (MemoryContextKey::of_directory(&folder), Some(MemoryScope::Project(id)))));
        for key in written.iter().flatten() {
            scopes.entry(key.clone()).or_insert_with(|| project_of(key));
        }
        let mut carried = |scope: Option<MemoryScope>| {
            let Some(scope) = scope.filter(|_| now.settings.inject) else { return Vec::new() };
            // Looked up first: an edit between the two is taken for one that is still to follow.
            let at = self.memory.stored_revision(&scope).ok();
            // A memory that cannot be read is not carried, as in the domain's own injection.
            let entries = self.memory.read(&scope).map(|memory| memory.confirmed).unwrap_or_default();
            read.push((scope, at));
            entries
        };
        let mut carries = now.settings.max_items != MEMORY_CONTEXT_DEFAULT_ITEMS;
        let mut files = vec![(MEMORY_CONTEXT_LIMIT_FILE.to_owned(), memory_context_limit(&now.settings))];
        for (key, scope) in scopes {
            let entries = carried(scope);
            carries |= !entries.is_empty();
            files.push((key.file_name(), key.render(&entries)));
        }
        if written.is_some() || carries {
            let outcomes: Vec<_> = files.iter().map(|(name, text)| self.write(name, text)).collect();
            outcomes.into_iter().collect::<Result<(), _>>()?;
        }
        made_of(Some(read));
        Ok(())
    }

    /// Whose memories were written here before, by this run or an earlier one: a project that is closed
    /// now may still have a chat that runs. `None` when nothing ever was.
    fn written_before(&self) -> Result<Option<Vec<MemoryContextKey>>, MutationFailure<StorageFailure>> {
        let unlisted = || MutationFailure::definite(StorageFailure::Other);
        let folder = match codepuppy_platform::directory_identity(&self.folder) {
            Ok(folder) => folder.canonical,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(unlisted()),
        };
        let root = CanonicalDirectory::new(folder.to_string_lossy()).map_err(|_| unlisted())?;
        // Every one of them: a file that was passed over would go on telling what it holds.
        let all = BTreeMap::from([(String::new(), usize::MAX)]);
        let listed = codepuppy_platform::filesystem::list_tree_with_limits(&root, &BTreeSet::new(), &all, usize::MAX)
            .map_err(|_| unlisted())?;
        let key = |name: &str| match read_raw(&folder.join(name)) {
            Ok(RawReadOutcome::Bytes(bytes)) => MemoryContextKey::of_file(&String::from_utf8_lossy(&bytes)),
            _ => None,
        };
        Ok(Some(listed.iter().filter_map(|file| key(&file.name)).collect()))
    }

    fn write(&self, name: &str, text: &str) -> Result<(), MutationFailure<StorageFailure>> {
        let path = self.folder.join(name);
        let says_so = || matches!(read_raw(&path), Ok(RawReadOutcome::Bytes(kept)) if kept == text.as_bytes());
        if says_so() {
            return Ok(());
        }
        let written = write_durable(&path, text.as_bytes(), Confidentiality::OwnerOnly, &PlatformWriteHardening);
        // An engine reads what is there, also when nobody could confirm that it survives a power cut.
        if says_so() { Ok(()) } else { written }
    }
}

/// The project whose directory `key` names. `None` when it names none, which then carries nothing.
fn project_of(key: &MemoryContextKey) -> Option<MemoryScope> {
    let request = DirectoryRequest { owner: ServerOwner::Managed, endpoint: None, raw: key.as_str().to_owned() };
    let location = resolve_location(&LexicalWorkspaces, &request, IdentityOptions::default()).ok()?;
    location.project_id().ok().map(MemoryScope::Project)
}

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
