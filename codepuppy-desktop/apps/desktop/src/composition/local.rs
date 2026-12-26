//! The production adapters that need nothing but this machine and the data root: preview
//! authorisation of workspace files, the ports a directory-write decision is made over, the files a
//! running engine reads its memories from, and the port shims the workspace and memory domains are
//! assembled over.
//!
//! None of them decides a product rule: the preview domain decides what may open, the permissions
//! domain what a decision releases and where it counts. The storage writes the documents the engine's
//! fence and policy read, and the engine adapter says what the engine calls a project.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use codepuppy_contracts::entities::{
    AccountId, ApprovalScope, CanonicalDirectory, PreviewResourceRef, ProjectId, ServerOwner, WorkspaceId,
};
use codepuppy_contracts::layout::{LayoutKey, ResolvedDataLayout};
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::{
    AmbiguousCause, EpochFence, MutationFailure, ResourceLease, RevisionToken, UtcTimestamp,
};
use codepuppy_contracts::runtime::{ActivationPolicy, ActivationReason};
use codepuppy_contracts::settings::MemorySettings;
use codepuppy_contracts::storage::{Confidentiality, RawReadOutcome, StorageFailure};
use codepuppy_models::{CatalogError, EngineModelsSnapshot, RegistrationSource};
use codepuppy_permissions::directory_fence::{
    DirectoryApprovalPorts, DirectoryStat, DirectoryStatFailure, FenceGrantFailure,
};
use codepuppy_permissions::partitions::{partition_of, partitions_of};
use codepuppy_permissions::protected::{ProtectedRoots, TOOL_POLICY_FOLDER};
use codepuppy_permissions::rules::CapabilityRule;
use codepuppy_platform::fence::{OfficeSockets, is_there, led_through, real_path};
use codepuppy_platform::system::scheduled_wake::jobs_in_home;
use codepuppy_platform::web_surface::web_view_storage;
use codepuppy_platform::{
    ContainmentError, FencePolicySpec, FenceTarget, PlatformPreviewReader, PtyError, PtySessionHandle, PtySupervisor,
    own_folder, plan_directory, restat_directory, restat_within, user_folders, user_home,
};
use codepuppy_preview::{AuthorisedResource, ContentFacts, ExpectedIntegrity, ReadPlan, ResolvedLocation};
use codepuppy_settings::SettingsService;
use codepuppy_storage::io::classify;
use codepuppy_storage::{PolicyJsonStores, read_raw, relative_path, write_durable};
use codepuppy_workspace::{
    DirectoryRequest, DomainError as WorkspaceError, IdentityOptions, MEMORY_CONTEXT_DEFAULT_ITEMS, MEMORY_CONTEXT_DIR,
    MEMORY_CONTEXT_LIMIT_FILE, MemoryCommitError, MemoryContextKey, MemoryPorts, MemoryScope, MemoryService,
    WorkspaceFsPorts, WorkspaceService, memory_context_limit, resolve_location,
};

use super::engine::{DirectoryOpened, EngineDemand, LazyEngine};
use super::free_places::{HOMEBREW, ToolPlaces, tool_homes};
use super::{PlatformWriteHardening, SettingsPortsBox};
use crate::runtime::WriteGate;

/// Per-data-root coordination for background writers outside `SerialLane` (`pinned-file` downloads and
/// `login-shell` cache refreshes): every write goes through the host's one [`WriteGate`], observes data-root
/// clears via its epoch, and can be cancelled and waited on with a deadline before the root is wiped.
struct RootWriteState {
    writes: Mutex<Option<Arc<WriteGate>>>,
    epoch: AtomicU64,
    active: Mutex<usize>,
    idle: Condvar,
}

impl Default for RootWriteState {
    fn default() -> Self {
        Self { writes: Mutex::new(None), epoch: AtomicU64::new(0), active: Mutex::new(0), idle: Condvar::new() }
    }
}

fn normalize_root(root: &Path) -> PathBuf {
    codepuppy_platform::directory_identity(root).map(|id| id.canonical).unwrap_or_else(|_| root.to_path_buf())
}

