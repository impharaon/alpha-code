//! Workspace domain: project identity, memory projection, files, diffs and terminal leases
//! (writers `memory-projection`, `terminal-lease`). Design §4.2.
//!
//! Also the pure models the application shell drives: `codepuppy://` deep links and their
//! cold-start queue, first-run app state, and the data-clear quiescence state machine.
#![forbid(unsafe_code)]

mod app_state;
mod deeplink;
mod identity;
mod memory;
mod registry;
mod sha256;
mod terminal;

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

pub use app_state::{
    AppStateCommand, AppStateDocument, AppStateV1, AppStateVersion, ClearAbortReason, ClearError, ClearGeneration,
    ClearLevel, ClearPhase, ClearSubsystem, DataClearCoordinator, UnsupportedAppStateVersion, WipeAuthorization,
    decode_app_state, encode_app_state,
};
pub use deeplink::{
    DEEP_LINK_QUEUE_CAPACITY, DeepLinkError, DeepLinkQueue, DeepLinkRoute, ExtensionDeepLinkTab, Ingested,
    MAX_DEEP_LINK_BYTES, SettingsSectionId, parse_deep_link,
};
pub use identity::{
    DirectoryKey, DirectoryRequest, IdentityError, IdentityOptions, MAX_DISTRO_BYTES, PathNamespace, ServerTarget,
    WorkspaceFsPorts, WorkspaceLocation, WslLocation, parse_wsl_unc, resolve_location, wsl_unc_path,
};
pub use memory::{
    DecodedMemory, InjectedMemory, MAX_MEMORY_ENTRIES, MAX_MEMORY_ENTRY_BYTES, MAX_MEMORY_TEXT_BYTES,
    MEMORY_CONTEXT_DEFAULT_ITEMS, MEMORY_CONTEXT_DIR, MEMORY_CONTEXT_LIMIT_FILE, MEMORY_INJECTION_MAX_BYTES,
    MemoryCommitError, MemoryContextKey, MemoryDocument, MemoryEditOutcome, MemoryEntry, MemoryEntryId, MemoryError,
    MemoryInjection, MemoryPorts, MemoryProjection, MemoryScope, MemoryService, build_injection, decode_memory,
    encode_memory, memory_context_limit, memory_revision,
};
pub use registry::{Attached, Released, WorkspaceRegistry};
pub use terminal::{TERMINAL_LINE_CELLS, TERMINAL_LINES, TerminalText};

use codepuppy_contracts::entities::{
    CanonicalDirectory, ProjectId, ServerEndpoint, ServerOwner, WindowId, WorkspaceId,
};
use codepuppy_contracts::primitives::{LeaseGeneration, LeaseId, ResourceLease};

/// One open workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenWorkspace {
    pub id: WorkspaceId,
    pub project: ProjectId,
    pub directory: CanonicalDirectory,
    /// The server the workspace is open on.
    pub owner: ServerOwner,
    /// Attached windows, in attach order.
    pub windows: Vec<WindowId>,
    /// Terminal and other resource leases, owned by an attached window or by the workspace.
    pub terminals: Vec<ResourceLease>,
}

/// Immutable view published to windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub open: Vec<OpenWorkspace>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Open or focus `directory` on `owner`'s server (at `endpoint`) in `window`.
    Attach {
        owner: ServerOwner,
        endpoint: Option<ServerEndpoint>,
        directory: String,
        window: WindowId,
    },
    Detach {
        workspace: WorkspaceId,
        window: WindowId,
    },
    /// A window closed: it detaches from every workspace.
    CloseWindow {
        window: WindowId,
    },
    AcquireLease {
        workspace: WorkspaceId,
        lease: ResourceLease,
    },
    ReleaseLease {
        workspace: WorkspaceId,
        lease: LeaseId,
        generation: LeaseGeneration,
    },
    /// Releases a whole workspace whatever windows are attached.
    Release {
        workspace: WorkspaceId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DomainError {
    #[error("the workspace is not open")]
    NotOpen,
    #[error("the window is not attached to the workspace")]
    NotAttached,
    #[error("the lease is not held by this workspace")]
    UnknownLease,
    #[error("the lease generation is stale")]
    StaleLease,
    #[error("the lease is already held")]
    DuplicateLease,
    #[error("the lease owner is neither the workspace nor an attached window")]
    ForeignLeaseOwner,
    #[error("the directory has no workspace identity: {0}")]
    Identity(IdentityError),
    #[error("the lease could not be released")]
    ReleaseFailed,
}

/// Workspace resources owned by adapters.
pub trait Ports: Send + Sync {
    fn release_lease(&self, lease: &ResourceLease) -> Result<(), DomainError>;
}

/// Result of one queued command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOutcome {
    pub snapshot: Snapshot,
    /// The workspace an `Attach` landed in.
    pub attached: Option<Attached>,
    /// Leases handed to [`Ports::release_lease`].
    pub released: Vec<ResourceLease>,
    /// Leases the adapter failed to release; they are no longer tracked by the registry.
    pub release_failures: Vec<LeaseId>,
    pub closed: Vec<WorkspaceId>,
}

