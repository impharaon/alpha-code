//! Automations binding: projects the automation ledger the host last copied, and what a window does with it,
//! into what the sidebar lists of the automations and into their page. Runs, their staging and their reconciliation belong to the
//! automation host; this binding only words what it reads.

use codepuppy_automation::{
    AutomationService, CloudJobState, CloudPass, CloudRun, CronDays, EndedRun, GONE, Hindrance, LinkedCloudJob,
    LocalTime, LocalZone, OpenRun, PendingTaskWish, Plan, PlanValue, Ran, Repeat, RunFailureReason, RunPhase,
    RunRecord, RunState, RunWaitReason, SaidTime, ScheduleSpec, TaskOptions, TaskStanding, TaskSummary, limits,
    read_schedule, run_id_for, upcoming, upcoming_in_cloud,
};
use codepuppy_contracts::entities::{AccountId, AutomationId, AutomationRunId, CanonicalDirectory, CloudJobId};
use codepuppy_contracts::models::EngineModelRef;
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::system::notifications::{Notice, NotificationTarget};
use codepuppy_ui::components::{SaveStatus, Status};
use codepuppy_ui::{I18nCatalog, IconName, Locale, Message, Tone};
use feature_automation::{
    ChoiceView, CloudJobView, ContentView, DetailTab, NewView, PageView, PlanChoice, PlanRepeat, PlanView, Reading,
    Remark, RowState, RunRef, RunView, RunsView, SettingsView, SideList, SideView, Standing, TaskRow, TaskState,
    TaskView, Toggle, ViewProps,
};

use super::status;
use crate::application::HostError;
use crate::application::automation::AutomationWindow;
use crate::application::automation::page::{Change, NewTask, Page, Press, Saving, TaskPage};
use crate::application::automation_host::{AutomationError, AutomationView};
use codepuppy_cloud::{CloudFailure, DomainError as CloudError};

mod run;

pub use run::copied;

/// Translates a cloud schedule domain error into the user-facing `HostError` shown on the automations page.
pub(crate) fn cloud_schedule_refusal(error: CloudError) -> HostError {
    let words = match &error {
        CloudError::Refused(CloudFailure::InvalidRequest { code }) => match code.as_deref() {
            Some("schedule_limit_reached") => Message::AutomationCloudLimit,
            Some("schedule_name_invalid") => Message::AutomationCloudName,
            Some("schedule_cron_invalid") => Message::AutomationCloudCron,
            Some("schedule_interval_too_tight") => Message::AutomationCloudTooTight,
            Some("control_envelope_too_large") => Message::AutomationCloudTooLong,
            _ => Message::AutomationCloudRefused,
        },
        CloudError::Refused(CloudFailure::NotFound) => Message::AutomationCloudGone,
        CloudError::Refused(CloudFailure::RateLimited) => Message::AutomationCloudRateLimited,
        CloudError::Unreachable => Message::AutomationCloudNoAnswer,
        _ => return error.into(),
    };
    HostError::OperationRefused(words)
}

/// How many runs a page lists until the user wants all.
const RECENT: usize = 10;
/// How many of its next times a new automation shows.
const UPCOMING: usize = 3;

/// What the automations of one window are drawn from.
pub struct Shown<'a> {
    pub(crate) view: &'a AutomationView,
    pub(crate) part: &'a AutomationWindow,
    /// The folder of the window's chat.
    pub(crate) folder: Option<&'a CanonicalDirectory>,
    /// Whether the end of a cloud job that has not ended can still arrive.
    pub(crate) followed: &'a dyn Fn(&CloudJobId) -> bool,
    /// Who is signed in.
    pub(crate) account: Option<AccountId>,
    /// The model a new automation is given now; `None` where that is left to the engine, or not shown.
    pub(crate) model: Option<EngineModelRef>,
    /// Whether the application starts when the user logs in, and whether the user has to allow that first.
    pub(crate) login: Option<(bool, bool)>,
    pub(crate) now: UtcTimestamp,
    pub(crate) instant: MonotonicInstant,
    pub(crate) locale: Locale,
}

/// A new automation that is written already.
pub struct Template {
    pub(crate) name: String,
    pub(crate) icon: IconName,
    pub(crate) sentence: String,
}

/// The new automations a window can begin with.
pub fn templates(locale: Locale) -> impl Iterator<Item = Template> {
    let templates = [
        (
            IconName::Message,
            ("每日站会摘要", "每个工作日早上 9 点，汇总昨天合并的拉取请求和还没关闭的议题"),
            ("Standup summary", "every weekday at 9am, sum up yesterday's merged pull requests and the open issues"),
        ),
        (
            IconName::ShieldCheck,
            ("依赖安全巡检", "每天凌晨 2 点，检查本项目依赖里有没有已知的安全漏洞，列出需要升级的包"),
            (
                "Dependency check",
                "every day at 2am, look for known vulnerabilities in this project's dependencies and list what to update",
            ),
        ),
        (
            IconName::Globe,
            ("竞品周报", "每周五下午 6 点，整理竞品这一周的更新和新闻，写成一份周报"),
            ("Competitor report", "every friday at 6pm, write a report on what competitors released this week"),
        ),
        (
            IconName::GitBranch,
            ("清理临时分支", "每周一早上 9 点，列出已经合并、可以删除的临时分支"),
            ("Merged branches", "every monday at 9am, list the merged branches that can be deleted"),
        ),
        (
            IconName::Notebook,
            (
                "每日总结",
                "每天晚上 9 点，按 codepuppy-workspace 技能的目录约定，回顾今天在此工作区里的会话与完成事项，用中文写一份当日总结，追加到 Journal/<今天日期 YYYY-MM-DD>.md（文件不存在则创建，已有内容只追加不覆盖）。只写事实：做了什么、结论、遗留；不要编造。",
            ),
            (
                "Daily journal",
                "every day at 9pm, follow the folders of the codepuppy-workspace skill, look back at today's chats and finished work in this workspace, and append a summary of the day to Journal/<today's date YYYY-MM-DD>.md (make the file if there is none, never overwrite it). Facts only: what was done, what was concluded, what is left.",
            ),
        ),
    ];
    templates.into_iter().map(move |(icon, chinese, english)| {
        let (name, sentence) = if locale == Locale::ZhCn { chinese } else { english };
        Template { name: name.to_owned(), icon, sentence: sentence.to_owned() }
    })
}

