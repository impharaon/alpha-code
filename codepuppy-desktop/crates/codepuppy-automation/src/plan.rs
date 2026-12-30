//! A schedule as the few choices a page offers: which days, and at what time.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use codepuppy_contracts::entities::{AutomationId, CanonicalDirectory, StagedPromptRef};
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::UtcTimestamp;
use serde::{Deserialize, Serialize};

use crate::cron::{Cron, CronDays, CronLimits};
use crate::local_time::LocalZone;
use crate::schedule::{CatchUpPolicy, ScheduleSpec};
use crate::words::{
    ModelSaid, SaidTime, derive_task_text, hear_schedule_sentence, parse_model_schedule, read_schedule,
};
use crate::{AutomationTask, QuestionAnswer};

/// How often something comes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Repeat {
    Daily,
    Workdays,
    Weekly,
    Monthly,
    Interval,
    /// In a way none of the others says: Monday and Thursday, once. It stays as it is.
    Other,
}

/// A schedule as the choices of a page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub repeat: Repeat,
    /// The hour and minute; `None` while one still has to be chosen.
    pub clock: Option<(u8, u8)>,
    /// 0 is Sunday.
    pub weekday: u8,
    /// Of the month.
    pub day: u8,
    /// Between two runs.
    pub minutes: u32,
    /// What [`Repeat::Other`] stands for.
    pub other: Option<ScheduleSpec>,
}

impl Default for Plan {
    /// Every day at nine.
    fn default() -> Self {
        Self { repeat: Repeat::Daily, clock: Some((9, 0)), weekday: 1, day: 1, minutes: 60, other: None }
    }
}

/// The intervals on offer, in minutes.
const INTERVALS: [u32; 7] = [15, 30, 60, 120, 180, 360, 720];
/// How long one run may take, in minutes.
const LIMITS: [u16; 6] = [5, 10, 15, 30, 60, 120];

impl Plan {
    /// What a page shows of `schedule`.
    pub fn of(schedule: &ScheduleSpec) -> Self {
        let other = || Self { repeat: Repeat::Other, other: Some(schedule.clone()), ..Self::default() };
        let expression = match schedule {
            ScheduleSpec::Interval { every_minutes } => {
                return Self { repeat: Repeat::Interval, minutes: *every_minutes, ..Self::default() };
            }
            ScheduleSpec::Cron { expr } => expr,
            ScheduleSpec::OnceAt { .. } => return other(),
        };
        let Some(clock) = expression.time() else { return other() };
        let plan = Self { clock: Some(clock), ..Self::default() };
        match expression.days() {
            CronDays::Every => plan,
            CronDays::Weekdays(days) if days == [1, 2, 3, 4, 5] => Self { repeat: Repeat::Workdays, ..plan },
            CronDays::Weekdays(days) if days.len() == 1 => {
                Self { repeat: Repeat::Weekly, weekday: days.first().copied().unwrap_or_default(), ..plan }
            }
            CronDays::OfMonth(day) => Self { repeat: Repeat::Monthly, day, ..plan },
            CronDays::Weekdays(_) | CronDays::Other => Self { clock: Some(clock), ..other() },
        }
    }

    /// Whether it comes at a time of the day, which can be chosen.
    pub fn has_clock(&self) -> bool {
        match self.repeat {
            Repeat::Daily | Repeat::Workdays | Repeat::Weekly | Repeat::Monthly => true,
            Repeat::Interval => false,
            Repeat::Other => matches!(&self.other, Some(ScheduleSpec::Cron { expr }) if expr.time().is_some()),
        }
    }

    /// The schedule that was chosen; `None` while the time of the day is missing.
    pub fn schedule(&self) -> Option<ScheduleSpec> {
        let at = |days: String| {
            let (hour, minute) = self.clock?;
            ScheduleSpec::cron(&format!("{minute} {hour} {days}")).ok()
        };
        match self.repeat {
            Repeat::Daily => at(String::from("* * *")),
            Repeat::Workdays => at(String::from("* * 1-5")),
            Repeat::Weekly => at(format!("* * {}", self.weekday)),
            Repeat::Monthly => at(format!("{} * *", self.day)),
            Repeat::Interval => Some(ScheduleSpec::Interval { every_minutes: self.minutes.max(1) }),
            Repeat::Other => match &self.other {
                Some(ScheduleSpec::Cron { expr }) if self.has_clock() => {
                    at(expr.expression().split(' ').skip(2).collect::<Vec<_>>().join(" "))
                }
                other => other.clone(),
            },
        }
    }

