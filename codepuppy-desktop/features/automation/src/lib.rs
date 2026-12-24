//! Automations page: the list of automation tasks and, for the one selected, its schedule, its
//! last run, the on/off switch, the run-now, cancel, open-report, edit and remove intents, the cloud
//! jobs its last run started and its run history. Below them the user makes a new task from what they
//! type there, or from the message the window writes while they typed nothing, and one of the schedules
//! on offer. While a task is edited its name, instructions and schedule take that place.
//!
//! Opening a report is read-only: it names a finished run whose report the automation domain
//! already holds, and never starts the task again. The page renders what it is given and decides
//! nothing about schedules or runs.
#![forbid(unsafe_code)]

use codepuppy_contracts::entities::{AutomationId, AutomationRunId, CloudJobId};
use codepuppy_ui::{Choice, ChoiceLabel, Command, Message, Node, Tone, UiIntent};

const TASKS_KEY: &str = "automation/tasks";
/// Every task in the list shares this choice key; the renderer numbers the rows.
const TASK_CHOICE_KEY: &str = "automation/task";
const HISTORY_KEY: &str = "automation/history";
const CLOUD_KEY: &str = "automation/cloud";
const NEW_KEY: &str = "automation/new";
/// Accessibility key of the page's one text field; the shell routes typed text to it while focused. It
/// takes the instructions of a new task or, while a task is edited, the text of it that is chosen.
pub const INSTRUCTIONS_INPUT_KEY: &str = "automation/new-instructions";
const NEW_SCHEDULE_KEY: &str = "automation/new-schedule";
/// Every schedule on offer shares this choice key; the renderer numbers the rows.
const NEW_SCHEDULE_CHOICE_KEY: &str = "automation/new-schedule-choice";
const CHANGE_KEY: &str = "automation/change";
const CHANGE_FIELD_KEY: &str = "automation/change-field";
/// Both texts of an edited task share this choice key; the renderer numbers the rows.
const CHANGE_FIELD_CHOICE_KEY: &str = "automation/change-field-choice";
const CHANGE_SCHEDULE_KEY: &str = "automation/change-schedule";
/// Every schedule on offer for an edited task shares this choice key; the renderer numbers the rows.
const CHANGE_SCHEDULE_CHOICE_KEY: &str = "automation/change-schedule-choice";
/// Command id of the button that pauses all tasks or lets them go on.
pub const PAUSE_COMMAND: &str = "automation.pause.toggle";
/// Command id of the button that opens the selected task for changes.
pub const EDIT_COMMAND: &str = "automation.edit";
/// Command id of the button that removes the selected task.
pub const DELETE_COMMAND: &str = "automation.delete";
/// Command id of the button that saves what was changed of a task.
pub const SAVE_COMMAND: &str = "automation.change.save";
/// Command id of the button that leaves a task as it was.
pub const DISCARD_COMMAND: &str = "automation.change.discard";
/// Command id of the selected task's on/off switch.
pub const ENABLED_COMMAND: &str = "automation.enabled.toggle";
/// Command id of the button that cancels the selected task's active run.
pub const CANCEL_RUN_COMMAND: &str = "automation.cancel-run";
/// Command id of the button that goes to where the instructions of a new task are written.
pub const WRITE_COMMAND: &str = "automation.new.write";
/// Command id of the button that makes the new task.
pub const CREATE_COMMAND: &str = "automation.new.create";
/// Command id of the button that opens the report of the selected task's last run.
pub const VIEW_REPORT_COMMAND: &str = "automation.view-report";

/// History rows the page draws: the number of finished runs the automation domain keeps per
/// task, so every kept run has a row.
pub const HISTORY_ROWS: usize = 100;
/// Cloud jobs of one run the page draws.
pub const CLOUD_ROWS: usize = 100;

/// Where a run stands, as the page shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RunBadge {
    /// Recorded or staged; its turn has not started.
    Pending,
    Running,
    Succeeded,
    Cancelled,
    /// The provider or the moderation list blocked the content.
    BlockedByModeration,
    Failed,
}

