//! What was made in the open folder: the documents the chat wrote and the files of its tasks, or the files of every
//! task of the project.

use codepuppy_ui::components::{
    Button, DirectoryRow, Glyph, InlineNotice, Justify, RailEmpty, RailPage, Select, Skeleton, Stack, Status,
    StatusMark, Text, TextSize,
};
use codepuppy_ui::{IconName, Message, Node, Tone, UiIntent, nodes};

use crate::{
    FeatureAction, FilesShown, PRODUCED_KEY, PRODUCED_READ_COMMAND, PRODUCED_SCOPE_KEY, ProducedFileView,
    ProducedState, RUN_FETCH_KEY, RUN_FILES_KEY, ViewProps,
};

/// Whose files the list has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ProducedScope {
    #[default]
    Chat,
    /// Those of every task of the project, whoever ordered it.
    Project,
}

impl ProducedScope {
    pub const ALL: [ProducedScope; 2] = [ProducedScope::Chat, ProducedScope::Project];

    const fn message(self) -> Message {
        match self {
            Self::Chat => Message::WorkspaceProducedChat,
            Self::Project => Message::WorkspaceProducedProject,
        }
    }
}

/// How a file of a task compares with what was saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunFileState {
    Verified,
    Unverified,
    Mismatch,
    /// It is on record and gone from the disk.
    Missing,
    /// It lies there and is on no record.
    Unlisted,
}

/// A file a task made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunFileView {
    pub name: String,
    /// Workspace-relative path.
    pub path: String,
    pub size: Option<String>,
    pub state: RunFileState,
}

/// What one task made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunView {
    pub run: String,
    pub title: String,
    pub files: Vec<RunFileView>,
    pub is_readable: bool,
    /// Why not all of its files are here.
    pub trouble: Option<Message>,
}

/// What is known of the tasks of the project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RunsState {
    #[default]
    Reading,
    Failed,
    Read {
        /// What all of them in the project take, and how many files that is.
        usage: String,
        /// Those that are listed, the latest first.
        runs: Vec<RunView>,
    },
}

/// The tasks on the page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TasksView {
    pub scope: ProducedScope,
    pub runs: RunsState,
}

impl ViewProps {
    /// The documents the chat wrote that are listed: none while the page is about the project.
    fn documents(&self) -> Option<&ProducedState> {
        (self.tasks.scope == ProducedScope::Chat).then_some(&self.produced)
    }

    fn runs(&self) -> &[RunView] {
        if let RunsState::Read { runs, .. } = &self.tasks.runs { runs } else { &[] }
    }

    /// Whether nothing was made, and that is known.
    pub(crate) fn made_nothing(&self) -> bool {
        let has_none = |files: &ProducedState| matches!(files, ProducedState::Files(files) if files.is_empty());
        self.documents().is_none_or(has_none)
            && matches!(&self.tasks.runs, RunsState::Read { runs, .. } if runs.is_empty())
    }
}

/// What a press on the page asks for.
pub(crate) fn intent_action(props: &ViewProps, intent: &UiIntent) -> Option<FeatureAction> {
    if !props.lists(FilesShown::Produced) {
        return None;
    }
    let open = |path: &String| FeatureAction::OpenFile { path: path.clone() };
    match *intent {
        UiIntent::Command(PRODUCED_READ_COMMAND) => {
            let has_failed = props.documents() == Some(&ProducedState::Failed) || props.tasks.runs == RunsState::Failed;
            has_failed.then_some(FeatureAction::ReadProduced)
        }
        UiIntent::Choose { listbox: PRODUCED_SCOPE_KEY, index } => {
            ProducedScope::ALL.get(index).copied().map(FeatureAction::ShowProduced)
        }
        UiIntent::Choose { listbox: PRODUCED_KEY, index } => {
            let Some(ProducedState::Files(files)) = props.documents() else { return None };
            files.get(index).map(|file| open(&file.path))
        }
        UiIntent::Choose { listbox: RUN_FILES_KEY, index } => {
            props.runs().iter().flat_map(|run| &run.files).nth(index).map(|file| open(&file.path))
        }
        UiIntent::Choose { listbox: RUN_FETCH_KEY, index } => {
            let run = props.runs().get(index).filter(|run| run.trouble.is_some())?;
            Some(FeatureAction::FetchRun { run: run.run.clone() })
        }
        _ => None,
    }
}

