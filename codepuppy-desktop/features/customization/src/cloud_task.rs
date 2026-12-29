//! The form that starts a task in the cloud: what an ability asks for, what the platform says before the task
//! is sent, how far it is and what it made. It is a component of its own: the page of an ability hangs
//! [`view`] in and gives a press on it to [`action`]. What is typed goes to the field that
//! [`cloud_task_field`] names.

use codepuppy_contracts::entities::RequestId;
use codepuppy_ui::components::{
    Align, Badge, Button, CollapsibleGroup, Dialog, Ink, InlineNotice, Justify, KeyValueList, Select, SettingGroup,
    Stack, Text, TextArea, TextField, TextSize,
};
use codepuppy_ui::{ChoiceLabel, DrawnFor, Message, Node, Tone, UiIntent, nodes};

#[cfg(test)]
mod tests;

macro_rules! fields {
    ($($field:literal)+) => { [$(concat!("cloud-task/field-", $field),)+] };
}

/// The keys of the fields: those of all the forms of one page, one after another. No published package comes
/// near so many.
const FIELDS: [&str; 48] = fields!(
    "00" "01" "02" "03" "04" "05" "06" "07" "08" "09" "10" "11" "12" "13" "14" "15"
    "16" "17" "18" "19" "20" "21" "22" "23" "24" "25" "26" "27" "28" "29" "30" "31"
    "32" "33" "34" "35" "36" "37" "38" "39" "40" "41" "42" "43" "44" "45" "46" "47"
);

/// The presses of the forms of a page. The index is that of the form.
const START: &str = "cloud-task/start";
const CANCEL: &str = "cloud-task/cancel";
const DISMISS: &str = "cloud-task/dismiss";
const WAY_ON: &str = "cloud-task/way-on";
const COPY: &str = "cloud-task/copy";
/// Chooses files of a project for the task, and answers whether they may leave.
const PICK: &str = "cloud-task/files";
const AGREE: &str = "cloud-task/files-agree";
const DECLINE: &str = "cloud-task/files-decline";
/// Here it is that of the form times [`FILES`] and that of the file.
const FILE: &str = "cloud-task/file";
const FILES: usize = 1_000;

/// The key of the field at `index` of a page.
pub const fn cloud_task_input(index: usize) -> &'static str {
    FIELDS[index % FIELDS.len()]
}

/// The index of the field keyed `key`.
pub fn cloud_task_field(key: &str) -> Option<usize> {
    FIELDS.iter().position(|own| *own == key)
}

/// The key of the button that starts the task of the form at `index`.
pub fn cloud_task_start(index: usize) -> String {
    format!("{START}#{index}")
}

/// One ability of the catalog that runs in the cloud.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct CloudTaskId {
    pub package: String,
    pub entry: String,
}

/// How a field is filled in, with what is in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloudTaskControl {
    Line(String),
    Text {
        value: String,
        rows: u8,
    },
    /// One of `options` `(value, label)`; `may_be_none` lets go of it again.
    Choice {
        options: Vec<(String, String)>,
        chosen: Option<usize>,
        may_be_none: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudTaskField {
    pub name: String,
    pub label: ChoiceLabel,
    /// More about it.
    pub help: Option<String>,
    pub is_required: bool,
    pub control: CloudTaskControl,
}

/// Whether the account may send a task.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CloudTaskGate {
    #[default]
    Ready,
    /// Its sign-in is being renewed.
    Recovering,
    SignedOut,
}

/// Where a user gets on when a task is not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudTaskWay {
    SignIn,
    TopUp,
    /// Lets the wallet pay once the plan is used up.
    PayOver,
    /// Retries fetching or saving the files of a completed task without resending it.
    Retry,
}

impl CloudTaskWay {
    const fn message(self) -> Message {
        match self {
            Self::SignIn => Message::CloudTaskSignIn,
            Self::TopUp => Message::CloudTaskTopUp,
            Self::PayOver => Message::CloudTaskOverflow,
            Self::Retry => Message::CommonRetry,
        }
    }
}