impl RunBadge {
    pub const ALL: [RunBadge; 6] = [
        RunBadge::Pending,
        RunBadge::Running,
        RunBadge::Succeeded,
        RunBadge::Cancelled,
        RunBadge::BlockedByModeration,
        RunBadge::Failed,
    ];

    /// The label. A moderation block has its own wording, so it never reads as a failure.
    pub const fn message(self) -> Message {
        match self {
            Self::Pending => Message::AutomationRunPending,
            Self::Running => Message::AutomationRunRunning,
            Self::Succeeded => Message::AutomationRunSucceeded,
            Self::Cancelled => Message::AutomationRunCancelled,
            Self::BlockedByModeration => Message::AutomationRunBlocked,
            Self::Failed => Message::AutomationRunFailed,
        }
    }

    pub const fn tone(self) -> Tone {
        match self {
            Self::Pending | Self::Cancelled => Tone::Neutral,
            Self::Running => Tone::Info,
            Self::Succeeded => Tone::Success,
            Self::BlockedByModeration => Tone::Warning,
            Self::Failed => Tone::Danger,
        }
    }

    /// The run has not ended: it can be cancelled and blocks another start.
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }

    /// The run finished with a report that can be opened.
    pub const fn has_report(self) -> bool {
        matches!(self, Self::Succeeded)
    }
}

/// One run of a task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunView {
    pub run_id: AutomationRunId,
    pub badge: RunBadge,
    /// Why it did not run and what helps, worded in the page's locale by the caller, when the badge
    /// alone does not say.
    pub note: Option<String>,
}

/// One automation task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutomationRowView {
    pub id: AutomationId,
    pub name: String,
    pub enabled: bool,
    /// The schedule worded in the page's locale by the caller (`每天 09:00`).
    pub schedule: String,
    /// When it runs next, worded in the page's locale by the caller; `None` while it does not.
    pub next_run: Option<String>,
    /// The latest run, if the task has run.
    pub last_run: Option<RunView>,
}

impl AutomationRowView {
    fn active_run(&self) -> Option<&RunView> {
        self.last_run.as_ref().filter(|run| run.badge.is_active())
    }

    fn report_run(&self) -> Option<&RunView> {
        self.last_run.as_ref().filter(|run| run.badge.has_report())
    }
}

/// One row of the selected task's history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunHistoryRowView {
    pub run: RunView,
    /// When the run was due, worded in the page's locale by the caller.
    pub label: String,
}

/// One cloud job of the selected task's last run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudJobRowView {
    pub job: CloudJobId,
    /// Steps done and steps in all, once the cloud said.
    pub steps: Option<(u32, u32)>,
    /// `None` when nothing is known any more of a job that had not ended.
    pub badge: Option<RunBadge>,
}

/// The task the user is about to make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTaskView {
    /// What the window typed into the field here.
    pub typed: String,
    /// The message the window writes in its chat: what the task is told to do while nothing is typed
    /// here.
    pub message: String,
    /// The schedules on offer, worded in the page's locale by the caller.
    pub schedules: Vec<String>,
    /// Index of the chosen one.
    pub schedule: usize,
}

impl NewTaskView {
    fn uses_message(&self) -> bool {
        self.typed.trim().is_empty() && !self.message.trim().is_empty()
    }

    /// What the task is told to do.
    fn instructions(&self) -> &str {
        if self.uses_message() { &self.message } else { &self.typed }
    }

    /// The task can be made: it has something to do and a schedule.
    fn is_complete(&self) -> bool {
        !self.instructions().trim().is_empty() && self.schedule < self.schedules.len()
    }
}

/// Which text of an edited task the page's field holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TaskField {
    Name,
    Instructions,
}

impl TaskField {
    pub const ALL: [TaskField; 2] = [TaskField::Name, TaskField::Instructions];

    pub const fn message(self) -> Message {
        match self {
            Self::Name => Message::ModelsCustomNameLabel,
            Self::Instructions => Message::ConversationComposerLabel,
        }
    }
}