    /// How often it may come: what it is now is among it.
    pub fn repeats(&self) -> Vec<Repeat> {
        let known = [Repeat::Daily, Repeat::Workdays, Repeat::Weekly, Repeat::Monthly, Repeat::Interval];
        known.into_iter().chain(self.other.is_some().then_some(Repeat::Other)).collect()
    }

    /// The times of the day on offer: every half hour, and the one it has.
    pub fn clocks(&self) -> Vec<(u8, u8)> {
        let mut clocks: Vec<_> = (0..24).flat_map(|hour| [(hour, 0), (hour, 30)]).collect();
        clocks.extend(self.clock);
        clocks.sort_unstable();
        clocks.dedup();
        clocks
    }

    /// The days of the week on offer, from Monday.
    pub const fn weekdays() -> [u8; 7] {
        [1, 2, 3, 4, 5, 6, 0]
    }

    /// The intervals on offer, in minutes, with the one it has.
    pub fn intervals(&self) -> Vec<u32> {
        with(&INTERVALS, self.minutes)
    }

    /// Returns a copy with `value` in the place of what this part of it was, whatever is on offer by now.
    pub fn choose(&self, value: PlanValue) -> Option<Self> {
        let mut plan = self.clone();
        match value {
            PlanValue::Repeat(Repeat::Other) if plan.other.is_none() => return None,
            PlanValue::Repeat(repeat) => plan.repeat = repeat,
            PlanValue::Weekday(day) if day <= 6 => plan.weekday = day,
            PlanValue::Day(day) if (1..=31).contains(&day) => plan.day = day,
            PlanValue::Every(minutes) if minutes >= 1 => plan.minutes = minutes,
            PlanValue::Clock(hour, minute) if hour < 24 && minute < 60 => plan.clock = Some((hour, minute)),
            _ => return None,
        }
        Some(plan)
    }

    /// Overlays the user's manually chosen `fields` from `own` onto `self`.
    pub fn keep_chosen(mut self, own: &Self, fields: &[PlanField]) -> Self {
        for field in fields {
            match field {
                PlanField::Repeat => (self.repeat, self.other) = (own.repeat, own.other.clone().or(self.other)),
                PlanField::Weekday => self.weekday = own.weekday,
                PlanField::Day => self.day = own.day,
                PlanField::Every => self.minutes = own.minutes,
                PlanField::Clock => self.clock = own.clock,
            }
        }
        self
    }
}

/// Which part of a [`Plan`] the user changed on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanField {
    Repeat,
    Weekday,
    Day,
    Every,
    Clock,
}

/// A typed value chosen for one part of a [`Plan`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanValue {
    Repeat(Repeat),
    Weekday(u8),
    Day(u8),
    Every(u32),
    Clock(u8, u8),
}

impl PlanValue {
    pub const fn field(self) -> PlanField {
        match self {
            Self::Repeat(_) => PlanField::Repeat,
            Self::Weekday(_) => PlanField::Weekday,
            Self::Day(_) => PlanField::Day,
            Self::Every(_) => PlanField::Every,
            Self::Clock(_, _) => PlanField::Clock,
        }
    }
}

/// What was understood of the sentence of a new automation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Understood {
    /// There is nothing to say of it: it is empty, or what it says is to be chosen anew.
    Nothing,
    /// When the automation would run, by what it says and what was chosen since.
    When(ScheduleSpec),
    /// It names this time, which there is not. The user has to choose another one.
    NoSuchTime(String),
    /// It says no time that is known here.
    NoTime,
}

/// Pure domain draft for a new automation being composed before creation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTaskDraft {
    pub id: Option<AutomationId>,
    pub sentence: String,
    heard: Option<(ScheduleSpec, Option<String>)>,
    pub model: Option<(String, ModelSaid)>,
    pub chosen: Vec<PlanField>,
    pub plan: Plan,
    pub in_cloud: bool,
    pub project: Option<CanonicalDirectory>,
    pub notify: bool,
}