/// Why something came to nothing, and where one gets on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudTaskFailure {
    pub words: ChoiceLabel,
    pub way: Option<CloudTaskWay>,
}

/// What the platform says before the task is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudTaskVerdict {
    /// Why it is not taken; `None` when it is.
    pub refused: Option<CloudTaskFailure>,
    /// What is set aside for it.
    pub hold: Option<String>,
}

/// How far a request to stop the task is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CloudTaskCancel {
    #[default]
    No,
    Asked,
    /// It is to end, and the cloud has not said yet that it did.
    Stopping,
    /// It ended, and what it made is on its way: there is nothing to stop.
    Over,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CloudTaskStep {
    #[default]
    Open,
    /// The folder is being chosen, or the task is on its way.
    Sending,
    /// It runs, with how far the cloud says it is.
    Running { said: Message, cancel: CloudTaskCancel },
    /// It is done, and what it made is in `folder`.
    Done {
        folder: String,
        /// What it says in words.
        answer: Option<String>,
        files: Vec<String>,
        is_copied: bool,
    },
}

/// What the user reads before the files they chose leave, as something in them may have to be protected.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CloudFilesView {
    /// What was found, one line each.
    pub found: Vec<String>,
    /// How many files these are and how much they have.
    pub count: String,
    pub files: Vec<CloudFileView>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CloudFileView {
    /// Where it is in its project.
    pub path: String,
    pub size: String,
    /// Something was found in it.
    pub is_flagged: bool,
}

/// The form of one ability.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CloudTaskView {
    /// Which catalog form this row is; `None` for a standalone cloud work row.
    pub id: Option<CloudTaskId>,
    /// Which request in the cloud ledger this row shows, if any.
    pub request: Option<RequestId>,
    /// What the ability is called, on a page that has more than one.
    pub name: Option<ChoiceLabel>,
    /// What goes to the cloud, where the form itself says it.
    pub sends: Vec<String>,
    pub fields: Vec<CloudTaskField>,
    pub gate: CloudTaskGate,
    /// What the account has, each with its value once that is known.
    pub account: Vec<(Message, Option<ChoiceLabel>)>,
    pub verdict: Option<CloudTaskVerdict>,
    /// The platform said nothing of the cost, so the form says how it is charged.
    pub tells_cost: bool,
    /// What its button says, where that is not that a task is started.
    pub start: Option<Message>,
    /// What the task works on, which nobody filled in.
    pub works_on: Option<String>,
    /// It works on files of a project as well, which the user chooses.
    pub takes_files: bool,
    /// The files that wait for the user to agree.
    pub asks: Option<CloudFilesView>,
    /// What still has to be filled in.
    pub waits_for: Option<String>,
    pub step: CloudTaskStep,
    pub failure: Option<CloudTaskFailure>,
    /// Whether this entry offers a button to put it aside (`CommonClear`).
    pub can_dismiss: bool,
    /// True for a standalone cloud work row without an input form of its own.
    pub is_entry_only: bool,
}

impl CloudTaskView {
    const fn is_busy(&self) -> bool {
        matches!(self.step, CloudTaskStep::Sending | CloudTaskStep::Running { .. })
    }

    /// Whether what is in the fields can be changed.
    fn is_open(&self) -> bool {
        self.gate == CloudTaskGate::Ready && !self.is_busy()
    }
}

/// What a press on a form asks for, bound to the task, request or option value that was drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloudTaskAction {
    /// In `field` of `task`; `None` lets go of what was chosen.
    Choose {
        task: CloudTaskId,
        field: String,
        value: Option<String>,
    },
    Start(CloudTaskId),
    /// Files of a project are chosen for the task.
    Pick(CloudTaskId),
    /// The files it was asked about go, or nothing does.
    Agree(CloudTaskId),
    Decline(CloudTaskId),
    Cancel {
        task: Option<CloudTaskId>,
        request: RequestId,
    },
    Dismiss {
        task: Option<CloudTaskId>,
        request: RequestId,
    },
    GoOn {
        task: Option<CloudTaskId>,
        request: Option<RequestId>,
        way: CloudTaskWay,
    },
    CopyAnswer {
        task: Option<CloudTaskId>,
        request: RequestId,
    },
    OpenFile {
        request: RequestId,
        file: String,
    },
}

