//! Automations binding: projects the automation ledger the host last copied, and what a window does with it,
//! into what the sidebar lists of the automations and into their page. Runs, their staging and their reconciliation belong to the
//! automation host; this binding only words what it reads.

use codepuppy_automation::{
    AutomationService, AutomationTask, CloudJobState, CloudPass, CloudPlace, CloudRun, CronDays, EndedRun, GONE,
    LinkedCloudJob, LocalTime, LocalZone, Plan, Repeat, RunFailureReason, RunPhase, RunRecord, SaidTime, ScheduleSpec,
    TaskOptions, limits, read_schedule, upcoming, upcoming_in_cloud,
};
use codepuppy_contracts::entities::{AccountId, AutomationId, CanonicalDirectory, CloudJobId};
use codepuppy_contracts::models::EngineModelRef;
use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_contracts::system::SystemFailure;
use codepuppy_platform::system::notifications::{Notice, NotificationTarget};
use codepuppy_ui::components::{SaveStatus, Status};
use codepuppy_ui::{I18nCatalog, IconName, Locale, Message, Tone};
use feature_automation::{
    ChoiceView, CloudJobView, ContentView, NewView, PageView, PlanView, Reading, Remark, RowState, RunRef, RunView,
    RunsView, SettingsView, SideList, SideView, Standing, TaskFilter, TaskRow, TaskState, TaskView, Toggle, ViewProps,
};

use super::status;
use crate::application::HostError;
use crate::application::automation::AutomationWindow;
use crate::application::automation::page::{Change, NewTask, Page, Press, Saving, TaskPage};
use crate::application::automation_host::{AutomationError, AutomationView};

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
            in_cloud: service.cloud_place(id).is_some(),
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
                offered: limits.into_iter().map(|limit| span(u32::from(limit), locale)).collect(),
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

/// Everything a schedule offers, in the order `application/automation/page.rs` reads a choice of it by.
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
            offered: repeats.iter().map(repeat).collect(),
            chosen: repeats.iter().position(|offered| *offered == plan.repeat),
        },
        weekday: (plan.repeat == Repeat::Weekly).then(|| ChoiceView {
            offered: Plan::weekdays().iter().map(weekday).collect(),
            chosen: Plan::weekdays().iter().position(|day| *day == plan.weekday),
        }),
        day: (plan.repeat == Repeat::Monthly).then(|| ChoiceView {
            offered: (1..=31).map(|day| if chinese { format!("{day} 日") } else { day.to_string() }).collect(),
            chosen: usize::from(plan.day).checked_sub(1),
        }),
        every: (plan.repeat == Repeat::Interval).then(|| ChoiceView {
            offered: intervals.iter().map(|minutes| span(*minutes, locale)).collect(),
            chosen: intervals.iter().position(|minutes| *minutes == plan.minutes),
        }),
        clock: plan.has_clock().then(|| ChoiceView {
            offered: clocks.iter().map(|(hour, minute)| format!("{hour:02}:{minute:02}")).collect(),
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
        Page::Task(task) => {
            shown.task_view(&task.id).map_or(PageView::Unreadable, |task| PageView::Task(Box::new(task)))
        }
    };
    ViewProps { page }
}

/// The automations as the sidebar lists them, with the one the page shows.
pub fn side(shown: &Shown<'_>) -> SideView {
    let service = shown.view.service();
    let tasks: Vec<(&AutomationTask, bool)> = service
        .into_iter()
        .flat_map(|service| service.tasks().map(|task| (task, service.cloud_place(&task.id).is_some())))
        .collect();
    let on_page = match shown.part.shown(shown.view) {
        Page::Task(task) => Some(&task.id),
        _ => None,
    };
    let filter = shown.part.filter();
    let list = match (service, shown.view.is_read()) {
        (None, _) => SideList::Unreadable,
        (Some(_), false) => SideList::Loading,
        (Some(service), true) => {
            let row = |(task, in_cloud): &(&AutomationTask, bool)| {
                let (status, detail) = shown.row_words(service, &task.id);
                TaskRow {
                    id: task.id.clone(),
                    name: task.name.clone(),
                    detail,
                    status,
                    is_in_cloud: *in_cloud,
                    is_shown: on_page == Some(&task.id),
                }
            };
            SideList::Tasks(tasks.iter().filter(|(_, in_cloud)| filter.has(*in_cloud)).map(row).collect())
        }
    };
    let paused = Toggle {
        is_on: service.is_some_and(AutomationService::paused),
        is_busy: shown.part.waits_for(&Press::PauseAll),
    };
    SideView {
        list,
        paused: (!tasks.is_empty()).then_some(paused),
        filter,
        counts: TaskFilter::ALL.map(|filter| tasks.iter().filter(|(_, in_cloud)| filter.has(*in_cloud)).count()),
        login: shown.login.map(|(is_on, _)| Toggle { is_on, is_busy: shown.part.waits_for(&Press::Login) }),
        login_waits: shown.login.is_some_and(|(_, waits)| waits),
    }
}

