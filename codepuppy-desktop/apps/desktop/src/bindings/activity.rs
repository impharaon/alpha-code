//! What goes on where the user does not look: the tasks in the cloud and the parts of the application that are fetched,
//! in the words of the released client (`renderer/features/activity/ActivityPill.tsx`, `main/activity-ipc.ts`). The title
//! bar says how many there are and has them one press away, with the way back to the chat that began one.

use codepuppy_cloud::activity::Standing;
use codepuppy_cloud::{Delivery, RunActivity, RunPhase};
use codepuppy_contracts::entities::{CanonicalDirectory, CloudJobId, SessionId};
use codepuppy_settings::runtimes::{RuntimeId, RuntimeState, RuntimeStatus};
use codepuppy_ui::components::{
    Align, Badge, BadgeLook, Divider, Glyph, IconButton, LogoSize, Meter, Place as PopupPlace, Popover, Pressable,
    Stack, Status, StatusMark, Text, TextSize,
};
use codepuppy_ui::{I18nCatalog, IconName, Message, Node, UiIntent};

use super::cloud_task::{disk_words, kind_name, tool_name};
use super::components::component_id;
use super::dialog::size_text;

/// Key of what the title bar says of them.
pub const ACTIVITY_KEY: &str = "app/activity";
const LIST_KEY: &str = "app/activity-list";
const OPEN: &str = "app/activity-open";
const STOP: &str = "app/activity-stop";

/// Something that goes on, or ended a short while ago.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activity {
    key: String,
    name: Message,
    is_cloud: bool,
    status: Status,
    is_over: bool,
    /// Since when it goes on, in milliseconds since the epoch.
    since: Option<i64>,
    /// How many bytes of how many are here.
    fetched: Option<(u64, u64)>,
    /// What came in its way.
    trouble: Option<Message>,
    /// The chat that began it, with the folder it is in.
    pub chat: Option<(CanonicalDirectory, SessionId)>,
    pub folder: Option<CanonicalDirectory>,
    pub stop: Option<ActivityStop>,
}

/// What a press on the cross of one ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActivityStop {
    Task(CloudJobId),
    Component(RuntimeId),
}

/// A press in the list, on the one at its index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityPress {
    Open(usize),
    Stop(usize),
}

pub fn press(intent: UiIntent) -> Option<ActivityPress> {
    match intent {
        UiIntent::Choose { listbox: OPEN, index } => Some(ActivityPress::Open(index)),
        UiIntent::Choose { listbox: STOP, index } => Some(ActivityPress::Stop(index)),
        _ => None,
    }
}

/// Why the run came to nothing, or what is in its way (`cloudRunError`).
fn trouble(run: &RunActivity, standing: Standing) -> Option<Message> {
    match (run.delivery, run.phase) {
        (Some(Delivery::LocalBlocked(failure)), _) => return Some(disk_words(failure)),
        (Some(Delivery::Failed), _) => return Some(Message::ActivityNotFetched),
        (Some(Delivery::Retrying), _) => return Some(Message::ActivityFetchAgain),
        (Some(Delivery::Gone), _) => return Some(Message::CloudTaskGone),
        (_, RunPhase::NotReceived) => return Some(Message::ActivityNotBegun),
        _ => {}
    }
    (standing == Standing::Failed).then_some(match run.failure.as_deref() {
        Some("not-authenticated" | "unauthorized") => Message::ActivitySignIn,
        Some("account_allowance_exhausted") => Message::ActivityAllowance,
        Some("account_wallet_insufficient") => Message::ActivityWallet,
        Some("account_suspended") => Message::ActivitySuspended,
        Some("pipeline_kind_retired") => Message::ActivityRetired,
        Some("dispatch_dead") => Message::ActivityNotBegun,
        _ => Message::ActivityNotDone,
    })
}

impl Activity {
    /// The task `run`; `is_asked`: the cloud was told to stop it.
    pub fn task(run: &RunActivity, standing: Standing, is_asked: bool) -> Activity {
        let order = run.order.as_ref();
        let name =
            if run.order.is_some() { kind_name(run.kind.as_deref()) } else { tool_name(run.tool, run.kind.as_deref()) };
        let status = match standing {
            Standing::Waiting => Status::Pending,
            Standing::Running | Standing::Blocked if is_asked => Status::Pending,
            Standing::Running => Status::Running,
            Standing::Blocked => Status::Warning,
            Standing::Done => Status::Success,
            Standing::Failed => Status::Error,
            Standing::Cancelled => Status::Cancelled,
        };
        let job = run.job.clone().filter(|_| run.may_be_stopped() && !is_asked);
        Activity {
            key: run.request_id.as_str().to_owned(),
            name,
            is_cloud: true,
            status,
            is_over: standing.is_over(),
            since: (!standing.is_over()).then(|| run.created_at.epoch_millis()),
            fetched: None,
            trouble: trouble(run, standing),
            chat: order.and_then(|order| Some((order.folder.clone(), order.session.clone()?))),
            folder: order.map(|order| order.folder.clone()),
            stop: job.map(ActivityStop::Task),
        }
    }