impl CloudTaskAction {
    /// What of the page it was pressed on it counts for: a task and what it made are its account's.
    pub const fn depends_on(&self) -> &'static [DrawnFor] {
        match self {
            Self::Choose { .. }
            | Self::Start(_)
            | Self::Pick(_)
            | Self::Agree(_)
            | Self::Decline(_)
            | Self::Cancel { .. }
            | Self::Dismiss { .. }
            | Self::GoOn { .. }
            | Self::CopyAnswer { .. }
            | Self::OpenFile { .. } => &[DrawnFor::Account],
        }
    }
}

fn field(key: &'static str, field: &CloudTaskField, is_open: bool) -> Vec<Node> {
    let CloudTaskField { label, help, is_required, control, .. } = field;
    let help = help.clone().map(ChoiceLabel::Text);
    let node = match control {
        CloudTaskControl::Line(value) => {
            let line = TextField::new(key, label.clone(), value.clone()).hint(help).enabled(is_open);
            if *is_required { line.required().into() } else { line.into() }
        }
        CloudTaskControl::Text { value, rows } => {
            let text = TextArea::new(key, label.clone(), value.clone()).rows(*rows).hint(help).enabled(is_open);
            if *is_required { text.required().into() } else { text.into() }
        }
        CloudTaskControl::Choice { options, chosen, may_be_none } => {
            let none = may_be_none.then(|| String::from("—"));
            let first = usize::from(*may_be_none);
            let chosen = chosen.map(|chosen| chosen + first);
            let labels = options.iter().map(|(_, label)| label.clone());
            let select = Select::new(key, label.clone(), none.into_iter().chain(labels), chosen);
            let select = select.hint(help).enabled(is_open);
            if *is_required { select.required().into() } else { select.into() }
        }
    };
    vec![node]
}

fn way_on(key: String, index: usize, failure: &CloudTaskFailure) -> Vec<Node> {
    let button = |way: CloudTaskWay| Button::new(key, way.message()).sm().press((WAY_ON, index)).into();
    failure.way.map(button).into_iter().collect()
}

fn verdict(index: usize, verdict: &CloudTaskVerdict) -> Node {
    let key = format!("cloud-task/{index}:verdict");
    let hold = verdict.hold.clone().map(ChoiceLabel::Text);
    let Some(refused) = &verdict.refused else {
        return match hold {
            Some(hold) => InlineNotice::new(key, Tone::Success, hold).title(Message::CloudTaskReady).into(),
            None => InlineNotice::new(key, Tone::Success, Message::CloudTaskReady).into(),
        };
    };
    let more = hold.map(|hold| Text::new(format!("{key}-hold"), hold).size(TextSize::Small).secondary().into());
    InlineNotice::new(key.clone(), Tone::Warning, refused.words.clone())
        .title(Message::CloudTaskBlocked)
        .children(more.into_iter().collect())
        .actions(way_on(format!("{key}-way"), index, refused))
        .into()
}

fn account(index: usize, rows: &[(Message, Option<ChoiceLabel>)]) -> Node {
    let list = KeyValueList::new(format!("cloud-task/{index}:account-rows")).framed();
    let list = rows.iter().fold(list, |list, (label, value)| {
        list.item(*label, value.clone().unwrap_or_else(|| ChoiceLabel::Text(String::from("…"))))
    });
    SettingGroup::new(format!("cloud-task/{index}:account"), Message::CloudTaskAccount)
        .bare()
        .children(nodes![list])
        .into()
}