/// Serial owner of the workspace registry. Identity resolution and lease release run outside
/// the registry lock, so an adapter call never blocks a reader of the registry.
pub struct WorkspaceService<P> {
    ports: P,
    options: IdentityOptions,
    registry: Mutex<WorkspaceRegistry>,
    /// What the terminals of held leases wrote; it goes with the lease.
    terminals: Mutex<BTreeMap<LeaseId, TerminalText>>,
}

impl<P> std::fmt::Debug for WorkspaceService<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceService").field("options", &self.options).finish_non_exhaustive()
    }
}

impl<P: Ports + WorkspaceFsPorts> WorkspaceService<P> {
    pub fn new(ports: P, options: IdentityOptions) -> Self {
        Self { ports, options, registry: Mutex::new(WorkspaceRegistry::default()), terminals: Mutex::default() }
    }

    fn registry(&self) -> std::sync::MutexGuard<'_, WorkspaceRegistry> {
        // Every registry transition is applied whole before the guard drops.
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn terminals(&self) -> MutexGuard<'_, BTreeMap<LeaseId, TerminalText>> {
        self.terminals.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.registry().snapshot()
    }

    /// Adds what the terminal of `lease` wrote. `false` when no workspace holds the lease any more:
    /// late output of a closed terminal is dropped.
    pub fn terminal_wrote(&self, lease: LeaseId, bytes: &[u8]) -> bool {
        // The registry stays locked, so a release cannot come between the check and the text.
        let registry = self.registry();
        let held = registry.holds(lease);
        if held {
            self.terminals().entry(lease).or_default().feed(bytes);
        }
        held
    }

    /// The text of the terminal of `lease`; `None` while it wrote nothing or once it closed.
    pub fn terminal_text(&self, lease: LeaseId) -> Option<String> {
        self.terminals().get(&lease).map(TerminalText::text)
    }

    /// Runs one command: resolve, transition the registry, then release what it gave up.
    pub fn handle(&self, command: Command) -> Result<CommandOutcome, DomainError> {
        let (attached, released) = match command {
            Command::Attach { owner, endpoint, directory, window } => {
                let request = DirectoryRequest { owner, endpoint, raw: directory };
                let location = resolve_location(&self.ports, &request, self.options).map_err(DomainError::Identity)?;
                (Some(self.registry().attach(location, window)?), Released::default())
            }
            Command::Detach { workspace, window } => (None, self.registry().detach(&workspace, window)?),
            Command::CloseWindow { window } => (None, self.registry().close_window(window)),
            Command::AcquireLease { workspace, lease } => {
                self.registry().add_lease(&workspace, lease)?;
                (None, Released::default())
            }
            Command::ReleaseLease { workspace, lease, generation } => {
                let lease = self.registry().release_lease(&workspace, lease, generation)?;
                (None, Released { leases: vec![lease], closed: Vec::new() })
            }
            Command::Release { workspace } => (None, self.registry().release(&workspace)?),
        };
        {
            let mut terminals = self.terminals();
            released.leases.iter().for_each(|lease| drop(terminals.remove(&lease.lease_id)));
        }
        let release_failures = released
            .leases
            .iter()
            .filter(|lease| self.ports.release_lease(lease).is_err())
            .map(|lease| lease.lease_id)
            .collect();
        Ok(CommandOutcome {
            snapshot: self.snapshot(),
            attached,
            released: released.leases,
            release_failures,
            closed: released.closed,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::primitives::LeaseOwner;
    use codepuppy_contracts::storage::StorageFailure;

    use super::*;

    #[test]
    fn snapshot_starts_without_workspaces() {
        assert!(Snapshot::default().open.is_empty());
    }

    #[derive(Default)]
    struct Adapter {
        released: Mutex<Vec<LeaseId>>,
        refuse: Option<LeaseId>,
    }

    impl Ports for Adapter {
        fn release_lease(&self, lease: &ResourceLease) -> Result<(), DomainError> {
            if self.refuse == Some(lease.lease_id) {
                return Err(DomainError::ReleaseFailed);
            }
            self.released.lock().unwrap().push(lease.lease_id);
            Ok(())
        }
    }

    impl WorkspaceFsPorts for Adapter {
        fn resolve_realpath(&self, raw: &str) -> Result<CanonicalDirectory, StorageFailure> {
            let target = if raw == "/link" { "/repo" } else { raw };
            CanonicalDirectory::new(target).map_err(|_| StorageFailure::NotAFile)
        }
    }

    fn attach(service: &WorkspaceService<Adapter>, directory: &str, window: u64) -> WorkspaceId {
        let command = Command::Attach {
            owner: ServerOwner::Managed,
            endpoint: None,
            directory: directory.to_owned(),
            window: WindowId::new(window),
        };
        service.handle(command).unwrap().attached.unwrap().workspace
    }

    #[test]
    fn two_windows_share_a_workspace_and_its_terminal_outlives_the_first() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let id = attach(&service, "/repo", 1);
        assert_eq!(attach(&service, "/link", 2), id, "a symlinked spelling reuses the workspace");
        assert!(!service.terminal_wrote(LeaseId::new(7), b"early"), "nothing holds the lease yet");
        let terminal = ResourceLease {
            lease_id: LeaseId::new(7),
            owner: LeaseOwner::Workspace { id: id.clone() },
            generation: LeaseGeneration::new(1),
        };
        service.handle(Command::AcquireLease { workspace: id.clone(), lease: terminal.clone() }).unwrap();
        let first = service.handle(Command::CloseWindow { window: WindowId::new(1) }).unwrap();
        assert!(first.released.is_empty());
        assert!(service.ports.released.lock().unwrap().is_empty());
        assert!(service.terminal_wrote(LeaseId::new(7), b"still here"));
        assert_eq!(service.terminal_text(LeaseId::new(7)).as_deref(), Some("still here"));
        let last = service.handle(Command::CloseWindow { window: WindowId::new(2) }).unwrap();
        assert_eq!(last.released, [terminal]);
        assert_eq!(last.closed, [id]);
        assert_eq!(*service.ports.released.lock().unwrap(), [LeaseId::new(7)]);
        assert!(!service.terminal_wrote(LeaseId::new(7), b"late"));
        assert_eq!(service.terminal_text(LeaseId::new(7)), None, "the text goes with the lease");
        assert!(last.snapshot.open.is_empty());
    }

    #[test]
    fn a_failed_adapter_release_is_reported_not_hidden() {
        let adapter = Adapter { refuse: Some(LeaseId::new(3)), ..Adapter::default() };
        let service = WorkspaceService::new(adapter, IdentityOptions::default());
        let id = attach(&service, "/repo", 1);
        let lease = ResourceLease {
            lease_id: LeaseId::new(3),
            owner: LeaseOwner::Window { id: WindowId::new(1) },
            generation: LeaseGeneration::new(4),
        };
        service.handle(Command::AcquireLease { workspace: id.clone(), lease }).unwrap();
        let outcome = service
            .handle(Command::ReleaseLease {
                workspace: id,
                lease: LeaseId::new(3),
                generation: LeaseGeneration::new(4),
            })
            .unwrap();
        assert_eq!(outcome.release_failures, [LeaseId::new(3)]);
    }

    #[test]
    fn an_unresolvable_directory_opens_nothing() {
        let service = WorkspaceService::new(Adapter::default(), IdentityOptions::default());
        let command = Command::Attach {
            owner: ServerOwner::Managed,
            endpoint: None,
            directory: "relative".into(),
            window: WindowId::new(1),
        };
        assert_eq!(
            service.handle(command),
            Err(DomainError::Identity(IdentityError::Unresolvable(StorageFailure::NotAFile)))
        );
        assert!(service.snapshot().open.is_empty());
    }
}
