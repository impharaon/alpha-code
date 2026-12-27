//! The schedules the cloud keeps for an account (`/v1/cloud/schedules`): what is due there starts there, also
//! while every computer is off. The jobs that ran since are read later, with the files they made.
//!
//! A schedule goes on by itself once it is made. So it is made under the key of its automation, and looked for
//! by that before anyone makes another: whoever asked last may never have heard that it is there.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{AutomationId, CloudAuthMode, CloudJobId, CloudScheduleId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{MutationFailure, UtcTimestamp};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::DomainError;
use crate::activity::JobPhase;
use crate::jobs::{CloudAnswer, CloudContext, CloudFailure, CloudJobService, DispatchOutcome};
use crate::tools::{CloudRequestPlanner, CloudRoute, IdempotencyKey, RequestSpec};

const FIRED_JOBS_LIMIT: usize = 100;
const SCHEDULE_NAME_CHARS: usize = 64;

/// What became of asking the cloud to create a schedule for an automation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleCreation {
    /// The schedule exists in the cloud as [`KeptSchedule`].
    Made(KeptSchedule),
    /// No schedule existed before and the creation request itself was definitely refused.
    CertainlyNotMade(DomainError),
    /// The outcome is uncertain (`Unreachable`, `StaleEpoch`, or looking up an ambiguous creation failed):
    /// keep the pending ledger entry until the account reconciles it.
    Unclear(DomainError),
}

/// A cloud schedule this machine asked to create or take back whose removal is not yet confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrphanSchedule {
    pub automation: AutomationId,
    pub schedule: Option<CloudScheduleId>,
    pub jobs: Vec<CloudJobId>,
}

/// Where ending an [`OrphanSchedule`] stands after one reconciliation pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrphanProgress {
    /// Every job it started has ended and the schedule is deleted from the cloud.
    Gone,
    /// At least one job is still active/cancelling/unconfirmed or schedule deletion has not succeeded yet.
    Remaining { schedule: Option<CloudScheduleId>, jobs: Vec<CloudJobId> },
}

/// What the cloud does by itself, and when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleForm {
    pub name: String,
    /// A cron expression of five fields, for the clock on the wall of whoever made it.
    pub cron: String,
    pub question: String,
}

impl ScheduleForm {
    /// Builds the cloud schedule form for a task, trimming and bounding `name` to cloud limits.
    pub fn for_task(name: &str, cron: String, prompt: &str) -> Self {
        Self { name: name.trim().chars().take(SCHEDULE_NAME_CHARS).collect(), cron, question: prompt.to_owned() }
    }
}

/// The zone of the clock on the wall here, as the cloud takes it: by its IANA name, or else as far ahead of UTC as
/// it is now.
fn zone_here(clock: &dyn ClockPort) -> String {
    clock.local_zone_name().unwrap_or_else(|| {
        let minutes = clock.local_offset_seconds(clock.now_utc()) / 60;
        match (minutes / 60, minutes % 60) {
            // Those names count to the west.
            (hours, 0) => format!("Etc/GMT{:+}", -hours),
            (hours, rest) => {
                format!("{}{:02}:{:02}", if minutes < 0 { '-' } else { '+' }, hours.abs(), rest.abs())
            }
        }
    })
}

/// A schedule as the cloud has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptSchedule {
    pub id: CloudScheduleId,
    pub enabled: bool,
    pub next_fire_at: Option<UtcTimestamp>,
    /// Why the cloud switched it off by itself (`consecutive_failures`).
    pub stopped_by: Option<String>,
    /// What it was made with.
    key: Option<String>,
    /// What it does, and the zone it counts in. The cloud may write it otherwise than it was told.
    does: Option<(ScheduleForm, String)>,
}

impl KeptSchedule {
    /// Whether it was made for `automation`.
    pub fn is_of(&self, automation: &AutomationId) -> bool {
        self.key.as_deref() == Some(IdempotencyKey::for_automation(automation).as_str())
    }

    fn is_as(&self, form: &ScheduleForm, zone: &str, enabled: bool) -> bool {
        let is_so = self.does.as_ref().is_some_and(|(does, counts_in)| does == form && counts_in == zone);
        is_so && self.enabled == enabled
    }
}

/// A job that a schedule started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FiredJob {
    pub schedule: CloudScheduleId,
    pub job: CloudJobId,
    pub at: UtcTimestamp,
}

