//! Application runtime (ADR-059, design §4.9, §6.6): bounded background lanes and the scope rules
//! every background receipt and lease follows. It coordinates; it decides no business rule.

pub mod scopes;
pub mod task_supervisor;

pub use scopes::{HeldLease, LastRefusal, LeaseBook, Receipt, ReceiptTag, scope_of};
pub use task_supervisor::{DEFAULT_CAPACITY, LaneOutcome, SerialLane, TaskSubmitError};
