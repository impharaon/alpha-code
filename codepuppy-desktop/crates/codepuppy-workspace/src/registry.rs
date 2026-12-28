//! Multi-window workspace registry (writer `terminal-lease`, AC-06).
//!
//! Opening a directory that is already open on the same server reuses its workspace and attaches
//! the window to it. A window shows one of the workspaces it is attached to; the others are parked:
//! it goes on holding what it has there and finds it again when it comes back. Leases belong either
//! to one attached window or to the workspace itself: a window's leases are released when that window
//! detaches, the workspace's own leases only when the last window detaches or the workspace is
//! explicitly released. The registry is pure state; it returns the leases to release and never
//! performs the release itself.

use std::collections::{BTreeSet, VecDeque};

use codepuppy_contracts::entities::{CanonicalDirectory, WindowId, WorkspaceId};
use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, LeaseOwner, ResourceLease};

use crate::files::TreeLimits;
use crate::identity::{DirectoryKey, ServerTarget, WorkspaceLocation};
use crate::{DomainError, OpenWorkspace, Snapshot};

/// Result of attaching a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    pub workspace: WorkspaceId,
    pub directory: CanonicalDirectory,
    /// `true` when the directory was already open on this server.
    pub reused: bool,
}

/// Leases a transition gave up and the workspaces that are not open any more after it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Released {
    pub leases: Vec<ResourceLease>,
    pub closed: Vec<WorkspaceId>,
}

impl Released {
    fn absorb(&mut self, other: Released) {
        self.leases.extend(other.leases);
        self.closed.extend(other.closed);
    }
}

/// How often the engine of a folder a window has open is told that it is looked at: `LOCATION_VIEW_RENEW_MS`
/// of `packages/util/src/codepuppy-location-view.ts`, where one report holds for 12 minutes.
pub const VIEW_RENEW_MS: u64 = 5 * 60 * 1_000;
/// How soon it is told again when it did not take that.
pub const VIEW_RETRY_MS: u64 = 1_000;
/// Reports of one folder whose identity is kept to tell a repeated one.
const KNOWN_EVENTS: usize = 512;
/// Changed files that are told apart; past them everything counts as changed.
const NAMED_FILES: usize = 512;

/// Something else than this desktop made, changed or removed a file of a folder: `filesystem.changed`
/// of the engine that watches it (`packages/schema/src/filesystem.ts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderChange {
    /// The identity of the report.
    pub event: String,
    /// The folder it was reported for.
    pub directory: CanonicalDirectory,
    /// The absolute path of the file, spelled as its system does.
    pub file: String,
}

impl FolderChange {
    /// The file below the folder. `None` for version control's own files and those elsewhere: they
    /// change what counts as a change and no file a page shows.
    fn relative(&self) -> Option<String> {
        let slashed = |path: &str, windows: bool| if windows { path.replace('\\', "/") } else { path.to_owned() };
        let folder = self.directory.as_str();
        let windows = folder.contains('\\') || folder.as_bytes().get(1) == Some(&b':');
        let (folder, file) = (slashed(folder, windows), slashed(&self.file, windows));
        let below = file.strip_prefix(folder.trim_end_matches('/'))?.strip_prefix('/')?;
        let internal = below == ".git" || below.starts_with(".git/");
        (!internal && !below.is_empty()).then(|| below.to_owned())
    }
}

/// What changed in a folder since its page last looked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderNews {
    files: BTreeSet<String>,
    /// More than can be named.
    all: bool,
}

impl FolderNews {
    /// Whether the file at `path`, relative to the folder, may be another one now.
    pub fn names(&self, path: &str) -> bool {
        self.all || self.files.contains(path)
    }
}

/// What the registry follows of an open folder. It goes with the last window that shows the folder.
#[derive(Clone, Debug, Default)]
struct Watch {
    known: VecDeque<String>,
    /// `None` while nothing is new.
    news: Option<FolderNews>,
    /// Somebody looks at the folder and has not ended yet.
    looking: bool,
    /// When its engine is told next that a window has it open; `None` for at once.
    view_due_ms: Option<u64>,
}

