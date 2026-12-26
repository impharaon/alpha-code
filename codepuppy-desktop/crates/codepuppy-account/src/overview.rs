//! What the signed-in account has, as the account service says it for display
//! (`codepuppy.web-account.summary.v1`).
//!
//! The answer is read like any display read: what is added to it later is ignored, and what it has to say and
//! does not makes all of it unreadable. A balance below zero is debt and stays below zero.

use codepuppy_contracts::primitives::{CurrencyCode, MoneyMinor};
use serde::Deserialize;

use crate::claims::{ClaimsError, WALLET_CURRENCY};

const SCHEMA: &str = "codepuppy.web-account.summary.v1";
/// The largest whole number every reader of the contract holds exactly.
const MAX_EXACT: u64 = (1 << 53) - 1;

/// The balance, the plan and the usage of an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountOverview {
    pub balance: MoneyMinor,
    /// The plan that runs; without one the account pays from its balance.
    pub plan: Option<ActivePlan>,
    pub today_tokens: u64,
    /// The tokens of the days the service keeps, oldest first.
    pub daily_tokens: Vec<u64>,
}

/// A plan that runs. The contract knows a window of five hours beside the one of seven days.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivePlan {
    pub name: String,
    pub week: QuotaWindow,
}

/// What a window of a plan allows and when it starts anew.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindow {
    #[serde(rename = "usedCredits", deserialize_with = "exact")]
    pub used: u64,
    #[serde(rename = "limitCredits", deserialize_with = "exact")]
    pub limit: u64,
    #[serde(deserialize_with = "exact")]
    pub resets_in_min: u64,
}

impl QuotaWindow {
    /// What is left of it: nothing once it is used up, never less.
    pub const fn left(&self) -> u64 {
        self.limit.saturating_sub(self.used)
    }
}

/// A whole number the contract can carry.
fn exact<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    let number = u64::deserialize(deserializer)?;
    if number <= MAX_EXACT { Ok(number) } else { Err(serde::de::Error::custom("too large")) }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OverviewWire {
    #[serde(default, rename = "schema_version")]
    schema_version: Option<u32>,
    #[serde(default)]
    schema: Option<String>,
    balance_fen: i64,
    #[serde(rename = "walletUsedFen", deserialize_with = "exact")]
    _wallet_used_fen: u64,
    plan: PlanWire,
    usage: UsageWire,
    usage_series: Vec<DayWire>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanWire {
    id: String,
    status: PlanStatusWire,
    #[serde(default)]
    name: Option<String>,
    #[serde(default, rename = "window5h")]
    _hours: Option<QuotaWindow>,
    #[serde(default, rename = "window7d")]
    week: Option<QuotaWindow>,
    #[serde(default)]
    renews_at: Option<String>,
    #[serde(default)]
    days_left: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PlanStatusWire {
    Active,
    None,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageWire {
    #[serde(deserialize_with = "exact")]
    today_tokens: u64,
    #[serde(rename = "weekTokens", deserialize_with = "exact")]
    _week_tokens: u64,
    #[serde(rename = "tasksThisMonth", deserialize_with = "exact")]
    _tasks_this_month: u64,
}

#[derive(Deserialize)]
struct DayWire {
    date: String,
    #[serde(deserialize_with = "exact")]
    tokens: u64,
}

/// `2026-07-22`.
fn is_date(text: &str) -> bool {
    text.len() == 10
        && text
            .bytes()
            .enumerate()
            .all(|(at, byte)| if at == 4 || at == 7 { byte == b'-' } else { byte.is_ascii_digit() })
}

impl AccountOverview {
    /// Reads the answer of the account service.
    pub fn decode(json: &[u8]) -> Result<Self, ClaimsError> {
        let wire: OverviewWire = serde_json::from_slice(json).map_err(|_| ClaimsError::Schema)?;
        if wire.schema_version.is_some_and(|version| version != 1) || wire.schema.is_some_and(|schema| schema != SCHEMA)
        {
            return Err(ClaimsError::UnsupportedVersion);
        }
        let dates = wire.usage_series.iter().map(|day| &day.date).chain(&wire.plan.renews_at);
        if wire.balance_fen.unsigned_abs() > MAX_EXACT
            || wire.plan.id.is_empty()
            || !dates.map(String::as_str).all(is_date)
        {
            return Err(ClaimsError::Schema);
        }
        let plan = match (wire.plan.status, wire.plan) {
            (PlanStatusWire::None, _) => None,
            // What the page says of a plan is all there, or the answer is none.
            (_, PlanWire { name: Some(name), week: Some(week), renews_at: Some(_), days_left: Some(_), .. })
                if !name.is_empty() =>
            {
                Some(ActivePlan { name, week })
            }
            _ => return Err(ClaimsError::Schema),
        };
        let currency = CurrencyCode::parse(WALLET_CURRENCY).map_err(|_| ClaimsError::Schema)?;
        Ok(Self {
            balance: MoneyMinor::new(wire.balance_fen, currency),
            plan,
            today_tokens: wire.usage.today_tokens,
            daily_tokens: wire.usage_series.iter().map(|day| day.tokens).collect(),
        })
    }
}
