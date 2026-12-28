//! Deterministic time and identifier ports (E6). Domains never read the ambient clock,
//! environment or home directory; the composition root injects these ports.

use std::sync::atomic::{AtomicI32, AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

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

    /// How many seconds the clock on the user's wall is ahead of UTC at `at`, daylight saving included, as
    /// the operating system says it: never on the thread that draws.
    fn local_offset_seconds(&self, _at: UtcTimestamp) -> i32 {
        0
    }

    /// The IANA name of the zone that clock is in (`Asia/Shanghai`), for whoever goes by it elsewhere; `None`
    /// when the operating system does not say it.
    fn local_zone_name(&self) -> Option<String> {
        None
    }

    /// The zone that clock is in as another computer takes it: by its IANA name, or else as far ahead of UTC as it is
    /// now.
    fn local_zone(&self) -> String {
        self.local_zone_name().unwrap_or_else(|| {
            let minutes = self.local_offset_seconds(self.now_utc()) / 60;
            match (minutes / 60, minutes % 60) {
                // Those names count to the west.
                (hours, 0) => format!("Etc/GMT{:+}", -hours),
                (hours, rest) => {
                    format!("{}{:02}:{:02}", if minutes < 0 { '-' } else { '+' }, hours.abs(), rest.abs())
                }
            }
        })
    }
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
    local_offset: AtomicI32,
    /// The moments the clock on the wall is turned at, in their order, and how many seconds it is ahead of UTC from
    /// then on.
    turned: Mutex<Vec<(UtcTimestamp, i32)>>,
    local_zone: Mutex<Option<String>>,
}

impl ManualClock {
    pub fn starting_at(wall: UtcTimestamp) -> Self {
        Self { wall_millis: AtomicI64::new(wall.epoch_millis()), ..Self::default() }
    }

    /// Advances both clocks by `millis`.
    pub fn advance_millis(&self, millis: u32) {
        self.wall_millis.fetch_add(i64::from(millis), Ordering::SeqCst);
        self.monotonic_nanos.fetch_add(u64::from(millis).saturating_mul(1_000_000), Ordering::SeqCst);
    }

    /// Sets the clock on the wall to `wall`, as the user or a time server does. No time passes.
    pub fn set_wall(&self, wall: UtcTimestamp) {
        self.wall_millis.store(wall.epoch_millis(), Ordering::SeqCst);
    }

    /// Takes the clock on the wall to a place that is `minutes` ahead of UTC.
    pub fn move_to_offset(&self, minutes: i32) {
        self.local_offset.store(minutes.saturating_mul(60), Ordering::SeqCst);
    }

    /// Has the clock on the wall turned at `moment`, after those before: from then on it is `minutes` ahead of UTC.
    pub fn turn_at(&self, moment: UtcTimestamp, minutes: i32) {
        self.turned.lock().unwrap_or_else(PoisonError::into_inner).push((moment, minutes.saturating_mul(60)));
    }

    /// The same for a place in the zone called `name`.
    pub fn move_to_zone(&self, name: &str, minutes: i32) {
        self.move_to_offset(minutes);
        *self.local_zone.lock().unwrap_or_else(PoisonError::into_inner) = Some(name.to_owned());
    }
}

impl ClockPort for ManualClock {
    fn now_utc(&self) -> UtcTimestamp {
        UtcTimestamp::from_epoch_millis(self.wall_millis.load(Ordering::SeqCst))
    }

    fn monotonic(&self) -> MonotonicInstant {
        MonotonicInstant::from_nanos(self.monotonic_nanos.load(Ordering::SeqCst))
    }

    fn local_offset_seconds(&self, at: UtcTimestamp) -> i32 {
        let turned = self.turned.lock().unwrap_or_else(PoisonError::into_inner);
        let last = turned.iter().rfind(|(since, _)| *since <= at);
        last.map_or_else(|| self.local_offset.load(Ordering::SeqCst), |(_, seconds)| *seconds)
    }

