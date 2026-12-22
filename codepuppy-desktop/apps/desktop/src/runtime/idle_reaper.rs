//! Reference-aware idle reclamation (ADR-059, design §4.9 RT-10, RX-02).
//!
//! An instance may be reclaimed only while none of the four [`IdleBlocker`]s holds it. The reaper
//! keeps one timer per idle instance and names the ones that ran out; it never stops anything
//! itself. The registry that owns the instance checks generation and occupancy again before it
//! acts on a timer, so a timer that lost a race changes nothing.
//!
//! Idle and stop limits belong to the category of a resource ([`ReapPolicy::for_kind`]); there is
//! no single timeout. The values are starting points until the performance runs calibrate them
//! (`runtime-benchmarks.json` `timingGate`).

use std::collections::HashMap;
use std::hash::Hash;

use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::LeaseGeneration;

use super::resource_registry::ResourceKind;

/// What keeps an instance from being reclaimed (`runtime-resources.json` `preventIdle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IdleBlocker {
    /// Someone holds a lease.
    Lease,
    /// Work handed to the instance has not ended.
    InFlight,
    /// A required subscription is open.
    Subscription,
    /// The instance still owes a recovery.
    Recovery,
}

impl IdleBlocker {
    pub const ALL: [IdleBlocker; 4] =
        [IdleBlocker::Lease, IdleBlocker::InFlight, IdleBlocker::Subscription, IdleBlocker::Recovery];

    /// The blocker's name in `runtime-resources.json`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lease => "lease",
            Self::InFlight => "inFlight",
            Self::Subscription => "subscription",
            Self::Recovery => "recovery",
        }
    }
}

/// How many of each blocker hold one instance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Occupancy {
    pub leases: usize,
    pub in_flight: usize,
    pub subscriptions: usize,
    pub recovery: usize,
}

impl Occupancy {
    /// Whether nothing holds the instance, which is the only time its idle timer may run.
    pub const fn is_idle(&self) -> bool {
        self.leases == 0 && self.in_flight == 0 && self.subscriptions == 0 && self.recovery == 0
    }

    pub const fn count(&self, blocker: IdleBlocker) -> usize {
        match blocker {
            IdleBlocker::Lease => self.leases,
            IdleBlocker::InFlight => self.in_flight,
            IdleBlocker::Subscription => self.subscriptions,
            IdleBlocker::Recovery => self.recovery,
        }
    }
}

/// When an unoccupied instance is reclaimed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleLimit {
    /// Only the named end of its scope releases it (application exit, window close, sign-out).
    OnlyWithItsScope,
    /// As soon as nothing holds it.
    AtOnce,
    /// After this many milliseconds without any blocker.
    AfterMillis(u32),
}

/// The limits of one resource category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReapPolicy {
    pub idle: IdleLimit,
    /// How long a stop may take before the instance is quarantined.
    pub stop_within_ms: u32,
}

impl ReapPolicy {
    /// The limits of `kind`, following its release event in `runtime-resources.json`.
    pub const fn for_kind(kind: ResourceKind) -> ReapPolicy {
        use ResourceKind as K;
        let (idle, stop_within_ms) = match kind {
            K::App | K::Window | K::Database | K::Identity => (IdleLimit::OnlyWithItsScope, 5_000),
            K::Engine | K::Model => (IdleLimit::AfterMillis(600_000), 10_000),
            K::Http => (IdleLimit::AfterMillis(90_000), 5_000),
            K::Plugin | K::Service | K::Connection => (IdleLimit::AfterMillis(300_000), 5_000),
            K::Container => (IdleLimit::AfterMillis(600_000), 30_000),
            K::Terminal | K::Document | K::Job | K::Page => (IdleLimit::AtOnce, 5_000),
        };
        ReapPolicy { idle, stop_within_ms }
    }

    /// When an instance that became idle at `now` may be reclaimed; `None` when idleness alone
    /// never releases it.
    pub fn idle_deadline(&self, now: MonotonicInstant) -> Option<MonotonicInstant> {
        match self.idle {
            IdleLimit::OnlyWithItsScope => None,
            IdleLimit::AtOnce => Some(now),
            IdleLimit::AfterMillis(millis) => Some(after_millis(now, millis)),
        }
    }
}

/// `now` plus `millis`, saturating.
pub(super) const fn after_millis(now: MonotonicInstant, millis: u32) -> MonotonicInstant {
    MonotonicInstant::from_nanos(now.nanos().saturating_add((millis as u64).saturating_mul(1_000_000)))
}

/// One idle timer that ran out: which instance, and the generation it was armed for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpiredIdle<K> {
    pub key: K,
    pub generation: LeaseGeneration,
}

