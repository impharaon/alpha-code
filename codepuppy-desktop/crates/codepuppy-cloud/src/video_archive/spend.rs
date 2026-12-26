//! What the money of an account went to, read off its ledger.
//!
//! Only a hold (`reservation_created`) has to name the action it is for; what was charged, or taken from the
//! plan, for the same hold finds the action by the hold's id.

use std::collections::BTreeMap;

use codepuppy_contracts::primitives::UtcTimestamp;

use super::wallet::{LedgerAmount, LedgerKind, LedgerTransaction};

const DAY_MS: i64 = 86_400_000;

/// What an amount was spent on, in the order a page lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SpendSource {
    Chat,
    Web,
    Vision,
    Generate,
    Decide,
    /// An action this build does not know. Its money is counted all the same.
    Other,
}

impl SpendSource {
    /// The source of a billing action of the platform.
    fn of_action(action: &str) -> Self {
        match action {
            "model.invoke.chat" | "model.invoke.messages" => Self::Chat,
            "tool.web_search" | "tool.web_fetch" => Self::Web,
            "tool.vision" | "tool.video_understand" => Self::Vision,
            "tool.image_generate" | "tool.document_generate" => Self::Generate,
            "tool.decide" => Self::Decide,
            _ => Self::Other,
        }
    }
}

/// What each of `transactions` was for, in their order; `None` where the ledger names no action.
pub fn spend_sources(transactions: &[LedgerTransaction]) -> Vec<Option<SpendSource>> {
    let of_hold: BTreeMap<&str, &str> = transactions
        .iter()
        .filter_map(|entry| Some((entry.reservation_id.as_deref()?, entry.action_id.as_deref()?)))
        .collect();
    let action = |entry: &LedgerTransaction| {
        let hold = || of_hold.get(entry.reservation_id.as_deref()?).copied();
        entry.action_id.as_deref().or_else(hold).map(SpendSource::of_action)
    };
    transactions.iter().map(action).collect()
}

/// What was charged to the wallet on one day of UTC, in minor units of its currency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaySpend {
    /// When the day began.
    pub day: UtcTimestamp,
    pub by_source: BTreeMap<SpendSource, u64>,
}

impl DaySpend {
    pub fn total(&self) -> u64 {
        self.by_source.values().fold(0, |sum, spent| sum.saturating_add(*spent))
    }
}

const fn day_of(at: UtcTimestamp) -> i64 {
    at.epoch_millis().div_euclid(DAY_MS)
}

/// When the first of the last `days` days begins, today being the last one.
pub fn first_of_days(days: u16, now: UtcTimestamp) -> UtcTimestamp {
    UtcTimestamp::from_epoch_millis((day_of(now) + 1 - i64::from(days)).saturating_mul(DAY_MS))
}

/// What `transactions` say was charged on each of the last `days` days, today last. They are all there are since
/// [`first_of_days`], or a day shows less than it cost.
pub fn daily_spend(transactions: &[LedgerTransaction], days: u16, now: UtcTimestamp) -> Vec<DaySpend> {
    let mut spend: Vec<DaySpend> = (0..days)
        .rev()
        .map(|before| DaySpend { day: first_of_days(before + 1, now), by_source: BTreeMap::new() })
        .collect();
    for (entry, source) in transactions.iter().zip(spend_sources(transactions)) {
        let is_charge =
            matches!(entry.kind, LedgerKind::UsageSettled | LedgerKind::ReservationSettled | LedgerKind::DebtIncurred);
        let LedgerAmount::Wallet(amount) = entry.amount else { continue };
        if !is_charge || amount.amount_minor >= 0 {
            continue;
        }
        if let Some(day) = spend.iter_mut().find(|day| day_of(day.day) == day_of(entry.created_at)) {
            let spent = day.by_source.entry(source.unwrap_or(SpendSource::Other)).or_default();
            *spent = spent.saturating_add(amount.amount_minor.unsigned_abs());
        }
    }
    spend
}
