//! One run by itself, over the page of its automation (`automation-run-sheet.tsx` of the released client): how it
//! stands and what can be done about it, what it answered, the files it left, and what is copied for whoever looks for
//! what went wrong. Looking at it again only asks for the same run; running it again begins another one.

use codepuppy_contracts::entities::AutomationRunId;
use codepuppy_ui::components::{
    Button, CollapsibleGroup, DirectoryRow, Glyph, IconButton, InlineNotice, KeyValueCard, KeyValueList, Menu,
    MenuItem, Sheet, Skeleton, Stack, StatusMark, Text, TextSize,
};
use codepuppy_ui::{ChoiceLabel, IconName, Message, Node, Tone, UiIntent, nodes};

use crate::{FeatureAction, Standing, TaskView};

const CLOSE: &str = "automation/run-close";
const LOOK: &str = "automation/run-look";
const STOP: &str = "automation/run-end";
const CHAT: &str = "automation/run-open-chat";
const AGAIN: &str = "automation/run-anew";
const READ: &str = "automation/run-read";
const REPORT: &str = "automation/run-report";
const FILE: &str = "automation/run-file";
const COPY: &str = "automation/run-copy";

/// What a run left in its chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunLeft {
    /// There is nothing to look for: it goes on, or never began.
    Nothing,
    Reading,
    /// The chat cannot be read now, in words with the summary the record keeps.
    Unread(ChoiceLabel),
    /// The chat has it no more.
    Gone,
    Is {
        /// What it answered; empty when it wrote nothing.
        said: String,
        /// The files it wrote or changed, from the project it worked in, and what stands over them; `None` for one that
        /// worked in no project.
        files: Option<(String, Vec<String>)>,
        /// That some of its subagents could not be read.
        unread: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSheetView {
    pub run: AutomationRunId,
    /// The automation and when it began.
    pub title: String,
    pub standing: Standing,
    /// When it began, to the second.
    pub at: String,
    pub started: String,
    pub time: String,
    pub is_running: bool,
    pub is_stopping: bool,
    /// Whether it can be looked at again, and whether that goes on.
    pub looks: Option<bool>,
    pub has_chat: bool,
    pub has_report: bool,
    /// What is to be known of it, one line each.
    pub notices: Vec<(Tone, ChoiceLabel)>,
    pub left: RunLeft,
    /// What is copied for whoever looks for what went wrong.
    pub facts: Vec<(Message, ChoiceLabel)>,
    pub is_copied: bool,
}

fn head(run: &RunSheetView, task: &TaskView) -> Node {
    let mut row = nodes![
        StatusMark::new("automation/run-state", run.standing.status.clone()).label(run.standing.word).pill(),
        Text::new("automation/run-at", run.at.clone()).size(TextSize::Caption).muted().digits().one_line(),
    ];
    if run.is_running {
        let label = if run.is_stopping { Message::AutomationStopping } else { Message::AutomationStopRun };
        row.push(Button::new(STOP, label).sm().icon(IconName::Square).busy(run.is_stopping).press(STOP).into());
    }
    if let Some(is_looking) = run.looks {
        let label = if is_looking { Message::AutomationRunLooksAgain } else { Message::AutomationRunLookAgain };
        row.push(Button::primary(LOOK, label).sm().icon(IconName::Refresh).busy(is_looking).press(LOOK).into());
    }
    if !run.is_running {
        if run.has_chat {
            row.push(
                Button::new(CHAT, Message::AutomationOpenChat).sm().icon(IconName::ArrowUpRight).press(CHAT).into(),
            );
        }
        let again = MenuItem::new(Message::AutomationRunAgain).icon(IconName::Play).press(AGAIN);
        let more = IconButton::new("automation/run-more", IconName::More, Message::AutomationMore).sm().bordered();
        row.push(Menu::new(more).item(again.blocked(task.is_running().then_some(Message::AutomationRunsNow))).into());
    }
    Stack::row("automation/run-head").gap(8).children(row).into()
}

fn section(key: &'static str, title: impl Into<ChoiceLabel>, beside: Vec<Node>, children: Vec<Node>) -> Node {
    let title = Text::new(format!("{key}-title"), title).medium();
    let head = Stack::row(format!("{key}-head")).gap(8).children(nodes![title].into_iter().chain(beside).collect());
    Stack::column(key).gap(8).children(nodes![head].into_iter().chain(children).collect()).into()
}

fn quiet(key: &'static str, words: Message) -> Node {
    Text::new(key, words).size(TextSize::Small).muted().into()
}

fn left(run: &RunSheetView) -> Vec<Node> {
    let again = || Button::new(READ, Message::CommonRetry).xs().icon(IconName::Refresh).press(READ);
    let reply = |children: Vec<Node>| {
        let report = Button::ghost(REPORT, Message::WorkspacePreviewLabel).xs().press(REPORT);
        let beside = if run.has_report { nodes![report] } else { Vec::new() };
        section("automation/run-reply", Message::AutomationRunReply, beside, children)
    };
    match &run.left {
        RunLeft::Nothing => Vec::new(),
        RunLeft::Reading => vec![reply(nodes![Skeleton::new("automation/run-reading").lines(3)])],
        RunLeft::Unread(words) => {
            let notice = InlineNotice::new("automation/run-unread", Tone::Warning, words.clone());
            let notice = notice.actions(nodes![again()]);
            vec![reply(nodes![notice])]
        }
        RunLeft::Gone => {
            vec![reply(nodes![InlineNotice::new("automation/run-gone", Tone::Warning, Message::AutomationRunGone)])]
        }
        RunLeft::Is { said, files, unread } => {
            let said = if said.is_empty() {
                quiet("automation/run-said", Message::AutomationRunNoReply)
            } else {
                Text::new("automation/run-said", said.clone()).size(TextSize::Small).into()
            };
            let mut shown = vec![reply(vec![said])];
            if let Some(words) = unread {
                let notice = InlineNotice::new("automation/run-helpers", Tone::Warning, words.clone());
                shown.push(notice.actions(nodes![again()]).into());
            }
            if let Some((title, files)) = files {
                let rows: Vec<Node> = if files.is_empty() {
                    vec![quiet("automation/run-no-files", Message::AutomationRunNoFiles)]
                } else {
                    files.iter().enumerate().map(|(at, path)| file(at, path, run.has_chat)).collect()
                };
                shown.push(section("automation/run-files", title.clone(), Vec::new(), rows));
            }
            shown
        }
    }
}

fn file(at: usize, path: &str, can_open: bool) -> Node {
    let key = format!("{FILE}-{at}");
    let name = path.rsplit('/').next().unwrap_or(path).to_owned();
    let icon = Glyph::new(format!("{key}-icon"), IconName::FileText).size(16);
    let row = DirectoryRow::new(key, name).description(path.to_owned()).lead(nodes![icon]);
    let open = Button::ghost(format!("{FILE}#{at}"), Message::WorkspacePreviewLabel).xs().press((FILE, at));
    if can_open { row.actions(nodes![open]).into() } else { row.into() }
}

pub(crate) fn view(run: &RunSheetView, task: &TaskView) -> Node {
    let notice = |(at, (tone, words)): (usize, &(Tone, ChoiceLabel))| {
        InlineNotice::new(format!("automation/run-notice-{at}"), *tone, words.clone()).into()
    };
    let numbers = KeyValueCard::new("automation/run-numbers")
        .item(Message::AutomationColumnStarted, run.started.clone())
        .item(Message::AutomationRunTook, run.time.clone())
        .item(Message::AutomationRunPlace, Message::AutomationPlaceLocal);
    let facts = run
        .facts
        .iter()
        .fold(KeyValueList::new("automation/run-facts"), |list, (label, value)| list.item(*label, value.clone()));
    let (label, icon) = if run.is_copied {
        (Message::AutomationRunDiagnosisCopied, IconName::Check)
    } else {
        (Message::AutomationRunDiagnosisCopy, IconName::Copy)
    };
    let copy = Button::new(COPY, label).xs().icon(icon).press(COPY);
    let diagnosis = CollapsibleGroup::new("automation/run-diagnosis", Message::AutomationRunDiagnosis)
        .note(Message::AutomationRunKindLocal)
        .children(nodes![facts, Stack::row("automation/run-diagnosis-ways").children(nodes![copy])]);
    let mut children = vec![head(run, task)];
    children.extend(run.notices.iter().enumerate().map(notice));
    children.push(numbers.into());
    children.extend(left(run));
    children.push(diagnosis.into());
    Sheet::new("automation/run", run.title.clone()).close(CLOSE).children(children).into()
}

pub(crate) fn action(run: &RunSheetView, task: &TaskView, intent: UiIntent) -> Option<FeatureAction> {
    let id = || run.run.clone();
    Some(match intent {
        UiIntent::Command(CLOSE) => FeatureAction::CloseRun,
        UiIntent::Command(LOOK) => FeatureAction::LookAtRun(id()),
        UiIntent::Command(STOP) => FeatureAction::CancelRun(id()),
        UiIntent::Command(CHAT) => FeatureAction::OpenRunChat(id()),
        UiIntent::Command(AGAIN) => FeatureAction::RunNow(task.id.clone()),
        UiIntent::Command(READ) => FeatureAction::ReadRun(id()),
        UiIntent::Command(REPORT) => FeatureAction::ShowReport(id()),
        UiIntent::Command(COPY) => FeatureAction::CopyRun(id()),
        UiIntent::Choose { listbox: FILE, index } => match &run.left {
            RunLeft::Is { files: Some((_, files)), .. } => {
                FeatureAction::OpenRunFile { run: id(), path: files.get(index)?.clone() }
            }
            _ => return None,
        },
        _ => return None,
    })
}