/// What the form says beside its button, and the way to stop the task.
fn beside(index: usize, task: &CloudTaskView) -> Vec<Node> {
    let words =
        |words: Message| Text::new(format!("cloud-task/{index}:state"), words).size(TextSize::Small).secondary().into();
    match (&task.step, task.gate) {
        (CloudTaskStep::Running { said, cancel }, _) => {
            match cancel {
                CloudTaskCancel::Stopping => return vec![words(Message::CloudTaskCancelling)],
                CloudTaskCancel::Over => return vec![words(*said)],
                CloudTaskCancel::No | CloudTaskCancel::Asked => {}
            }
            let stop = Button::new(format!("{CANCEL}#{index}"), Message::CloudTaskCancel);
            let stop = stop.busy(*cancel == CloudTaskCancel::Asked).press((CANCEL, index));
            vec![words(*said), stop.into()]
        }
        (_, CloudTaskGate::SignedOut) => vec![words(Message::CloudTaskNeedsAccount)],
        (_, CloudTaskGate::Recovering) => vec![words(Message::CloudTaskRecovering)],
        (_, CloudTaskGate::Ready) => Vec::new(),
    }
}

/// What the task made.
fn made(index: usize, step: &CloudTaskStep) -> Vec<Node> {
    let CloudTaskStep::Done { folder, answer, files, is_copied } = step else { return Vec::new() };
    let of = |what: &str| format!("cloud-task/{index}:{what}");
    let mut done_parts =
        nodes![Text::new(of("done-word"), Message::CloudTaskDone).size(TextSize::Small).ink(Ink::Tone(Tone::Success))];
    if !folder.is_empty() {
        done_parts.push(Text::new(of("done-folder"), folder.clone()).size(TextSize::Small).code().into());
    }
    let done = Stack::row(of("done")).gap(6).children(done_parts);
    let mut children = nodes![done];
    if let Some(answer) = answer {
        let text = Text::new(of("answer"), answer.clone()).size(TextSize::Small).code();
        children.push(Stack::column(of("answer-box")).scrolls_at(320).children(nodes![text]).into());
        let label = if *is_copied { Message::CommonCopied } else { Message::CommonCopy };
        let copy = Button::new(format!("{COPY}#{index}"), label).sm().press((COPY, index));
        children.push(Stack::row(of("answer-ways")).children(nodes![copy]).into());
    }
    let file = |(at, name): (usize, &String)| {
        let at = index * FILES + at;
        let label = name.rsplit('/').next().unwrap_or(name).to_owned();
        Button::new(format!("{FILE}#{at}"), label).sm().press((FILE, at)).into()
    };
    if !files.is_empty() {
        let files = files.iter().take(FILES).enumerate().map(file).collect();
        children.push(Stack::row(of("files")).children(files).into());
    }
    children
}