impl Default for NewTaskDraft {
    fn default() -> Self {
        Self {
            id: None,
            sentence: String::new(),
            heard: None,
            model: None,
            chosen: Vec::new(),
            plan: Plan::default(),
            in_cloud: false,
            project: None,
            notify: true,
        }
    }
}

impl NewTaskDraft {
    pub fn project_in(&self, folder: Option<&CanonicalDirectory>) -> Option<CanonicalDirectory> {
        self.project.as_ref().or(folder).cloned()
    }

    /// Updates `sentence` and re-parses any recognized schedule phrase; returns whether `sentence` changed.
    pub fn hear(&mut self, sentence: String) -> bool {
        let changed = sentence != self.sentence;
        let (heard, plan) = hear_schedule_sentence(&self.heard, &self.plan, &sentence);
        (self.heard, self.plan, self.sentence) = (heard, plan, sentence);
        changed
    }

    pub fn choose(&mut self, value: PlanValue) {
        if let Some(plan) = self.plan.choose(value) {
            self.plan = plan;
        }
        self.chosen.push(value.field());
    }

    pub fn apply_model_text(&mut self, text: &str) -> bool {
        let Some(said) = parse_model_schedule(text) else { return false };
        self.plan = Plan::of(&said.schedule).keep_chosen(&self.plan, &self.chosen);
        self.model = Some((self.sentence.clone(), said));
        true
    }

    pub fn model_said(&self) -> Option<&ModelSaid> {
        self.model.as_ref().filter(|(sentence, _)| *sentence == self.sentence).map(|(_, said)| said)
    }

    /// What was understood of the sentence. What a model said of it goes before what is read off it here.
    pub fn understood(&self) -> Understood {
        if self.sentence.trim().is_empty() {
            return Understood::Nothing;
        }
        let schedule = self.plan.schedule();
        if self.model_said().is_some() {
            return schedule.map_or(Understood::Nothing, Understood::When);
        }
        let said = read_schedule(&self.sentence);
        match (said.time, said.schedule, schedule) {
            (SaidTime::Impossible(time), _, None) => Understood::NoSuchTime(time),
            (_, Some(_), Some(schedule)) => Understood::When(schedule),
            (SaidTime::Impossible(_), None, _) | (_, Some(_), None) => Understood::Nothing,
            (_, None, _) => Understood::NoTime,
        }
    }

    /// Builds the [`AutomationTask`] when a schedule is chosen (`None` = no time yet, `Some(Err(()))` = blank prompt).
    pub fn build_task(
        &self,
        id: AutomationId,
        anchor: UtcTimestamp,
        templates: impl IntoIterator<Item = (String, String)>,
        is_zh: bool,
    ) -> Option<Result<AutomationTask, ()>> {
        let schedule = self.plan.schedule()?;
        let (name, prompt) = derive_task_text(&self.sentence, self.model_said(), templates, is_zh);
        if prompt.trim().is_empty() {
            return Some(Err(()));
        }
        Some(Ok(AutomationTask {
            id,
            name,
            prompt,
            enabled: true,
            schedule,
            catch_up: CatchUpPolicy::default(),
            anchor,
            next_due: None,
        }))
    }
}

const ROW_SAVED_FOR: Duration = Duration::from_millis(1500);

/// Lifecycle state of saving one row edit on an automation page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavingState<E> {
    UnderWay,
    Done(MonotonicInstant),
    Failed(E),
}

/// One row's latest change and saving status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowEditState<C, E> {
    pub ticket: u64,
    pub change: C,
    pub saving: SavingState<E>,
}

impl<C, E> RowEditState<C, E> {
    pub fn is_over(&self, now: MonotonicInstant) -> bool {
        matches!(self.saving, SavingState::Done(at) if u128::from(now.saturating_elapsed_since(at)) >= ROW_SAVED_FOR.as_nanos())
    }
}

/// Per-task form draft and row-save status tracker independent of UI tabs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskPageEdits<R: Ord, C, E> {
    pub of: Option<AutomationId>,
    pub shows_all: bool,
    pub name: Option<String>,
    pub prompt: Option<String>,
    pub rows: BTreeMap<R, RowEditState<C, E>>,
}