/// The settings of an automation as a window shows them: what the ledger has, and over it what is on its way
/// or could not be saved.
pub struct Settings {
    pub(crate) plan: Plan,
    pub(crate) in_cloud: bool,
    project: Option<CanonicalDirectory>,
    notify: bool,
    pub(crate) max_minutes: u16,
    /// The model of its runs here; without one the engine chooses.
    model: Option<EngineModelRef>,
}

impl Settings {
    pub(crate) fn of(
        service: &AutomationService,
        id: &AutomationId,
        page: Option<&TaskPage>,
        now: MonotonicInstant,
    ) -> Self {
        let TaskOptions { notify, max_minutes, model } = service.options(id);
        let mut settings = Self {
            plan: service.task(id).map(|task| Plan::of(&task.schedule)).unwrap_or_default(),
            in_cloud: service.shown_in_cloud(id),
            project: service.workspace_directory(id).cloned(),
            notify,
            max_minutes,
            model,
        };
        for (_, edit) in page.into_iter().flat_map(|page| page.rows(now)) {
            match edit.change.clone() {
                Change::When(plan) => settings.plan = plan,
                Change::InCloud(in_cloud) => settings.in_cloud = in_cloud,
                Change::Project(project) => settings.project = Some(project),
                Change::Notify(notify) => settings.notify = notify,
                Change::Limit(minutes) => settings.max_minutes = minutes,
                Change::Name(_) | Change::Prompt(_) => {}
            }
        }
        settings
    }

    pub(crate) fn with_effective_model(
        mut self,
        service: &AutomationService,
        id: &AutomationId,
        default_model: Option<&EngineModelRef>,
    ) -> Self {
        self.model = service.effective_model(id, default_model);
        self
    }

    fn view(&self, rows: Vec<RowState>, is_signed_in: bool, locale: Locale) -> SettingsView {
        let limits = limits(self.max_minutes);
        SettingsView {
            plan: plan_view(&self.plan, locale),
            in_cloud: self.in_cloud,
            is_signed_in,
            is_on_quota: codepuppy_models::uses_platform_quota(self.model.as_ref(), is_signed_in),
            project: self.project.as_ref().map(folder_name),
            notify: self.notify,
            limit: Some(ChoiceView {
                chosen: limits.iter().position(|limit| *limit == self.max_minutes),
                offered: limits.into_iter().map(|limit| (limit, span(u32::from(limit), locale))).collect(),
            }),
            rows,
        }
    }
}

/// The last name of a folder.
fn folder_name(folder: &CanonicalDirectory) -> String {
    let path = folder.as_str();
    path.rsplit('/').find(|name| !name.is_empty()).unwrap_or(path).to_owned()
}

/// `15 分钟` or `2 小时`.
fn span(minutes: u32, locale: Locale) -> String {
    match (minutes.is_multiple_of(60), minutes / 60, locale) {
        (true, hours, Locale::ZhCn) => format!("{hours} 小时"),
        (true, 1, Locale::EnUs) => String::from("1 hour"),
        (true, hours, Locale::EnUs) => format!("{hours} hours"),
        (false, _, Locale::ZhCn) => format!("{minutes} 分钟"),
        (false, _, Locale::EnUs) => format!("{minutes} min"),
    }
}

pub(crate) const fn plan_value(choice: PlanChoice) -> PlanValue {
    match choice {
        PlanChoice::Repeat(repeat) => PlanValue::Repeat(match repeat {
            PlanRepeat::Daily => Repeat::Daily,
            PlanRepeat::Workdays => Repeat::Workdays,
            PlanRepeat::Weekly => Repeat::Weekly,
            PlanRepeat::Monthly => Repeat::Monthly,
            PlanRepeat::Interval => Repeat::Interval,
            PlanRepeat::Other => Repeat::Other,
        }),
        PlanChoice::Weekday(day) => PlanValue::Weekday(day),
        PlanChoice::Day(day) => PlanValue::Day(day),
        PlanChoice::Every(minutes) => PlanValue::Every(minutes),
        PlanChoice::Clock(hour, minute) => PlanValue::Clock(hour, minute),
    }
}

const fn plan_repeat(repeat: Repeat) -> PlanRepeat {
    match repeat {
        Repeat::Daily => PlanRepeat::Daily,
        Repeat::Workdays => PlanRepeat::Workdays,
        Repeat::Weekly => PlanRepeat::Weekly,
        Repeat::Monthly => PlanRepeat::Monthly,
        Repeat::Interval => PlanRepeat::Interval,
        Repeat::Other => PlanRepeat::Other,
    }
}

