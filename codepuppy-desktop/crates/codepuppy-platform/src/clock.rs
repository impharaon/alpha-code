//! Process clock. Contract and domain code never read ambient time; they receive this adapter
//! through `ClockPort` from the composition root.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::UtcTimestamp;

/// Wall-clock time and a monotonic clock that starts at zero when the adapter is created.
#[derive(Clone, Copy, Debug)]
pub struct SystemClock {
    origin: Instant,
    /// How many seconds the clock on the wall is ahead of UTC at a time.
    offset: Option<fn(UtcTimestamp) -> i32>,
}

/// Where the rules of the zone are that the system is in.
#[cfg(unix)]
fn zone_link() -> Option<PathBuf> {
    std::fs::read_link("/etc/localtime").ok()
}

#[cfg(not(unix))]
const fn zone_link() -> Option<PathBuf> {
    None
}

/// The IANA name of the zone whose rules are at `path` (`/var/db/timezone/zoneinfo/Asia/Shanghai`).
fn zone_of(path: &Path) -> Option<String> {
    let mut parts = path.iter().filter_map(OsStr::to_str);
    parts.find(|part| part.starts_with("zoneinfo"))?;
    let name = parts.collect::<Vec<_>>().join("/");
    let is_letter = |letter: char| letter.is_ascii_alphanumeric() || matches!(letter, '/' | '_' | '-' | '+');
    (!name.is_empty() && name.chars().all(is_letter)).then_some(name)
}

impl SystemClock {
    pub fn new() -> Self {
        Self { origin: Instant::now(), offset: None }
    }

    /// The same clock on a wall where `offset` says how many seconds it is ahead of UTC at a time. The
    /// standard library does not know that; what draws the windows asks the operating system for it.
    #[must_use]
    pub const fn on_a_wall(self, offset: fn(UtcTimestamp) -> i32) -> Self {
        Self { offset: Some(offset), ..self }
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

    fn local_offset_seconds(&self, at: UtcTimestamp) -> i32 {
        self.offset.map_or(0, |offset| offset(at))
    }

    fn local_zone_name(&self) -> Option<String> {
        // A clock on no wall is in no zone.
        self.offset?;
        zone_of(&zone_link()?)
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

    #[test]
    fn the_zone_of_the_wall_goes_by_the_name_of_its_rules() {
        let named = |path: &str| zone_of(Path::new(path));
        assert_eq!(named("/var/db/timezone/zoneinfo/Asia/Shanghai").as_deref(), Some("Asia/Shanghai"));
        assert_eq!(named("/usr/share/zoneinfo/America/Argentina/Salta").as_deref(), Some("America/Argentina/Salta"));
        assert_eq!(named("../usr/share/zoneinfo/Etc/GMT+5").as_deref(), Some("Etc/GMT+5"));
        for nameless in ["/usr/share/zoneinfo", "/etc/clock", "/usr/share/zoneinfo/a b"] {
            assert_eq!(named(nameless), None, "{nameless}");
        }
        assert_eq!(SystemClock::new().local_zone_name(), None);
    }
}
