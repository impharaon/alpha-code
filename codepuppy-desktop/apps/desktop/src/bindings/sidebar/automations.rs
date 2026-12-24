//! The sidebar of the automations: which there are, with what is next for each.

use codepuppy_ui::components::{EmptyState, Item, Segmented, Skeleton, Status};
use feature_automation::{SideList, SideView, TaskFilter, TaskRow};

use super::*;

/// Key of the button that begins a new automation, and of what narrows the list.
pub const NEW_KEY: &str = "app/new-automation";
pub const FILTER_KEY: &str = "app/automations-filter";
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
    sidebar.drawn.buttons = vec![SideButton::new(NEW_KEY, IconName::Plus, says(Message::AutomationNew), new)];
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
    sidebar
}

fn row(sidebar: &mut Sidebar, task: &TaskRow) -> SideRow {
    let press = sidebar.to(SidebarTarget::Automation(task.id.clone()));
    let cloud = task.is_in_cloud.then(|| SideMark::Sign(IconName::Cloud, says(TaskFilter::Cloud.label())));
    let row = SideRow::new(task_key(&task.id), task.name.clone().into(), press);
    SideRow { detail: Some(task.detail.clone()), end: cloud.into_iter().collect(), ..row }
        .lead(SideMark::Dot(task.status.clone(), task.detail.clone().into()))
        .selected(task.is_shown)
}
