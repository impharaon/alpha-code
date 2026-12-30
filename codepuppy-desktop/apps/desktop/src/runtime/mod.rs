//! Application runtime (ADR-059, design §4.9, §6.6): bounded background lanes, the scope rules every
//! background receipt and lease follows, the registry of on-demand resources with its idle reaper,
//! and redacted diagnostics. It coordinates; it decides no business rule.

use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};

pub mod diagnostics;
pub mod due;
pub mod idle_reaper;
pub mod resource_registry;
pub mod scopes;
pub mod task_supervisor;
pub mod write_gate;

pub use diagnostics::{RuntimeDiagnostics, RuntimeInvariantReport, ZeroPerRun};
pub use due::Due;
pub use idle_reaper::{IdleBlocker, IdleLimit, Occupancy, ReapPolicy};
pub use resource_registry::{
    AcquireError, AcquireRequest, Acquisition, FenceChange, Leased, ResourceDriver, ResourceKey, ResourceKind,
    ResourceRegistry, ShutdownReport, StartContext, StartFailure, StopReport, TaskExecutor, ThreadExecutor, WaiterId,
    WaiterPoll,
};
pub use scopes::{HeldLease, LastRefusal, LeaseBook, Receipt, ReceiptTag, scope_of};
pub use task_supervisor::{
    Crew, DEFAULT_CAPACITY, DROP_GRACE, LaneGauge, LaneLoad, LaneOutcome, LaneWork, LeftWork, Refused, SerialLane,
    TaskSubmitError, Undone, Waker,
};
pub use write_gate::{Shut, WriteGate};

/// What `mutex` keeps, also after somebody who held it panicked.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The same for who must not wait, as a frame: `None` while somebody holds it, and the next one looks again.
pub(crate) fn lock_at_once<T>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match mutex.try_lock() {
        Ok(kept) => Some(kept),
        Err(TryLockError::Poisoned(kept)) => Some(kept.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}
