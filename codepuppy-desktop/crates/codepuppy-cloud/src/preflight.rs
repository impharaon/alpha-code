//! What the platform says about an account before it sends a task (`AccountStatusV1` asked with a `task`):
//! what it has, and whether this kind of work is taken now. A hint only; the platform decides again when the
//! task arrives.

use serde::Deserialize;

use crate::DomainError;

/// The account and what it may do now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskAdmission {
    /// What the wallet has, in the smallest unit.
    pub available_fen: i64,
    /// What is left of the seven days and how much they have, for an account with a plan.
    pub week: Option<(u64, u64)>,
    /// Whether the wallet pays once the plan is used up.
    pub overflow: bool,
    /// Whether the task is taken; `None` when the platform did not say.
    pub verdict: Option<Verdict>,
    /// What is set aside for a task whose price nobody knows before.
    pub hold_fen: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Taken,
    /// Refused with this code.
    Refused(String),
}

#[derive(Deserialize)]
struct StatusWire {
    schema_version: u32,
    account: AccountWire,
    #[serde(default)]
    task: Option<TaskWire>,
}

#[derive(Deserialize)]
struct AccountWire {
    plan: PlanWire,
    wallet: WalletWire,
    wallet_overflow: bool,
}

#[derive(Deserialize)]
struct PlanWire {
    status: String,
    #[serde(default)]
    window7d: Option<WindowWire>,
}

#[derive(Deserialize)]
struct WindowWire {
    remaining_credits: f64,
    limit_credits: f64,
}

#[derive(Deserialize)]
struct WalletWire {
    available_fen: i64,
}

#[derive(Deserialize)]
struct TaskWire {
    estimate: EstimateWire,
    #[serde(default)]
    reserve: Option<ReserveWire>,
    #[serde(default)]
    admission: Option<AdmissionWire>,
}

#[derive(Deserialize)]
struct EstimateWire {
    available: bool,
}

#[derive(Deserialize)]
struct ReserveWire {
    hold_fen: i64,
}

#[derive(Deserialize)]
struct AdmissionWire {
    ok: bool,
    #[serde(default)]
    code: Option<String>,
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a number of credits, never below nothing")]
fn credits(credits: f64) -> u64 {
    credits.max(0.0).round() as u64
}

impl TaskAdmission {
    pub fn decode(bytes: &[u8]) -> Result<Self, DomainError> {
        let wire: StatusWire = serde_json::from_slice(bytes).map_err(|_| DomainError::ContractIncompatible)?;
        if wire.schema_version != 1 {
            return Err(DomainError::ContractIncompatible);
        }
        let AccountWire { plan, wallet, wallet_overflow } = wire.account;
        let week = plan.window7d.filter(|_| plan.status == "active");
        let (mut verdict, mut hold_fen) = (None, None);
        if let Some(task) = wire.task {
            verdict = match task.admission {
                Some(AdmissionWire { ok: true, .. }) => Some(Verdict::Taken),
                Some(AdmissionWire { code: Some(code), .. }) => Some(Verdict::Refused(code)),
                _ => None,
            };
            hold_fen = task.reserve.filter(|_| !task.estimate.available).map(|reserve| reserve.hold_fen);
        }
        Ok(Self {
            available_fen: wallet.available_fen,
            week: week.map(|week| (credits(week.remaining_credits), credits(week.limit_credits))),
            overflow: wallet_overflow,
            verdict,
            hold_fen,
        })
    }
}