impl<R: Ord, C, E> Default for TaskPageEdits<R, C, E> {
    fn default() -> Self {
        Self { of: None, shows_all: false, name: None, prompt: None, rows: BTreeMap::new() }
    }
}

impl<R: Copy + Ord, C, E: PartialEq> TaskPageEdits<R, C, E> {
    pub fn active_rows(&self, now: MonotonicInstant) -> impl Iterator<Item = (R, &RowEditState<C, E>)> {
        self.rows.iter().filter(move |(_, edit)| !edit.is_over(now)).map(|(row, edit)| (*row, edit))
    }

    pub fn chosen(&self, row: R, now: MonotonicInstant) -> Option<&C> {
        self.rows.get(&row).filter(|edit| !edit.is_over(now)).map(|edit| &edit.change)
    }

    pub fn take_back(&mut self, left: Self) {
        if self.of.is_none() {
            *self = left;
            self.rows.retain(|_, edit| edit.saving != SavingState::UnderWay);
        }
    }

    pub fn record_save(&mut self, row: R, ticket: u64, change: C, saving: SavingState<E>) {
        self.rows.insert(row, RowEditState { ticket, change, saving });
    }

    pub fn fail_if_under_way(&mut self, ticket: u64, make_err: impl FnOnce() -> E) {
        if let Some(edit) = self.rows.values_mut().find(|edit| edit.ticket == ticket)
            && edit.saving == SavingState::UnderWay
        {
            edit.saving = SavingState::Failed(make_err());
        }
    }

    pub fn settle_ticket(
        &mut self,
        ticket: u64,
        now: MonotonicInstant,
        result: Result<(), E>,
        saved_text: impl FnOnce(&C) -> Option<(bool, String)>,
    ) -> Option<E> {
        let Some(edit) = self.rows.values_mut().find(|edit| edit.ticket == ticket) else { return result.err() };
        match result {
            Err(error) => {
                edit.saving = SavingState::Failed(error);
                None
            }
            Ok(()) => {
                edit.saving = SavingState::Done(now);
                if let Some((is_name, saved)) = saved_text(&edit.change) {
                    let slot = if is_name { &mut self.name } else { &mut self.prompt };
                    slot.take_if(|typed| typed.trim() == saved);
                }
                None
            }
        }
    }

    pub fn prune_expired(&mut self, now: MonotonicInstant) -> bool {
        let before = self.rows.len();
        self.rows.retain(|_, edit| !edit.is_over(now));
        self.rows.len() != before
    }
}

/// One user setting change on an existing automation task.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskSettingChange {
    When(Plan),
    InCloud(bool),
    Project(CanonicalDirectory),
    Notify(bool),
    Limit(u16),
    Name(String),
    Prompt(String),
}

impl TaskSettingChange {
    /// Whether the cloud schedule needs to be updated when the task runs in the cloud.
    pub const fn is_told_to_the_cloud(&self) -> bool {
        matches!(self, Self::When(_) | Self::InCloud(_) | Self::Name(_) | Self::Prompt(_))
    }

    /// Converts this change into a [`TaskEdit`].
    pub fn edit(&self) -> crate::TaskEdit {
        let edit = crate::TaskEdit::default();
        match self.clone() {
            Self::When(plan) => crate::TaskEdit { schedule: plan.schedule(), ..edit },
            Self::InCloud(_) => edit,
            Self::Project(project) => crate::TaskEdit { project: Some(project), ..edit },
            Self::Notify(notify) => crate::TaskEdit { notify: Some(notify), ..edit },
            Self::Limit(minutes) => crate::TaskEdit { max_minutes: Some(minutes), ..edit },
            Self::Name(name) => crate::TaskEdit { name: Some(name), ..edit },
            Self::Prompt(prompt) => crate::TaskEdit { prompt: Some(prompt), ..edit },
        }
    }

    /// Returns `(is_name, saved_text)` when this change saved a text field.
    pub fn saved_text(&self) -> Option<(bool, String)> {
        match self {
            Self::Name(saved) => Some((true, saved.clone())),
            Self::Prompt(saved) => Some((false, saved.clone())),
            _ => None,
        }
    }
}

const QUESTION_LOOK_EVERY: Duration = Duration::from_secs(1);
const QUESTION_SILENT_FOR: Duration = Duration::from_secs(30);