    pub const fn is_over(&self) -> bool {
        self.is_over
    }

    /// The part `status` of the application, while it is fetched.
    pub fn component(status: &RuntimeStatus) -> Option<Activity> {
        let RuntimeState::Fetching(received) = status.state else { return None };
        let name = component_id(status.id).name();
        Some(Activity {
            key: format!("component-{:?}", status.id),
            name,
            is_cloud: false,
            status: Status::Running,
            is_over: false,
            since: None,
            fetched: Some((received, status.bytes)),
            trouble: None,
            chat: None,
            folder: None,
            stop: Some(ActivityStop::Component(status.id)),
        })
    }
}

/// How many of `activity` go on, in the title bar, and behind it each of them; `called` is what the folder of each is
/// called.
pub fn title_bar(activity: &[Activity], called: &[Option<String>], catalog: &I18nCatalog) -> Option<Node> {
    if activity.is_empty() {
        return None;
    }
    let goes_on = activity.iter().filter(|one| !one.is_over).count();
    let (words, icon) = match goes_on {
        0 => (catalog.text(Message::ActivityEnded).to_owned(), IconName::CircleCheck),
        count => (catalog.filled(Message::ActivityGoesOn, &count.to_string()), IconName::Loader),
    };
    let fetched = activity.iter().filter_map(|one| one.fetched);
    let (here, whole) = fetched.fold((0, 0), |(here, whole), (received, bytes)| (here + received, whole + bytes));
    let ring = (whole > 0).then(|| Meter::new("app/activity-ring", Message::ActivityTitle, here, whole).ring().plain());
    let badge = Badge::new("app/activity-count", words.clone()).control();
    let badge = if ring.is_none() { badge.icon(icon) } else { badge };
    let mark = ring.map(Node::from).into_iter().chain([badge.into()]).collect();
    let open = Pressable::new(ACTIVITY_KEY, format!("{}: {words}", catalog.text(Message::ActivityTitle)), mark);
    let mut rows: Vec<Node> = Vec::new();
    for (index, one) in activity.iter().enumerate() {
        if one.is_over && index == goes_on {
            let head = Text::new("app/activity-ended", Message::ActivityEnded).size(TextSize::Caption).muted();
            rows.push(head.into());
        } else if index > 0 {
            rows.push(Divider::new(format!("{LIST_KEY}/{}-line", one.key)).into());
        }
        rows.push(listed(index, one, called.get(index).cloned().flatten(), catalog));
    }
    let list = Popover::new(open.corner(12).padding([0; 4])).title(Message::ActivityTitle).place(PopupPlace::BottomEnd);
    Some(list.children(vec![Stack::column(LIST_KEY).gap(4).children(rows).into()]).into())
}

