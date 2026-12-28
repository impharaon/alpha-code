//! The rows of the settings: when an automation runs, where, in which project and what happens at its end.
//! The page of a new one and that of one there is have the same.

use codepuppy_contracts::entities::AutomationId;
use codepuppy_ui::components::{Button, Item, SaveStatus, Segmented, Select, SettingRow, Stack, Switch};
use codepuppy_ui::{ChoiceLabel, IconName, Message, Node, UiIntent, nodes};

use crate::{ChoiceView, FeatureAction, Setting};

const REPEAT: &str = "automation/repeat";
const WEEKDAY: &str = "automation/weekday";
const DAY: &str = "automation/month-day";
const EVERY: &str = "automation/every";
const CLOCK: &str = "automation/clock";
const PLACE: &str = "automation/place";
const PROJECT: &str = "automation/project";
const NOTIFY: &str = "automation/notify";
const LIMIT: &str = "automation/limit";
const SIGN_IN: &str = "automation/sign-in";
const AGAIN: &str = "automation/save-again";

/// How often a schedule repeats, as offered on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlanRepeat {
    Daily,
    Workdays,
    Weekly,
    Monthly,
    Interval,
    Other,
}

/// The value chosen in one part of a schedule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlanChoice {
    Repeat(PlanRepeat),
    Weekday(u8),
    Day(u8),
    Every(u32),
    Clock(u8, u8),
}

/// What a schedule offers and what of it is chosen. A part that it does not have is `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlanView {
    pub repeat: ChoiceView<PlanRepeat>,
    pub weekday: Option<ChoiceView<u8>>,
    pub day: Option<ChoiceView<u8>>,
    pub every: Option<ChoiceView<u32>>,
    pub clock: Option<ChoiceView<(u8, u8)>>,
}

/// What saves itself: a row of the settings, or one of the two texts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Row {
    When,
    Place,
    Project,
    Notify,
    Limit,
    Name,
    Prompt,
}

impl Row {
    const ALL: [Self; 7] =
        [Self::When, Self::Place, Self::Project, Self::Notify, Self::Limit, Self::Name, Self::Prompt];
}

/// How the last change of a row went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowState {
    pub row: Row,
    pub status: SaveStatus,
    /// Why it was not saved.
    pub why: Option<ChoiceLabel>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingsView {
    pub plan: PlanView,
    /// The cloud starts it.
    pub in_cloud: bool,
    pub is_signed_in: bool,
    /// What it runs here uses the quota of the platform, as every run in the cloud does.
    pub is_on_quota: bool,
    /// The name of the folder it works in.
    pub project: Option<String>,
    pub notify: bool,
    /// How long one run may take; `None` where that is not asked.
    pub limit: Option<ChoiceView<u16>>,
    pub rows: Vec<RowState>,
}

fn select<T>(key: &'static str, label: Message, choice: &ChoiceView<T>) -> Select {
    Select::new(key, label, choice.offered.iter().map(|(_, words)| words.clone()), choice.chosen).sm().label_hidden()
}

