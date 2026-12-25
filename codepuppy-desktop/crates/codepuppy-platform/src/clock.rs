//! Process clock. Contract and domain code never read ambient time; they receive this adapter
//! through `ClockPort` from the composition root.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::UtcTimestamp;

/// Wall-clock time and a monotonic clock that starts at zero when the adapter is created.
#[derive(Clone, Copy, Debug)]
pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self { origin: Instant::now() }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl ClockPort for SystemClock {
    /// Milliseconds since the Unix epoch; a clock set before the epoch reads as the epoch.
    fn now_utc(&self) -> UtcTimestamp {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX));
        UtcTimestamp::from_epoch_millis(millis)
    }

    fn monotonic(&self) -> MonotonicInstant {
        MonotonicInstant::from_nanos(u64::try_from(self.origin.elapsed().as_nanos()).unwrap_or(u64::MAX))
    }

    fn read_local_offset(&self) -> Option<i16> {
        crate::local_time::local_offset_minutes()
    }

    fn read_local_offsets(&self, moments: &[UtcTimestamp]) -> Option<Vec<i16>> {
        crate::local_time::local_offsets_at(moments)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_monotonic_clock_never_goes_back_and_wall_time_is_after_the_epoch() {
        let clock = SystemClock::new();
        let first = clock.monotonic();
        let second = clock.monotonic();
        assert!(second >= first);
        assert!(clock.now_utc().epoch_millis() > 0);
    }
}