pub(crate) fn view(props: &ViewProps) -> Vec<Node> {
    let scope = props.tasks.scope;
    let chosen = ProducedScope::ALL.iter().position(|one| *one == scope);
    let scopes = ProducedScope::ALL.map(ProducedScope::message);
    let mut page = nodes![Select::new(PRODUCED_SCOPE_KEY, Message::WorkspaceProducedScope, scopes, chosen).sm()];
    let again = |key: &'static str| Button::new(key, Message::CommonRetry).sm().press(PRODUCED_READ_COMMAND);
    match &props.tasks.runs {
        RunsState::Reading => {}
        RunsState::Failed => page.push(
            InlineNotice::new("workspace/project-state", Tone::Danger, Message::WorkspaceProjectFailed)
                .actions(nodes![again("workspace/project-read")])
                .into(),
        ),
        RunsState::Read { usage, .. } => {
            let label = Text::new("workspace/project-usage:label", Message::WorkspaceProjectUsage);
            let used = Text::new("workspace/project-usage:used", usage.clone());
            let line = nodes![label.size(TextSize::Caption).muted(), used.size(TextSize::Caption).muted()];
            page.push(Stack::row("workspace/project-usage").justify(Justify::Between).children(line).into());
        }
    }
    if props.made_nothing() {
        let words = match scope {
            ProducedScope::Chat => Message::WorkspaceProducedEmpty,
            ProducedScope::Project => Message::WorkspaceProjectEmpty,
        };
        page.push(RailEmpty::new("workspace/produced-state", RailPage::Files, words).into());
        return page;
    }
    match props.documents() {
        Some(ProducedState::Failed) => page.push(
            InlineNotice::new("workspace/produced-state", Tone::Danger, Message::WorkspaceProducedFailed)
                .actions(nodes![again("workspace/produced-read")])
                .into(),
        ),
        Some(ProducedState::Files(files)) if !files.is_empty() => page.push(documents(files)),
        Some(ProducedState::Files(_) | ProducedState::Reading) | None => {}
    }
    let mut first = 0;
    for (index, run) in props.runs().iter().enumerate() {
        page.push(task(index, run, first));
        first += run.files.len();
    }
    if props.documents() == Some(&ProducedState::Reading) || props.tasks.runs == RunsState::Reading {
        page.push(Skeleton::new("workspace/produced-loading").lines(4).into());
    }
    page
}

/// A group under its `title`.
fn group(key: &'static str, title: Text, rows: Vec<Node>) -> Node {
    let rows = Stack::column(format!("{key}-rows")).gap(0).children(rows);
    Stack::column(key).children(nodes![title.size(TextSize::Caption).muted(), rows]).into()
}

/// The documents the chat wrote. Each opens in the preview.
fn documents(files: &[ProducedFileView]) -> Node {
    let row = |(index, file): (usize, &ProducedFileView)| {
        let (status, words) = if file.is_checked {
            (Status::Success, Message::WorkspaceProducedChecked)
        } else {
            (Status::Idle, Message::WorkspaceProducedUnchecked)
        };
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        let place = (name != file.path).then(|| file.path.clone());
        let row = row_of(codepuppy_ui::list_item_key(PRODUCED_KEY, index), name, (status, words));
        row.description(place).open((PRODUCED_KEY, index)).into()
    };
    let title = Text::new("workspace/produced-title", Message::WorkspaceProducedLabel);
    group("workspace/produced", title, files.iter().enumerate().map(row).collect())
}

fn row_of(key: String, name: &str, (status, words): (Status, Message)) -> DirectoryRow {
    let lead = Glyph::new(format!("{key}:mark"), IconName::File);
    let check = StatusMark::new(format!("{key}:check"), status).label(words).pill();
    DirectoryRow::new(key, name.to_owned()).lead(nodes![lead]).badge(nodes![check])
}

/// What the task at `index` made. Its files count on from `first` in the list of all of them.
fn task(index: usize, run: &RunView, first: usize) -> Node {
    let key = codepuppy_ui::list_item_key(RUN_FETCH_KEY, index);
    let mut children = nodes![Text::new(format!("{key}:title"), run.title.clone()).size(TextSize::Caption).muted()];
    if !run.is_readable {
        let words = Message::WorkspaceRunUnreadable;
        children.push(InlineNotice::new(format!("{key}:unreadable"), Tone::Warning, words).into());
    }
    if let Some(words) = run.trouble {
        let again = Button::new(format!("{key}:again"), Message::CommonRetry).sm().press((RUN_FETCH_KEY, index));
        let said = InlineNotice::new(format!("{key}:trouble"), Tone::Warning, words);
        children.push(said.actions(nodes![again]).into());
    }
    let row = |(index, file): (usize, &RunFileView)| {
        let state = match file.state {
            RunFileState::Verified => (Status::Success, Message::WorkspaceRunVerified),
            RunFileState::Unverified => (Status::Warning, Message::WorkspaceRunUnverified),
            RunFileState::Mismatch => (Status::Error, Message::WorkspaceRunMismatch),
            RunFileState::Missing => (Status::Warning, Message::WorkspaceRunMissing),
            RunFileState::Unlisted => (Status::Idle, Message::WorkspaceRunUnlisted),
        };
        let index = first + index;
        let row = row_of(codepuppy_ui::list_item_key(RUN_FILES_KEY, index), &file.name, state);
        row.description(file.size.clone()).open((RUN_FILES_KEY, index)).into()
    };
    if !run.files.is_empty() {
        let rows = run.files.iter().enumerate().map(row).collect();
        children.push(Stack::column(format!("{key}:files")).gap(0).children(rows).into());
    }
    Stack::column(key).children(children).into()
}