/// Why a schedule-parsing model question ended without a usable schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestionFailure {
    SaysNothing,
    Blocked,
    Unavailable,
}

/// Polling state for an in-flight schedule-parsing model question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingScheduleQuestion {
    pub staged: StagedPromptRef,
    pub looked: MonotonicInstant,
    /// When a look at it first heard nothing. One look that takes long is no silence yet.
    pub silent_since: Option<MonotonicInstant>,
    pub is_looked_up: bool,
    pub completed: bool,
}

impl PendingScheduleQuestion {
    pub const fn new(staged: StagedPromptRef, now: MonotonicInstant) -> Self {
        Self { staged, looked: now, silent_since: None, is_looked_up: false, completed: false }
    }

    pub fn take_due(&mut self, now: MonotonicInstant) -> bool {
        let due = !self.is_looked_up
            && u128::from(now.saturating_elapsed_since(self.looked)) >= QUESTION_LOOK_EVERY.as_nanos();
        if due {
            self.is_looked_up = true;
        }
        due
    }

    /// Processes a probe [`QuestionAnswer`], returning `None` while still waiting or `Some` once terminal.
    pub fn on_answer(
        &mut self,
        draft: &mut NewTaskDraft,
        now: MonotonicInstant,
        answer: QuestionAnswer,
    ) -> Option<Result<(), QuestionFailure>> {
        (self.is_looked_up, self.looked) = (false, now);
        let is_silent = answer == QuestionAnswer::Unheard;
        self.silent_since = if is_silent { self.silent_since.or(Some(now)) } else { None };
        let silent_for = self.silent_since.map_or(0, |since| now.saturating_elapsed_since(since));
        match answer {
            QuestionAnswer::Pending => None,
            QuestionAnswer::Unread => {
                self.completed = true;
                None
            }
            QuestionAnswer::Unheard if self.completed || u128::from(silent_for) < QUESTION_SILENT_FOR.as_nanos() => {
                None
            }
            QuestionAnswer::Said(text) => {
                Some(if draft.apply_model_text(&text) { Ok(()) } else { Err(QuestionFailure::SaysNothing) })
            }
            QuestionAnswer::Blocked => Some(Err(QuestionFailure::Blocked)),
            QuestionAnswer::Failed | QuestionAnswer::Unheard => Some(Err(QuestionFailure::Unavailable)),
        }
    }
}

/// Engine schedule questions in `open` that no window in `waited` still awaits and are not yet in `ending`.
pub fn abandoned_questions(
    open: &[StagedPromptRef],
    waited: &[StagedPromptRef],
    ending: &[StagedPromptRef],
) -> Vec<StagedPromptRef> {
    open.iter().filter(|s| !waited.contains(s) && !ending.contains(s)).cloned().collect()
}

/// How long one run may take, in minutes: what is on offer, with `chosen`.
pub fn limits(chosen: u16) -> Vec<u16> {
    with(&LIMITS, chosen)
}

fn with<T: Copy + Ord>(offered: &[T], chosen: T) -> Vec<T> {
    let mut all = offered.to_vec();
    all.push(chosen);
    all.sort_unstable();
    all.dedup();
    all
}

/// The next `count` times of `schedule` after `now`, which is where an interval counts from.
pub fn upcoming(schedule: &ScheduleSpec, now: UtcTimestamp, zone: &LocalZone, count: usize) -> Vec<UtcTimestamp> {
    std::iter::successors(schedule.next_after(now, now, zone), |last| schedule.next_after(*last, now, zone))
        .take(count)
        .collect()
}

/// The next `count` times after `now` that the cloud comes for `schedule` when that is made in `zone`; none for one
/// it cannot come at.
pub fn upcoming_in_cloud(
    schedule: &ScheduleSpec,
    now: UtcTimestamp,
    zone: &LocalZone,
    count: usize,
) -> Vec<UtcTimestamp> {
    let schedule = cloud_cron(schedule).and_then(|expression| ScheduleSpec::cron(&expression).ok());
    schedule.map(|schedule| upcoming(&schedule, now, zone, count)).unwrap_or_default()
}