/// Whether the files the user chose may leave.
fn asked(index: usize, files: &CloudFilesView) -> Node {
    let of = |what: &str| format!("cloud-task/{index}:files-{what}");
    let small = |key: &str, words: ChoiceLabel| Text::new(of(key), words).size(TextSize::Small);
    let file = |(at, file): (usize, &CloudFileView)| {
        let path = small(&format!("path{at}"), file.path.clone().into()).code();
        let flag = file
            .is_flagged
            .then(|| Badge::new(of(&format!("flag{at}")), Message::CloudFilesFlagged).tone(Tone::Warning).into());
        let size = small(&format!("size{at}"), file.size.clone().into()).muted();
        let children = [path.into()].into_iter().chain(flag).chain([size.into()]).collect();
        Stack::row(of(&format!("file{at}"))).gap(8).align(Align::Center).children(children).into()
    };
    let found = InlineNotice::new(of("found"), Tone::Warning, files.found.join("\n")).title(Message::CloudFilesFound);
    let only = Stack::column(of("only-words")).gap(2).grow().children(nodes![
        Text::new(of("only-word"), Message::CloudFilesOnly),
        small("only-hint", Message::CloudFilesOnlyHint.into()).muted(),
    ]);
    let count = small("count", files.count.clone().into()).muted();
    let only = Stack::row(of("only")).gap(8).align(Align::Center).one_line().children(nodes![only, count]);
    let rows = Stack::column(of("rows")).gap(4).scrolls_at(240);
    let rows = rows.children(files.files.iter().enumerate().map(file).collect());
    let list = CollapsibleGroup::new(of("list"), Message::CloudFilesList).note(files.count.clone());
    let terms = KeyValueList::new(of("terms"))
        .item(Message::CloudFilesPurpose, Message::CloudFilesPurposeReview)
        .item(Message::CloudFilesRetention, Message::CloudFilesRetentionStandard);
    let covers = small("covers", Message::CloudFilesCovers.into()).muted();
    let decline = Button::ghost(format!("{DECLINE}#{index}"), Message::CommonCancel).press((DECLINE, index));
    let agree = Button::primary(format!("{AGREE}#{index}"), Message::CloudFilesSend).press((AGREE, index));
    Dialog::new(of("asked"), Message::CloudFilesTitle)
        .description(Message::CloudFilesIntro)
        .close((DECLINE, index))
        .children(nodes![found, only, list.children(nodes![rows]), terms, covers])
        .footer(nodes![decline, agree])
        .into()
}

/// The form `task`, the one at `index` of its page. `first` is the index of its first field there.
pub fn view(index: usize, first: usize, task: &CloudTaskView) -> Node {
    let of = |what: &str| format!("cloud-task/{index}:{what}");
    let mut children = Vec::new();
    if !task.sends.is_empty() {
        let lines = task.sends.iter().enumerate();
        let lines = lines.map(|(at, line)| Text::new(of(&format!("sends{at}")), line.clone()).into()).collect();
        children.push(SettingGroup::new(of("sends"), Message::CloudTaskSends).bare().children(lines).into());
    }
    if task.tells_cost {
        children.push(Text::new(of("cost"), Message::CloudTaskCost).size(TextSize::Small).muted().into());
    }
    for (at, own) in task.fields.iter().enumerate().take_while(|(at, _)| first + at < FIELDS.len()) {
        children.extend(field(FIELDS[first + at], own, task.is_open()));
    }
    if !task.account.is_empty() {
        children.push(account(index, &task.account));
    }
    children.extend(task.verdict.as_ref().filter(|_| !task.is_busy()).map(|own| verdict(index, own)));
    if task.takes_files {
        children.push(Text::new(of("files-hint"), Message::CloudFilesHint).size(TextSize::Small).muted().into());
    }
    let works_on = task.works_on.clone().map(|what| Text::new(of("works-on"), what).size(TextSize::Small).secondary());
    let mut ways: Vec<Node> = works_on.into_iter().map(Node::from).chain(beside(index, task)).collect();
    if task.can_dismiss {
        ways.push(
            Button::ghost(format!("{DISMISS}#{index}"), Message::CommonClear).sm().press((DISMISS, index)).into(),
        );
    }
    if !task.is_entry_only {
        let label = match task.step {
            CloudTaskStep::Sending => Some(Message::CloudTaskSending),
            CloudTaskStep::Running { .. } => Some(Message::CloudTaskRunning),
            CloudTaskStep::Open | CloudTaskStep::Done { .. } => None,
        };
        let start = task.start.unwrap_or(Message::CloudTaskStart);
        // The last button is the one that says how far it is.
        let start = if task.takes_files {
            Button::new(cloud_task_start(index), start)
        } else {
            Button::primary(cloud_task_start(index), label.unwrap_or(start))
        };
        let start = start.enabled(task.is_open());
        let start = start.blocked(task.waits_for.clone().filter(|_| task.is_open()).map(ChoiceLabel::Text));
        ways.push(start.press((START, index)).into());
        if task.takes_files {
            let pick = Button::primary(format!("{PICK}#{index}"), label.unwrap_or(Message::CloudFilesPick));
            ways.push(pick.enabled(task.is_open()).press((PICK, index)).into());
        }
    }
    if !ways.is_empty() {
        children.push(Stack::row(of("ways")).justify(Justify::End).align(Align::Center).children(ways).into());
    }
    children.extend(made(index, &task.step));
    if let Some(failure) = &task.failure {
        let notice = InlineNotice::new(of("failure"), Tone::Danger, failure.words.clone());
        children.push(notice.actions(way_on(of("failure-way"), index, failure)).into());
    }
    children.extend(task.asks.as_ref().map(|files| asked(index, files)));
    let form = Stack::column(of("form")).gap(12).children(children);
    let title = task.name.clone().unwrap_or_else(|| Message::CloudTaskTitle.into());
    SettingGroup::new(of("group"), title).bare().children(nodes![form]).into()
}

