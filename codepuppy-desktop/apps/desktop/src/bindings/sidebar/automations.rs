//! The sidebar of the automations: which there are, with what is next for each, and what concerns all of them.

use codepuppy_ui::components::{
    Align, Button, EmptyState, Item, Justify, Segmented, Skeleton, Stack, Status, Switch, Text, TextSize,
};
use feature_automation::{SideList, SideView, TaskFilter, TaskRow, Toggle};

use super::*;

/// Key of the button that begins a new automation, of the one that has all of them rest, and of what narrows
/// the list.
pub const NEW_KEY: &str = "app/new-automation";
pub const PAUSE_KEY: &str = "app/automations-pause";
pub const FILTER_KEY: &str = "app/automations-filter";
/// Key of the switch for starting at login, and of what leads to where the user allows that.
pub const LOGIN_KEY: &str = "app/automations-login";
pub const ALLOW_LOGIN_KEY: &str = "app/automations-login-allow";
const STATE_KEY: &str = "app/automations-state";

/// Key of the row of the automation `id`.
pub fn task_key(id: &AutomationId) -> String {
    format!("app/automation/{}", id.as_str())
}

/// Which automations a segment of the filter lists.
pub(super) static PLACES: [SidebarTarget; 3] = [
    SidebarTarget::Automations(TaskFilter::All),
    SidebarTarget::Automations(TaskFilter::Local),
    SidebarTarget::Automations(TaskFilter::Cloud),
];

/// The automations of `side`, as they are at `now`.
pub fn automations(side: &SideView, now: UtcTimestamp) -> Sidebar {
    let mut sidebar = Sidebar::named(Message::NavAutomations);
    if let SideList::Tasks(tasks) = &side.list
        && tasks.iter().any(|task| task.status == Status::Running)
    {
        sidebar.drawn_in = Some(second_of(now));
    }
    let new = sidebar.to(SidebarTarget::NewAutomation);
    let new = SideButton::new(NEW_KEY, IconName::Plus, says(Message::AutomationNew), new);
    let pause = side.paused.map(|paused| {
        let (icon, label) = if paused.is_on {
            (IconName::Play, Message::AutomationResumeAll)
        } else {
            (IconName::Pause, Message::AutomationPauseAll)
        };
        SideButton::new(PAUSE_KEY, icon, says(label), sidebar.to(SidebarTarget::PauseAutomations(!paused.is_on)))
    });
    sidebar.drawn.buttons = pause.into_iter().chain([new]).collect();
    let places = TaskFilter::ALL.iter().zip(side.counts).map(|(place, count)| Item::new(place.label()).count(count));
    let shown = TaskFilter::ALL.iter().position(|place| *place == side.filter);
    let filter = Segmented::new(FILTER_KEY, Message::AutomationPlaceLabel, places, shown).sm().wide();
    sidebar.drawn.filter = Some(filter.into());
    let state = |title, icon| vec![SidePart::Page(EmptyState::new(STATE_KEY, title).icon(icon).into())];
    sidebar.drawn.parts = match &side.list {
        SideList::Loading => vec![SidePart::Page(Skeleton::new(STATE_KEY).lines(5).into())],
        SideList::Unreadable => state(Message::AutomationUnreadable, IconName::CircleAlert),
        SideList::Tasks(tasks) if tasks.is_empty() => state(Message::AutomationNone, IconName::Clock),
        SideList::Tasks(tasks) => tasks.iter().map(|task| SidePart::Row(row(&mut sidebar, task))).collect(),
    };
    sidebar.drawn.foot = side.login.map(|login| foot(&mut sidebar, login, side.login_waits)).into_iter().collect();
    sidebar
}

/// Whether the application starts when the user logs in.
fn foot(sidebar: &mut Sidebar, login: Toggle, waits: bool) -> SidePart {
    let turn = sidebar.to(SidebarTarget::StartAtLogin(!login.is_on));
    let words = Text::new("app/automations-login-words", Message::AutomationLogin).size(TextSize::Caption).secondary();
    let switch = Switch::bare(LOGIN_KEY, Message::AutomationLogin, login.is_on).busy(login.is_busy).press(turn);
    let row = |key: &'static str| Stack::row(key).align(Align::Center).justify(Justify::Between);
    let mut lines = nodes![row("app/automations-login-row").one_line().children(nodes![words, switch])];
    if waits {
        let allow = sidebar.to(SidebarTarget::AllowLogin);
        let why = Text::new("app/automations-login-waits", Message::AutomationLoginWaits).size(TextSize::Caption);
        let allow = Button::ghost(ALLOW_LOGIN_KEY, Message::AutomationLoginAllow).xs().press(allow);
        lines.push(row("app/automations-login-allow-row").children(nodes![why.muted(), allow]).into());
    }
    SidePart::Page(Stack::column("app/automations-login-foot").gap(4).padding([7, 8, 7, 8]).children(lines).into())
}

fn row(sidebar: &mut Sidebar, task: &TaskRow) -> SideRow {
    let press = sidebar.to(SidebarTarget::Automation(task.id.clone()));
    let cloud = task.is_in_cloud.then(|| SideMark::Sign(IconName::Cloud, says(TaskFilter::Cloud.label())));
    let row = SideRow::new(task_key(&task.id), task.name.clone().into(), press);
    SideRow { detail: Some(task.detail.clone()), end: cloud.into_iter().collect(), ..row }
        .lead(SideMark::Dot(task.status.clone(), task.detail.clone().into()))
        .selected(task.is_shown)
}