/// How many automations failed when they last ran, as the list marks them.
pub fn failed(view: &AutomationView) -> usize {
    let Some(service) = view.service() else { return 0 };
    let has_failed = |task: &&AutomationTask| {
        running(service, &task.id).is_none() && !service.is_paused(&task.id) && has_failed(service, &task.id)
    };
    service.tasks().filter(has_failed).count()
}

/// The run of an automation that has not ended: the one at work before one that waits for its turn.
fn running<'a>(service: &'a AutomationService, id: &AutomationId) -> Option<&'a RunRecord> {
    let runs = service.history(id);
    let last = |of: fn(&RunPhase) -> bool| runs.iter().rev().find(|run| of(&run.phase)).copied();
    last(RunPhase::is_sent).or_else(|| last(RunPhase::is_waiting))
}

/// The runs of an automation, the newest first.
fn runs<'a>(service: &'a AutomationService, id: &AutomationId) -> Vec<LastRun<'a>> {
    let here = service.history(id).into_iter().map(LastRun::Here);
    let in_cloud = service.cloud_history(id).map(LastRun::InCloud);
    let mut runs: Vec<_> = here.chain(in_cloud).chain(service.cloud_passes(id).iter().map(LastRun::Passed)).collect();
    runs.reverse();
    runs.sort_by_key(|run| std::cmp::Reverse(run.at()));
    runs
}

fn has_failed(service: &AutomationService, id: &AutomationId) -> bool {
    runs(service, id).first().is_some_and(|run| run.standing().status == Status::Error)
}

/// What the cloud calls a time it wanted to start a run and could not.
const FAILED_TO_BEGIN: [&str; 2] = ["error", "invalid_envelope"];