#[derive(Clone, Debug)]
struct Entry {
    open: OpenWorkspace,
    /// Attached windows that show another workspace now, in the order they left.
    parked: Vec<WindowId>,
    watch: Watch,
    /// How much of its files is listed.
    limits: TreeLimits,
    /// The normalized server and directory: `Ubuntu` and `ubuntu` are one workspace, two
    /// external servers serving the same path are two.
    key: (ServerTarget, DirectoryKey),
}

impl Entry {
    /// Whether some window shows it or something runs in it. One that is only parked keeps its identity
    /// for the windows that come back, and is nobody's open workspace until then.
    fn is_open(&self) -> bool {
        !self.open.windows.is_empty() || !self.open.terminals.is_empty()
    }

    fn is_attached(&self, window: WindowId) -> bool {
        self.open.windows.contains(&window) || self.parked.contains(&window)
    }

    fn show(&mut self, window: WindowId) {
        self.parked.retain(|parked| *parked != window);
        if !self.open.windows.contains(&window) {
            self.open.windows.push(window);
        }
    }

    /// Takes `window` out of those that show it; `false` when it is none of them.
    fn leave(&mut self, window: WindowId) -> bool {
        let Some(slot) = self.open.windows.iter().position(|shown| *shown == window) else { return false };
        self.open.windows.remove(slot);
        if self.open.windows.is_empty() {
            // Whoever shows it next looks at all of it, and its engine has to be told anew.
            self.watch.news = None;
            self.watch.view_due_ms = None;
        }
        true
    }
}

/// All open workspaces of one application instance.
#[derive(Clone, Debug, Default)]
pub struct WorkspaceRegistry {
    entries: Vec<Entry>,
    minted: u64,
}

impl WorkspaceRegistry {
    pub fn snapshot(&self) -> Snapshot {
        let open = self.entries.iter().filter(|entry| entry.is_open());
        Snapshot { open: open.map(|entry| entry.open.clone()).collect() }
    }

    /// Whether a window is attached to `workspace`, shown or parked.
    pub fn is_attached(&self, workspace: &WorkspaceId) -> bool {
        self.entries.iter().any(|entry| entry.open.id == *workspace)
    }

    /// Whether an open workspace holds `lease`.
    pub fn holds(&self, lease: LeaseId) -> bool {
        self.entries.iter().any(|entry| entry.open.terminals.iter().any(|held| held.lease_id == lease))
    }

    fn entry_mut(&mut self, workspace: &WorkspaceId) -> Result<&mut Entry, DomainError> {
        self.entries.iter_mut().find(|entry| entry.open.id == *workspace).ok_or(DomainError::NotOpen)
    }

    pub fn limits_mut(&mut self, workspace: &WorkspaceId) -> Result<&mut TreeLimits, DomainError> {
        Ok(&mut self.entry_mut(workspace)?.limits)
    }

    fn mint(&mut self) -> Result<WorkspaceId, DomainError> {
        self.minted = self.minted.saturating_add(1);
        WorkspaceId::new(format!("wsp_{:012}", self.minted)).map_err(|_| DomainError::NotOpen)
    }

