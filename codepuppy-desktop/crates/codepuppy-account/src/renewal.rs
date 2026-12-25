//! When credentials are renewed ahead of their end, as the released client plans it (`codepuppy-auth-clock.ts`,
//! `auth-renewal.ts`): nobody has to be refused first, and an issuer that is of no help is not asked on and on.

use codepuppy_contracts::primitives::UtcTimestamp;

/// The longest time ahead of their end; shorter lived ones have a third of their life left.
const AHEAD_MS: i64 = 5 * 60_000;
/// From one try to the next. Credentials that live no longer than this are of no use.
const PAUSE_MS: i64 = 30_000;
/// The same after the issuer answered with something of no use.
const LONG_PAUSE_MS: i64 = 15 * 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tried {
    at: i64,
    was_useless: bool,
}

/// What the next renewal of the credentials that are held follows from, beside their end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RenewalPlan {
    /// How long they were good for as they were issued. Of stored ones nobody knows.
    lifetime_ms: Option<i64>,
    /// They are of an earlier run, and nobody can tell how old they are.
    is_of_unknown_age: bool,
    tried: Option<Tried>,
    /// The issuer was asked for the ones after them, and gave none.
    was_in_vain: bool,
}

impl RenewalPlan {
    /// Credentials that are good until `ends_at` were issued at `now`.
    pub(crate) fn issued(&mut self, now: UtcTimestamp, ends_at: Option<UtcTimestamp>) {
        let Some(ends_at) = ends_at.map(|at| at.epoch_millis()) else { return };
        let now = now.epoch_millis();
        let lifetime_ms = ends_at.saturating_sub(now);
        self.lifetime_ms = Some(lifetime_ms);
        self.is_of_unknown_age = false;
        self.was_in_vain = false;
        if lifetime_ms < PAUSE_MS {
            // Their end is no reason to ask at once again: the next ones would be like them.
            self.tried = Some(Tried { at: now.max(ends_at), was_useless: true });
        }
    }

    /// Credentials of an earlier run, which received them at `received_at`, are taken up at `now`. That lies ahead when
    /// the clock was set back since.
    pub(crate) fn resumed(&mut self, now: UtcTimestamp, received_at: Option<UtcTimestamp>) {
        self.is_of_unknown_age = received_at.is_none_or(|received| received > now);
    }

    /// The issuer is asked at `now`.
    pub(crate) fn asked(&mut self, now: UtcTimestamp) {
        self.tried = Some(Tried { at: now.epoch_millis(), was_useless: false });
    }

    /// Nothing came of that. It is asked again.
    pub(crate) fn failed(&mut self) {
        self.was_in_vain = true;
    }

    /// Whether the issuer was asked for new credentials and gave none so far.
    pub(crate) const fn was_in_vain(&self) -> bool {
        self.was_in_vain
    }

    /// It answered with something of no use.
    pub(crate) fn was_useless(&mut self) {
        self.was_in_vain = true;
        if let Some(tried) = &mut self.tried {
            tried.was_useless = true;
        }
    }

    /// Whether the credentials that are good until `ends_at` are to be renewed now.
    pub(crate) fn is_due(&self, now: UtcTimestamp, ends_at: UtcTimestamp) -> bool {
        let (now, ends_at) = (now.epoch_millis(), ends_at.epoch_millis());
        let ahead = self.lifetime_ms.map_or(AHEAD_MS, |lifetime| (lifetime / 3).clamp(0, AHEAD_MS));
        let planned = if self.is_of_unknown_age { i64::MIN } else { ends_at.saturating_sub(ahead) };
        // A try that lies ahead was made before the clock was set back.
        let due = match self.tried.filter(|tried| tried.at <= now.saturating_add(PAUSE_MS)) {
            None => planned,
            Some(tried) if !tried.was_useless => planned.max(tried.at.saturating_add(PAUSE_MS)),
            // The issuer gets another chance when they end, and keeps to the long pause from then on.
            Some(tried) if tried.at < ends_at => planned.max(tried.at.saturating_add(LONG_PAUSE_MS)).min(ends_at),
            Some(tried) => tried.at.saturating_add(LONG_PAUSE_MS),
        };
        now >= due
    }
}