/// How the last run of an automation went, wherever it was made.
#[derive(Clone, Copy)]
enum LastRun<'a> {
    Here(&'a RunRecord),
    InCloud(&'a CloudRun),
    /// The cloud came and started none.
    Passed(&'a CloudPass),
}

impl LastRun<'_> {
    const fn at(self) -> UtcTimestamp {
        match self {
            Self::Here(run) => run.started_at,
            Self::InCloud(run) => run.at,
            Self::Passed(pass) => pass.at,
        }
    }

    fn standing(self) -> Standing {
        match self {
            Self::Here(run) => standing(&run.phase),
            Self::InCloud(run) => job_standing(run.state),
            Self::Passed(pass) if FAILED_TO_BEGIN.contains(&pass.reason.as_str()) => {
                job_standing(CloudJobState::Failed)
            }
            Self::Passed(_) => Standing { status: Status::Warning, word: Message::AutomationRunSkipped },
        }
    }

    fn is_skipped(self) -> bool {
        self.standing().status == Status::Warning
    }
}

impl Shown<'_> {
    fn said(&self, zh: &str, en: &str) -> String {
        String::from(if self.locale == Locale::ZhCn { zh } else { en })
    }

    /// `02:14`: how long a run goes on.
    fn elapsed(&self, run: &RunRecord) -> String {
        clock_text(self.now.epoch_millis().saturating_sub(run.started_at.epoch_millis()))
    }

    /// The dot of an automation in the list and the words under its name.
    fn row_words(&self, service: &AutomationService, id: &AutomationId) -> (Status, String) {
        if let Some(run) = running(service, id) {
            return (run_status(run), self.goes_on(run));
        }
        if service.is_paused(id) {
            return (Status::Idle, self.said("已暂停", "Paused"));
        }
        let last = runs(service, id).first().copied();
        let status = last.map_or(Status::Pending, |run| run.standing().status);
        if let Some(run) = last.filter(|_| status == Status::Error) {
            let LocalTime { month, day, .. } = self.view.zone().local(run.at());
            let words = self.said("上次失败", "Last run failed");
            return (status, format!("{words} · {month:02}-{day:02}"));
        }
        (status, self.next_run(id))
    }

    /// What a run does that has not ended: `运行中 · 02:14`, or it has yet to begin.
    fn goes_on(&self, run: &RunRecord) -> String {
        if run.phase.is_waiting() {
            return self.said("等待运行", "Pending");
        }
        format!("{} · {}", self.said("运行中", "Running"), self.elapsed(run))
    }

    /// When the automation runs next.
    fn next_run(&self, id: &AutomationId) -> String {
        let service = self.view.service();
        let place = service.and_then(|service| service.cloud_place(id));
        let due = match place {
            // Only its own account hears when it comes after that.
            Some(place) => place.next_due.filter(|due| place.enabled && *due > self.now),
            None => service.and_then(|service| service.task(id)).and_then(|task| task.next_due),
        };
        due.map_or_else(|| String::from("—"), |due| next_label(due, self.now, self.view.zone(), self.locale))
    }

    fn new_view(&self) -> NewView {
        let fresh = NewTask::default();
        let new = self.part.new_automation().unwrap_or(&fresh);
        let schedule = new.plan.schedule();
        let words = schedule.as_ref().map(|schedule| schedule_label(schedule, self.view.zone(), self.locale));
        let templates: Vec<_> = templates(self.locale).collect();
        let settings = Settings {
            plan: new.plan.clone(),
            in_cloud: new.in_cloud,
            project: new.project.as_ref().or(self.folder).cloned(),
            notify: new.notify,
            max_minutes: TaskOptions::default().max_minutes,
            model: self.model.clone(),
        };
        let upcoming = schedule.as_ref().map(|schedule| match new.in_cloud {
            true => upcoming_in_cloud(schedule, self.now, self.view.zone(), UPCOMING),
            false => upcoming(schedule, self.now, self.view.zone(), UPCOMING),
        });
        let upcoming = upcoming.unwrap_or_default();
        NewView {
            sentence: new.sentence.clone(),
            reading: self.reading(new, words),
            template: templates.iter().position(|template| template.sentence == new.sentence),
            templates: templates.into_iter().map(|template| (template.name, template.icon)).collect(),
            settings: SettingsView { limit: None, ..settings.view(Vec::new(), self.account.is_some(), self.locale) },
            upcoming: upcoming.into_iter().map(|at| upcoming_label(at, self.view.zone(), self.locale)).collect(),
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

    fn task_view(&self, id: &AutomationId) -> Option<TaskView> {
        let service = self.view.service()?;
        let task = service.task(id)?;
        let page = self.part.page(id);
        let place = service.cloud_place(id);
        let is_paused = service.is_paused(id);
        let state = match running(service, id) {
            Some(run) => TaskState::Running {
                run: run.run_id.clone(),
                status: run_status(run),
                words: self.goes_on(run).replace(" · ", " "),
                is_stopping: self.is_stopping(run),
            },
            None if is_paused => TaskState::Paused,
            None => TaskState::Waiting,
        };
        let runs = runs(service, id);
        let ended = runs.iter().filter(|run| is_over(**run)).count();
        let succeeded = runs.iter().filter(|run| run.standing().status == Status::Success).count();
        let succeeded = match (ended, runs.is_empty()) {
            (0, true) => None,
            (0, false) => Some(self.said("尚无已结束记录", "None has ended yet")),
            _ => Some(format!("{succeeded} / {ended}")),
        };
        let rows = page.into_iter().flat_map(|page| page.rows(self.instant)).map(|(row, edit)| RowState {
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
        });
        let settings = Settings::of(service, id, page, self.instant);
        let typed = |typed: Option<&String>, saved: &str| typed.cloned().unwrap_or_else(|| saved.to_owned());
        Some(TaskView {
            id: id.clone(),
            name: task.name.clone(),
            is_in_cloud: place.is_some(),
            state,
            schedule: schedule_label(&task.schedule, self.view.zone(), self.locale),
            enabled: Toggle { is_on: task.enabled, is_busy: self.part.waits_for(&Press::Enable(id.clone())) },
            is_starting: self.part.waits_for(&Press::Run(id.clone())),
            remark: self
                .elsewhere(id)
                .or_else(|| if is_paused { None } else { self.remark(place, runs.first().copied()) }),
            next_run: if is_paused { self.said("已暂停", "Paused") } else { self.next_run(id) },
            succeeded,
            average: self.average(&runs),
            tab: page.map(|page| page.tab).unwrap_or_default(),
            runs: self.runs_view(&runs, page.is_some_and(|page| page.shows_all)),
            content: ContentView {
                name: typed(page.and_then(|page| page.name.as_ref()), &task.name),
                prompt: typed(page.and_then(|page| page.prompt.as_ref()), &task.prompt),
            },
            settings: settings.view(rows.collect(), self.account.is_some(), self.locale),
        })
    }

    /// Whose the automation `id` is, when nobody who is signed in now can change it.
    fn elsewhere(&self, id: &AutomationId) -> Option<Remark> {
        let place = self.view.service()?.cloud_place_for(id, self.account.as_ref());
        let error = HostError::from(AutomationError::Domain(place.err()?));
        Some(Remark { tone: Tone::Info, words: status::failure_words(&error, &I18nCatalog::new(self.locale)) })
    }

    /// What keeps an automation from running as it says, or kept its `last` run from it.
    fn remark(&self, place: Option<&CloudPlace>, last: Option<LastRun<'_>>) -> Option<Remark> {
        let info = |words: Message| Remark { tone: Tone::Info, words: words.into() };
        let last = last.and_then(|run| if let LastRun::Here(run) = run { Some(run) } else { None });
        if last.is_some_and(|run| run.phase == RunPhase::WaitsForEngine) {
            return Some(info(Message::AutomationRunWaits));
        }
        let hindrance = match place {
            Some(place) => place.stopped_by.as_deref().map(|why| match why {
                "consecutive_failures" => Message::AutomationCloudFailing,
                "stuck_job" => Message::AutomationCloudStuck,
                "execution_grant_missing" | "execution_grant_expired" => Message::AutomationCloudGrant,
                GONE => Message::AutomationCloudGone,
                _ => Message::AutomationCloudStopped,
            }),
            None => self.view.wakes_refused().map(|why| match why {
                SystemFailure::NotPermitted => Message::AutomationWakesRefused,
                _ => Message::AutomationWakesFailed,
            }),
        };
        let was_late = last.is_some_and(|run| run.waited_for_engine && run.was_sent);
        hindrance
            .map(|words| Remark { tone: Tone::Warning, words: words.into() })
            .or_else(|| was_late.then(|| info(Message::AutomationRunWaited)))
    }

    /// How long a run takes that succeeds, as far as that is known.
    fn average(&self, runs: &[LastRun<'_>]) -> Option<String> {
        let times: Vec<i64> = runs
            .iter()
            .filter_map(|run| match run {
                LastRun::Here(run) if matches!(run.phase, RunPhase::Succeeded { .. }) => duration(run),
                _ => None,
            })
            .collect();
        let count = i64::try_from(times.len()).ok().filter(|count| *count > 0)?;
        let seconds = (times.iter().sum::<i64>() / count + 500) / 1000;
        let (hours, minutes, rest) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
        Some(match (hours, minutes, self.locale) {
            (0, 0, Locale::ZhCn) => format!("{rest} 秒"),
            (0, _, Locale::ZhCn) => format!("{minutes} 分 {rest} 秒"),
            (_, _, Locale::ZhCn) => format!("{hours} 小时 {minutes} 分"),
            (0, 0, Locale::EnUs) => format!("{rest} s"),
            (0, _, Locale::EnUs) => format!("{minutes} min {rest} s"),
            (_, _, Locale::EnUs) => format!("{hours} h {minutes} min"),
        })
    }

    fn runs_view(&self, runs: &[LastRun<'_>], shows_all: bool) -> RunsView {
        let ended = runs.iter().filter(|run| is_over(**run)).count();
        let waiting = runs.iter().filter(|run| is_waiting(**run)).count();
        let skipped = runs.iter().filter(|run| run.is_skipped()).count();
        let open = runs.len() - ended - waiting - skipped;
        let is_cut = !shows_all && runs.len() > RECENT;
        let mut counts = match self.locale {
            Locale::ZhCn => format!("已结束 {ended} 次"),
            Locale::EnUs => format!("{ended} ended"),
        };
        if open > 0 {
            counts.push_str(&match self.locale {
                Locale::ZhCn => format!("，运行中 {open} 次"),
                Locale::EnUs => format!(", {open} running"),
            });
        }
        if waiting > 0 {
            counts.push_str(&match self.locale {
                Locale::ZhCn => format!("，等待运行 {waiting} 次"),
                Locale::EnUs => format!(", {waiting} pending"),
            });
        }
        if skipped > 0 {
            counts.push_str(&match self.locale {
                Locale::ZhCn => format!("，已跳过 {skipped} 次"),
                Locale::EnUs => format!(", {skipped} skipped"),
            });
        }
        if is_cut {
            counts.push_str(&match self.locale {
                Locale::ZhCn => format!("（列出最近 {RECENT} 次）"),
                Locale::EnUs => format!(" (the last {RECENT} are listed)"),
            });
        }
        let listed = if is_cut { RECENT } else { runs.len() };
        RunsView {
            rows: runs.iter().take(listed).map(|run| self.run_view(*run)).collect(),
            counts: (!runs.is_empty()).then_some(counts),
            is_cut,
        }
    }

    fn is_stopping(&self, run: &RunRecord) -> bool {
        let is_wanted = run.stop_wanted || self.part.waits_for(&Press::Stop(run.run_id.clone()));
        is_wanted && !run.phase.is_terminal()
    }

    fn run_view(&self, run: LastRun<'_>) -> RunView {
        let started = past_label(run.at(), self.now, self.view.zone(), self.locale);
        let standing = run.standing();
        match run {
            LastRun::Here(run) => {
                let is_running = !run.phase.is_terminal();
                let is_stopping = self.is_stopping(run);
                let service = self.view.service();
                let has_project = service.is_some_and(|service| service.workspace_directory(&run.automation).is_some());
                RunView {
                    run: Some(RunRef::Here(run.run_id.clone())),
                    started,
                    standing: if is_stopping {
                        Standing { word: Message::AutomationStopping, ..standing }
                    } else {
                        standing
                    },
                    time: if run.phase.is_sent() {
                        self.elapsed(run)
                    } else {
                        duration(run).map(clock_text).unwrap_or_default()
                    },
                    result: match result_label(run, self.locale) {
                        Some(said) => said,
                        None if is_stopping => {
                            self.said("正在停止，等待原运行确认结束", "Stopping. Waiting for the run to end")
                        }
                        None => self.said("正在运行", "Running now"),
                    },
                    cloud_jobs: run.cloud_jobs.iter().rev().map(|job| self.cloud_job(job)).collect(),
                    is_running,
                    has_result: matches!(run.phase, RunPhase::Succeeded { .. }),
                    has_chat: !is_running && has_project && was_admitted(run),
                    fetches: None,
                }
            }
            LastRun::InCloud(run) => RunView {
                run: Some(RunRef::InCloud(run.job.clone())),
                started,
                standing,
                time: String::new(),
                result: self.cloud_result(run),
                cloud_jobs: Vec::new(),
                is_running: false,
                has_result: !run.files.is_empty() || run.answer.as_ref().is_some_and(|answer| answer.text.is_some()),
                has_chat: false,
                fetches: run.awaits_files.then(|| self.view.is_looking_at_schedules()),
            },
            LastRun::Passed(pass) => RunView {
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
            reason if FAILED_TO_BEGIN.contains(&reason) => {
                ("云端没能开始这次运行", "The cloud could not start this run")
            }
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
            _ => return self.said("正在运行", "Running now"),
        }
        let is_first = run.answer.as_ref().is_some_and(|answer| answer.text.is_none());
        let files = run.files.iter().skip(usize::from(is_first)).filter(|_| !run.awaits_files);
        let names: Vec<&str> = files.map(|file| file.rsplit('/').next().unwrap_or(file)).collect();
        let names = names.join(if self.locale == Locale::ZhCn { "、" } else { ", " });
        let lost = match (run.awaits_files, run.missing, self.locale) {
            (true, ..) => self.said("产出文件没能取回", "The files could not be fetched"),
            (_, 0, _) => String::new(),
            (_, missing, Locale::ZhCn) => format!("{missing} 个文件没能存入项目"),
            (_, missing, Locale::EnUs) => format!("{missing} files could not be saved"),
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
        CloudJobView { words, standing: known.then(|| job_standing(linked.state)) }
    }
}

/// Whether nobody was asked to begin it yet.
fn is_waiting(run: LastRun<'_>) -> bool {
    matches!(run, LastRun::Here(run) if run.phase.is_waiting())
}

fn is_over(run: LastRun<'_>) -> bool {
    match run {
        LastRun::Here(run) => run.phase.is_terminal(),
        LastRun::InCloud(run) => run.state.is_terminal(),
        LastRun::Passed(_) => !run.is_skipped(),
    }
}

/// How long a run took, in milliseconds.
fn duration(run: &RunRecord) -> Option<i64> {
    let took = run.updated_at.epoch_millis().saturating_sub(run.started_at.epoch_millis());
    (run.phase.is_terminal() && was_admitted(run) && took >= 0).then_some(took)
}

/// `02:14`, or `1:02:14` from an hour on.
fn clock_text(millis: i64) -> String {
    let seconds = (millis.max(0) + 500) / 1000;
    let (hours, minutes, rest) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{rest:02}") } else { format!("{minutes:02}:{rest:02}") }
}

/// Whether the engine had what the run was told, so there is a chat of it.
const fn was_admitted(run: &RunRecord) -> bool {
    use RunFailureReason::{EngineRefused, NotAdmitted};
    run.was_sent && !matches!(run.phase, RunPhase::Failed { reason: EngineRefused | NotAdmitted })
}

/// The dot of a run that has not ended.
fn run_status(run: &RunRecord) -> Status {
    standing(&run.phase).status
}

const fn standing(phase: &RunPhase) -> Standing {
    let (status, word) = match phase {
        RunPhase::Queued | RunPhase::WaitsForEngine => (Status::Pending, Message::AutomationRunPending),
        RunPhase::PendingStage | RunPhase::Staged => (Status::Running, Message::AutomationRunPending),
        RunPhase::Running { .. } => (Status::Running, Message::AutomationRunRunning),
        RunPhase::Succeeded { .. } => (Status::Success, Message::AutomationRunSucceeded),
        RunPhase::Cancelled => (Status::Cancelled, Message::AutomationRunStopped),
        RunPhase::Failed { reason: RunFailureReason::BlockedByModeration } => {
            (Status::Error, Message::AutomationRunBlocked)
        }
        RunPhase::Failed { reason: RunFailureReason::TooLong } => (Status::Error, Message::AutomationRunTimedOut),
        RunPhase::Failed { .. } => (Status::Error, Message::AutomationRunFailed),
    };
    Standing { status, word }
}

const fn job_standing(state: CloudJobState) -> Standing {
    let (status, word) = match state {
        CloudJobState::Queued => (Status::Pending, Message::AutomationRunPending),
        CloudJobState::Running | CloudJobState::Blocked | CloudJobState::Cancelling => {
            (Status::Running, Message::AutomationRunRunning)
        }
        CloudJobState::Completed => (Status::Success, Message::AutomationRunSucceeded),
        CloudJobState::Failed => (Status::Error, Message::AutomationRunFailed),
        CloudJobState::Cancelled => (Status::Cancelled, Message::AutomationRunStopped),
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

/// What became of a run that ended, in words: what it answered, or why it did not.
fn result_label(run: &RunRecord, locale: Locale) -> Option<String> {
    let said = |zh: &str, en: &str| Some(String::from(if locale == Locale::ZhCn { zh } else { en }));
    match &run.phase {
        RunPhase::Queued => said("等前面的任务结束", "Waiting for the run before it to end"),
        RunPhase::WaitsForEngine => said("等新的文件夹权限生效", "Waiting for the new folder permissions"),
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
fn past_label(at: UtcTimestamp, now: UtcTimestamp, zone: &LocalZone, locale: Locale) -> String {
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
fn schedule_label(schedule: &ScheduleSpec, zone: &LocalZone, locale: Locale) -> String {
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
            let LocalTime { month, day, hour, minute, .. } = zone.local(*at);
            let once = if chinese { "一次性" } else { "Once" };
            format!("{once} · {month}/{day} {hour:02}:{minute:02}")
        }
    }
}