    /// Attaches `window` to the workspace of `location`, opening it when needed, and shows it there. A
    /// window that parked it comes back to the very same one, with all it holds in it. A fresh open
    /// gets a new identity, so receipts fenced on a closed workspace never match a reopened one.
    pub fn attach(&mut self, location: WorkspaceLocation, window: WindowId) -> Result<Attached, DomainError> {
        let key = (location.server.clone(), location.key.clone());
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.key == key) {
            entry.show(window);
            let OpenWorkspace { id, directory, .. } = &entry.open;
            return Ok(Attached { workspace: id.clone(), directory: directory.clone(), reused: true });
        }
        let project = location.project_id().map_err(DomainError::Identity)?;
        let id = self.mint()?;
        let directory = location.directory.clone();
        self.entries.push(Entry {
            open: OpenWorkspace {
                id: id.clone(),
                project,
                directory: location.directory,
                owner: location.owner,
                windows: vec![window],
                terminals: Vec::new(),
            },
            parked: Vec::new(),
            watch: Watch::default(),
            limits: TreeLimits::default(),
            key,
        });
        Ok(Attached { workspace: id, directory, reused: false })
    }

    /// `window` shows `workspace`, which it is attached to, and none of its others: those are parked
    /// with everything it holds in them.
    pub fn switch_active(&mut self, workspace: &WorkspaceId, window: WindowId) -> Result<Released, DomainError> {
        if !self.entry_mut(workspace)?.is_attached(window) {
            return Err(DomainError::NotAttached);
        }
        let mut released = Released::default();
        for entry in &mut self.entries {
            if entry.open.id == *workspace {
                entry.show(window);
            } else if entry.leave(window) {
                entry.parked.push(window);
                if !entry.is_open() {
                    released.closed.push(entry.open.id.clone());
                }
            }
        }
        Ok(released)
    }

    /// Notes `change` in the folder it is of; `false` when it is no news.
    pub fn changed(&mut self, change: &FolderChange) -> bool {
        let is_watched = |open: &OpenWorkspace| open.directory == change.directory && !open.windows.is_empty();
        let watched = self.entries.iter_mut().find(|entry| is_watched(&entry.open));
        let Some(Entry { watch, .. }) = watched else { return false };
        if watch.known.contains(&change.event) {
            return false;
        }
        if watch.known.len() >= KNOWN_EVENTS {
            watch.known.pop_front();
        }
        watch.known.push_back(change.event.clone());
        let news = watch.news.get_or_insert_default();
        news.files.extend(change.relative());
        if news.files.len() > NAMED_FILES {
            *news = FolderNews { files: BTreeSet::new(), all: true };
        }
        true
    }

    /// Hands what changed in `workspace` to somebody who looks at it now; `None` while there is nothing
    /// new or an earlier look goes on.
    pub fn take_news(&mut self, workspace: &WorkspaceId) -> Option<FolderNews> {
        let watch = &mut self.entry_mut(workspace).ok()?.watch;
        let news = if watch.looking { None } else { watch.news.take() };
        watch.looking |= news.is_some();
        news
    }

    /// The look [`Self::take_news`] was asked for never started: `earlier` is news again.
    pub fn keep_news(&mut self, workspace: &WorkspaceId, earlier: FolderNews) {
        let Ok(Entry { watch, .. }) = self.entry_mut(workspace) else { return };
        watch.looking = false;
        let news = watch.news.get_or_insert_default();
        news.all |= earlier.all;
        news.files.extend(earlier.files);
    }

    /// The look [`Self::take_news`] started ended.
    pub fn looked_at(&mut self, workspace: &WorkspaceId) {
        if let Ok(entry) = self.entry_mut(workspace) {
            entry.watch.looking = false;
        }
    }

    /// The open folders whose engine is to be told at `now_ms`, each again after [`VIEW_RENEW_MS`].
    pub fn views_due(&mut self, now_ms: u64) -> Vec<CanonicalDirectory> {
        let mut due = Vec::new();
        for Entry { open, watch, .. } in self.entries.iter_mut().filter(|entry| !entry.open.windows.is_empty()) {
            if watch.view_due_ms.is_none_or(|due| now_ms >= due) {
                watch.view_due_ms = Some(now_ms.saturating_add(VIEW_RENEW_MS));
                due.push(open.directory.clone());
            }
        }
        due
    }

    /// The engine did not take at `now_ms` that `folders` are looked at: they are due after [`VIEW_RETRY_MS`].
    pub fn views_not_taken(&mut self, folders: &[CanonicalDirectory], now_ms: u64) {
        for Entry { watch, .. } in self.entries.iter_mut().filter(|entry| folders.contains(&entry.open.directory)) {
            watch.view_due_ms = Some(now_ms.saturating_add(VIEW_RETRY_MS));
        }
    }

    /// No engine knows that the open folders are looked at: each is due again.
    pub fn views_unknown(&mut self) {
        for entry in &mut self.entries {
            entry.watch.view_due_ms = None;
        }
    }

    /// Registers a lease owned by an attached window or by the workspace itself.
    pub fn add_lease(&mut self, workspace: &WorkspaceId, lease: ResourceLease) -> Result<(), DomainError> {
        let entry = self.entry_mut(workspace)?;
        let owned = match &lease.owner {
            LeaseOwner::Workspace { id } => id == workspace,
            LeaseOwner::Window { id } => entry.is_attached(*id),
            LeaseOwner::Application | LeaseOwner::Session { .. } => false,
        };
        if !owned {
            return Err(DomainError::ForeignLeaseOwner);
        }
        if entry.open.terminals.iter().any(|held| held.lease_id == lease.lease_id) {
            return Err(DomainError::DuplicateLease);
        }
        entry.open.terminals.push(lease);
        Ok(())
    }

    /// Gives up one lease. A holder with a stale generation cannot release it.
    pub fn release_lease(
        &mut self,
        workspace: &WorkspaceId,
        lease: LeaseId,
        generation: LeaseGeneration,
    ) -> Result<ResourceLease, DomainError> {
        let entry = self.entry_mut(workspace)?;
        let at =
            entry.open.terminals.iter().position(|held| held.lease_id == lease).ok_or(DomainError::UnknownLease)?;
        if entry.open.terminals[at].generation != generation {
            return Err(DomainError::StaleLease);
        }
        Ok(entry.open.terminals.remove(at))
    }

    fn close(&mut self, at: usize) -> Released {
        let entry = self.entries.remove(at);
        Released { leases: entry.open.terminals, closed: vec![entry.open.id] }
    }

    /// Detaches `window`, whether it shows the workspace or parked it: its own leases go; the last
    /// attached window takes the workspace with it.
    pub fn detach(&mut self, workspace: &WorkspaceId, window: WindowId) -> Result<Released, DomainError> {
        let at = self.entries.iter().position(|entry| entry.open.id == *workspace).ok_or(DomainError::NotOpen)?;
        let entry = &mut self.entries[at];
        if !entry.is_attached(window) {
            return Err(DomainError::NotAttached);
        }
        let was_open = entry.is_open();
        entry.leave(window);
        entry.parked.retain(|parked| *parked != window);
        if entry.open.windows.is_empty() && entry.parked.is_empty() {
            let mut last = self.close(at);
            last.closed.retain(|_| was_open);
            return Ok(last);
        }
        let (mine, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut entry.open.terminals)
            .into_iter()
            .partition(|lease| lease.owner == LeaseOwner::Window { id: window });
        entry.open.terminals = kept;
        let closed = was_open && !entry.is_open();
        Ok(Released { leases: mine, closed: closed.then(|| entry.open.id.clone()).into_iter().collect() })
    }

    /// A window closed: it detaches from every workspace it was attached to, parked ones included.
    pub fn close_window(&mut self, window: WindowId) -> Released {
        let attached: Vec<WorkspaceId> =
            self.entries.iter().filter(|entry| entry.is_attached(window)).map(|entry| entry.open.id.clone()).collect();
        let mut released = Released::default();
        for workspace in attached {
            if let Ok(step) = self.detach(&workspace, window) {
                released.absorb(step);
            }
        }
        released
    }

    /// Explicit release of a whole workspace, whatever windows are attached.
    pub fn release(&mut self, workspace: &WorkspaceId) -> Result<Released, DomainError> {
        let at = self.entries.iter().position(|entry| entry.open.id == *workspace).ok_or(DomainError::NotOpen)?;
        Ok(self.close(at))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{CanonicalDirectory, ServerEndpoint, ServerOwner};

    use super::*;
    use crate::identity::PathNamespace;

    fn located(owner: ServerOwner, endpoint: Option<&str>, directory: &str) -> WorkspaceLocation {
        let (namespace, server) = match &owner {
            ServerOwner::Wsl { distro } => {
                let distro_key = distro.to_ascii_lowercase();
                (PathNamespace::Wsl { distro_key: distro_key.clone() }, ServerTarget::Wsl { distro_key })
            }
            ServerOwner::External => {
                let endpoint = ServerEndpoint::new(endpoint.unwrap_or("http://10.0.0.5:4096")).unwrap();
                (PathNamespace::Host, ServerTarget::External(endpoint))
            }
            ServerOwner::Managed => (PathNamespace::Host, ServerTarget::Managed),
        };
        WorkspaceLocation {
            owner,
            server,
            directory: CanonicalDirectory::new(directory).unwrap(),
            key: DirectoryKey { namespace, folded: directory.to_owned() },
        }
    }

    fn location(owner: ServerOwner, directory: &str) -> WorkspaceLocation {
        located(owner, None, directory)
    }

    fn lease(id: u64, owner: LeaseOwner) -> ResourceLease {
        ResourceLease { lease_id: LeaseId::new(id), owner, generation: LeaseGeneration::new(1) }
    }

    const W1: WindowId = WindowId::new(1);
    const W2: WindowId = WindowId::new(2);

    #[test]
    fn a_report_names_the_file_below_its_folder_and_too_many_name_them_all() {
        let changed = |directory: &str, file: &str| {
            let directory = CanonicalDirectory::new(directory).unwrap();
            FolderChange { event: String::from("evt"), directory, file: file.to_owned() }.relative()
        };
        assert_eq!(changed("/repo", "/repo/src/a.rs").as_deref(), Some("src/a.rs"));
        assert_eq!(changed("C:\\repo", "C:\\repo\\src\\a.rs").as_deref(), Some("src/a.rs"));
        assert_eq!(changed("/repo", "/repo/a\\b").as_deref(), Some("a\\b"), "an ordinary character there");
        for elsewhere in ["/repo/.git/HEAD", "/repo/.git", "/repository/a.rs", "/repo", "/other/HEAD"] {
            assert_eq!(changed("/repo", elsewhere), None, "{elsewhere}");
        }

        let mut registry = WorkspaceRegistry::default();
        let id = registry.attach(location(ServerOwner::Managed, "/repo"), W1).unwrap().workspace;
        let change = |event: usize, file: String| {
            let directory = CanonicalDirectory::new("/repo").unwrap();
            FolderChange { event: event.to_string(), directory, file }
        };
        for file in 0..=NAMED_FILES {
            assert!(registry.changed(&change(file, format!("/repo/{file}"))));
        }
        assert!(registry.take_news(&id).unwrap().names("never/reported"));
        // Another branch is news too, though it names no file.
        registry.looked_at(&id);
        assert!(registry.changed(&change(usize::MAX, String::from("/repo/.git/HEAD"))));
        assert!(!registry.take_news(&id).unwrap().names("README.md"));
    }

    #[test]
    fn opening_the_same_directory_on_the_same_server_reuses_the_workspace() {
        let mut registry = WorkspaceRegistry::default();
        let first = registry.attach(location(ServerOwner::Managed, "/repo"), W1).unwrap();
        let second = registry.attach(location(ServerOwner::Managed, "/repo"), W2).unwrap();
        assert!(!first.reused && second.reused);
        assert_eq!(first.workspace, second.workspace);
        assert_eq!(registry.snapshot().open[0].windows, [W1, W2]);
        let again = registry.attach(location(ServerOwner::Managed, "/repo"), W2).unwrap();
        assert_eq!(registry.snapshot().open[0].windows, [W1, W2], "focusing again does not attach twice");
        assert!(again.reused);
        let external = registry.attach(location(ServerOwner::External, "/repo"), W1).unwrap();
        assert_ne!(external.workspace, first.workspace, "another server is another workspace");
        assert_eq!(registry.snapshot().open[0].project, registry.snapshot().open[1].project, "but the same project");
    }

    #[test]
    fn wsl_distributions_fold_their_case_and_external_servers_differ_by_endpoint() {
        let mut registry = WorkspaceRegistry::default();
        let upper = ServerOwner::Wsl { distro: String::from("Ubuntu") };
        let lower = ServerOwner::Wsl { distro: String::from("ubuntu") };
        let first = registry.attach(location(upper.clone(), "/home/u/app"), W1).unwrap();
        let second = registry.attach(location(lower, "/home/u/app"), W2).unwrap();
        assert_eq!(first.workspace, second.workspace, "Ubuntu and ubuntu are one distribution");
        assert!(second.reused);
        assert_eq!(registry.snapshot().open[0].owner, upper, "the first spelling is the one shown");

        let a = registry.attach(located(ServerOwner::External, Some("http://10.0.0.5:4096"), "/work/app"), W1).unwrap();
        let b = registry.attach(located(ServerOwner::External, Some("http://10.0.0.6:4096"), "/work/app"), W1).unwrap();
        assert_ne!(a.workspace, b.workspace, "two external servers sharing a path are two workspaces");
        let again =
            registry.attach(located(ServerOwner::External, Some("http://10.0.0.5:4096"), "/work/app"), W2).unwrap();
        assert_eq!(again.workspace, a.workspace);
    }

    #[test]
    fn workspace_leases_survive_until_the_last_window_detaches() {
        let mut registry = WorkspaceRegistry::default();
        let id = registry.attach(location(ServerOwner::Managed, "/repo"), W1).unwrap().workspace;
        registry.attach(location(ServerOwner::Managed, "/repo"), W2).unwrap();
        let shared = lease(10, LeaseOwner::Workspace { id: id.clone() });
        let w1_terminal = lease(11, LeaseOwner::Window { id: W1 });
        registry.add_lease(&id, shared.clone()).unwrap();
        registry.add_lease(&id, w1_terminal.clone()).unwrap();

        let first = registry.detach(&id, W1).unwrap();
        assert_eq!(first.leases, [w1_terminal], "only the closing window's own lease goes");
        assert!(first.closed.is_empty());
        assert_eq!(registry.snapshot().open[0].terminals, std::slice::from_ref(&shared));

        let last = registry.close_window(W2);
        assert_eq!(last.leases, [shared]);
        assert_eq!(last.closed, std::slice::from_ref(&id));
        assert!(registry.snapshot().open.is_empty());
        assert_eq!(registry.detach(&id, W2), Err(DomainError::NotOpen));
    }

    #[test]
    fn a_window_that_shows_another_workspace_keeps_what_it_holds_in_the_one_it_left() {
        let mut registry = WorkspaceRegistry::default();
        let attach = |registry: &mut WorkspaceRegistry, directory, window| {
            registry.attach(location(ServerOwner::Managed, directory), window).unwrap().workspace
        };
        let open = |registry: &WorkspaceRegistry| -> Vec<_> {
            registry.snapshot().open.into_iter().map(|open| (open.id, open.windows, open.terminals)).collect()
        };
        let left = attach(&mut registry, "/left", W1);
        let terminal = lease(1, LeaseOwner::Window { id: W1 });
        registry.add_lease(&left, terminal.clone()).unwrap();
        let next = attach(&mut registry, "/next", W1);
        assert_eq!(registry.switch_active(&next, W1), Ok(Released::default()));
        let running = (left.clone(), Vec::new(), vec![terminal.clone()]);
        assert_eq!(open(&registry), [running, (next.clone(), vec![W1], Vec::new())]);
        assert!(registry.holds(LeaseId::new(1)));

        // Back again it is the same one, and the one left without anything in it is not open meanwhile.
        assert_eq!(attach(&mut registry, "/left", W1), left);
        let parked = Released { leases: Vec::new(), closed: vec![next.clone()] };
        assert_eq!(registry.switch_active(&left, W1), Ok(parked));
        assert_eq!(open(&registry), [(left.clone(), vec![W1], vec![terminal.clone()])]);

        // Only leaving it for good gives the lease up, from wherever the window is.
        assert_eq!(registry.switch_active(&next, W1).unwrap().closed, []);
        let detached = registry.detach(&left, W1).unwrap();
        assert_eq!((detached.leases, detached.closed), (vec![terminal], vec![left.clone()]));
        assert_eq!(registry.switch_active(&left, W1), Err(DomainError::NotOpen));
        assert_eq!(registry.switch_active(&next, W2), Err(DomainError::NotAttached));
    }

    #[test]
    fn a_parked_workspace_ends_with_the_last_window_that_is_still_attached() {
        let mut registry = WorkspaceRegistry::default();
        let mut attach =
            |directory, window| registry.attach(location(ServerOwner::Managed, directory), window).unwrap().workspace;
        let shared = attach("/shared", W1);
        attach("/shared", W2);
        let next = attach("/next", W1);
        let own = lease(1, LeaseOwner::Workspace { id: shared.clone() });
        let [one, two] = [(2, W1), (3, W2)].map(|(id, window)| lease(id, LeaseOwner::Window { id: window }));
        for held in [&own, &one, &two] {
            registry.add_lease(&shared, held.clone()).unwrap();
        }
        registry.switch_active(&next, W1).unwrap();

        // The window that shows it leaves; the one that parked it still has it.
        let shown = registry.detach(&shared, W2).unwrap();
        assert_eq!((shown.leases, shown.closed), (vec![two], Vec::new()));
        let closed = registry.close_window(W1);
        assert_eq!(closed.leases, [own, one]);
        assert_eq!(closed.closed, [shared, next]);
        assert!(registry.snapshot().open.is_empty() && registry.entries.is_empty());
    }

    #[test]
    fn reopening_after_close_mints_a_new_identity() {
        let mut registry = WorkspaceRegistry::default();
        let first = registry.attach(location(ServerOwner::Managed, "/repo"), W1).unwrap().workspace;
        registry.close_window(W1);
        let second = registry.attach(location(ServerOwner::Managed, "/repo"), W1).unwrap().workspace;
        assert_ne!(first, second);
    }

    #[test]
    fn leases_need_an_attached_owner_and_the_current_generation() {
        let mut registry = WorkspaceRegistry::default();
        let id = registry.attach(location(ServerOwner::Managed, "/repo"), W1).unwrap().workspace;
        let other = registry.attach(location(ServerOwner::Managed, "/other"), W2).unwrap().workspace;
        assert_eq!(
            registry.add_lease(&id, lease(1, LeaseOwner::Window { id: W2 })),
            Err(DomainError::ForeignLeaseOwner)
        );
        assert_eq!(
            registry.add_lease(&id, lease(1, LeaseOwner::Workspace { id: other })),
            Err(DomainError::ForeignLeaseOwner)
        );
        assert_eq!(registry.add_lease(&id, lease(1, LeaseOwner::Application)), Err(DomainError::ForeignLeaseOwner));
        registry.add_lease(&id, lease(1, LeaseOwner::Window { id: W1 })).unwrap();
        assert_eq!(registry.add_lease(&id, lease(1, LeaseOwner::Window { id: W1 })), Err(DomainError::DuplicateLease));
        assert_eq!(registry.release_lease(&id, LeaseId::new(1), LeaseGeneration::new(0)), Err(DomainError::StaleLease));
        assert_eq!(
            registry.release_lease(&id, LeaseId::new(9), LeaseGeneration::new(1)),
            Err(DomainError::UnknownLease)
        );
        assert_eq!(
            registry.release_lease(&id, LeaseId::new(1), LeaseGeneration::new(1)).unwrap().lease_id,
            LeaseId::new(1)
        );
        assert_eq!(registry.detach(&id, W2), Err(DomainError::NotAttached));
    }

    #[test]
    fn an_explicit_release_frees_everything_regardless_of_windows() {
        let mut registry = WorkspaceRegistry::default();
        let id = registry.attach(location(ServerOwner::Managed, "/repo"), W1).unwrap().workspace;
        registry.attach(location(ServerOwner::Managed, "/repo"), W2).unwrap();
        registry.add_lease(&id, lease(1, LeaseOwner::Workspace { id: id.clone() })).unwrap();
        registry.add_lease(&id, lease(2, LeaseOwner::Window { id: W2 })).unwrap();
        let released = registry.release(&id).unwrap();
        assert_eq!(released.leases.len(), 2);
        assert_eq!(released.closed, [id]);
    }
}