#[derive(Clone, Copy, Debug)]
struct IdleTimer {
    generation: LeaseGeneration,
    deadline: MonotonicInstant,
}

/// The idle timers of the instances nothing holds.
#[derive(Debug)]
pub struct IdleReaper<K> {
    timers: HashMap<K, IdleTimer>,
}

impl<K> Default for IdleReaper<K> {
    fn default() -> Self {
        Self { timers: HashMap::new() }
    }
}

impl<K: Clone + Eq + Hash> IdleReaper<K> {
    /// Starts the timer of `key`'s instance of `generation`, or restarts it for a new generation.
    /// A timer that already runs for the same generation keeps its deadline.
    pub fn arm(&mut self, key: &K, generation: LeaseGeneration, deadline: MonotonicInstant) {
        match self.timers.get(key) {
            Some(timer) if timer.generation == generation => {}
            _ => {
                self.timers.insert(key.clone(), IdleTimer { generation, deadline });
            }
        }
    }

    /// Drops the timer of `key`: someone uses it again, or it is gone.
    pub fn cancel(&mut self, key: &K) -> bool {
        self.timers.remove(key).is_some()
    }

    /// Takes the timers that ran out by `now`. Whoever acts on one checks its generation and the
    /// instance's occupancy again first.
    pub fn take_expired(&mut self, now: MonotonicInstant) -> Vec<ExpiredIdle<K>> {
        let expired: Vec<ExpiredIdle<K>> = self
            .timers
            .iter()
            .filter(|(_, timer)| timer.deadline <= now)
            .map(|(key, timer)| ExpiredIdle { key: key.clone(), generation: timer.generation })
            .collect();
        for idle in &expired {
            self.timers.remove(&idle.key);
        }
        expired
    }

    pub fn is_armed(&self, key: &K) -> bool {
        self.timers.contains_key(key)
    }

    /// The timers running now.
    pub fn len(&self) -> usize {
        self.timers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.timers.is_empty()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const fn at(millis: u64) -> MonotonicInstant {
        MonotonicInstant::from_nanos(millis * 1_000_000)
    }

    #[test]
    fn every_blocker_alone_keeps_an_instance() {
        assert!(Occupancy::default().is_idle());
        for blocker in IdleBlocker::ALL {
            let mut held = Occupancy::default();
            match blocker {
                IdleBlocker::Lease => held.leases = 1,
                IdleBlocker::InFlight => held.in_flight = 1,
                IdleBlocker::Subscription => held.subscriptions = 1,
                IdleBlocker::Recovery => held.recovery = 1,
            }
            assert!(!held.is_idle(), "{} alone must hold it", blocker.name());
            assert_eq!(held.count(blocker), 1);
        }
    }

    #[test]
    fn a_running_timer_is_not_extended_and_a_new_generation_restarts_it() {
        let mut reaper = IdleReaper::default();
        let (first, second) = (LeaseGeneration::new(1), LeaseGeneration::new(2));
        reaper.arm(&"engine", first, at(10));
        reaper.arm(&"engine", first, at(99));
        assert!(reaper.take_expired(at(9)).is_empty());
        reaper.arm(&"engine", second, at(50));
        assert!(reaper.take_expired(at(10)).is_empty(), "the old generation's deadline is gone");
        assert_eq!(reaper.take_expired(at(50)), [ExpiredIdle { key: "engine", generation: second }]);
        assert!(reaper.is_empty(), "a timer runs out once");
    }

    #[test]
    fn cancelling_drops_only_that_timer() {
        let mut reaper = IdleReaper::default();
        reaper.arm(&"a", LeaseGeneration::new(1), at(1));
        reaper.arm(&"b", LeaseGeneration::new(1), at(1));
        assert!(reaper.cancel(&"a") && !reaper.cancel(&"a"));
        assert!(!reaper.is_armed(&"a") && reaper.is_armed(&"b"));
        assert_eq!(reaper.take_expired(at(1)).len(), 1);
    }

    #[test]
    fn limits_follow_the_release_event_of_each_category() {
        assert_eq!(ReapPolicy::for_kind(ResourceKind::Identity).idle_deadline(at(5)), None, "only sign-out ends it");
        assert_eq!(ReapPolicy::for_kind(ResourceKind::Job).idle_deadline(at(5)), Some(at(5)), "a settled job ends");
        let engine = ReapPolicy::for_kind(ResourceKind::Engine).idle_deadline(at(5)).unwrap();
        assert!(engine > at(5), "a reusable engine stays warm for a while");
        assert!(ResourceKind::ALL.iter().all(|kind| ReapPolicy::for_kind(*kind).stop_within_ms > 0));
    }
}