/// A time a schedule was due and started no job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassedOver {
    pub at: UtcTimestamp,
    /// Why, in the word of the cloud (`skipped_quota`).
    pub outcome: String,
}

/// What a time says that started a job, and one the cloud is still at.
const NOT_PASSED_OVER: [&str; 2] = ["dispatched", "reserved"];

/// `CloudScheduleView`, as far as this build uses it.
#[derive(Deserialize)]
struct ScheduleWire {
    id: String,
    name: Option<String>,
    cron: Option<String>,
    tz: Option<String>,
    enabled: bool,
    next_fire_at: Option<i64>,
    disabled_reason: Option<String>,
    envelope: Option<Value>,
}

impl ScheduleWire {
    fn kept(self) -> Result<KeptSchedule, DomainError> {
        let said = |path: &str| self.envelope.as_ref()?.pointer(path)?.as_str().map(str::to_owned);
        let (key, question) = (said("/idempotency_key"), said("/input/question"));
        let does = self.name.zip(self.cron).zip(self.tz.zip(question));
        Ok(KeptSchedule {
            id: CloudScheduleId::new(self.id)?,
            enabled: self.enabled,
            next_fire_at: self.next_fire_at.map(UtcTimestamp::from_epoch_millis),
            stopped_by: self.disabled_reason,
            key,
            does: does.map(|((name, cron), (zone, question))| (ScheduleForm { name, cron, question }, zone)),
        })
    }
}

#[derive(Deserialize)]
struct ListWire {
    schedules: Vec<ScheduleWire>,
}

#[derive(Deserialize)]
struct FiredWire {
    jobs: Vec<FiredJobWire>,
}

#[derive(Deserialize)]
struct FiredJobWire {
    schedule_id: String,
    job_id: String,
    fired_at: i64,
}

#[derive(Deserialize)]
struct RunsWire {
    runs: Vec<RunWire>,
}

#[derive(Deserialize)]
struct RunWire {
    fired_at: i64,
    outcome: String,
}

pub(crate) fn read<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, DomainError> {
    serde_json::from_slice(body).map_err(|_| DomainError::ContractIncompatible)
}

/// The document the cloud takes: the task it dispatches each time, under `key`. Without a `zone` a schedule goes on
/// in the one it has.
fn document(form: &ScheduleForm, zone: Option<&str>, key: &IdempotencyKey) -> Value {
    let envelope = json!({
        "schema_version": 1,
        "idempotency_key": key.as_str(),
        "autonomy": "pipeline",
        "kind": "research",
        "input": { "question": form.question },
    });
    let mut document = json!({ "name": form.name, "cron": form.cron, "envelope": envelope });
    if let Some(zone) = zone {
        document["tz"] = json!(zone);
    }
    document
}

/// What one request about schedules is about.
#[derive(Default)]
pub(crate) struct About<'a> {
    pub(crate) schedule: Option<&'a CloudScheduleId>,
    pub(crate) job: Option<&'a CloudJobId>,
    pub(crate) query: Vec<(&'static str, String)>,
    pub(crate) body: Option<Value>,
}

impl CloudJobService {
    /// Sends one request that charges nothing and returns the answer to it.
    pub(crate) fn ask_free(
        &self,
        route: CloudRoute,
        about: About<'_>,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<Vec<u8>, DomainError> {
        let epoch = ctx.account.current_epoch();
        let body = about.body.map(|body| serde_json::to_vec(&body)).transpose();
        let mut request = planner.plan(RequestSpec {
            epoch,
            request_id: ctx.ids.mint_request_id()?,
            route,
            auth: CloudAuthMode::PlatformAccess,
            tool: None,
            job: about.job.cloned(),
            query: about.query,
            body: body.map_err(|_| DomainError::InvalidCall)?.unwrap_or_default(),
            uploads: Vec::new(),
        })?;
        if let Some(schedule) = about.schedule {
            request = request.about(schedule.clone());
        }
        let (answer, _) = self.send_once_or_renew(&request, ctx);
        if ctx.account.current_epoch() != epoch {
            return Err(DomainError::StaleEpoch);
        }
        match answer {
            Ok(CloudAnswer::Body(body)) => Ok(body),
            Ok(CloudAnswer::Accepted { .. }) => Err(DomainError::ContractIncompatible),
            Err(MutationFailure::Definite { error }) => Err(DomainError::Refused(error)),
            Err(MutationFailure::Ambiguous { .. }) => Err(DomainError::Unreachable),
        }
    }