/// `schedule` as the cloud takes it; `None` for one it cannot come at.
pub fn cloud_cron(schedule: &ScheduleSpec) -> Option<String> {
    match schedule {
        ScheduleSpec::Cron { expr } => Some(expr.expression().to_owned()),
        ScheduleSpec::Interval { every_minutes: minutes @ 1..60 } => Some(format!("*/{minutes} * * * *")),
        ScheduleSpec::Interval { every_minutes } => {
            // Whole hours come at the same hours of every day only when they add up to a day.
            let hours = every_minutes / 60;
            let fits = every_minutes % 60 == 0 && hours > 0 && 24 % hours == 0;
            fits.then(|| if hours == 24 { String::from("0 0 * * *") } else { format!("0 */{hours} * * *") })
        }
        ScheduleSpec::OnceAt { .. } => None,
    }
}

const MINUTE_MS: i64 = 60_000;
const HOUR_MINUTES: u32 = 60;
const DAY_MINUTES: u32 = 24 * HOUR_MINUTES;
const WEEK_MINUTES: u32 = 7 * DAY_MINUTES;
const WAKE_OFTEN_MINUTES: u32 = 15;
const MAX_WAKE_TIMES: usize = 400;

/// One wall-clock pattern (`month`, `day`, Monday-based `weekday`, `hour`, `minute`) at which the OS wakes the app.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct WakeSlot {
    pub month: Option<u8>,
    pub day: Option<u8>,
    pub weekday: Option<u8>,
    pub hour: Option<u8>,
    pub minute: Option<u8>,
}

const ANY_WAKE: WakeSlot = WakeSlot { month: None, day: None, weekday: None, hour: None, minute: None };

/// Pure OS wake schedule computed from enabled local tasks and the current wall-clock [`LocalZone`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WakeSchedule {
    pub at: BTreeSet<WakeSlot>,
    pub every: Option<u32>,
}

impl WakeSchedule {
    /// Computes when the system must start the application for `tasks` in `zone`.
    pub fn of<'a>(tasks: impl Iterator<Item = &'a AutomationTask>, zone: &LocalZone) -> Self {
        let mut plan = Self::default();
        for task in tasks.filter(|task| task.next_due.is_some()) {
            match &task.schedule {
                ScheduleSpec::Cron { expr } => plan.at.extend(times_of(expr)),
                ScheduleSpec::Interval { every_minutes } => plan.interval(*every_minutes, task.anchor, zone),
                ScheduleSpec::OnceAt { at } => {
                    let time = zone.local(whole_minute(*at));
                    let (month, day) = (Some(time.month), Some(time.day));
                    plan.at.insert(WakeSlot {
                        month,
                        day,
                        hour: Some(time.hour),
                        minute: Some(time.minute),
                        ..ANY_WAKE
                    });
                }
            }
        }
        if plan.at.remove(&ANY_WAKE) || plan.every == Some(1) {
            plan = Self { at: BTreeSet::new(), every: Some(1) };
        }
        plan
    }

    fn interval(&mut self, every: u32, anchor: UtcTimestamp, zone: &LocalZone) {
        let every = every.max(1);
        let first = zone.local(whole_minute(anchor));
        let of_the_day = u32::from(first.hour) * HOUR_MINUTES + u32::from(first.minute);
        let part = |value: u32| u8::try_from(value).ok();
        if every.is_multiple_of(DAY_MINUTES) {
            let weekday = every.is_multiple_of(WEEK_MINUTES).then(|| from_monday(first.weekday));
            self.at.insert(WakeSlot { weekday, hour: Some(first.hour), minute: Some(first.minute), ..ANY_WAKE });
        } else if HOUR_MINUTES.is_multiple_of(every) {
            let minutes = (of_the_day % every..HOUR_MINUTES).step_by(every as usize);
            self.at.extend(minutes.map(|minute| WakeSlot { minute: part(minute), ..ANY_WAKE }));
        } else if DAY_MINUTES.is_multiple_of(every) {
            let times = (of_the_day % every..DAY_MINUTES).step_by(every as usize);
            self.at.extend(times.map(|time| WakeSlot {
                hour: part(time / HOUR_MINUTES),
                minute: part(time % HOUR_MINUTES),
                ..ANY_WAKE
            }));
        } else {
            let every = every.min(WAKE_OFTEN_MINUTES);
            self.every = Some(self.every.map_or(every, |often| often.min(every)));
        }
        if every == 1 {
            self.every = Some(1);
        }
    }
}

