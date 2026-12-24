//! Application runtime (ADR-059, design §4.9, §6.6): bounded background lanes, the scope rules every
//! background receipt and lease follows, the registry of on-demand resources with its idle reaper,
//! the capability snapshot and redacted diagnostics. It coordinates; it decides no business rule.

pub mod capability_cache;
pub mod diagnostics;
pub mod idle_reaper;
pub mod resource_registry;
pub mod scopes;
pub mod task_supervisor;
pub mod write_gate;

pub use capability_cache::{
    CacheCounters, CapabilityCache, CapabilitySource, InvalidateReason, PermissionContextSnapshot, SnapshotVersions,
};
pub use diagnostics::{RuntimeDiagnostics, RuntimeInvariantReport, ZeroPerRun};
pub use idle_reaper::{IdleBlocker, IdleLimit, Occupancy, ReapPolicy};
pub use resource_registry::{
    AcquireError, AcquireRequest, Acquisition, FenceChange, Leased, ResourceDriver, ResourceKey, ResourceKind,
    ResourceRegistry, ShutdownReport, StartContext, StartFailure, StopReport, TaskExecutor, ThreadExecutor, WaiterId,
    WaiterPoll,
};
pub use scopes::{HeldLease, LastRefusal, LeaseBook, Receipt, ReceiptTag, scope_of};
pub use task_supervisor::{
    DEFAULT_CAPACITY, DROP_GRACE, LaneGauge, LaneLoad, LaneOutcome, LaneWork, LeftWork, Refused, SerialLane,
    TaskSubmitError,
};
pub use write_gate::WriteGate;