fn listed(index: usize, one: &Activity, folder: Option<String>, catalog: &I18nCatalog) -> Node {
    let key = |part: &str| format!("{LIST_KEY}/{}{part}", one.key);
    let icon = if one.is_cloud { IconName::Cloud } else { IconName::Package };
    let title = Text::new(key("-title"), one.name).one_line().into();
    let cloud = one.is_cloud.then(|| Badge::new(key("-cloud"), Message::ActivityCloud).look(BadgeLook::Outline).into());
    let head = Stack::row(key("-head")).gap(6).one_line().children([title].into_iter().chain(cloud).collect());
    let status = StatusMark::new(key("-status"), one.status.clone()).since(one.since);
    let is_timed = one.status == Status::Running && one.since.is_some();
    let status = if is_timed { status.label(Message::ActivityFor) } else { status };
    let fetched = one.fetched.map(|(here, whole)| format!("{} / {}", size_text(here), size_text(whole)));
    let trouble = one.trouble.map(|trouble| catalog.text(trouble).to_owned());
    let facts: Vec<String> = folder.into_iter().chain(fetched).chain(trouble).collect();
    let facts = (!facts.is_empty())
        .then(|| Text::new(key("-facts"), facts.join(" · ")).size(TextSize::Caption).muted().digits().into());
    let bar = one.fetched.map(|(here, whole)| Meter::new(key("-bar"), one.name, here, whole).track().plain().into());
    let words = [Node::from(head), status.into()].into_iter().chain(facts).chain(bar).collect();
    let words = Stack::column(key("-words")).gap(2).grow().children(words).into();
    let open = one.chat.is_some().then(|| {
        let open = IconButton::new(key("-open"), IconName::ArrowUpRight, Message::ActivityOpen).sm();
        open.press(UiIntent::Choose { listbox: OPEN, index }).closes(ACTIVITY_KEY).into()
    });
    let stop = one.stop.is_some().then(|| {
        let label = catalog.filled(Message::ActivityStop, catalog.text(one.name));
        IconButton::new(key("-stop"), IconName::X, label).sm().press(UiIntent::Choose { listbox: STOP, index }).into()
    });
    let mark = Glyph::new(key("-mark"), icon).framed(LogoSize::Small).quiet().into();
    let row = Stack::row(key("")).gap(8).align(Align::Start).one_line().padding([6, 0, 6, 4]);
    row.children([mark, words].into_iter().chain(open).chain(stop).collect()).into()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_cloud::{FirstPartyCloudTool, JobPhase, TaskOrder};
    use codepuppy_contracts::entities::{AccountId, RequestId};
    use codepuppy_contracts::primitives::UtcTimestamp;
    use codepuppy_ui::Locale;
    use codepuppy_ui::components::Trigger;

    use super::*;

    fn run(id: &str, phase: JobPhase) -> RunActivity {
        let folder = CanonicalDirectory::new("/work/alpha").unwrap();
        let session = Some(SessionId::new("ses_1").unwrap());
        RunActivity {
            request_id: RequestId::new(id).unwrap(),
            account: AccountId::new("a").unwrap(),
            tool: FirstPartyCloudTool::Dispatch,
            job: Some(CloudJobId::new("job_1").unwrap()),
            phase: RunPhase::Job(phase),
            kind: Some(String::from("research")),
            created_at: UtcTimestamp::from_epoch_millis(0),
            order: Some(TaskOrder { kind: None, folder, session, run: None }),
            request_body: None,
            failure: None,
            ended_at: None,
            delivery: None,
            answer: None,
            saved_files: Vec::new(),
            is_stopping: false,
        }
    }

    fn of(run: &RunActivity) -> Activity {
        Activity::task(run, run.standing(), false)
    }

    /// The words of `CLOUD_JOB_ERROR` and `cloudRunError`.
    #[test]
    fn a_task_that_came_to_nothing_says_why_as_in_the_released_client() {
        let catalog = I18nCatalog::new(Locale::ZhCn);
        let says = |run: &RunActivity| of(run).trouble.map(|trouble| catalog.text(trouble));
        for (code, words) in [
            (None, "任务没有完成"),
            (Some("no_such_code"), "任务没有完成"),
            (Some("unauthorized"), "需要重新登录"),
            (Some("account_allowance_exhausted"), "会员额度已用完"),
            (Some("account_wallet_insufficient"), "钱包余额不够"),
            (Some("account_suspended"), "账户已被停用"),
            (Some("pipeline_kind_retired"), "这项云端功能已停用"),
            (Some("dispatch_dead"), "任务没能开始"),
        ] {
            let failed = RunActivity { failure: code.map(str::to_owned), ..run("a", JobPhase::Failed) };
            assert_eq!(says(&failed), Some(words), "{code:?}");
        }
        for (delivery, words) in [
            (Delivery::Failed, Some("结果没能取回本机")),
            (Delivery::Retrying, Some("取回结果没成功，正在重试")),
            (Delivery::Fetching, None),
            (Delivery::Saved, None),
        ] {
            let ended = RunActivity { delivery: Some(delivery), ..run("a", JobPhase::Completed) };
            assert_eq!(says(&ended), words, "{delivery:?}");
        }
        assert_eq!(says(&run("a", JobPhase::Cancelled)), None);
    }

    #[test]
    fn the_title_bar_counts_what_goes_on_and_has_each_behind_one_button() {
        let catalog = I18nCatalog::new(Locale::ZhCn);
        assert_eq!(title_bar(&[], &[], &catalog), None);
        let fetched = RuntimeStatus {
            id: RuntimeId::Speech,
            state: RuntimeState::Fetching(3 << 20),
            version: String::new(),
            bytes: 12 << 20,
        };
        let activity =
            [Activity::component(&fetched).unwrap(), of(&run("b", JobPhase::Running)), of(&run("c", JobPhase::Failed))];
        let bar = title_bar(&activity, &[None, Some(String::from("alpha")), None], &catalog).unwrap();
        bar.validate().unwrap();
        assert_eq!(catalog.missing_keys(&bar), Vec::<&str>::new());
        let button = |bar: &Node| {
            let popover = <&Popover>::try_from(bar).unwrap();
            let Trigger::Pressable(button) = &popover.trigger else { panic!("{popover:?}") };
            let count = button.children.iter().find_map(|node| node.component::<Badge>("app/activity-count")).unwrap();
            let ring = button.children.iter().find_map(|node| node.component::<Meter>("app/activity-ring"));
            (count.label.clone(), ring.map(|ring| (ring.used, ring.total)))
        };
        assert_eq!(button(&bar), ("2 项进行中".to_owned().into(), Some((3 << 20, 12 << 20))));
        let presses =
            |key: &str| bar.component::<IconButton>(&format!("{LIST_KEY}/{key}")).and_then(|button| button.press);
        assert_eq!(presses("b-open").and_then(press), Some(ActivityPress::Open(1)));
        assert_eq!(presses("b-stop").and_then(press), Some(ActivityPress::Stop(1)));
        assert_eq!(presses("component-Speech-stop").and_then(press), Some(ActivityPress::Stop(0)));
        assert!(presses("component-Speech-open").is_none() && presses("c-stop").is_none());
        assert_eq!(press(UiIntent::Command("app.update.install")), None);
        let over = title_bar(&activity[2..], &[None], &catalog).unwrap();
        assert_eq!(button(&over), ("最近完成".to_owned().into(), None));
    }
}