fn root_states() -> &'static Mutex<HashMap<PathBuf, Arc<RootWriteState>>> {
    static STATES: OnceLock<Mutex<HashMap<PathBuf, Arc<RootWriteState>>>> = OnceLock::new();
    STATES.get_or_init(Mutex::default)
}

fn state_for_root(root: &Path) -> Arc<RootWriteState> {
    let key = normalize_root(root);
    let mut table = root_states().lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(table.entry(key).or_default())
}

/// Keeps the host's [`WriteGate`] bound to its data root for the lifetime of the host.
pub(crate) struct RootWriteRegistration {
    root: PathBuf,
    gate: Arc<WriteGate>,
}

impl Drop for RootWriteRegistration {
    fn drop(&mut self) {
        let mut table = root_states().lock().unwrap_or_else(PoisonError::into_inner);
        let remove = table.get(&self.root).is_some_and(|state| {
            let mut slot = state.writes.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.as_ref().is_some_and(|existing| Arc::ptr_eq(existing, &self.gate)) {
                *slot = None;
            }
            slot.is_none() && *state.active.lock().unwrap_or_else(PoisonError::into_inner) == 0
        });
        if remove {
            table.remove(&self.root);
        }
    }
}

/// Binds `writes` to `root` so background writers targeting `root` pass through the same [`WriteGate`].
pub(crate) fn register_root_writes(root: &Path, writes: Arc<WriteGate>) -> RootWriteRegistration {
    let key = normalize_root(root);
    let state = {
        let mut table = root_states().lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(table.entry(key.clone()).or_default())
    };
    *state.writes.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&writes));
    RootWriteRegistration { root: key, gate: writes }
}

/// Signals every active background writer under `root` to stop and drop any pending write.
pub(crate) fn cancel_root_writes(root: &Path) {
    let key = normalize_root(root);
    let state = root_states().lock().unwrap_or_else(PoisonError::into_inner).get(&key).cloned();
    if let Some(state) = state {
        state.epoch.fetch_add(1, Ordering::SeqCst);
    }
}

/// Signals all background writers under `root` to stop and waits until `deadline` for every one of them to exit.
pub(crate) fn wait_root_writes(root: &Path, deadline: Instant) -> bool {
    let key = normalize_root(root);
    let state = root_states().lock().unwrap_or_else(PoisonError::into_inner).get(&key).cloned();
    let Some(state) = state else { return true };
    state.epoch.fetch_add(1, Ordering::SeqCst);
    let active = state.active.lock().unwrap_or_else(PoisonError::into_inner);
    let left = deadline.saturating_duration_since(Instant::now());
    let (active, _) =
        state.idle.wait_timeout_while(active, left, |count| *count > 0).unwrap_or_else(PoisonError::into_inner);
    *active == 0
}

/// Active background writer ticket for one data root. Dropped when the writer thread finishes.
pub(crate) struct RootWriteTicket {
    state: Arc<RootWriteState>,
    epoch: u64,
}

impl RootWriteTicket {
    /// Whether no data clear has invalidated this writer since it started.
    pub(crate) fn is_current(&self) -> bool {
        self.state.epoch.load(Ordering::Acquire) == self.epoch
    }

    /// Runs `f` behind the data root's [`WriteGate`] if no clear has invalidated this writer either before or
    /// while waiting for the gate. Returns `None` when cancelled by a clear.
    pub(crate) fn write_if_current<R>(&self, f: impl FnOnce() -> R) -> Option<R> {
        if !self.is_current() {
            return None;
        }
        let gate = self.state.writes.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let _writing = gate.as_deref().map(|gate| gate.enter(|_| {}));
        if !self.is_current() {
            return None;
        }
        Some(f())
    }
}

impl Drop for RootWriteTicket {
    fn drop(&mut self) {
        let mut active = self.state.active.lock().unwrap_or_else(PoisonError::into_inner);
        *active = active.saturating_sub(1);
        self.state.idle.notify_all();
    }
}