/// Everything a schedule offers, with each option's value attached.
fn plan_view(plan: &Plan, locale: Locale) -> PlanView {
    let chinese = locale == Locale::ZhCn;
    let said = |zh: &str, en: &str| String::from(if chinese { zh } else { en });
    let repeats = plan.repeats();
    let repeat = |repeat: &Repeat| match repeat {
        Repeat::Daily => said("每天", "Every day"),
        Repeat::Workdays => said("每个工作日", "Weekdays"),
        Repeat::Weekly => said("每周", "Every week"),
        Repeat::Monthly => said("每月", "Every month"),
        Repeat::Interval => said("每隔一段时间", "At intervals"),
        Repeat::Other => other_label(plan, locale),
    };
    let weekday = |day: &u8| {
        let (zh, en) = WEEKDAYS.get(usize::from(*day)).copied().unwrap_or_default();
        if chinese { format!("周{zh}") } else { en.to_owned() }
    };
    let clocks = plan.clocks();
    let intervals = plan.intervals();
    PlanView {
        repeat: ChoiceView {
            offered: repeats.iter().map(|offered| (plan_repeat(*offered), repeat(offered))).collect(),
            chosen: repeats.iter().position(|offered| *offered == plan.repeat),
        },
        weekday: (plan.repeat == Repeat::Weekly).then(|| ChoiceView {
            offered: Plan::weekdays().iter().map(|day| (*day, weekday(day))).collect(),
            chosen: Plan::weekdays().iter().position(|day| *day == plan.weekday),
        }),
        day: (plan.repeat == Repeat::Monthly).then(|| ChoiceView {
            offered: (1..=31).map(|day| (day, if chinese { format!("{day} 日") } else { day.to_string() })).collect(),
            chosen: usize::from(plan.day).checked_sub(1),
        }),
        every: (plan.repeat == Repeat::Interval).then(|| ChoiceView {
            offered: intervals.iter().map(|minutes| (*minutes, span(*minutes, locale))).collect(),
            chosen: intervals.iter().position(|minutes| *minutes == plan.minutes),
        }),
        clock: plan.has_clock().then(|| ChoiceView {
            offered: clocks.iter().map(|(hour, minute)| ((*hour, *minute), format!("{hour:02}:{minute:02}"))).collect(),
            chosen: clocks.iter().position(|clock| Some(*clock) == plan.clock),
        }),
    }
}

/// The days of a schedule that no other choice says. Its time stands beside it, when it has one.
fn other_label(plan: &Plan, locale: Locale) -> String {
    let days = match &plan.other {
        Some(ScheduleSpec::Cron { expr }) if expr.time().is_some() => days_label(&expr.days(), locale == Locale::ZhCn),
        _ => None,
    };
    days.unwrap_or_else(|| custom(locale))
}

/// What a schedule is called that has no words.
fn custom(locale: Locale) -> String {
    String::from(if locale == Locale::ZhCn { "自定义时间" } else { "Custom" })
}

/// The page of the automations.
pub fn props(shown: &Shown<'_>) -> ViewProps {
    let page = match shown.part.shown(shown.view) {
        Page::Unread => PageView::Loading,
        Page::Unreadable => PageView::Unreadable,
        Page::NoneHere => PageView::NoneHere(shown.part.filter()),
        Page::New => PageView::New(Box::new(shown.new_view())),
        Page::Task(task) => shown.task_view(task).map_or(PageView::Unreadable, |task| PageView::Task(Box::new(task))),
    };
    ViewProps { page }
}

/// The automations as the sidebar lists them, with the one the page shows.
pub fn side(shown: &Shown<'_>) -> SideView {
    let summary = shown.view.summary();
    let on_page = match shown.part.shown(shown.view) {
        Page::Task(task) => Some(&task.id),
        _ => None,
    };
    let filter = shown.part.filter();
    let list = match (summary, shown.view.is_read()) {
        (None, _) => SideList::Unreadable,
        (Some(_), false) => SideList::Loading,
        (Some(summary), true) => {
            let row = |task: &TaskSummary| {
                let (status, detail) = shown.row_words(task);
                TaskRow {
                    id: task.id.clone(),
                    name: task.name.clone(),
                    detail,
                    status,
                    is_in_cloud: task.is_in_cloud,
                    is_shown: on_page == Some(&task.id),
                }
            };
            SideList::Tasks(summary.tasks.iter().filter(|task| filter.has(task.is_in_cloud)).map(row).collect())
        }
    };
    let (all, in_cloud) = summary.map_or((0, 0), |summary| (summary.tasks.len(), summary.in_cloud));
    let paused = Toggle {
        is_on: summary.is_some_and(|summary| summary.is_paused),
        is_busy: shown.part.waits_for(&Press::PauseAll) || summary.is_some_and(|summary| summary.is_pausing),
    };
    SideView {
        list,
        paused: (all > 0).then_some(paused),
        filter,
        counts: [all, all - in_cloud, in_cloud],
        login: shown.login.map(|(is_on, _)| Toggle { is_on, is_busy: shown.part.waits_for(&Press::Login) }),
        login_waits: shown.login.is_some_and(|(_, waits)| waits),
    }
}