fn whole_minute(at: UtcTimestamp) -> UtcTimestamp {
    let millis = at.epoch_millis();
    UtcTimestamp::from_epoch_millis(millis.saturating_add((-millis).rem_euclid(MINUTE_MS)))
}

const fn from_monday(weekday: u8) -> u8 {
    (weekday + 6) % 7
}

fn times_of(cron: &Cron) -> Vec<WakeSlot> {
    let CronLimits { minutes, hours, days, months, weekdays } = cron.limits();
    let open = |values: Option<Vec<u8>>| values.map_or_else(|| vec![None], |all| all.into_iter().map(Some).collect());
    let (minutes, hours, months) = (open(minutes), open(hours), open(months));
    let days = days.unwrap_or_default().into_iter().map(|day| (Some(day), None));
    let weekdays = weekdays.unwrap_or_default().into_iter().map(|weekday| (None, Some(from_monday(weekday))));
    let mut days: Vec<(Option<u8>, Option<u8>)> = days.chain(weekdays).collect();
    if days.is_empty() {
        days.push((None, None));
    }
    let every = |months: &[Option<u8>], days: &[(Option<u8>, Option<u8>)], hours: &[Option<u8>]| {
        let mut times = Vec::new();
        for month in months {
            for (day, weekday) in days {
                for hour in hours {
                    let at = |minute: &Option<u8>| WakeSlot {
                        month: *month,
                        day: *day,
                        weekday: *weekday,
                        hour: *hour,
                        minute: *minute,
                    };
                    times.extend(minutes.iter().map(at));
                }
            }
        }
        times
    };
    if months.len() * days.len() * hours.len() * minutes.len() <= MAX_WAKE_TIMES {
        every(&months, &days, &hours)
    } else if hours.len() * minutes.len() <= MAX_WAKE_TIMES {
        every(&[None], &[(None, None)], &hours)
    } else {
        every(&[None], &[(None, None)], &[None])
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn cron(expression: &str) -> ScheduleSpec {
        ScheduleSpec::cron(expression).unwrap()
    }

    #[test]
    fn a_schedule_is_shown_as_choices_and_none_is_lost() {
        let choices = [
            ("30 9 * * *", Repeat::Daily),
            ("0 9 * * 1-5", Repeat::Workdays),
            ("0 18 * * 5", Repeat::Weekly),
            ("15 7 28 * *", Repeat::Monthly),
            ("0 9 * * 1,4", Repeat::Other),
            ("0 9 1 1 *", Repeat::Other),
            ("0 9,18 * * *", Repeat::Other),
        ];
        for (expression, repeat) in choices {
            let plan = Plan::of(&cron(expression));
            assert_eq!(plan.repeat, repeat, "{expression}");
            assert_eq!(plan.schedule(), Some(cron(expression)), "{expression}");
        }
        for schedule in [ScheduleSpec::Interval { every_minutes: 45 }, ScheduleSpec::OnceAt { at: at(5) }] {
            assert_eq!(Plan::of(&schedule).schedule(), Some(schedule));
        }
    }

    fn at(millis: i64) -> UtcTimestamp {
        UtcTimestamp::from_epoch_millis(millis)
    }

    /// A time there is not is asked for until the user chose another one, and what a model said of the sentence goes
    /// before what is read off it here.
    #[test]
    fn what_was_understood_of_a_sentence_is_when_it_would_run_or_what_is_wrong_with_it() {
        let after = |sentence: &str| {
            let mut draft = NewTaskDraft::default();
            draft.hear(sentence.to_owned());
            draft
        };
        assert_eq!(after("  ").understood(), Understood::Nothing);
        assert_eq!(after("整理今天的提交").understood(), Understood::NoTime);
        assert_eq!(after("每天早上 9 点整理提交").understood(), Understood::When(cron("0 9 * * *")));

        let mut draft = after("每天 25:61，整理提交");
        assert_eq!(draft.understood(), Understood::NoSuchTime(String::from("25:61")));
        draft.choose(PlanValue::Clock(7, 45));
        assert_eq!(draft.understood(), Understood::When(cron("45 7 * * *")), "that is chosen by now");

        let mut draft = after("整理今天的提交");
        let said = r#"{"name":"提交","prompt":"整理今天的提交","schedule":{"kind":"cron","expr":"30 18 * * *"}}"#;
        assert!(draft.apply_model_text(said));
        assert_eq!(draft.understood(), Understood::When(cron("30 18 * * *")));
        draft.plan.clock = None;
        assert_eq!(draft.understood(), Understood::Nothing, "the page asks for the time below");
    }

    #[test]
    fn a_way_without_a_name_keeps_its_days_when_another_time_is_chosen() {
        let mut plan = Plan::of(&cron("0 9 * * 1,4"));
        assert!(plan.has_clock());
        plan.clock = Some((7, 45));
        assert_eq!(plan.schedule(), Some(cron("45 7 * * 1,4")));
        assert!(plan.clocks().contains(&(7, 45)));
        plan.clock = None;
        assert_eq!(plan.schedule(), None, "nothing is put in its place");
        assert!(!Plan::of(&cron("0 9,18 * * *")).has_clock());
    }

    #[test]
    fn what_comes_next_is_known_before_it_is_saved() {
        let zone = LocalZone::fixed(480);
        // 2026-12-22 12:00 at UTC+8.
        let now = at(1_797_912_000_000);
        const DAY: i64 = 24 * 3_600_000;
        let nine = now.epoch_millis() + 21 * 3_600_000;
        assert_eq!(upcoming(&cron("0 9 * * *"), now, &zone, 3), [at(nine), at(nine + DAY), at(nine + 2 * DAY)]);
        let hourly = ScheduleSpec::Interval { every_minutes: 60 };
        assert_eq!(
            upcoming(&hourly, now, &zone, 2),
            [at(now.epoch_millis() + 3_600_000), at(now.epoch_millis() + 7_200_000)]
        );
        // The cloud comes at the full quarters.
        let quarterly = ScheduleSpec::Interval { every_minutes: 15 };
        let late = at(now.epoch_millis() + 7 * 60_000);
        let quarter = now.epoch_millis() + 15 * 60_000;
        assert_eq!(upcoming_in_cloud(&quarterly, late, &zone, 2), [at(quarter), at(quarter + 15 * 60_000)]);
        assert_eq!(upcoming_in_cloud(&cron("0 9 * * *"), now, &zone, 1), [at(nine)]);
        assert_eq!(upcoming_in_cloud(&ScheduleSpec::Interval { every_minutes: 90 }, now, &zone, 1), []);
    }

    #[test]
    fn the_cloud_takes_what_comes_at_the_same_times_every_day() {
        let every = |every_minutes| cloud_cron(&ScheduleSpec::Interval { every_minutes });
        assert_eq!(every(15).as_deref(), Some("*/15 * * * *"));
        assert_eq!(every(60).as_deref(), Some("0 */1 * * *"));
        assert_eq!(every(360).as_deref(), Some("0 */6 * * *"));
        assert_eq!(every(1440).as_deref(), Some("0 0 * * *"));
        assert_eq!([every(90), every(300), every(2880)], [None, None, None]);
        assert_eq!(cloud_cron(&cron("0 9 * * 1")).as_deref(), Some("0 9 * * 1"));
        assert_eq!(cloud_cron(&ScheduleSpec::OnceAt { at: at(5) }), None);
        for minutes in [15, 60, 720] {
            assert!(ScheduleSpec::cron(&every(minutes).unwrap()).is_ok());
        }
    }

    #[test]
    fn abandoned_questions_excludes_waited_and_already_ending() {
        use codepuppy_contracts::entities::{AutomationRunId, MessageId, SessionId};

        let staged = |n: u8| StagedPromptRef {
            run_id: AutomationRunId::new(format!("run_q{n}")).unwrap(),
            session_id: SessionId::new(format!("ses_q{n}")).unwrap(),
            message_id: MessageId::new(format!("msg_q{n}")).unwrap(),
        };
        let (q1, q2, q3) = (staged(1), staged(2), staged(3));
        assert_eq!(abandoned_questions(&[q1.clone(), q2.clone(), q3.clone()], &[q1], &[q2]), vec![q3]);
    }
}