/// Registers an active background writer targeting `root` before spawning or writing.
pub(crate) fn begin_root_write(root: &Path) -> RootWriteTicket {
    let state = state_for_root(root);
    let mut active = state.active.lock().unwrap_or_else(PoisonError::into_inner);
    *active += 1;
    let epoch = state.epoch.load(Ordering::Acquire);
    drop(active);
    RootWriteTicket { state, epoch }
}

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
        // Path resolution, link containment, target-name classification and size checks run in the
        // background reader, never on the frame; `name` is only a fallback for non-resolving test readers.
        let real_path = Path::new(root.as_str()).join(relative).to_string_lossy().into_owned();
        let name = Path::new(relative)
            .file_name()
            .map_or_else(|| relative.to_owned(), |name| name.to_string_lossy().into_owned());
        Ok(AuthorisedResource {
            fence: fence.clone(),
            location: Some(ResolvedLocation { root, real_path }),
            // A workspace file has no recorded digest: its bytes are shown as unverified.
            plan: ReadPlan::Bytes {
                facts: ContentFacts { name, ..ContentFacts::default() },
                integrity: ExpectedIntegrity::default(),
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

/// The largest workspace file a preview of this host reads, as in the released client
/// (`FILE_VIEWER_DOC_MAX_BYTES`, `packages/ui-mac/src/shared/file-viewer.ts`).
pub const MAX_PREVIEW_BYTES: u64 = 32 * 1024 * 1024;

/// The reader of the workspace files [`LocalPreviewAuthority`] authorises.
pub fn workspace_file_reader() -> PlatformPreviewReader {
    PlatformPreviewReader::default().with_ceiling(MAX_PREVIEW_BYTES)
}

/// What the engine calls the projects of folders, for the rules both keep of them.
#[derive(Clone, Debug, Default)]
pub struct EngineProjects(Option<Arc<LazyEngine>>);

impl EngineProjects {
    /// As the engine `engine` runs says it; `None` for a host without engines.
    pub const fn new(engine: Option<Arc<LazyEngine>>) -> Self {
        Self(engine)
    }

    /// What the engine that has `directory` open calls its project, or the next one to open it will. None is
    /// started to say it, and none is held while the folder itself is looked at, which may never answer.
    pub fn name(self, directory: &CanonicalDirectory) -> Option<ProjectId> {
        let demand = EngineDemand {
            policy: ActivationPolicy::OnEvent,
            reason: ActivationReason::RequiredHook,
            ..EngineDemand::user("permissions.project")
        };
        let told = self.0.and_then(|engine| {
            let running = engine.running_generation()?;
            engine.on_connection_of(running, demand, |engine| codepuppy_engine::project_opened_by(engine, directory))?
        });
        told.unwrap_or_else(|| codepuppy_engine::project_of(directory))
    }
}

/// The system's temporary folders, which the engine, a shell and the tools they run write (rows W11
/// and W12 of `packages/ext/host/main/process-fence-profile.ts`).
const TEMPORARY_ROOTS: [&str; 2] = ["/private/tmp", "/private/var/folders"];

/// What nobody a fence holds may read of a data root. Users export keys in the files of their shell. The runtime of
/// the connectors is none of them: they are prepared and run in there, and nothing secret is kept in it
/// (`plugin-package-v2-and-config-4layer`, §4.1).
const CREDENTIAL_STORES: [LayoutKey; 4] =
    [LayoutKey::Credentials, LayoutKey::Crashpad, LayoutKey::Partitions, LayoutKey::ShellEnv];

/// `protected` with what the home of the user who runs this process keeps. It looks at the disk, so
/// never from a frame.
pub fn protected_for_user(protected: ProtectedRoots) -> ProtectedRoots {
    let home = user_home().ok();
    protected_for(protected, home.as_deref(), &HOMEBREW)
}

/// `protected` with what its data roots, `home`, the prefixes of `homebrew` and the pages of the wallet keep,
/// each location also under the path it really has: a fence knows no other, and a folder of settings is often a
/// link into a repository.
fn protected_for(protected: ProtectedRoots, home: Option<&Path>, homebrew: &[&str]) -> ProtectedRoots {
    // The configuration every managed engine starts from, and the tool policy its extension goes by.
    let policy = format!("{}/data/opencode/{TOOL_POLICY_FOLDER}", relative_path(LayoutKey::Opencode));
    let configuration = [relative_path(LayoutKey::EngineGlobal), &policy];
    let credentials = CREDENTIAL_STORES.map(relative_path);
    let config = home.and(user_folders().config).and_then(|folder| CanonicalDirectory::new(folder.to_str()?).ok());
    let protected = config.iter().fold(protected, ProtectedRoots::with_config);
    let home = home.and_then(|home| Some(restat_directory(home.to_str()?).ok()?.canonical_dir));
    let listed = home.iter().fold(protected.with_stores(&configuration, &credentials), |listed, home| {
        listed.with_home(home).with_own_files(home, &jobs_in_home(), |folder| Path::new(folder).is_dir())
    });
    let listed = homebrew.iter().fold(listed, |listed, prefix| match real_path(&format!("{prefix}/bin/brew")) {
        Some(launcher) => listed.with_homebrew(prefix, &launcher, is_there),
        None => listed,
    });
    let pages = web_view_storage().and_then(|folder| CanonicalDirectory::new(folder.to_str()?).ok());
    pages.iter().fold(listed, ProtectedRoots::with_credentials).followed(led_through)
}

/// What is protected in a fence of the data root of `layout`, whose real folder is `data_root`, for the user whose
/// home is `home` and around an engine that keeps its data in `engine_data`.
pub(super) fn protected_in(
    layout: &ResolvedDataLayout,
    data_root: &CanonicalDirectory,
    home: Option<&Path>,
    engine_data: Option<&CanonicalDirectory>,
) -> Option<ProtectedRoots> {
    // A data root that is spelled another way still is this one.
    let spelled = CanonicalDirectory::new(layout.root().to_str()?).ok();
    let roots = [Some(data_root.clone()), spelled.filter(|spelled| spelled != data_root)];
    let listed = ProtectedRoots::new(roots.into_iter().flatten().collect());
    Some(protected_for(engine_data.into_iter().fold(listed, ProtectedRoots::with_engine_data), home, &HOMEBREW))
}

/// How long a fence waits for the folders the user granted.
pub(super) const FOLDERS_ANSWER: Duration = Duration::from_secs(2);

/// Which of `folders`, which the user granted, are open: those that still are what they were then, as `found`
/// says, and what was new in the home, which was opened as itself and may be a file. One whose drive does not answer
/// stays granted. What is known of it is its real path of that time, and a fence goes by real paths: whatever a link
/// leads to by now is open by its own path or not at all.
fn still_opened(
    folders: &[CanonicalDirectory],
    found: Vec<Option<Result<DirectoryStat, DirectoryStatFailure>>>,
    listed: &ProtectedRoots,
) -> impl Iterator<Item = CanonicalDirectory> {
    folders.iter().zip(found).filter_map(|(folder, found)| match found {
        Some(Ok(found)) => found.still_opened(folder.as_str(), listed),
        Some(Err(_)) => (listed.is_right_in_home(folder.as_str()) && !listed.closes(folder)).then(|| folder.clone()),
        None => (!listed.closes(folder)).then(|| folder.clone()),
    })
}

/// The fence everything that works for the user in this data root starts from: it writes `scratch`,
/// the temporary folders, `folders`, which the user granted, and what the package managers and the usual tools
/// write. The data root, whose real folder is `data_root`, stays read-only but for the caches of the package
/// managers, what is protected stays closed in every folder that is granted and the credential files are out of
/// reach (ADR-051#sandbox). There is no way to the network in it yet.
pub(super) fn data_root_fence(
    layout: &ResolvedDataLayout,
    folders: &[CanonicalDirectory],
    data_root: CanonicalDirectory,
    scratch: CanonicalDirectory,
) -> Option<FencePolicySpec> {
    let home = user_home().ok();
    data_root_fence_of(layout, folders, data_root, scratch, home.as_deref(), None)
}

/// [`data_root_fence`] for the user whose home is `home`, around an engine that keeps its data in
/// `engine_data`.
pub(super) fn data_root_fence_of(
    layout: &ResolvedDataLayout,
    folders: &[CanonicalDirectory],
    data_root: CanonicalDirectory,
    scratch: CanonicalDirectory,
    home: Option<&Path>,
    engine_data: Option<&CanonicalDirectory>,
) -> Option<FencePolicySpec> {
    let listed = protected_in(layout, &data_root, home, engine_data)?;
    let temporary = TEMPORARY_ROOTS.into_iter().map(CanonicalDirectory::new);
    let mut writable_roots = temporary.collect::<Result<Vec<_>, _>>().ok()?;
    // Both looks begin here, so that no drive is waited for longer than once.
    let tools = home.and_then(tool_homes).map(ToolPlaces::seek);
    let looked: Vec<_> = folders.iter().map(CanonicalDirectory::as_str).collect();
    for folder in still_opened(folders, restat_within(&looked, FOLDERS_ANSWER), &listed) {
        if !writable_roots.contains(&folder) {
            writable_roots.push(folder);
        }
    }
    let open = tools.map(|tools| tools.open_in(layout, &listed, FOLDERS_ANSWER)).unwrap_or_default();
    writable_roots.extend(open.caches);
    let caches = own_folder(&data_root, relative_path(LayoutKey::PackageManagers));
    let office_sockets = home.and_then(|home| OfficeSockets::of(Path::new(data_root.as_str()), home));
    Some(FencePolicySpec {
        writable_roots,
        free_places: open.places,
        engine_storage: caches.into_iter().collect(),
        scratch,
        protected: listed.configuration().iter().map(FenceTarget::from).collect(),
        desktop_data_root: Some(data_root),
        credential_stores: listed.credentials().iter().map(FenceTarget::from).collect(),
        loopback_egress_proxy_port: None,
        unix_sockets: Vec::new(),
        office_sockets,
    })
}

/// The directory-write ports of one decision: the real re-stat and the folder rule saved in the deciding
/// account's partition, which every fence to come is made from. A fence that is in force is the engine's to
/// open ([`ProjectDirectoryApprovals`]).
pub struct LocalDirectoryApprovals<'a> {
    pub stores: &'a PolicyJsonStores,
    pub account: Option<AccountId>,
}

impl DirectoryApprovalPorts for LocalDirectoryApprovals<'_> {
    fn restat(&self, requested_path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
        plan_directory(requested_path)
    }

    fn grant_fence_directories(
        &self,
        _directories: &[CanonicalDirectory],
        _fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        Ok(())
    }

    fn persist_folder_rules(
        &self,
        scope: &ApprovalScope,
        rules: &[CapabilityRule],
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let partition =
            partition_of(scope, self.account.as_ref()).ok_or(MutationFailure::definite(StorageFailure::Other))?;
        self.stores.save_rules(std::slice::from_ref(&partition), rules)
    }
}

/// How long a running engine may take to say what it made of a new fence. It starts what works on files
/// anew under that fence first, and gives up on that within five seconds itself.
pub(crate) const FENCE_REVISION: Duration = Duration::from_secs(6);

/// [`LocalDirectoryApprovals`] for a request of an engine that runs, which calls the project it came from
/// `engines`: the directories are opened in the fence of that engine too, and their rules are kept where
/// its extension looks for them.
pub struct ProjectDirectoryApprovals<'a> {
    pub local: LocalDirectoryApprovals<'a>,
    pub engines: Option<ProjectId>,
    /// `None` for a host without engines.
    pub engine: Option<Arc<LazyEngine>>,
}

