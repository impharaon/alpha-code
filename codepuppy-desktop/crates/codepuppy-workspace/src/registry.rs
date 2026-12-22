//! Multi-window workspace registry (writer `terminal-lease`, AC-06).
//!
//! Opening a directory that is already open on the same server reuses its workspace and attaches
//! the window to it. Leases belong either to one attached window or to the workspace itself:
//! a window's leases are released when that window detaches, the workspace's own leases only
//! when the last window detaches or the workspace is explicitly released. The registry is pure
//! state; it returns the leases to release and never performs the release itself.

use codepuppy_contracts::entities::{WindowId, WorkspaceId};
use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, LeaseOwner, ResourceLease};

use crate::identity::{DirectoryKey, ServerTarget, WorkspaceLocation};
use crate::{DomainError, OpenWorkspace, Snapshot};

/// Result of attaching a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    pub workspace: WorkspaceId,
    /// `true` when the directory was already open on this server.
    pub reused: bool,
}

/// Leases a transition gave up and whether the workspace closed with it.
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

#[derive(Clone, Debug)]
struct Entry {
    open: OpenWorkspace,
    /// The normalized server and directory: `Ubuntu` and `ubuntu` are one workspace, two
    /// external servers serving the same path are two.
    key: (ServerTarget, DirectoryKey),
}

/// All open workspaces of one application instance.
#[derive(Clone, Debug, Default)]
pub struct WorkspaceRegistry {
    entries: Vec<Entry>,
    minted: u64,
}

impl WorkspaceRegistry {
    pub fn snapshot(&self) -> Snapshot {
        Snapshot { open: self.entries.iter().map(|entry| entry.open.clone()).collect() }
    }

    /// Whether an open workspace holds `lease`.
    pub fn holds(&self, lease: LeaseId) -> bool {
        self.entries.iter().any(|entry| entry.open.terminals.iter().any(|held| held.lease_id == lease))
    }

    fn entry_mut(&mut self, workspace: &WorkspaceId) -> Result<&mut Entry, DomainError> {
        self.entries.iter_mut().find(|entry| entry.open.id == *workspace).ok_or(DomainError::NotOpen)
    }

    fn mint(&mut self) -> Result<WorkspaceId, DomainError> {
        self.minted = self.minted.saturating_add(1);
        WorkspaceId::new(format!("wsp_{:012}", self.minted)).map_err(|_| DomainError::NotOpen)
    }

    /// Attaches `window` to the workspace of `location`, opening it when needed. A fresh open
    /// gets a new identity, so receipts fenced on a closed workspace never match a reopened one.
    pub fn attach(&mut self, location: WorkspaceLocation, window: WindowId) -> Result<Attached, DomainError> {
        let key = (location.server.clone(), location.key.clone());
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.key == key) {
            if !entry.open.windows.contains(&window) {
                entry.open.windows.push(window);
            }
            return Ok(Attached { workspace: entry.open.id.clone(), reused: true });
        }
        let project = location.project_id().map_err(DomainError::Identity)?;
        let id = self.mint()?;
        self.entries.push(Entry {
            open: OpenWorkspace {
                id: id.clone(),
                project,
                directory: location.directory,
                owner: location.owner,
                windows: vec![window],
                terminals: Vec::new(),
            },
            key,
        });
        Ok(Attached { workspace: id, reused: false })
    }

    /// Registers a lease owned by an attached window or by the workspace itself.
    pub fn add_lease(&mut self, workspace: &WorkspaceId, lease: ResourceLease) -> Result<(), DomainError> {
        let entry = self.entry_mut(workspace)?;
        let owned = match &lease.owner {
            LeaseOwner::Workspace { id } => id == workspace,
            LeaseOwner::Window { id } => entry.open.windows.contains(id),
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

    /// Detaches `window`: its own leases go; the last window takes the workspace with it.
    pub fn detach(&mut self, workspace: &WorkspaceId, window: WindowId) -> Result<Released, DomainError> {
        let at = self.entries.iter().position(|entry| entry.open.id == *workspace).ok_or(DomainError::NotOpen)?;
        let open = &mut self.entries[at].open;
        let Some(slot) = open.windows.iter().position(|attached| *attached == window) else {
            return Err(DomainError::NotAttached);
        };
        open.windows.remove(slot);
        if open.windows.is_empty() {
            return Ok(self.close(at));
        }
        let (mine, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut open.terminals)
            .into_iter()
            .partition(|lease| lease.owner == LeaseOwner::Window { id: window });
        open.terminals = kept;
        Ok(Released { leases: mine, closed: Vec::new() })
    }

    /// A window closed: it detaches from every workspace it was attached to.
    pub fn close_window(&mut self, window: WindowId) -> Released {
        let attached: Vec<WorkspaceId> = self
            .entries
            .iter()
            .filter(|entry| entry.open.windows.contains(&window))
            .map(|entry| entry.open.id.clone())
            .collect();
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