/// The rows of `settings`. `asks_clock`: the time of the day has to be chosen before it can be saved.
pub(crate) fn rows(settings: &SettingsView, asks_clock: bool) -> Vec<Node> {
    let line = |row: Row, key: &'static str, title: Message| {
        let line = SettingRow::new(key, title);
        match settings.rows.iter().find(|state| state.row == row) {
            Some(state) => line.status(state.status).error(state.why.clone()).retry((AGAIN, row as usize)),
            None => line,
        }
    };
    let PlanView { repeat, weekday, day, every, clock } = &settings.plan;
    let parts = [
        weekday.as_ref().map(|c| select(WEEKDAY, Message::AutomationWeekday, c).into()),
        day.as_ref().map(|c| select(DAY, Message::AutomationMonthDay, c).into()),
        every.as_ref().map(|c| select(EVERY, Message::AutomationEvery, c).into()),
        clock
            .as_ref()
            .map(|c| select(CLOCK, Message::AutomationClock, c).placeholder(Message::AutomationClockChoose).into()),
    ]
    .into_iter()
    .flatten();
    let repeat = nodes![select(REPEAT, Message::AutomationRepeat, repeat)];
    let when = Stack::row("automation/when-parts").gap(6).children(repeat.into_iter().chain(parts).collect());
    let when = line(Row::When, "automation/when", Message::AutomationWhen).alert(asks_clock).control(nodes![when]);

    let places = [
        Item::new(Message::AutomationPlaceLocal).icon(IconName::Monitor),
        Item::new(Message::AutomationPlaceCloud).icon(IconName::Cloud),
    ];
    let place = Segmented::new(PLACE, Message::AutomationPlaceLabel, places, usize::from(settings.in_cloud));
    let needs_sign_in = settings.in_cloud && !settings.is_signed_in;
    let said = match (settings.in_cloud, needs_sign_in) {
        (false, _) if settings.is_on_quota => Message::AutomationLocalHintQuota,
        (false, _) => Message::AutomationLocalHint,
        (true, true) => Message::AutomationCloudSignIn,
        (true, false) => Message::AutomationCloudHint,
    };
    let sign_in = needs_sign_in.then(|| Button::ghost(SIGN_IN, Message::AccountSignIn).sm().press(SIGN_IN).into());
    let place = line(Row::Place, "automation/place-row", Message::AutomationPlaceLabel)
        .description(said)
        .control(sign_in.into_iter().chain(nodes![place]).collect());

    let project = settings.project.clone().map_or_else(|| Message::AutomationProjectChoose.into(), ChoiceLabel::Text);
    let project = Button::new(PROJECT, project).sm().icon(IconName::Folder).trailing(IconName::ChevronsUpDown);
    let project = line(Row::Project, "automation/project-row", Message::AutomationProject)
        .control(nodes![project.press(PROJECT)]);
    let mut lines = nodes![when, place, project];
    if !settings.in_cloud {
        let notify = Switch::bare(NOTIFY, Message::AutomationNotify, settings.notify).press(NOTIFY);
        let notify = line(Row::Notify, "automation/notify-row", Message::AutomationNotify).control(nodes![notify]);
        lines.push(notify.into());
        if let Some(limit) = &settings.limit {
            let limit = select(LIMIT, Message::AutomationLimit, limit);
            let limit = line(Row::Limit, "automation/limit-row", Message::AutomationLimit).control(nodes![limit]);
            lines.push(limit.into());
        }
    }
    lines
}

/// What a press on one of the rows of `settings` means for the automation `id`, `None` for the new one.
pub(crate) fn action(settings: &SettingsView, id: Option<&AutomationId>, intent: UiIntent) -> Option<FeatureAction> {
    let setting = match intent {
        UiIntent::Choose { listbox, index } => match listbox {
            REPEAT => Setting::When(PlanChoice::Repeat(settings.plan.repeat.value(index)?)),
            WEEKDAY => Setting::When(PlanChoice::Weekday(settings.plan.weekday.as_ref()?.value(index)?)),
            DAY => Setting::When(PlanChoice::Day(settings.plan.day.as_ref()?.value(index)?)),
            EVERY => Setting::When(PlanChoice::Every(settings.plan.every.as_ref()?.value(index)?)),
            CLOCK => {
                let (hour, minute) = settings.plan.clock.as_ref()?.value(index)?;
                Setting::When(PlanChoice::Clock(hour, minute))
            }
            PLACE => Setting::InCloud(index == 1),
            LIMIT => Setting::Limit(settings.limit.as_ref()?.value(index)?),
            AGAIN => {
                let row = Row::ALL.into_iter().find(|row| *row as usize == index)?;
                return Some(FeatureAction::SaveAgain { id: id?.clone(), row });
            }
            _ => return None,
        },
        UiIntent::Command(PROJECT) => Setting::Project,
        UiIntent::Command(NOTIFY) => Setting::Notify(!settings.notify),
        UiIntent::Command(SIGN_IN) => return Some(FeatureAction::SignIn),
        _ => return None,
    };
    Some(FeatureAction::Set { id: id.cloned(), setting })
}