impl Shown<'_> {
    fn said(&self, zh: &str, en: &str) -> String {
        String::from(if self.locale == Locale::ZhCn { zh } else { en })
    }

    fn word(&self, message: Message) -> String {
        I18nCatalog::new(self.locale).text(message).to_owned()
    }

    /// `02:14`: how long a run goes on.
    fn elapsed(&self, since: UtcTimestamp) -> String {
        clock_text(self.now.epoch_millis().saturating_sub(since.epoch_millis()))
    }

    /// The dot of an automation in the list and the words under its name.
    fn row_words(&self, task: &TaskSummary) -> (Status, String) {
        match task.standing() {
            TaskStanding::Wish(PendingTaskWish::Removing) => (Status::Running, self.word(Message::AutomationStopping)),
            TaskStanding::Wish(_) => (Status::Pending, self.word(Message::AutomationRunUnknown)),
            TaskStanding::Open(run) => (standing(run.state).status, self.goes_on(run)),
            TaskStanding::Paused => (Status::Idle, self.word(Message::AutomationPaused)),
            TaskStanding::Failed(at) => match self.view.zone() {
                Some(zone) => {
                    let LocalTime { month, day, .. } = zone.local(at);
                    (Status::Error, format!("{} · {month:02}-{day:02}", self.said("上次失败", "Last run failed")))
                }
                None => (Status::Error, self.said("上次失败", "Last run failed")),
            },
            TaskStanding::Rests(last) => {
                (last.map_or(Status::Pending, |last| standing(last).status), self.next_run(task))
            }
        }
    }

    /// What a run does that has not ended: `运行中 · 02:14`, or that it has yet to begin.
    fn goes_on(&self, run: &OpenRun) -> String {
        let word = I18nCatalog::new(self.locale).text(standing(run.state).word).to_owned();
        if run.state == RunState::Running { format!("{word} · {}", self.elapsed(run.since)) } else { word }
    }

    /// When the automation runs next.
    fn next_run(&self, task: &TaskSummary) -> String {
        task.next_run(self.now)
            .zip(self.view.zone())
            .map_or_else(|| String::from("—"), |(due, zone)| next_label(due, self.now, zone, self.locale))
    }

    fn new_view(&self) -> NewView {
        let fresh = NewTask::default();
        let new = self.part.new_automation().unwrap_or(&fresh);
        let schedule = new.plan.schedule();
        let zone = self.view.zone();
        let words = schedule.as_ref().map(|schedule| schedule_label(schedule, zone, self.locale));
        let templates: Vec<_> = templates(self.locale).collect();
        let settings = Settings {
            plan: new.plan.clone(),
            in_cloud: new.in_cloud,
            project: new.project_in(self.folder),
            notify: new.notify,
            max_minutes: TaskOptions::default().max_minutes,
            model: self.model.clone(),
        };
        let upcoming = schedule.as_ref().zip(zone).map(|(schedule, zone)| {
            let times = match new.in_cloud {
                true => upcoming_in_cloud(schedule, self.now, zone, UPCOMING),
                false => upcoming(schedule, self.now, zone, UPCOMING),
            };
            times.into_iter().map(|at| upcoming_label(at, zone, self.locale)).collect()
        });
        NewView {
            sentence: new.sentence.clone(),
            reading: self.reading(new, words),
            template: templates.iter().position(|template| template.sentence == new.sentence),
            templates: templates.into_iter().map(|template| (template.name, template.icon)).collect(),
            settings: SettingsView { limit: None, ..settings.view(Vec::new(), self.account.is_some(), self.locale) },
            upcoming: upcoming.unwrap_or_default(),
            asks_clock: schedule.is_none(),
            failure: new.failure.clone(),
            is_busy: self.part.waits_for(&Press::Make),
        }
    }

    /// What was understood of the sentence of a new automation. `plan` is what it would be made with, in words.
    fn reading(&self, new: &NewTask, plan: Option<String>) -> Reading {
        if new.sentence.trim().is_empty() {
            return Reading::Nothing;
        }
        let heard = |words: String| Reading::Heard(format!("{}{words}", self.said("已识别为 ", "Understood as ")));
        if new.model_said().is_some() {
            return plan.map_or(Reading::Nothing, heard);
        }
        let said = read_schedule(&new.sentence);
        match (said.time, said.schedule, plan) {
            (SaidTime::Impossible(time), _, None) => Reading::NoSuchTime(if self.locale == Locale::ZhCn {
                format!("未识别的时刻「{time}」，请在下方重新选择，不会自动改为 09:00")
            } else {
                format!("There is no time “{time}”. Choose one below. It isn’t set to 09:00 for you.")
            }),
            (_, Some(_), Some(plan)) => heard(plan),
            (SaidTime::Impossible(_), None, _) | (_, Some(_), None) => Reading::Nothing,
            (_, None, _) => Reading::NoTime { is_asked: self.part.asks_model() },
        }
    }

    fn task_view(&self, known: &TaskSummary) -> Option<TaskView> {
        let (service, id) = (self.view.service()?, &known.id);
        let task = service.task(id)?;
        let page = self.part.page(id);
        let is_removing = known.open_wish == Some(PendingTaskWish::Removing);
        let state = match known.standing() {
            TaskStanding::Wish(PendingTaskWish::Removing) => match run_id_for(id, self.now) {
                Ok(run) => TaskState::Running {
                    run,
                    status: Status::Running,
                    words: self.word(Message::AutomationStopping),
                    is_stopping: true,
                },
                Err(_) => TaskState::Waiting,
            },
            TaskStanding::Open(run) => TaskState::Running {
                run: run.run.clone(),
                status: standing(run.state).status,
                words: self.goes_on(run).replace(" · ", " "),
                is_stopping: run.is_stopping || self.is_being_stopped(&run.run),
            },
            TaskStanding::Paused => TaskState::Paused,
            TaskStanding::Wish(_) | TaskStanding::Failed(_) | TaskStanding::Rests(_) => TaskState::Waiting,
        };
        let succeeded = match (known.counts.ended, known.counts.all()) {
            (0, 0) => None,
            (0, _) => Some(self.said("尚无已结束记录", "None has ended yet")),
            (ended, _) => Some(format!("{} / {ended}", known.counts.succeeded)),
        };
        let mut rows: Vec<RowState> = page
            .into_iter()
            .flat_map(|page| page.rows(self.instant))
            .map(|(row, edit)| RowState {
                row,
                status: match edit.saving {
                    Saving::UnderWay => SaveStatus::Saving,
                    Saving::Done(_) => SaveStatus::Saved,
                    Saving::Failed(_) => SaveStatus::Error,
                },
                why: match &edit.saving {
                    Saving::Failed(error) => Some(status::failure_words(error, &I18nCatalog::new(self.locale))),
                    _ => None,
                },
            })
            .collect();
        if known.open_wish.is_some_and(PendingTaskWish::moves_place)
            && !rows.iter().any(|item| item.row == feature_automation::Row::Place)
        {
            rows.push(RowState { row: feature_automation::Row::Place, status: SaveStatus::Saving, why: None });
        }
        let settings =
            Settings::of(service, id, page, self.instant).with_effective_model(service, id, self.model.as_ref());
        let typed = |typed: Option<&String>, saved: &str| typed.cloned().unwrap_or_else(|| saved.to_owned());
        let next_run = match known.open_wish {
            Some(PendingTaskWish::Removing) => self.word(Message::AutomationStopping),
            _ if known.is_paused => self.word(Message::AutomationPaused),
            Some(_) => self.word(Message::AutomationRunUnknown),
            None => self.next_run(known),
        };
        Some(TaskView {
            id: id.clone(),
            name: task.name.clone(),
            is_in_cloud: known.is_in_cloud,
            state,
            schedule: schedule_label(&task.schedule, self.view.zone(), self.locale),
            enabled: Toggle {
                is_on: !is_removing && task.enabled,
                is_busy: is_removing || self.part.waits_for(&Press::Enable(id.clone())),
            },
            is_starting: self.part.waits_for(&Press::Run(id.clone())),
            remark: self.elsewhere(id).or_else(|| self.remark(known)),
            next_run,
            succeeded,
            average: known.average_millis().map(|millis| self.average(millis)),
            tab: page.map(|page| page.tab).unwrap_or_default(),
            runs: self.runs_view(known, page),
            content: ContentView {
                name: typed(page.and_then(|page| page.name.as_ref()), &task.name),
                prompt: typed(page.and_then(|page| page.prompt.as_ref()), &task.prompt),
            },
            settings: settings.view(rows, self.account.is_some(), self.locale),
            run: self.run_sheet(id, &task.name).map(Box::new),
        })
    }

    /// Whose the automation `id` is, when nobody who is signed in now can change it.
    fn elsewhere(&self, id: &AutomationId) -> Option<Remark> {
        let place = self.view.service()?.cloud_place_for(id, self.account.as_ref());
        let error = HostError::from(AutomationError::Domain(place.err()?));
        Some(Remark { tone: Tone::Info, words: status::failure_words(&error, &I18nCatalog::new(self.locale)) })
    }

    /// What keeps an automation from running as it says, or kept its latest run from it.
    fn remark(&self, task: &TaskSummary) -> Option<Remark> {
        let refused = self.view.wakes_refused();
        let (tone, words) = match task.hindrance(refused.is_none())? {
            Hindrance::WaitsForEngine => (Tone::Info, Message::AutomationRunWaits),
            Hindrance::WasLate => (Tone::Info, Message::AutomationRunWaited),
            Hindrance::NotWoken if refused == Some(SystemFailure::NotPermitted) => {
                (Tone::Warning, Message::AutomationWakesRefused)
            }
            Hindrance::NotWoken => (Tone::Warning, Message::AutomationWakesFailed),
            Hindrance::StoppedByCloud(why) => {
                let words = match why {
                    "consecutive_failures" => Message::AutomationCloudFailing,
                    "stuck_job" => Message::AutomationCloudStuck,
                    "execution_grant_missing" | "execution_grant_expired" => Message::AutomationCloudGrant,
                    GONE => Message::AutomationCloudGone,
                    _ => Message::AutomationCloudStopped,
                };
                (Tone::Warning, words)
            }
        };
        Some(Remark { tone, words: words.into() })
    }

    /// `2 分 5 秒`: how long a run takes.
    fn average(&self, millis: i64) -> String {
        let seconds = (millis + 500) / 1000;
        let (hours, minutes, rest) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
        match (hours, minutes, self.locale) {
            (0, 0, Locale::ZhCn) => format!("{rest} 秒"),
            (0, _, Locale::ZhCn) => format!("{minutes} 分 {rest} 秒"),
            (_, _, Locale::ZhCn) => format!("{hours} 小时 {minutes} 分"),
            (0, 0, Locale::EnUs) => format!("{rest} s"),
            (0, _, Locale::EnUs) => format!("{minutes} min {rest} s"),
            (_, _, Locale::EnUs) => format!("{hours} h {minutes} min"),
        }
    }

    /// The table of the runs, read from the ledger while it is on the page, and how many there are of each.
    fn runs_view(&self, task: &TaskSummary, page: Option<&TaskPage>) -> RunsView {
        let counts = task.counts;
        let is_cut = counts.all() > RECENT && !page.is_some_and(|page| page.shows_all);
        let listed = if is_cut { RECENT } else { counts.all() };
        let is_shown = page.is_none_or(|page| page.tab == DetailTab::Runs);
        let runs = if is_shown { self.view.runs_of(&task.id) } else { Vec::new() };
        let parts = [
            (counts.unknown, "，待确认 {} 次", ", {} unconfirmed"),
            (counts.running, "，运行中 {} 次", ", {} running"),
            (counts.waiting, "，等待运行 {} 次", ", {} pending"),
            (counts.skipped, "，已跳过 {} 次", ", {} skipped"),
            (if is_cut { RECENT } else { 0 }, "（列出最近 {} 次）", " (the last {} are listed)"),
        ];
        let mut words = self.said("已结束 {} 次", "{} ended").replace("{}", &counts.ended.to_string());
        for (count, zh, en) in parts.into_iter().filter(|(count, ..)| *count > 0) {
            words.push_str(&self.said(zh, en).replace("{}", &count.to_string()));
        }
        let is_removing = task.open_wish == Some(PendingTaskWish::Removing);
        RunsView {
            rows: runs.into_iter().take(listed).map(|run| self.run_view(run, is_removing)).collect(),
            counts: (counts.all() > 0).then_some(words),
            is_cut,
        }
    }

    /// Whether the user just pressed for the run `id` to end.
    fn is_being_stopped(&self, id: &AutomationRunId) -> bool {
        self.part.waits_for(&Press::Stop(id.clone()))
    }

    fn run_view(&self, run: Ran<'_>, task_is_removing: bool) -> RunView {
        let started = self
            .view
            .zone()
            .map_or_else(|| String::from("—"), |zone| past_label(run.at(), self.now, zone, self.locale));
        let state = run.state();
        let standing = standing(state);
        match run {
            Ran::Here(run) => {
                let is_running = !run.phase.is_terminal();
                let is_stopping = is_running && (run.stop_wanted || self.is_being_stopped(&run.run_id));
                let wait_reason = self
                    .view
                    .service()
                    .and_then(|service| self.view.run_wait_reason(service, run, self.now, self.instant));
                RunView {
                    run: Some(RunRef::Here(run.run_id.clone())),
                    started,
                    standing: if is_stopping {
                        Standing { word: Message::AutomationStopping, ..standing }
                    } else {
                        standing
                    },
                    time: if state == RunState::Running {
                        self.elapsed(run.started_at)
                    } else {
                        run.took_millis().map(clock_text).unwrap_or_default()
                    },
                    result: match wait_reason
                        .as_ref()
                        .map(|reason| wait_label(reason, self.locale))
                        .or_else(|| result_label(run, self.locale))
                    {
                        Some(said) => said,
                        None if is_stopping => {
                            self.said("正在停止，等待原运行确认结束", "Stopping. Waiting for the run to end")
                        }
                        None if state == RunState::Unknown => self.said("结果待确认", "Not confirmed yet"),
                        None if state == RunState::Accepted => self.said("等待运行", "Pending"),
                        None => self.said("正在运行", "Running now"),
                    },
                    cloud_jobs: run.cloud_jobs.iter().rev().map(|job| self.cloud_job(job)).collect(),
                    is_running,
                    has_result: true,
                    has_chat: run.chat().is_some(),
                    fetches: None,
                }
            }
            Ran::InCloud(run) => {
                let is_stopping = task_is_removing && !run.state.is_terminal();
                RunView {
                    run: Some(RunRef::InCloud(run.job.clone())),
                    started,
                    standing: if is_stopping {
                        Standing { word: Message::AutomationStopping, ..standing }
                    } else {
                        standing
                    },
                    time: String::new(),
                    result: if is_stopping { self.said("正在停止", "Stopping") } else { self.cloud_result(run) },
                    cloud_jobs: Vec::new(),
                    is_running: false,
                    has_result: !run.files.is_empty()
                        || run.answer.as_ref().is_some_and(|answer| answer.text.is_some()),
                    has_chat: false,
                    fetches: run.awaits_files.then(|| self.view.is_looking_at_schedules()),
                }
            }
            Ran::Passed(pass) => RunView {
                run: None,
                started,
                standing,
                time: String::new(),
                result: self.passed_over(pass),
                cloud_jobs: Vec::new(),
                is_running: false,
                has_result: false,
                has_chat: false,
                fetches: None,
            },
        }
    }

    /// Why the cloud came and started nothing.
    fn passed_over(&self, pass: &CloudPass) -> String {
        let (zh, en) = match pass.reason.as_str() {
            "skipped_quota" => {
                ("今天的运行次数到上限了，这次跳过了", "Today’s cloud runs are used up, so this one was skipped")
            }
            "skipped_overlap" => {
                ("上一次还没跑完，这次跳过了", "The run before it hadn’t ended, so this one was skipped")
            }
            "skipped_suspended" => ("账户已被停用，这次跳过了", "The account is suspended, so this one was skipped"),
            "breaker_tripped" => {
                ("前几次接连失败，云端停用了这项计划", "The runs before it kept failing, so the cloud switched it off")
            }
            _ if pass.has_failed() => ("云端没能开始这次运行", "The cloud could not start this run"),
            _ => ("云端跳过了这次运行", "The cloud skipped this run"),
        };
        self.said(zh, en)
    }

    /// What became of a run the cloud made by itself: what it says, and the names of its files.
    fn cloud_result(&self, run: &CloudRun) -> String {
        match run.state {
            CloudJobState::Completed => {}
            CloudJobState::Failed => return self.said("没能完成", "It could not be completed"),
            CloudJobState::Cancelled => return self.said("这次运行已停止", "This run was stopped"),
            CloudJobState::Gone => return self.word(Message::CloudTaskGone),
            _ => return self.said("正在运行", "Running now"),
        }
        let is_first = run.answer.as_ref().is_some_and(|answer| answer.text.is_none());
        let files = run.files.iter().skip(usize::from(is_first)).filter(|_| !run.awaits_files);
        let names: Vec<&str> = files.map(|file| file.rsplit('/').next().unwrap_or(file)).collect();
        let names = names.join(if self.locale == Locale::ZhCn { "、" } else { ", " });
        let folder = run.project.as_ref().map_or("—", CanonicalDirectory::as_str);
        let lost = match (run.awaits_files, run.awaits_folder, run.missing, self.locale) {
            (true, true, _, Locale::ZhCn) => format!("打不开项目文件夹「{folder}」，产出文件待存入"),
            (true, true, _, Locale::EnUs) => {
                format!("Project folder “{folder}” cannot be opened right now; waiting to save the files")
            }
            (true, false, ..) => self.said("产出文件没能取回", "The files could not be fetched"),
            (false, _, 0, _) => String::new(),
            (false, _, missing, Locale::ZhCn) => format!("{missing} 个文件没能存入项目"),
            (false, _, missing, Locale::EnUs) => format!("{missing} files could not be saved"),
        };
        let summary = run.answer.as_ref().map(|answer| answer.summary.clone()).unwrap_or_default();
        let parts: Vec<String> = [summary, names, lost].into_iter().filter(|part| !part.is_empty()).collect();
        if parts.is_empty() {
            return self.said("这次运行没有交付文件", "This run made no files");
        }
        parts.join(" · ")
    }

    fn cloud_job(&self, linked: &LinkedCloudJob) -> CloudJobView {
        let name = linked.job.as_str();
        let words = match linked.steps {
            Some(steps) => format!("{name} · {}/{}", steps.completed, steps.total),
            None => name.to_owned(),
        };
        let known = linked.state.is_terminal() || (self.followed)(&linked.job);
        CloudJobView { words, standing: known.then(|| standing(linked.state.into())) }
    }
}

