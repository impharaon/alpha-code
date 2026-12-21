//! Deterministic time and identifier ports (E6). Domains never read the ambient clock,
//! environment or home directory; the composition root injects these ports.

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use crate::entities::{IdError, MessageId, PartId, RequestId, SessionId, WindowId};
use crate::primitives::{LeaseId, UtcTimestamp};

/// Monotonic instant in nanoseconds from an arbitrary origin; only differences are meaningful.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MonotonicInstant(u64);

impl MonotonicInstant {
    pub const fn from_nanos(nanos: u64) -> Self {
        Self(nanos)
    }

    pub const fn nanos(&self) -> u64 {
        self.0
    }

    pub const fn saturating_elapsed_since(&self, earlier: MonotonicInstant) -> u64 {
        self.0.saturating_sub(earlier.0)
    }
}

/// Wall and monotonic time source.
pub trait ClockPort: Send + Sync {
    fn now_utc(&self) -> UtcTimestamp;
    fn monotonic(&self) -> MonotonicInstant;
}

/// Mints identifiers in the formats the owning systems require.
pub trait IdMintPort: Send + Sync {
    fn mint_session_id(&self) -> Result<SessionId, IdError>;
    fn mint_message_id(&self) -> Result<MessageId, IdError>;
    fn mint_part_id(&self) -> Result<PartId, IdError>;
    fn mint_request_id(&self) -> Result<RequestId, IdError>;
    fn mint_window_id(&self) -> WindowId;
    fn mint_lease_id(&self) -> LeaseId;
}

/// Virtual clock for deterministic tests and replays; advances only when told to.
#[derive(Debug, Default)]
pub struct ManualClock {
    wall_millis: AtomicI64,
    monotonic_nanos: AtomicU64,
}

impl ManualClock {
    pub fn starting_at(wall: UtcTimestamp) -> Self {
        Self { wall_millis: AtomicI64::new(wall.epoch_millis()), monotonic_nanos: AtomicU64::new(0) }
    }

    /// Advances both clocks by `millis`.
    pub fn advance_millis(&self, millis: u32) {
        self.wall_millis.fetch_add(i64::from(millis), Ordering::SeqCst);
        self.monotonic_nanos.fetch_add(u64::from(millis).saturating_mul(1_000_000), Ordering::SeqCst);
    }
}

impl ClockPort for ManualClock {
    fn now_utc(&self) -> UtcTimestamp {
        UtcTimestamp::from_epoch_millis(self.wall_millis.load(Ordering::SeqCst))
    }

    fn monotonic(&self) -> MonotonicInstant {
        MonotonicInstant::from_nanos(self.monotonic_nanos.load(Ordering::SeqCst))
    }
}

/// Deterministic identifier source: `<prefix>_<zero-padded counter>`.
#[derive(Debug, Default)]
pub struct SequentialIdMint {
    next: AtomicU64,
}

impl SequentialIdMint {
    fn take(&self) -> u64 {
        self.next.fetch_add(1, Ordering::SeqCst).saturating_add(1)
    }
}

impl IdMintPort for SequentialIdMint {
    fn mint_session_id(&self) -> Result<SessionId, IdError> {
        SessionId::new(format!("ses_{:012}", self.take()))
    }

    fn mint_message_id(&self) -> Result<MessageId, IdError> {
        MessageId::new(format!("msg_{:012}", self.take()))
    }

    fn mint_part_id(&self) -> Result<PartId, IdError> {
        PartId::new(format!("prt_{:012}", self.take()))
    }

    fn mint_request_id(&self) -> Result<RequestId, IdError> {
        RequestId::new(format!("req_{:012}", self.take()))
    }

    fn mint_window_id(&self) -> WindowId {
        WindowId::new(self.take())
    }

    fn mint_lease_id(&self) -> LeaseId {
        LeaseId::new(self.take())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn manual_clock_moves_only_when_advanced() {
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_000));
        let start = clock.monotonic();
        assert_eq!(clock.now_utc(), UtcTimestamp::from_epoch_millis(1_000));
        clock.advance_millis(250);
        assert_eq!(clock.now_utc(), UtcTimestamp::from_epoch_millis(1_250));
        assert_eq!(clock.monotonic().saturating_elapsed_since(start), 250_000_000);
    }

    #[test]
    fn sequential_ids_are_unique_and_deterministic() {
        let mint = SequentialIdMint::default();
        assert_eq!(mint.mint_message_id().unwrap().as_str(), "msg_000000000001");
        assert_eq!(mint.mint_session_id().unwrap().as_str(), "ses_000000000002");
        assert_eq!(mint.mint_window_id(), WindowId::new(3));
    }
}