    /// Has the cloud start `automation`, as `form` says, from now on, at the times of the clock on the wall here.
    /// If the account changes while in flight, the operation freezes with [`DomainError::StaleEpoch`] and sends
    /// no stale-credential follow-up or DELETE (I-46).
    pub fn make_schedule(
        &self,
        automation: &AutomationId,
        form: &ScheduleForm,
        enabled: bool,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<KeptSchedule, DomainError> {
        match self.create_schedule(automation, form, enabled, planner, ctx) {
            ScheduleCreation::Made(kept) => Ok(kept),
            ScheduleCreation::CertainlyNotMade(error) | ScheduleCreation::Unclear(error) => Err(error),
        }
    }

    /// Creates or reconciles the cloud schedule of `automation`, classifying the result into
    /// [`ScheduleCreation::Made`], [`ScheduleCreation::CertainlyNotMade`] (only when `ScheduleMake` itself
    /// was definitely refused while none existed), or [`ScheduleCreation::Unclear`].
    pub fn create_schedule(
        &self,
        automation: &AutomationId,
        form: &ScheduleForm,
        enabled: bool,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> ScheduleCreation {
        let zone = zone_here(ctx.clock);
        let mut body = document(form, Some(&zone), &IdempotencyKey::for_automation(automation));
        body["enabled"] = json!(enabled);
        let listed = match self.schedules(planner, ctx) {
            Ok(listed) => listed,
            Err(error) => return ScheduleCreation::Unclear(error),
        };
        let Some(there) = listed.into_iter().find(|kept| kept.is_of(automation)) else {
            let about = About { body: Some(body), ..About::default() };
            return match self.ask_free(CloudRoute::ScheduleMake, about, planner, ctx) {
                Ok(bytes) => match read::<ScheduleWire>(&bytes).and_then(ScheduleWire::kept) {
                    Ok(kept) => ScheduleCreation::Made(kept),
                    Err(error) => ScheduleCreation::Unclear(error),
                },
                Err(DomainError::Unreachable) => match self.schedules(planner, ctx) {
                    Ok(kept) => kept
                        .into_iter()
                        .find(|item| item.is_of(automation))
                        .map_or(ScheduleCreation::Unclear(DomainError::Unreachable), ScheduleCreation::Made),
                    Err(DomainError::StaleEpoch) => ScheduleCreation::Unclear(DomainError::StaleEpoch),
                    Err(_) => ScheduleCreation::Unclear(DomainError::Unreachable),
                },
                Err(error @ (DomainError::StaleEpoch | DomainError::ContractIncompatible)) => {
                    ScheduleCreation::Unclear(error)
                }
                Err(definite) => ScheduleCreation::CertainlyNotMade(definite),
            };
        };
        if there.is_as(form, &zone, enabled) {
            return ScheduleCreation::Made(there);
        }
        let about = About { schedule: Some(&there.id), body: Some(body), ..About::default() };
        let is_it = |kept: &KeptSchedule| kept.id == there.id && kept.is_as(form, &zone, enabled);
        match self.have_kept(CloudRoute::ScheduleChange, about, is_it, planner, ctx) {
            Ok(kept) => ScheduleCreation::Made(kept),
            Err(error) => ScheduleCreation::Unclear(error),
        }
    }

    /// Has the cloud keep a schedule as `about` says. When nobody hears the answer it may do so by now, and
    /// here nobody would know of it: then it is the one of its schedules that `is_it`.
    fn have_kept(
        &self,
        route: CloudRoute,
        about: About<'_>,
        is_it: impl Fn(&KeptSchedule) -> bool,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<KeptSchedule, DomainError> {
        match self.ask_free(route, about, planner, ctx) {
            Err(DomainError::Unreachable) => match self.schedules(planner, ctx) {
                Ok(kept) => kept.into_iter().find(is_it).ok_or(DomainError::Unreachable),
                Err(DomainError::StaleEpoch) => Err(DomainError::StaleEpoch),
                Err(_) => Err(DomainError::Unreachable),
            },
            answer => read::<ScheduleWire>(&answer?)?.kept(),
        }
    }

    /// Has the schedule `id` do what `form` says. One the cloud switched off stays off. Only one that is `timed_anew`
    /// goes by the clock on the wall here from now on: whoever is on a journey moves nothing with another name.
    pub fn change_schedule(
        &self,
        id: &CloudScheduleId,
        form: &ScheduleForm,
        timed_anew: bool,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<KeptSchedule, DomainError> {
        let key = IdempotencyKey::for_request(&ctx.ids.mint_request_id()?);
        let zone = timed_anew.then(|| zone_here(ctx.clock));
        let about = About { schedule: Some(id), body: Some(document(form, zone.as_deref(), &key)), ..About::default() };
        let is_it = |kept: &KeptSchedule| kept.id == *id && kept.key.as_deref() == Some(key.as_str());
        self.have_kept(CloudRoute::ScheduleChange, about, is_it, planner, ctx)
    }

    /// Switches all of `turns` on or off, rolling back any already-switched schedules if one fails.
    /// Returns the resulting state of every schedule whose state changed or could not be rolled back.
    pub fn turn_schedules(
        &self,
        turns: &[(AutomationId, CloudScheduleId, bool)],
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> (Vec<(AutomationId, KeptSchedule)>, Result<(), DomainError>) {
        let mut turned: Vec<(AutomationId, CloudScheduleId, bool, KeptSchedule)> = Vec::new();
        let mut failure = None;
        for (id, schedule, on) in turns {
            match self.turn_schedule(schedule, *on, planner, ctx) {
                Ok(kept) => turned.push((id.clone(), schedule.clone(), *on, kept)),
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        let Some(error) = failure else {
            return (turned.into_iter().map(|(id, _, _, kept)| (id, kept)).collect(), Ok(()));
        };
        let stand = turned
            .into_iter()
            .map(|(id, schedule, on, kept)| (id, self.turn_schedule(&schedule, !on, planner, ctx).unwrap_or(kept)))
            .collect();
        (stand, Err(error))
    }

    /// Switches the schedule `id` on or off. On also clears why the cloud had switched it off.
    pub fn turn_schedule(
        &self,
        id: &CloudScheduleId,
        on: bool,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<KeptSchedule, DomainError> {
        let about = About { schedule: Some(id), body: Some(json!({ "enabled": on })), ..About::default() };
        let is_it = |kept: &KeptSchedule| kept.id == *id && kept.enabled == on;
        self.have_kept(CloudRoute::ScheduleChange, about, is_it, planner, ctx)
    }

    /// Ends the schedule `id`. One the cloud does not have has ended.
    pub fn end_schedule(
        &self,
        id: &CloudScheduleId,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<(), DomainError> {
        let about = About { schedule: Some(id), ..About::default() };
        match self.ask_free(CloudRoute::ScheduleEnd, about, planner, ctx) {
            Ok(_) | Err(DomainError::Refused(CloudFailure::NotFound)) => Ok(()),
            Err(DomainError::Unreachable) => {
                let is_there = self.schedules(planner, ctx)?.iter().any(|kept| kept.id == *id);
                if is_there { Err(DomainError::Unreachable) } else { Ok(()) }
            }
            Err(error) => Err(error),
        }
    }

    /// Every schedule of the account.
    pub fn schedules(
        &self,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<Vec<KeptSchedule>, DomainError> {
        let body = self.ask_free(CloudRoute::Schedules, About::default(), planner, ctx)?;
        read::<ListWire>(&body)?.schedules.into_iter().map(ScheduleWire::kept).collect()
    }

    /// The last times the schedule `id` was due and started nothing, the newest first.
    pub fn passed_over(
        &self,
        id: &CloudScheduleId,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<Vec<PassedOver>, DomainError> {
        let about = About { schedule: Some(id), ..About::default() };
        let runs = read::<RunsWire>(&self.ask_free(CloudRoute::ScheduleRuns, about, planner, ctx)?)?.runs;
        let passed = runs.into_iter().filter(|run| !NOT_PASSED_OVER.contains(&run.outcome.as_str()));
        let passed =
            passed.map(|run| PassedOver { at: UtcTimestamp::from_epoch_millis(run.fired_at), outcome: run.outcome });
        Ok(passed.collect())
    }

    /// The jobs schedules started from `since` on, oldest first, paginating with `limit=100`
    /// from the latest observed `fired_at` until fewer than 100 rows arrive, deduplicating each job.
    pub fn fired_jobs(
        &self,
        since: UtcTimestamp,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> Result<Vec<FiredJob>, DomainError> {
        let mut cursor_ms = since.epoch_millis();
        let mut seen = BTreeSet::new();
        let mut all = Vec::new();
        loop {
            let query = vec![
                ("since", cursor_ms.to_string()),
                ("origin", String::from("schedule")),
                ("limit", FIRED_JOBS_LIMIT.to_string()),
            ];
            let body = self.ask_free(CloudRoute::FiredJobs, About { query, ..About::default() }, planner, ctx)?;
            let wires = read::<FiredWire>(&body)?.jobs;
            let page_len = wires.len();
            let mut max_at = cursor_ms;
            let mut added = 0usize;
            for wire in wires {
                max_at = max_at.max(wire.fired_at);
                let item = FiredJob {
                    schedule: CloudScheduleId::new(wire.schedule_id)?,
                    job: CloudJobId::new(wire.job_id)?,
                    at: UtcTimestamp::from_epoch_millis(wire.fired_at),
                };
                if seen.insert(item.job.clone()) {
                    all.push(item);
                    added += 1;
                }
            }
            if page_len < FIRED_JOBS_LIMIT {
                break;
            }
            if max_at > cursor_ms {
                cursor_ms = max_at;
            } else if added == 0 {
                break;
            } else {
                cursor_ms = cursor_ms.saturating_add(1);
            }
        }
        Ok(all)
    }

    /// Queries `schedules` and `fired_jobs(since)` and reconciles `orphan`; if either lookup fails,
    /// returns [`OrphanProgress::Remaining`] without deleting the schedule ("a failed question is not none").
    pub fn reconcile_orphan_live(
        &self,
        orphan: &OrphanSchedule,
        since: UtcTimestamp,
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> OrphanProgress {
        let rem = || OrphanProgress::Remaining { schedule: orphan.schedule.clone(), jobs: orphan.jobs.clone() };
        let (Ok(kept), Ok(fired)) = (self.schedules(planner, ctx), self.fired_jobs(since, planner, ctx)) else {
            return rem();
        };
        self.reconcile_orphan(orphan, &kept, &fired, planner, ctx)
    }

    /// Reconciles one orphan cloud schedule owned by this machine in strict teardown order:
    /// gather all its jobs, stop each active one, verify each has reached a terminal state, and only
    /// then delete the schedule. A refused or unconfirmed stop keeps the entry and its job list.
    pub fn reconcile_orphan(
        &self,
        orphan: &OrphanSchedule,
        kept: &[KeptSchedule],
        fired: &[FiredJob],
        planner: &CloudRequestPlanner<'_>,
        ctx: &CloudContext<'_>,
    ) -> OrphanProgress {
        let schedule_id = orphan
            .schedule
            .clone()
            .or_else(|| kept.iter().find(|item| item.is_of(&orphan.automation)).map(|item| item.id.clone()));
        let mut candidate_jobs = orphan.jobs.clone();
        if let Some(sid) = &schedule_id {
            for item in fired.iter().filter(|item| &item.schedule == sid) {
                if !candidate_jobs.contains(&item.job) {
                    candidate_jobs.push(item.job.clone());
                }
            }
        }
        let mut remaining_jobs = Vec::new();
        for job in candidate_jobs {
            let status = match self.query(&job, planner, ctx) {
                Ok(status) => status,
                Err(DomainError::Refused(CloudFailure::NotFound)) => continue,
                Err(_) => {
                    remaining_jobs.push(job);
                    continue;
                }
            };
            if status.phase.is_terminal() {
                continue;
            }
            if status.phase == JobPhase::Cancelling {
                remaining_jobs.push(job);
                continue;
            }
            match self.stop(&job, planner, ctx) {
                Ok(DispatchOutcome::Refused { failure: CloudFailure::NotFound, .. })
                | Err(DomainError::Refused(CloudFailure::NotFound)) => continue,
                Ok(DispatchOutcome::Refused { .. } | DispatchOutcome::Unconfirmed { .. }) | Err(_) => {
                    remaining_jobs.push(job);
                }
                Ok(_) => match self.query(&job, planner, ctx) {
                    Ok(after) if after.phase.is_terminal() => {}
                    Err(DomainError::Refused(CloudFailure::NotFound)) => {}
                    _ => remaining_jobs.push(job),
                },
            }
        }
        if !remaining_jobs.is_empty() {
            return OrphanProgress::Remaining { schedule: schedule_id, jobs: remaining_jobs };
        }
        if let Some(id) = &schedule_id {
            let exists_in_kept = kept.iter().any(|item| &item.id == id);
            if (exists_in_kept || orphan.schedule.is_some()) && self.end_schedule(id, planner, ctx).is_err() {
                return OrphanProgress::Remaining { schedule: schedule_id, jobs: Vec::new() };
            }
        }
        OrphanProgress::Gone
    }
}