/// `02:14`, or `1:02:14` from an hour on.
pub(super) fn clock_text(millis: i64) -> String {
    let seconds = (millis.max(0) + 500) / 1000;
    let (hours, minutes, rest) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{rest:02}") } else { format!("{minutes:02}:{rest:02}") }
}

/// The dot of a run and its word.
fn standing(state: RunState) -> Standing {
    let (status, word) = match state {
        RunState::Waiting | RunState::Accepted => (Status::Pending, Message::AutomationRunPending),
        RunState::Unknown => (Status::Pending, Message::AutomationRunUnknown),
        RunState::Running => (Status::Running, Message::AutomationRunRunning),
        RunState::Succeeded => (Status::Success, Message::AutomationRunSucceeded),
        RunState::Stopped => (Status::Cancelled, Message::AutomationRunStopped),
        RunState::Skipped => (Status::Warning, Message::AutomationRunSkipped),
        RunState::Failed(Some(RunFailureReason::BlockedByModeration)) => (Status::Error, Message::AutomationRunBlocked),
        RunState::Failed(Some(RunFailureReason::TooLong)) => (Status::Error, Message::AutomationRunTimedOut),
        RunState::Failed(_) => (Status::Error, Message::AutomationRunFailed),
    };
    Standing { status, word }
}