/// The forms `tasks`, one after another.
pub fn forms(tasks: &[CloudTaskView]) -> Vec<Node> {
    let mut first = 0;
    let form = |(index, task): (usize, &CloudTaskView)| {
        let form = view(index, first, task);
        first += task.fields.len();
        form
    };
    tasks.iter().enumerate().map(form).collect()
}

/// What `intent` asks of `tasks`, the forms of the page.
pub fn action(tasks: &[CloudTaskView], intent: UiIntent) -> Option<CloudTaskAction> {
    let UiIntent::Choose { listbox, index } = intent else { return None };
    Some(match listbox {
        START => {
            let task = tasks.get(index).filter(|task| !task.is_entry_only)?;
            CloudTaskAction::Start(task.id.clone()?)
        }
        PICK => CloudTaskAction::Pick(tasks.get(index).filter(|task| task.takes_files)?.id.clone()?),
        AGREE => CloudTaskAction::Agree(tasks.get(index).filter(|task| task.asks.is_some())?.id.clone()?),
        DECLINE => CloudTaskAction::Decline(tasks.get(index).filter(|task| task.asks.is_some())?.id.clone()?),
        CANCEL => {
            let task = tasks.get(index)?;
            CloudTaskAction::Cancel { task: task.id.clone(), request: task.request.clone()? }
        }
        DISMISS => {
            let task = tasks.get(index).filter(|task| task.can_dismiss)?;
            CloudTaskAction::Dismiss { task: task.id.clone(), request: task.request.clone()? }
        }
        COPY => {
            let task = tasks.get(index)?;
            CloudTaskAction::CopyAnswer { task: task.id.clone(), request: task.request.clone()? }
        }
        FILE => {
            let task = tasks.get(index / FILES)?;
            let CloudTaskStep::Done { files, .. } = &task.step else { return None };
            CloudTaskAction::OpenFile { request: task.request.clone()?, file: files.get(index % FILES)?.clone() }
        }
        WAY_ON => {
            let task = tasks.get(index)?;
            let refused = task.verdict.as_ref().and_then(|verdict| verdict.refused.as_ref());
            // The refusal of the task itself stands in the place of what was said before it.
            let way = task.failure.as_ref().or(refused).and_then(|failure| failure.way)?;
            if way == CloudTaskWay::Retry && task.request.is_none() {
                return None;
            }
            CloudTaskAction::GoOn { task: task.id.clone(), request: task.request.clone(), way }
        }
        key => {
            let field = cloud_task_field(key)?;
            let (task, shown) =
                tasks.iter().flat_map(|task| task.fields.iter().map(move |field| (task, field))).nth(field)?;
            let CloudTaskControl::Choice { options, may_be_none, .. } = &shown.control else { return None };
            let value = if *may_be_none {
                match index.checked_sub(1) {
                    None => None,
                    Some(at) => Some(options.get(at)?.0.clone()),
                }
            } else {
                Some(options.get(index)?.0.clone())
            };
            CloudTaskAction::Choose { task: task.id.clone()?, field: shown.name.clone(), value }
        }
    })
}
