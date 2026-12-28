//! What the platform says about an account before it sends a task (`AccountStatusV1` asked with a `task`):
//! what it has, and whether this kind of work is taken now. A hint only; the platform decides again when the
//! task arrives.

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_contracts::ports::MonotonicInstant;
use serde::Deserialize;

use crate::DomainError;
use crate::jobs::{CloudFailure, DispatchOutcome};

/// How long an answer about the account counts for a form that comes back.
const ADMISSION_NANOS: u64 = 30_000_000_000;

/// What the platform said of one kind of work when asked pre-flight.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AdmissionSaid {
    /// It was asked, or is about to be.
    #[default]
    Asked,
    Told(TaskAdmission),
    /// It does not know the account.
    SignedOut,
    /// It does not take this kind of work, with its code.
    Refused(String),
    /// It gave no answer.
    Nothing,
}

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

    /// Classifies the outcome of a pre-flight `AccountStatus` check.
    pub fn from_outcome(outcome: Result<&DispatchOutcome, &DomainError>) -> AdmissionSaid {
        match outcome {
            Ok(DispatchOutcome::Answered { body, .. }) => {
                Self::decode(body).map_or(AdmissionSaid::Nothing, AdmissionSaid::Told)
            }
            Ok(DispatchOutcome::Refused { failure: CloudFailure::Unauthorized, .. }) => AdmissionSaid::SignedOut,
            Ok(DispatchOutcome::Refused { failure: CloudFailure::InvalidRequest { code: Some(code) }, .. })
                if matches!(code.as_str(), "pipeline_kind_retired" | "unknown_pipeline_kind") =>
            {
                AdmissionSaid::Refused(code.clone())
            }
            _ => AdmissionSaid::Nothing,
        }
    }
}

/// Cached pre-flight answer of one kind of work for one account epoch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admission {
    epoch: AccountEpoch,
    pub said: AdmissionSaid,
    /// Last full answer for this epoch, kept visible while a task is in flight.
    pub last: Option<TaskAdmission>,
    at: MonotonicInstant,
    is_due: bool,
    is_asked: bool,
}

/// Domain cache of pre-flight admissions keyed by task kind for the active account epoch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdmissionCache {
    entries: BTreeMap<String, Admission>,
}

impl AdmissionCache {
    pub fn get(&self, kind: &str, epoch: AccountEpoch) -> Option<&Admission> {
        self.entries.get(kind).filter(|known| known.epoch == epoch)
    }

    pub fn invalidate_all(&mut self) {
        self.entries.values_mut().for_each(|known| known.is_due = true);
    }

    pub fn retain_epoch(&mut self, epoch: AccountEpoch) {
        self.entries.retain(|_, known| known.epoch == epoch);
    }

    pub fn note_window_shown(
        &mut self,
        epoch: AccountEpoch,
        now: MonotonicInstant,
        before: &BTreeSet<String>,
        shown: &BTreeSet<String>,
    ) {
        for kind in shown {
            let is_new = !before.contains(kind);
            let known = self.entries.entry(kind.clone()).or_insert_with(|| Admission {
                epoch,
                said: AdmissionSaid::Asked,
                last: None,
                at: now,
                is_due: true,
                is_asked: false,
            });
            known.is_due |= is_new && now.saturating_elapsed_since(known.at) > ADMISSION_NANOS;
        }
    }

    pub fn due(&self, mut is_shown: impl FnMut(&String) -> bool) -> Vec<String> {
        self.entries
            .iter()
            .filter(|(kind, known)| known.is_due && !known.is_asked && is_shown(kind))
            .map(|(kind, _)| kind.clone())
            .collect()
    }

    pub fn mark_asked(&mut self, kind: &str) {
        if let Some(known) = self.entries.get_mut(kind) {
            (known.said, known.is_due, known.is_asked) = (AdmissionSaid::Asked, false, true);
        }
    }

    pub fn settle(&mut self, kind: &str, epoch: AccountEpoch, said: AdmissionSaid, at: MonotonicInstant) {
        let Some(known) = self.entries.get_mut(kind).filter(|known| known.epoch == epoch) else { return };
        if let AdmissionSaid::Told(admission) = &said {
            known.last = Some(admission.clone());
        }
        (known.said, known.at, known.is_asked) = (said, at, false);
    }

    pub fn lost(&mut self, kind: &str, epoch: AccountEpoch) {
        if let Some(known) = self.entries.get_mut(kind).filter(|known| known.epoch == epoch) {
            (known.said, known.is_asked) = (AdmissionSaid::Nothing, false);
        }
    }
}