/// What the user hears of a run that ended.
pub fn notice(EndedRun { run, name, .. }: &EndedRun, locale: Locale) -> Notice {
    let target = NotificationTarget::Run { automation: run.automation.clone(), run: run.run_id.clone() };
    Notice {
        id: run.run_id.as_str().to_owned(),
        title: format!("⏱ {name}"),
        body: result_label(run, locale).unwrap_or_default(),
        group: Some(run.automation.as_str().to_owned()),
        sound: true,
        target,
    }
}

/// Why a waiting run waits, in words of the page, from the domain's [`RunWaitReason`].
fn wait_label(reason: &RunWaitReason, locale: Locale) -> String {
    let said = |zh: &str, en: &str| String::from(if locale == Locale::ZhCn { zh } else { en });
    match reason {
        RunWaitReason::ForAccount(Some(_)) => {
            said("等待原账号重新登录后再运行", "Waiting for the account that claimed this run")
        }
        RunWaitReason::ForAccount(None) => {
            said("等待切回未登录状态后再运行", "Waiting to return to the signed-out state")
        }
        RunWaitReason::ForBalance => said("等待核实账户余额", "Waiting to check the account balance"),
        RunWaitReason::BehindAnotherRun => said("等前面的任务结束", "Waiting for the run before it to end"),
        RunWaitReason::ForEngine => said("等改过的设置生效", "Waiting for the changed settings"),
    }
}