impl DirectoryApprovalPorts for ProjectDirectoryApprovals<'_> {
    fn restat(&self, requested_path: &str) -> Result<DirectoryStat, DirectoryStatFailure> {
        self.local.restat(requested_path)
    }

    fn grant_fence_directories(
        &self,
        directories: &[CanonicalDirectory],
        fence: &EpochFence,
    ) -> Result<(), MutationFailure<FenceGrantFailure>> {
        let running = self.engine.as_ref();
        let opened =
            running.map(|engine| engine.open_directories(fence.engine_generation, directories, FENCE_REVISION));
        match opened.unwrap_or(DirectoryOpened::NoFence) {
            // Nothing is written of it here: what is allowed once ends with this engine, and what is allowed
            // for good is the rule that is saved next.
            DirectoryOpened::Opened | DirectoryOpened::NoFence => {
                self.local.grant_fence_directories(directories, fence)
            }
            DirectoryOpened::Refused => Err(MutationFailure::definite(FenceGrantFailure::Refused)),
            DirectoryOpened::Unconfirmed => Err(MutationFailure::Ambiguous {
                correlation_id: directories.first().map(|first| first.as_str().to_owned()).unwrap_or_default(),
                cause: AmbiguousCause::Timeout,
            }),
        }
    }

    fn persist_folder_rules(
        &self,
        scope: &ApprovalScope,
        rules: &[CapabilityRule],
    ) -> Result<(), MutationFailure<StorageFailure>> {
        let partitions = partitions_of(scope, self.local.account.as_ref(), self.engines.clone());
        if partitions.is_empty() {
            return Err(MutationFailure::definite(StorageFailure::Other));
        }
        self.local.stores.save_rules(&partitions, rules)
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

    fn keep(&self) -> Result<(), CatalogError> {
        self.0.keep()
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
    /// Monotonic sequence number for every refresh execution or refusal on this `MemoryContext`,
    /// so an older unread refresh result never overwrites a newer one.
    sync_seq: AtomicU64,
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
        let (followed, made_of, writing, sync_seq) =
            (Mutex::default(), Mutex::default(), Mutex::default(), AtomicU64::new(0));
        Self { folder, settings, memory, workspaces, followed, made_of, writing, sync_seq }
    }

    /// Next monotonic sequence number for a refresh attempt or refusal on this context.
    pub fn next_sync_seq(&self) -> u64 {
        self.sync_seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// `None` while the settings cannot be read: what the user wants is not known, so the files stay.
    fn now(&self) -> Option<CarriedUnder> {
        let settings = self.settings.shared_snapshot().ui.as_ref()?.value.memory.clone();
        let open = self.workspaces.snapshot().open;
        Some(CarriedUnder { settings, open: open.into_iter().map(|open| (open.project, open.directory)).collect() })
    }

    /// Whether the settings or the open projects changed since the last refresh that succeeded.
    /// Reads no file and never advances `followed`.
    pub fn is_due(&self) -> bool {
        let Some(now) = self.now() else { return false };
        self.followed.lock().unwrap_or_else(PoisonError::into_inner).as_ref() != Some(&now)
    }

    /// [`Self::refresh`], unless every memory in the files is stored as it was when they were made of it.
    /// The user edits and removes those in other programs too, where nobody tells of it. Off the frame
    /// only.
    pub fn refresh_if_edited(&self) -> Result<(), MutationFailure<StorageFailure>> {
        self.refresh_if_edited_numbered().map_or(Ok(()), |(_, res)| res)
    }

    /// Like [`Self::refresh_if_edited`], returning the execution sequence number when a refresh ran.
    pub fn refresh_if_edited_numbered(&self) -> Option<(u64, Result<(), MutationFailure<StorageFailure>>)> {
        let made_of = self.made_of.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let as_it_was = |(scope, at): &(MemoryScope, _)| self.memory.stored_revision(scope).ok() == *at;
        if !self.is_due() && made_of.is_some_and(|made_of| made_of.iter().all(as_it_was)) {
            None
        } else {
            Some(self.refresh_numbered())
        }
    }

    /// Brings the files up to date with the memory and the settings as they are now. A file that says
    /// so already is not written again, and a data root with nothing to carry gets none. One that
    /// cannot be written keeps no other from being brought up to date. Off the frame only.
    pub fn refresh(&self) -> Result<(), MutationFailure<StorageFailure>> {
        self.refresh_numbered().1
    }

    /// Like [`Self::refresh`], returning the monotonic sequence number minted under the refresh lock.
    pub fn refresh_numbered(&self) -> (u64, Result<(), MutationFailure<StorageFailure>>) {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let seq = self.next_sync_seq();
        (seq, self.refresh_locked())
    }

    fn refresh_locked(&self) -> Result<(), MutationFailure<StorageFailure>> {
        let Some(now) = self.now() else { return Ok(()) };
        // Until all of it worked the files are not known to say what is stored.
        let made_of = |of| *self.made_of.lock().unwrap_or_else(PoisonError::into_inner) = of;
        made_of(None);
        let mut read = ReadMemories::new();
        let written = self.written_before()?;
        let mut scopes = BTreeMap::from([(MemoryContextKey::user_private(), Some(MemoryScope::UserPrivate))]);
        for (id, folder) in &now.open {
            scopes.insert(MemoryContextKey::of_directory(folder), Some(MemoryScope::Project(id.clone())));
        }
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
        *self.followed.lock().unwrap_or_else(PoisonError::into_inner) = Some(now);
        made_of(Some(read));
        Ok(())
    }

    /// Whose memories were written here before, by this run or an earlier one: a project that is closed
    /// now may still have a chat that runs. `None` when nothing ever was.
    fn written_before(&self) -> Result<Option<Vec<MemoryContextKey>>, MutationFailure<StorageFailure>> {
        let unlisted = |error: &io::Error| MutationFailure::definite(classify(error));
        let folder = match codepuppy_platform::directory_identity(&self.folder) {
            Ok(folder) => folder.canonical,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(unlisted(&error)),
        };
        let root = CanonicalDirectory::new(folder.to_string_lossy())
            .map_err(|_| MutationFailure::definite(StorageFailure::Other))?;
        // Every one of them: a file that was passed over would go on telling what it holds.
        let all = BTreeMap::from([(String::new(), usize::MAX)]);
        let listed = codepuppy_platform::filesystem::list_tree_with_limits(&root, &BTreeSet::new(), &all, usize::MAX)
            .map_err(|error| match error {
            ContainmentError::Io(kind) => unlisted(&kind.into()),
            ContainmentError::Missing | ContainmentError::Outside | ContainmentError::NotAFile => {
                MutationFailure::definite(StorageFailure::Other)
            }
        })?;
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
    fn the_protected_list_names_the_places_the_layout_has_them_in() {
        use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
        use codepuppy_permissions::protected::ProtectedLocation;

        let root = DataRoot::new("/data").unwrap();
        let layout = codepuppy_storage::resolve_data_layout(&DataRootLayout { channel: BuildChannel::Dev, root });
        let layout = layout.unwrap();
        let listed = protected_for(ProtectedRoots::new(vec![CanonicalDirectory::new("/data").unwrap()]), None, &[]);
        let at = |path: &Path| ProtectedLocation::Subtree(path.to_str().unwrap().to_owned());
        let sorted = |mut listed: Vec<ProtectedLocation>| {
            listed.sort_unstable();
            listed
        };
        let stores = [LayoutKey::Credentials, LayoutKey::Crashpad, LayoutKey::Partitions, LayoutKey::ShellEnv];
        let pages = web_view_storage();
        assert_eq!(pages.is_some(), codepuppy_platform::host_target() == codepuppy_platform::HostTarget::MacOs);
        let mut closed: Vec<_> =
            stores.iter().map(|key| at(layout.path(*key))).chain(pages.as_deref().map(at)).collect();
        closed.extend(pages.and_then(|folder| real_path(folder.to_str()?)).map(ProtectedLocation::Subtree));
        closed.sort_unstable();
        closed.dedup();
        assert_eq!(listed.credentials(), closed);
        let roots = EngineStorageRoots::IsolatedUnderDataRoot;
        let storage = codepuppy_engine::resolve_engine_storage(&layout, &roots, None).unwrap();
        let configuration = sorted(vec![at(&storage.config), at(&storage.data.join(TOOL_POLICY_FOLDER))]);
        assert_eq!(listed.configuration(), configuration);
    }

    /// The drive of a folder the user granted may be away when an engine or a terminal starts.
    #[test]
    fn a_granted_folder_that_does_not_answer_stays_open_by_its_real_path_and_a_protected_one_closed() {
        let folder = |path: &str| CanonicalDirectory::new(path).unwrap();
        let listed = ProtectedRoots::new(vec![folder("/data")]).with_home(&folder("/home/u"));
        let [silent, moved, missing, own] = ["/share/project", "/work/link", "/work/gone", "/data/engine"].map(folder);
        let [new, file, linked, kept] =
            ["new", "note.txt", "link", ".opencode"].map(|name| folder(&format!("/home/u/{name}")));
        let elsewhere = || {
            let canonical_dir = folder("/elsewhere");
            Some(Ok(DirectoryStat { canonical_dir, device_id: 1, inode_id: 2, is_there: true }))
        };
        let is_missing = || Some(Err(DirectoryStatFailure::Missing));
        let is_a_file = Some(Err(DirectoryStatFailure::Unreadable));
        let found = vec![None, elsewhere(), is_missing(), None, is_missing(), is_a_file, elsewhere(), is_missing()];
        let granted = [silent.clone(), moved, missing, own, new.clone(), file.clone(), linked, kept];
        let open: Vec<_> = still_opened(&granted, found, &listed).collect();
        assert_eq!(open, [silent, new, file]);
    }

    #[test]
    fn only_paths_that_stay_below_their_root_are_relative() {
        assert!(stays_below("src/report.rs"));
        for refused in ["", "../etc/passwd", "/etc/passwd", "src/../../x", "./src"] {
            assert!(!stays_below(refused), "{refused}");
        }
    }

    #[test]
    fn a_failed_memory_context_refresh_does_not_advance_followed() {
        let stamp = codepuppy_contracts::ports::ClockPort::monotonic(&codepuppy_platform::SystemClock::new()).nanos();
        let dir = std::env::temp_dir().join(format!("cp-mem-ctx-followed-{stamp}"));
        let layout = codepuppy_contracts::layout::DataRootLayout {
            channel: codepuppy_contracts::layout::BuildChannel::Dev,
            root: codepuppy_contracts::layout::DataRoot::new(dir.clone()).unwrap(),
        };
        let composed =
            crate::compose(&layout, &codepuppy_contracts::layout::EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        let settings = Arc::new(SettingsService::new(SettingsPortsBox::new(Box::new(composed.settings))));
        settings.reload().unwrap();
        let memory = Arc::new(DesktopMemory::new(
            MemoryPortsBox(Box::new(composed.memory)),
            SharedClock(Arc::new(codepuppy_platform::SystemClock::new())),
        ));
        let workspaces = Arc::new(DesktopWorkspaces::new(
            HostWorkspaces { folders: Arc::new(LexicalWorkspaces), pty: None },
            IdentityOptions::default(),
        ));
        let context = MemoryContext::new(&dir, settings, memory, workspaces);
        assert!(context.is_due(), "fresh context has not synced yet");

        let blocker = dir.join(MEMORY_CONTEXT_DIR);
        write_durable(&blocker, b"blocked", Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
        assert!(context.refresh().is_err(), "refresh must fail while memory-context is a file");
        assert!(context.is_due(), "failed refresh must not advance followed");

        codepuppy_platform::own_files::remove_folder(&dir).unwrap();
        context.refresh().unwrap();
        assert!(!context.is_due(), "successful refresh advances followed");
        codepuppy_platform::own_files::remove_folder(&dir).unwrap();
    }
}