/// A task the user is changing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedTaskView {
    pub id: AutomationId,
    pub name: String,
    pub instructions: String,
    pub field: TaskField,
    /// The schedules on offer, worded in the page's locale by the caller.
    pub schedules: Vec<String>,
    /// Index of the chosen one.
    pub schedule: usize,
}

impl ChangedTaskView {
    fn text(&self) -> &str {
        match self.field {
            TaskField::Name => &self.name,
            TaskField::Instructions => &self.instructions,
        }
    }

    /// The change can be saved: the task still has a name, something to do and a schedule.
    fn is_complete(&self) -> bool {
        let written = !self.name.trim().is_empty() && !self.instructions.trim().is_empty();
        written && self.schedule < self.schedules.len()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub automations: Vec<AutomationRowView>,
    /// The user paused all of them.
    pub paused: bool,
    /// The task shown in detail; the first task when `None` or no longer listed.
    pub selected: Option<AutomationId>,
    /// Runs of the selected task, newest first.
    pub history: Vec<RunHistoryRowView>,
    /// The cloud jobs the selected task's last run started, newest first.
    pub cloud_jobs: Vec<CloudJobRowView>,
    /// The task that can be made here; `None` while the tasks cannot be read.
    pub new_task: Option<NewTaskView>,
    /// The task that is being changed, shown instead of the new one.
    pub changed_task: Option<ChangedTaskView>,
}

impl ViewProps {
    fn selected_index(&self) -> Option<usize> {
        let listed = self.selected.as_ref().and_then(|id| self.automations.iter().position(|row| &row.id == id));
        listed.or_else(|| (!self.automations.is_empty()).then_some(0))
    }