/// What became of a run that ended, in words: what it answered, or why it did not.
fn result_label(run: &RunRecord, locale: Locale) -> Option<String> {
    let said = |zh: &str, en: &str| Some(String::from(if locale == Locale::ZhCn { zh } else { en }));
    match &run.phase {
        RunPhase::Queued => said("等前面的任务结束", "Waiting for the run before it to end"),
        RunPhase::WaitsForEngine => said("等改过的设置生效", "Waiting for the changed settings"),
        RunPhase::PendingStage | RunPhase::Staged | RunPhase::Running { .. } => None,
        RunPhase::Succeeded { .. } => run.summary.clone().or_else(|| said("已完成", "Done")),
        RunPhase::Cancelled => said("你停止了这次运行", "You stopped this run"),
        RunPhase::Failed { reason } => match reason {
            RunFailureReason::NotStarted => {
                said("到点时引擎没有启动，这次没有运行", "The engine didn’t start when this was due, so nothing ran")
            }
            RunFailureReason::NotReady => {
                said("到点时引擎没有准备好，这次没有运行", "The engine wasn’t ready when this was due, so nothing ran")
            }
            RunFailureReason::TooLong => said("超过了单次最长运行时间", "It took longer than one run may"),
            RunFailureReason::EngineGone => {
                said("引擎中途退出，这次没有做完", "The engine ended halfway, so this run wasn’t finished")
            }
            RunFailureReason::BlockedByModeration => said("内容未通过安全审核", "The content was blocked"),
            RunFailureReason::UnsandboxedRefused => Some(unsandboxed_note(locale).to_owned()),
            RunFailureReason::EngineRefused
            | RunFailureReason::NotAdmitted
            | RunFailureReason::TurnFailed
            | RunFailureReason::Interrupted
                if run.was_sign_in_unreadable =>
            {
                said(
                    "没能完成：保存的登录信息读不出来，请重新登录",
                    "It could not be completed: the saved sign-in could not be read. Sign in again",
                )
            }
            RunFailureReason::EngineRefused
            | RunFailureReason::NotAdmitted
            | RunFailureReason::TurnFailed
            | RunFailureReason::Interrupted => said("没能完成", "It could not be completed"),
        },
    }
}

/// Why a run without a sandbox did not start, and what to do about it.
const fn unsandboxed_note(locale: Locale) -> &'static str {
    match locale {
        Locale::ZhCn => "自动化任务不能以无沙盒方式运行，这次没有执行。请删除后重新创建这个任务，它会按自动档运行。",
        Locale::EnUs => {
            "Automations can’t run without a sandbox, so this run didn’t start. Remove this task and create it \
             again to run it in the automatic tier."
        }
    }
}

/// `今天 09:00`, `昨天 09:00` or `12-20 09:00`: when `at` was on the clock on the wall.
pub(super) fn past_label(at: UtcTimestamp, now: UtcTimestamp, zone: &LocalZone, locale: Locale) -> String {
    let (then, today) = (zone.local(at), zone.local(now));
    let LocalTime { month, day, hour, minute, .. } = then;
    match (today.day_number() - then.day_number(), locale) {
        (0, Locale::ZhCn) => format!("今天 {hour:02}:{minute:02}"),
        (0, Locale::EnUs) => format!("Today {hour:02}:{minute:02}"),
        (1, Locale::ZhCn) => format!("昨天 {hour:02}:{minute:02}"),
        (1, Locale::EnUs) => format!("Yesterday {hour:02}:{minute:02}"),
        _ => format!("{month:02}-{day:02} {hour:02}:{minute:02}"),
    }
}