    fn local_zone_name(&self) -> Option<String> {
        self.local_zone.lock().unwrap_or_else(PoisonError::into_inner).clone()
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

/// Identifier source whose string ids stay unique across process restarts:
/// `<prefix>_<boot millis, hex>_<boot nonce, hex>_<counter>`.
///
/// The composition root supplies the wall-clock instant the process started and a random nonce
/// read once at start; this type reads neither. A restart with a later boot instant or another
/// nonce therefore mints from a namespace disjoint from every earlier run, so a persisted request,
/// session, message or part id is never minted again. Every field is fixed width, so ids sort by
/// boot and then by counter. Window and lease ids live only inside one process and keep the plain
/// counter. [`SequentialIdMint`] stays the deterministic source for golden tests.
#[derive(Debug)]
pub struct TimestampedIdMint {
    boot: String,
    next: AtomicU64,
}

impl TimestampedIdMint {
    /// A mint for the process that started at `boot_epoch_millis` and drew `boot_nonce`. An
    /// instant before 1970 counts as 0; the nonce still separates such boots.
    pub fn new(boot_epoch_millis: i64, boot_nonce: u64) -> Self {
        let millis = u64::try_from(boot_epoch_millis).unwrap_or(0);
        Self { boot: format!("{millis:012x}_{boot_nonce:016x}"), next: AtomicU64::new(0) }
    }

    /// Whether `id` has the form of the ones minted here: no part of an id of the engine's own says which boot
    /// it is of.
    pub fn is_formed_here(id: &str) -> bool {
        let parts: Vec<&str> = id.split('_').skip(1).collect();
        matches!(parts.as_slice(), [millis, nonce, count] if (millis.len(), nonce.len(), count.len()) == (12, 16, 12))
    }

    fn take(&self) -> u64 {
        self.next.fetch_add(1, Ordering::SeqCst).saturating_add(1)
    }

    fn string_id(&self, prefix: &str) -> String {
        format!("{prefix}_{}_{:012}", self.boot, self.take())
    }
}

impl IdMintPort for TimestampedIdMint {
    fn mint_session_id(&self) -> Result<SessionId, IdError> {
        SessionId::new(self.string_id("ses"))
    }

    fn mint_message_id(&self) -> Result<MessageId, IdError> {
        MessageId::new(self.string_id("msg"))
    }

    fn mint_part_id(&self) -> Result<PartId, IdError> {
        PartId::new(self.string_id("prt"))
    }

    fn mint_request_id(&self) -> Result<RequestId, IdError> {
        RequestId::new(self.string_id("req"))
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

    /// Nine o'clock is nine on the wall of whoever chose it, also where the system does not name the zone.
    #[test]
    fn the_zone_of_the_wall_has_a_name_everywhere() {
        let clock = ManualClock::starting_at(UtcTimestamp::from_epoch_millis(1_000));
        for (minutes, zone) in
            [(480, "Etc/GMT-8"), (-300, "Etc/GMT+5"), (0, "Etc/GMT+0"), (330, "+05:30"), (-210, "-03:30")]
        {
            clock.move_to_offset(minutes);
            assert_eq!(clock.local_zone(), zone);
        }
        clock.move_to_zone("America/New_York", -300);
        assert_eq!(clock.local_zone(), "America/New_York");
    }

    #[test]
    fn sequential_ids_are_unique_and_deterministic() {
        let mint = SequentialIdMint::default();
        assert_eq!(mint.mint_message_id().unwrap().as_str(), "msg_000000000001");
        assert_eq!(mint.mint_session_id().unwrap().as_str(), "ses_000000000002");
        assert_eq!(mint.mint_window_id(), WindowId::new(3));
    }

    #[test]
    fn timestamped_ids_of_two_boots_never_collide() {
        // Two processes of the same build: each starts its counter at 1, as SequentialIdMint
        // does, but a later boot instant or another nonce gives a disjoint namespace.
        let first = TimestampedIdMint::new(1_797_814_800_000, 0x1f);
        let restarted = TimestampedIdMint::new(1_797_814_800_001, 0x1f);
        let same_instant = TimestampedIdMint::new(1_797_814_800_000, 0x20);
        let minted = |mint: &TimestampedIdMint| {
            (0..3).map(|_| mint.mint_request_id().unwrap().as_str().to_owned()).collect::<Vec<_>>()
        };
        let (a, b, c) = (minted(&first), minted(&restarted), minted(&same_instant));
        assert_eq!(a[0], "req_01a2961cce80_000000000000001f_000000000001");
        for id in &a {
            assert!(!b.contains(id) && !c.contains(id), "{id} was minted again after a restart");
        }
        let sequential = SequentialIdMint::default();
        let golden = SequentialIdMint::default();
        assert_eq!(sequential.mint_request_id(), golden.mint_request_id(), "the golden source repeats by design");
    }

    #[test]
    fn timestamped_ids_keep_their_prefixes_and_sort_by_boot_then_counter() {
        let earlier = TimestampedIdMint::new(1_000, 7);
        let later = TimestampedIdMint::new(2_000, 1);
        assert!(earlier.mint_session_id().unwrap().as_str().starts_with("ses_"));
        assert!(earlier.mint_message_id().unwrap().as_str().starts_with("msg_"));
        assert!(earlier.mint_part_id().unwrap().as_str().starts_with("prt_"));
        assert!(TimestampedIdMint::is_formed_here(earlier.mint_message_id().unwrap().as_str()));
        for of_the_engine in ["msg_01a2961cce80KbNf3c0hQ1w2E3", "msg_1", "msg_01a2961cce80_x_y"] {
            assert!(!TimestampedIdMint::is_formed_here(of_the_engine), "{of_the_engine}");
        }
        let third = earlier.mint_request_id().unwrap();
        assert!(third.as_str().ends_with("_000000000005"));
        assert!(later.mint_request_id().unwrap().as_str() > third.as_str());
        assert_eq!(earlier.mint_window_id(), WindowId::new(6));
        assert_eq!(
            TimestampedIdMint::new(-5, 9).mint_request_id().unwrap().as_str(),
            "req_000000000000_0000000000000009_000000000001"
        );
    }
}