    fn selected_row(&self) -> Option<&AutomationRowView> {
        self.selected_index().and_then(|index| self.automations.get(index))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    Select(AutomationId),
    /// Pause all tasks, or let them go on.
    SetPaused(bool),
    SetEnabled {
        id: AutomationId,
        enabled: bool,
    },
    RunNow(AutomationId),
    CancelRun(AutomationRunId),
    /// Show the stored report of a finished run; starts nothing.
    OpenRunReport(AutomationRunId),
    /// Go to where the instructions of a new task are written.
    WriteInstructions,
    /// Choose the schedule at this index of those on offer for the new task.
    ChooseSchedule(usize),
    /// Make the task shown: these instructions on the schedule at this index.
    Create {
        instructions: String,
        schedule: usize,
    },
    /// Open the task for changes.
    Change(AutomationId),
    /// Go on with this text of the task that is changed.
    WriteField(TaskField),
    /// Choose the schedule at this index of those on offer for the task that is changed.
    ChooseChangedSchedule(usize),
    /// Leave the task as it was.
    DiscardChange,
    /// Save the task as shown, on the schedule at this index of those on offer for it.
    Update {
        id: AutomationId,
        name: String,
        instructions: String,
        schedule: usize,
    },
    /// Remove the task, and stop a run of it.
    Delete(AutomationId),
}

/// The keys and command of one history row.
struct HistorySlot {
    row: &'static str,
    label: &'static str,
    status: &'static str,
    report: &'static str,
    report_command: &'static str,
}

/// The keys of one cloud job row.
struct CloudSlot {
    row: &'static str,
    job: &'static str,
    status: &'static str,
}

macro_rules! row_slots {
    ($($n:literal)*) => {
        const HISTORY_SLOTS: [HistorySlot; HISTORY_ROWS] = [$(HistorySlot {
            row: concat!("automation/run-", $n),
            label: concat!("automation/run-", $n, "-label"),
            status: concat!("automation/run-", $n, "-status"),
            report: concat!("automation/run-", $n, "-report"),
            report_command: concat!("automation.run-", $n, ".view-report"),
        },)*];
        const CLOUD_SLOTS: [CloudSlot; CLOUD_ROWS] = [$(CloudSlot {
            row: concat!("automation/cloud-", $n),
            job: concat!("automation/cloud-", $n, "-job"),
            status: concat!("automation/cloud-", $n, "-status"),
        },)*];
    };
}

row_slots!(
    0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34
    35 36 37 38 39 40 41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56 57 58 59 60 61 62 63 64 65 66
    67 68 69 70 71 72 73 74 75 76 77 78 79 80 81 82 83 84 85 86 87 88 89 90 91 92 93 94 95 96 97 98
    99
);

fn badge(key: &'static str, run: RunBadge) -> Node {
    Node::Badge { key, tone: run.tone(), label: ChoiceLabel::Message(run.message().key()) }
}

fn button(key: &'static str, message: Message, command: &'static str, enabled: bool) -> Node {
    Node::Button { key, message: message.key(), command, enabled }
}

fn task_list(props: &ViewProps, selected: Option<usize>) -> Node {
    Node::Listbox {
        key: TASKS_KEY,
        message: Message::AutomationListLabel.key(),
        choices: props
            .automations
            .iter()
            .enumerate()
            .map(|(index, row)| Choice::text(TASK_CHOICE_KEY, row.name.clone(), Some(index) == selected, true))
            .collect(),
    }
}

fn detail(row: &AutomationRowView) -> Vec<Node> {
    let mut status = Vec::new();
    if let Some(run) = &row.last_run {
        status.push(badge("automation/last-run", run.badge));
    }
    status.push(Node::Switch {
        key: "automation/enabled",
        message: Message::AutomationEnabledLabel.key(),
        on: row.enabled,
        command: ENABLED_COMMAND,
    });
    let mut children = vec![
        Node::Text { key: "automation/name", text: row.name.clone() },
        Node::TextInput {
            key: "automation/schedule",
            label_message: Message::AutomationScheduleLabel.key(),
            value: row.schedule.clone(),
            placeholder_message: Message::AutomationScheduleLabel.key(),
            editable: false,
        },
        Node::Row { key: "automation/status", children: status },
    ];
    children.extend(row.next_run.clone().map(|text| Node::TextInput {
        key: "automation/next-run",
        label_message: Message::AutomationNextRunLabel.key(),
        value: text,
        placeholder_message: Message::AutomationNextRunLabel.key(),
        editable: false,
    }));
    let note = row.last_run.as_ref().and_then(|run| run.note.clone());
    children.extend(note.map(|text| Node::Text { key: "automation/last-run-note", text }));
    children.extend([
        Node::Row {
            key: "automation/actions",
            children: vec![
                button(
                    "automation/run-now",
                    Message::AutomationRunNow,
                    Command::AutomationRunNow.id_str(),
                    row.active_run().is_none(),
                ),
                button(
                    "automation/cancel-run",
                    Message::AutomationCancelRun,
                    CANCEL_RUN_COMMAND,
                    row.active_run().is_some(),
                ),
                button(
                    "automation/view-report",
                    Message::AutomationViewReport,
                    VIEW_REPORT_COMMAND,
                    row.report_run().is_some(),
                ),
            ],
        },
        Node::Row {
            key: "automation/manage",
            children: vec![
                button("automation/edit", Message::ModelsCustomEdit, EDIT_COMMAND, true),
                button("automation/delete", Message::ModelsCustomRemove, DELETE_COMMAND, true),
            ],
        },
    ]);
    children
}

/// The cloud jobs of the last run: which they are, how far each is and how each ended.
fn cloud_jobs(rows: &[CloudJobRowView]) -> Node {
    let children = rows
        .iter()
        .zip(CLOUD_SLOTS.iter())
        .map(|(row, slot)| {
            let job = row.job.as_str();
            let text = row.steps.map_or_else(|| job.to_owned(), |(done, all)| format!("{job} · {done}/{all}"));
            let mut children = vec![Node::Text { key: slot.job, text }];
            children.extend(row.badge.map(|state| badge(slot.status, state)));
            Node::Row { key: slot.row, children }
        })
        .collect();
    Node::Section { key: CLOUD_KEY, title_message: Message::AutomationCloudProgress.key(), children }
}

fn history(rows: &[RunHistoryRowView]) -> Vec<Node> {
    let items = rows
        .iter()
        .zip(HISTORY_SLOTS.iter())
        .map(|(row, slot)| Node::Row {
            key: slot.row,
            children: vec![
                Node::Text { key: slot.label, text: row.label.clone() },
                badge(slot.status, row.run.badge),
                button(slot.report, Message::AutomationViewReport, slot.report_command, row.run.badge.has_report()),
            ],
        })
        .collect();
    vec![
        Node::VirtualList {
            key: HISTORY_KEY,
            label_message: Message::AutomationHistoryLabel.key(),
            total_count: rows.len(),
            viewport_start: 0,
            items,
        },
        Node::Notice { key: "automation/report-note", message: Message::AutomationReportNoRerun.key() },
    ]
}

/// The task that is about to be made: what it is told to do, when it runs and the button that makes it.
fn new_task(new: &NewTaskView) -> Node {
    let schedules =
        new.schedules.iter().enumerate().map(|(index, schedule)| {
            Choice::text(NEW_SCHEDULE_CHOICE_KEY, schedule.clone(), index == new.schedule, true)
        });
    let mut children = vec![Node::TextInput {
        key: INSTRUCTIONS_INPUT_KEY,
        label_message: Message::ConversationComposerLabel.key(),
        value: new.typed.clone(),
        placeholder_message: Message::ConversationComposerPlaceholder.key(),
        editable: true,
    }];
    if new.uses_message() {
        children.push(Node::Text { key: "automation/new-message", text: new.message.clone() });
    }
    children.extend([
        Node::Listbox {
            key: NEW_SCHEDULE_KEY,
            message: Message::AutomationScheduleLabel.key(),
            choices: schedules.collect(),
        },
        Node::Row {
            key: "automation/new-actions",
            children: vec![
                button("automation/new-write", Message::ConversationComposerLabel, WRITE_COMMAND, true),
                button("automation/new-create", Message::AutomationEnabledLabel, CREATE_COMMAND, new.is_complete()),
            ],
        },
    ]);
    Node::Section { key: NEW_KEY, title_message: Message::AutomationListLabel.key(), children }
}

/// The task that is changed: the text being written, which of the two that is, when the task runs, and
/// whether to keep it.
fn changed_task(change: &ChangedTaskView) -> Node {
    let fields = TaskField::ALL
        .into_iter()
        .map(|field| Choice::message(CHANGE_FIELD_CHOICE_KEY, field.message().key(), field == change.field, true));
    let schedules = change.schedules.iter().enumerate().map(|(index, schedule)| {
        Choice::text(CHANGE_SCHEDULE_CHOICE_KEY, schedule.clone(), index == change.schedule, true)
    });
    let label = change.field.message().key();
    let children = vec![
        Node::Listbox { key: CHANGE_FIELD_KEY, message: Message::ModelsCustomEdit.key(), choices: fields.collect() },
        Node::TextInput {
            key: INSTRUCTIONS_INPUT_KEY,
            label_message: label,
            value: change.text().to_owned(),
            placeholder_message: label,
            editable: true,
        },
        Node::Listbox {
            key: CHANGE_SCHEDULE_KEY,
            message: Message::AutomationScheduleLabel.key(),
            choices: schedules.collect(),
        },
        Node::Row {
            key: "automation/change-actions",
            children: vec![
                button(
                    "automation/change-save",
                    Message::SettingsMemoryCandidateConfirm,
                    SAVE_COMMAND,
                    change.is_complete(),
                ),
                button("automation/change-discard", Message::ModelsCustomCancel, DISCARD_COMMAND, true),
            ],
        },
    ];
    Node::Section { key: CHANGE_KEY, title_message: Message::ModelsCustomEdit.key(), children }
}

pub fn view(props: &ViewProps) -> Node {
    let mut children = vec![Node::Heading { key: "automation/title", message: Message::NavAutomations.key() }];
    let selected = props.selected_index();
    match props.selected_row() {
        None => children.push(Node::Notice { key: "automation/empty", message: Message::AutomationEmpty.key() }),
        Some(row) => {
            let pause = if props.paused { Message::AutomationResumeAll } else { Message::AutomationPauseAll };
            children.push(button("automation/pause-all", pause, PAUSE_COMMAND, true));
            children.push(task_list(props, selected));
            children.extend(detail(row));
            if !props.cloud_jobs.is_empty() {
                children.push(cloud_jobs(&props.cloud_jobs));
            }
            if !props.history.is_empty() {
                children.extend(history(&props.history));
            }
        }
    }
    // The page's one text field belongs to whichever of the two is shown.
    let written = props.changed_task.as_ref().map(changed_task).or_else(|| props.new_task.as_ref().map(new_task));
    children.extend(written);
    Node::Column { key: "automation/root", children }
}

/// The page action a rendered control asks for, or `None` when the intent is not this page's or
/// does not apply to the state shown (no start while a run is active, no report before success).
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let change = props.changed_task.as_ref();
    let new_shown = props.new_task.as_ref().filter(|_| change.is_none());
    match intent {
        UiIntent::Choose { listbox: CHANGE_FIELD_KEY, index } => {
            change.and_then(|_| TaskField::ALL.get(index)).copied().map(FeatureAction::WriteField)
        }
        UiIntent::Choose { listbox: CHANGE_SCHEDULE_KEY, index } => {
            let offered = change.is_some_and(|change| index < change.schedules.len());
            offered.then_some(FeatureAction::ChooseChangedSchedule(index))
        }
        UiIntent::Command(DISCARD_COMMAND) => change.map(|_| FeatureAction::DiscardChange),
        UiIntent::Command(SAVE_COMMAND) => {
            let change = change.filter(|change| change.is_complete())?.clone();
            let ChangedTaskView { id, name, instructions, schedule, .. } = change;
            Some(FeatureAction::Update { id, name, instructions, schedule })
        }
        UiIntent::Choose { listbox: TASKS_KEY, index } => {
            props.automations.get(index).map(|row| FeatureAction::Select(row.id.clone()))
        }
        UiIntent::Choose { listbox: NEW_SCHEDULE_KEY, index } => {
            let offered = new_shown.is_some_and(|new| index < new.schedules.len());
            offered.then_some(FeatureAction::ChooseSchedule(index))
        }
        UiIntent::Command(WRITE_COMMAND) => new_shown.map(|_| FeatureAction::WriteInstructions),
        UiIntent::Command(CREATE_COMMAND) => {
            let new = new_shown.filter(|new| new.is_complete())?;
            Some(FeatureAction::Create { instructions: new.instructions().to_owned(), schedule: new.schedule })
        }
        UiIntent::Command(id) => {
            let row = props.selected_row()?;
            match id {
                PAUSE_COMMAND => Some(FeatureAction::SetPaused(!props.paused)),
                ENABLED_COMMAND => Some(FeatureAction::SetEnabled { id: row.id.clone(), enabled: !row.enabled }),
                EDIT_COMMAND => Some(FeatureAction::Change(row.id.clone())),
                DELETE_COMMAND => Some(FeatureAction::Delete(row.id.clone())),
                CANCEL_RUN_COMMAND => row.active_run().map(|run| FeatureAction::CancelRun(run.run_id.clone())),
                VIEW_REPORT_COMMAND => row.report_run().map(|run| FeatureAction::OpenRunReport(run.run_id.clone())),
                _ if Command::from_id_str(id) == Some(Command::AutomationRunNow) => {
                    row.active_run().is_none().then(|| FeatureAction::RunNow(row.id.clone()))
                }
                _ => HISTORY_SLOTS
                    .iter()
                    .position(|slot| slot.report_command == id)
                    .and_then(|index| props.history.get(index))
                    .filter(|row| row.run.badge.has_report())
                    .map(|row| FeatureAction::OpenRunReport(row.run.run_id.clone())),
            }
        }
        UiIntent::Choose { .. } | UiIntent::Placed { .. } => None,
    }
}

#[cfg(test)]
mod tests;