/// `今天 18:00`, `明天 09:00`, `周五 18:00` within a week or `12 月 28 日 09:00`: when `at` will be on the clock
/// on the wall.
fn next_label(at: UtcTimestamp, now: UtcTimestamp, zone: &LocalZone, locale: Locale) -> String {
    let (then, today) = (zone.local(at), zone.local(now));
    let LocalTime { month, day, hour, minute, .. } = then;
    let (weekday, english) = WEEKDAYS.get(usize::from(then.weekday)).copied().unwrap_or_default();
    match (then.day_number() - today.day_number(), locale) {
        (0, Locale::ZhCn) => format!("今天 {hour:02}:{minute:02}"),
        (0, Locale::EnUs) => format!("Today {hour:02}:{minute:02}"),
        (1, Locale::ZhCn) => format!("明天 {hour:02}:{minute:02}"),
        (1, Locale::EnUs) => format!("Tomorrow {hour:02}:{minute:02}"),
        (2..7, Locale::ZhCn) => format!("周{weekday} {hour:02}:{minute:02}"),
        (2..7, Locale::EnUs) => format!("{english} {hour:02}:{minute:02}"),
        (_, Locale::ZhCn) => format!("{month} 月 {day} 日 {hour:02}:{minute:02}"),
        (_, Locale::EnUs) => format!("{month}/{day} {hour:02}:{minute:02}"),
    }
}

/// `12 月 28 日 周一 09:00`.
fn upcoming_label(at: UtcTimestamp, zone: &LocalZone, locale: Locale) -> String {
    let LocalTime { month, day, hour, minute, weekday, .. } = zone.local(at);
    let (weekday, english) = WEEKDAYS.get(usize::from(weekday)).copied().unwrap_or_default();
    match locale {
        Locale::ZhCn => format!("{month} 月 {day} 日 周{weekday} {hour:02}:{minute:02}"),
        Locale::EnUs => format!("{english} {month}/{day} {hour:02}:{minute:02}"),
    }
}

/// The days of the week, from Sunday.
const WEEKDAYS: [(&str, &str); 7] =
    [("日", "Sun"), ("一", "Mon"), ("二", "Tue"), ("三", "Wed"), ("四", "Thu"), ("五", "Fri"), ("六", "Sat")];

/// The days a cron expression comes on, in words; `None` for days that have none.
fn days_label(days: &CronDays, chinese: bool) -> Option<String> {
    let said = |zh: &str, en: &str| Some(if chinese { zh.to_owned() } else { en.to_owned() });
    match days {
        CronDays::Every => said("每天", "Every day"),
        CronDays::OfMonth(day) if chinese => Some(format!("每月 {day} 日")),
        CronDays::OfMonth(day) => Some(format!("Every month on day {day}")),
        CronDays::Weekdays(days) => match days[..] {
            [1, 2, 3, 4, 5] => said("工作日", "Weekdays"),
            [0, 6] => said("周末", "Weekends"),
            _ => {
                let names = days.iter().filter_map(|day| WEEKDAYS.get(usize::from(*day)));
                let names: Vec<_> = names.map(|(zh, en)| if chinese { *zh } else { *en }).collect();
                Some(if chinese { format!("每周{}", names.join("/")) } else { format!("Every {}", names.join("/")) })
            }
        },
        CronDays::Other => None,
    }
}

/// A schedule in words. One that has none is `自定义时间`: nobody has to read cron.
fn schedule_label(schedule: &ScheduleSpec, zone: Option<&LocalZone>, locale: Locale) -> String {
    let chinese = locale == Locale::ZhCn;
    match schedule {
        ScheduleSpec::Interval { every_minutes } if every_minutes % 60 == 0 => match (every_minutes / 60, chinese) {
            (hours, true) => format!("每 {hours} 小时"),
            (1, false) => String::from("Every hour"),
            (hours, false) => format!("Every {hours} hours"),
        },
        ScheduleSpec::Interval { every_minutes } if chinese => format!("每 {every_minutes} 分钟"),
        ScheduleSpec::Interval { every_minutes } => format!("Every {every_minutes} min"),
        ScheduleSpec::Cron { expr } => {
            let words = days_label(&expr.days(), chinese).zip(expr.time());
            words.map_or_else(
                || String::from(if chinese { "自定义时间" } else { "Custom" }),
                |(days, (hour, minute))| format!("{days} {hour:02}:{minute:02}"),
            )
        }
        ScheduleSpec::OnceAt { at } => {
            let once = if chinese { "一次性" } else { "Once" };
            match zone {
                Some(zone) => {
                    let LocalTime { month, day, hour, minute, .. } = zone.local(*at);
                    format!("{once} · {month}/{day} {hour:02}:{minute:02}")
                }
                None => once.to_owned(),
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn wait_labels_distinguish_account_balance_engine_and_queue_in_both_locales() {
        let acct = AccountId::new("acct_a").unwrap();
        assert_eq!(
            wait_label(&RunWaitReason::ForAccount(Some(acct.clone())), Locale::ZhCn),
            "等待原账号重新登录后再运行"
        );
        assert_eq!(
            wait_label(&RunWaitReason::ForAccount(Some(acct)), Locale::EnUs),
            "Waiting for the account that claimed this run"
        );
        assert_eq!(wait_label(&RunWaitReason::ForAccount(None), Locale::ZhCn), "等待切回未登录状态后再运行");
        assert_eq!(wait_label(&RunWaitReason::ForBalance, Locale::ZhCn), "等待核实账户余额");
        assert_eq!(wait_label(&RunWaitReason::ForBalance, Locale::EnUs), "Waiting to check the account balance");
        assert_eq!(wait_label(&RunWaitReason::BehindAnotherRun, Locale::ZhCn), "等前面的任务结束");
        assert_eq!(wait_label(&RunWaitReason::ForEngine, Locale::ZhCn), "等改过的设置生效");
    }
}
