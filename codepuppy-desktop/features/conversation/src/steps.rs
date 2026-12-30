//! The steps of a turn: what the model thought, which tools it used and what it said in passing. Each is a
//! line, and all of them stand behind one that says how much it was. While the turn runs that one says what it
//! is at.

use codepuppy_contracts::session::{AnsweredQuestion, FailureCause, StepResult};
use codepuppy_ui::components::{
    Align, Button, Loader, Markdown, Meter, Picture, Stack, StepDetail, StepIcon, StepsNow, Text, TextSize, TurnStep,
    TurnStepState, TurnSteps,
};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Message, Node, UiIntent};

use crate::failure;
use crate::turns::{item_key, mark, written};
use crate::{
    CONNECTOR_TASKS, ConnectorCallView, FeatureAction, LINKS, OPENS, SIGN_INS, STEPS, SubagentModelView, TaskStateView,
    TaskView, TimeView, TimelineItemView, TimelineRowView, ToolCardView, ToolSourceView, ToolStatusView, VIEWS,
    WaitsFor,
};

/// How many calls stand behind one line at most.
const MOST_TOGETHER: usize = 24;
/// A call that took more milliseconds says how long it took.
const LONG: i64 = 10_000;

/// The turn the steps belong to.
#[derive(Clone, Debug, Default)]
pub(crate) struct Course {
    pub(crate) goes_on: bool,
    /// What it waits for the user for while it does.
    pub(crate) waits_for: Option<WaitsFor>,
    /// Why it cannot go on by itself just now.
    pub(crate) held_up_by: Option<ChoiceLabel>,
    /// Whether its answer has begun.
    pub(crate) is_answering: bool,
    /// Whether its engine was gone before it was done.
    pub(crate) is_cut_off: bool,
    /// Whether it broke off, which its notice says.
    pub(crate) has_failed: bool,
    /// Whether the times in what it says lead somewhere.
    pub(crate) has_recording: bool,
    pub(crate) time: TimeView,
}

type Call<'a> = (&'a TimelineRowView, &'a ToolCardView);

enum Step<'a> {
    /// Thoughts one after another, with how long all of them took.
    Thought { first: &'a TimelineRowView, texts: Vec<&'a str>, time: TimeView, is_over: bool },
    /// Calls of one kind, one after another.
    Calls(Vec<Call<'a>>),
    /// What was said between two others.
    Said(&'a TimelineRowView, &'a str),
}

impl Step<'_> {
    fn is_over(&self) -> bool {
        match self {
            Step::Thought { is_over, .. } => *is_over,
            Step::Calls(calls) => calls.iter().all(|(_, card)| is_over(card)),
            Step::Said(..) => true,
        }
    }
}

const fn is_over(card: &ToolCardView) -> bool {
    !matches!(card.status, ToolStatusView::Running | ToolStatusView::Waiting)
}

/// Whether `card` has a line of its own. The list of what is to do and a question that waits stand over the
/// composer.
pub(crate) fn is_step(card: &ToolCardView) -> bool {
    let waits = !is_over(card);
    let is_builtin = card.source == ToolSourceView::Builtin;
    !(is_builtin && (card.name == "todowrite" || (card.name == "question" && waits)))
}

/// The sign of a tool of ours and what it does; `None` for one there are no words for.
fn known(card: &ToolCardView) -> Option<(StepIcon, Message)> {
    let name = card.name.as_str();
    Some(match card.source {
        ToolSourceView::Builtin => match name {
            "read" => (StepIcon::Read, Message::StepRead),
            "list" => (StepIcon::List, Message::StepList),
            "glob" => (StepIcon::Glob, Message::StepGlob),
            "grep" => (StepIcon::Search, Message::StepGrep),
            "webfetch" => (StepIcon::Link, Message::StepPage),
            "websearch" => (StepIcon::Web, Message::StepSearch),
            "bash" | "shell" => (StepIcon::Terminal, Message::StepCommand),
            "edit" | "multiedit" => (StepIcon::Edit, Message::StepEdit),
            "write" => (StepIcon::Write, Message::StepWrite),
            "patch" | "apply_patch" => (StepIcon::Edit, Message::StepPatch),
            "skill" => (StepIcon::Skill, Message::StepSkill),
            "task" | "subagent" => (StepIcon::Task, Message::StepTask),
            "question" => (StepIcon::Question, Message::StepQuestion),
            _ => return None,
        },
        ToolSourceView::Cloud => {
            let does = match name.strip_prefix("cloud_").unwrap_or(name) {
                "web_search" => Message::StepSearch,
                "dispatch" => Message::StepCloudDispatch,
                "status" => Message::StepCloudStatus,
                "await" => Message::StepCloudAwait,
                "artifacts" => Message::StepCloudArtifacts,
                "cancel" => Message::StepCloudCancel,
                "web_fetch" => Message::StepCloudPage,
                "vision" => Message::StepCloudVision,
                "decide" => Message::StepCloudDecide,
                "account_status" => Message::StepCloudAccount,
                "image_generate" => Message::StepCloudImage,
                "video_understand" => Message::StepCloudVideo,
                "schedule_create" => Message::StepCloudScheduleCreate,
                "schedule_list" => Message::StepCloudScheduleList,
                "schedule_delete" => Message::StepCloudScheduleDelete,
                _ => return None,
            };
            (StepIcon::Cloud, does)
        }
        ToolSourceView::Bundled | ToolSourceView::Connector(_) | ToolSourceView::Plugin | ToolSourceView::Unknown => {
            return None;
        }
    })
}

/// The sign of `card` and the words before what it is about: what a tool of ours does, whose any other is.
fn lead(card: &ToolCardView) -> (StepIcon, Option<ChoiceLabel>) {
    let (icon, words) = names(card);
    (icon, card.progress.as_ref().map(|progress| progress.does.into()).or(words))
}

/// [`lead`] of a call that does not tell how far it is.
fn names(card: &ToolCardView) -> (StepIcon, Option<ChoiceLabel>) {
    if let Some((icon, does)) = known(card) {
        return (icon, Some(does.into()));
    }
    match &card.source {
        ToolSourceView::Builtin | ToolSourceView::Bundled => (StepIcon::Own, Some(Message::StepFromBuiltin.into())),
        ToolSourceView::Cloud => (StepIcon::Own, Some(Message::StepFromCloud.into())),
        ToolSourceView::Connector(name) if name.is_empty() => {
            (StepIcon::Connector, Some(Message::StepOfConnector.into()))
        }
        ToolSourceView::Connector(name) => (StepIcon::Connector, Some(name.clone().into())),
        ToolSourceView::Plugin => (StepIcon::Plugin, Some(Message::StepOfPlugin.into())),
        ToolSourceView::Unknown => (StepIcon::Unknown, None),
    }
}

/// What the call is about, short enough for its line, and whether that is code. A command is told by what the
/// model says of it: the command itself stands behind the line.
fn object(card: &ToolCardView) -> (&str, bool) {
    if let Some(progress) = &card.progress {
        return (&progress.amount, false);
    }
    let Some((_, does)) = known(card) else { return (&card.name, false) };
    if let (Message::StepCommand, Some(purpose)) = (does, &card.purpose) {
        return (purpose, false);
    }
    let is_code = !matches!(does, Message::StepTask | Message::StepQuestion | Message::StepSkill);
    let about = card.summary.as_deref().unwrap_or_default();
    let about = match does {
        Message::StepRead => about.rsplit(['/', '\\']).next().unwrap_or(about),
        Message::StepPage | Message::StepCloudPage => {
            about.strip_prefix("https://").or_else(|| about.strip_prefix("http://")).unwrap_or(about)
        }
        _ => about,
    };
    (about, is_code)
}

/// Whether both are told in the same words.
fn is_alike(one: &ToolCardView, other: &ToolCardView) -> bool {
    one.source == other.source
        && one.work_model == other.work_model
        && one.status.left_behind() == other.status.left_behind()
        && match (known(one), known(other)) {
            (Some(one), Some(other)) => one == other,
            (None, None) => one.name == other.name,
            _ => false,
        }
}

/// The steps `rows` make. What is alike and over stands together until something is said in between.
fn together<'a>(rows: &[&'a TimelineRowView]) -> Vec<Step<'a>> {
    let mut steps: Vec<Step<'a>> = Vec::new();
    for row in rows {
        match (&row.item, steps.last_mut()) {
            (
                TimelineItemView::Reasoning { summary, time: more, is_streaming: false },
                Some(Step::Thought { texts, time, is_over: true, .. }),
            ) => {
                texts.push(summary);
                time.took = match (time.took, more.took) {
                    (Some(before), Some(more)) => Some(before.saturating_add(more)),
                    (before, more) => before.or(more),
                };
            }
            (TimelineItemView::Reasoning { summary, time, is_streaming }, _) => {
                steps.push(Step::Thought { first: row, texts: vec![summary], time: *time, is_over: !is_streaming });
            }
            (TimelineItemView::ToolCard(card), Some(Step::Calls(calls)))
                if calls.len() < MOST_TOGETHER
                    && is_over(card)
                    && calls.last().is_some_and(|(_, last)| is_over(last) && is_alike(last, card)) =>
            {
                calls.push((row, card));
            }
            (TimelineItemView::ToolCard(card), _) => steps.push(Step::Calls(vec![(row, card)])),
            (TimelineItemView::AssistantText { text, .. }, _) => steps.push(Step::Said(row, text)),
            _ => {}
        }
    }
    steps
}

/// The heading a thought begins with, if it has one. While it is written its first line has to be whole.
fn heading(thought: &str, is_over: bool) -> Option<String> {
    let thought = thought.trim_start();
    let line = match thought.split_once('\n') {
        Some((line, _)) => line.trim(),
        None if is_over => thought.trim(),
        None => return None,
    };
    let level = line.len() - line.trim_start_matches('#').len();
    let bold = |mark: &str| line.strip_prefix(mark)?.strip_suffix(mark).filter(|inside| !inside.contains(mark));
    let words = match level {
        1..=6 => line[level..].strip_prefix([' ', '\t'])?.trim_end_matches('#'),
        _ => bold("**").or_else(|| bold("__"))?,
    };
    let words = words.replace(['*', '`', '~'], "");
    Some(words.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|words| !words.is_empty())
}

/// Whose the tool is and where it ran.
fn origin(card: &ToolCardView, catalog: &I18nCatalog) -> String {
    let whose = catalog.text(match card.source {
        ToolSourceView::Builtin | ToolSourceView::Bundled => Message::StepFromBuiltin,
        ToolSourceView::Cloud => Message::StepFromCloud,
        ToolSourceView::Connector(_) | ToolSourceView::Plugin | ToolSourceView::Unknown => Message::StepFromThirdParty,
    });
    if card.source == ToolSourceView::Unknown {
        return whose.to_owned();
    }
    let place = if card.is_remote { Message::StepRanInCloud } else { Message::StepRanHere };
    format!("{whose} · {}", catalog.text(place))
}

/// Half-line description of which model a subagent works on, who pays, and any unused suggestion.
fn work_model_words(work: &SubagentModelView, catalog: &I18nCatalog) -> String {
    let payer = catalog.text(work.payer);
    match &work.instead_of {
        Some(instead_of) => {
            let not_used = catalog.filled(Message::StepModelInsteadOf, instead_of);
            format!("{} · {payer} · {not_used}", work.model)
        }
        None => format!("{} · {payer}", work.model),
    }
}

/// What `card`, which `does` what there are words for, was about and what it gave.
fn gave((row, card): Call<'_>, does: Message) -> Option<StepDetail> {
    let about = card.summary.clone().filter(|about| !about.is_empty());
    match (card.result.as_deref(), does) {
        (Some(StepResult::Wrote { text, .. }), _) => {
            Some(StepDetail::Command { line: about.unwrap_or_default(), wrote: text.clone() })
        }
        (Some(StepResult::Changed { rows: None, .. }), _) => Some(StepDetail::Note(Message::StepChangeTooLarge.into())),
        (Some(StepResult::Changed { rows: Some(rows), .. }), _) if !rows.all.is_empty() => {
            Some(StepDetail::Change(rows.clone()))
        }
        (Some(StepResult::Written { path, text, lines }), _) => {
            Some(StepDetail::Written { path: path.clone(), text: text.clone(), lines: *lines })
        }
        (Some(StepResult::Files(files)), _) if !files.all.is_empty() => Some(StepDetail::Files(files.clone())),
        (Some(StepResult::Lines(lines)), _) if !lines.all.is_empty() => Some(StepDetail::Lines(lines.clone())),
        (Some(StepResult::Pages(pages)), _) if !pages.all.is_empty() => {
            Some(StepDetail::Pages { pages: pages.clone(), list: LINKS, from: mark(&row.part) })
        }
        (Some(StepResult::Answers(asked)), _) if !asked.is_empty() => Some(StepDetail::Answers(asked.clone())),
        (_, Message::StepCommand) => about.map(|line| StepDetail::Command { line, wrote: "".into() }),
        _ => about.map(StepDetail::Output),
    }
}

/// What `card` leads to and what that is called: the chat of the subagent it sent out, or the file it wrote.
pub(crate) fn opens(card: &ToolCardView) -> Option<(Message, FeatureAction)> {
    let does = known(card)?.1;
    let is_over = !matches!(card.status, ToolStatusView::Running | ToolStatusView::Waiting);
    match does {
        Message::StepTask => Some((Message::StepOpenChat, FeatureAction::OpenChat(*card.chat.clone()?))),
        Message::StepEdit | Message::StepWrite if is_over => {
            Some((Message::StepOpenFile, FeatureAction::OpenLink(link_to(card.file.as_deref()?))))
        }
        _ => None,
    }
}

/// The link that leads to the file at `path`, whatever is in its name.
pub(crate) fn link_to(path: &str) -> String {
    let path = path.replace('%', "%25").replace('?', "%3F").replace('#', "%23");
    if path.starts_with('/') { path } else { format!("./{path}") }
}

/// What the line of `card` opens to.
fn behind((row, card): Call<'_>, catalog: &I18nCatalog) -> Vec<StepDetail> {
    let about = known(card).and_then(|(_, does)| gave((row, card), does));
    let said = card.error.as_deref().cloned().filter(|said| !said.is_empty());
    let why = match (&card.cause, said) {
        // The words of the engine are for the model there, and those of a tool nobody vouches for are not shown.
        (Some(FailureCause::NotAnswered), _) => {
            let words = [Message::FailureNotAnswered, Message::FailureNotAnsweredWhy].map(|words| catalog.text(words));
            Some(StepDetail::Note(words.join("\n").into()))
        }
        (cause, Some(said)) => Some(match cause.as_ref().and_then(|cause| failure::why(cause, catalog)) {
            Some(why) => {
                let is_enough = matches!(cause, Some(FailureCause::KeptIn { .. }));
                StepDetail::Because { why: why.into(), said, is_enough }
            }
            None => StepDetail::Error(said),
        }),
        (_, None) => None,
    };
    let model = card.work_model.as_deref().map(|work| StepDetail::Note(work_model_words(work, catalog).into()));
    let hidden = (about.is_none() && why.is_none() && model.is_none()).then(|| {
        StepDetail::Note(
            match card.source {
                ToolSourceView::Builtin | ToolSourceView::Bundled | ToolSourceView::Cloud => Message::StepHiddenOwn,
                ToolSourceView::Plugin => Message::StepHiddenPlugin,
                ToolSourceView::Connector(_) | ToolSourceView::Unknown => Message::StepHiddenConnector,
            }
            .into(),
        )
    });
    let sign_in = card.sign_in.is_some().then(|| StepDetail::Act {
        words: Message::CustomizationAuthorize.into(),
        press: UiIntent::Choose { listbox: SIGN_INS, index: mark(&row.part) },
    });
    let open = opens(card).map(|(words, _)| StepDetail::Open {
        words: words.into(),
        press: UiIntent::Choose { listbox: OPENS, index: mark(&row.part) },
    });
    let origin = StepDetail::Origin(origin(card, catalog).into());
    about.into_iter().chain(why).chain(model).chain(hidden).chain(sign_in).chain(open).chain([origin]).collect()
}

/// What the user answered, at the end of a line: so much of it that the line stays one.
fn chosen(asked: &AnsweredQuestion, catalog: &I18nCatalog) -> Option<ChoiceLabel> {
    const LETTERS: usize = 48;
    let answers = asked.answers().collect::<Vec<_>>().join(catalog.text(Message::CommonListSeparator));
    let answers = answers.split_whitespace().collect::<Vec<_>>().join(" ");
    let shown = match answers.char_indices().nth(LETTERS) {
        Some((end, _)) => format!("{}…", &answers[..end]),
        None => answers,
    };
    (!shown.is_empty()).then(|| catalog.filled(Message::StepYouChose, &shown).into())
}

/// What a connector goes on with, keyed `key`: how it stands, what there is to know and, until it is over, what ends
/// it by a press of `cancel`. What is not over stands away from its call and names the tool.
fn task_card(key: &str, task: &TaskView, cancel: (&'static str, usize), catalog: &I18nCatalog) -> Node {
    let state = match (task.state, task.percent) {
        (TaskStateView::Working, Some(percent)) => catalog.filled(Message::ConnectorTaskProgress, &percent.to_string()),
        (state, _) => catalog
            .text(match state {
                TaskStateView::Working => Message::ConnectorTaskWorking,
                TaskStateView::NeedsInput => Message::ConnectorTaskNeedsInput,
                TaskStateView::Reconnecting => Message::ConnectorTaskReconnecting,
                TaskStateView::NeedsSignIn => Message::ConnectorTaskNeedsSignIn,
                TaskStateView::Cancelling => Message::ConnectorTaskCancelling,
                TaskStateView::NotCancelled => Message::ConnectorTaskNotCancelled,
                TaskStateView::Done => Message::ConnectorTaskDone,
                TaskStateView::Failed => Message::ConnectorTaskFailed,
                TaskStateView::Cancelled => Message::ConnectorTaskCancelled,
                TaskStateView::Lost => Message::ConnectorTaskLost,
            })
            .to_owned(),
    };
    let is_over = task.state.is_over();
    let of = (!is_over).then(|| task.tool.clone());
    let words = [of, Some(state), task.detail.clone()].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let line = |name: &str, words: &str| {
        Text::new(format!("{key}:{name}"), words.to_owned()).size(TextSize::Small).secondary()
    };
    let head: Node = match task.percent {
        None if !is_over => Loader::new(format!("{key}:words"), words.clone()).into(),
        _ => line("words", &words).into(),
    };
    let cancel = (!is_over).then(|| {
        let words = if task.is_ending { Message::ConnectorTaskCancelling } else { Message::ConnectorTaskCancel };
        Button::new(format!("{key}:cancel"), words).xs().enabled(!task.is_ending).press(cancel).into()
    });
    let head = Stack::row(format!("{key}:head"))
        .gap(8)
        .align(Align::Center)
        .children([head].into_iter().chain(cancel).collect());
    let share = task
        .percent
        .filter(|_| !is_over)
        .map(|percent| Meter::new(format!("{key}:progress"), words, u64::from(percent), 100).plain().slim().into());
    let result = task.result.as_ref().map(|result| line("result", result).into());
    let made = task.made.iter().enumerate().map(|(at, name)| line(&format!("made-{at}"), name).into());
    let parts = [head.into()].into_iter().chain(share).chain(result).chain(made);
    Stack::column(key.to_owned()).gap(4).children(parts.collect()).into()
}

/// The tasks of a call that are over, or those that are not.
fn tasks((row, card): Call<'_>, are_over: bool, catalog: &I18nCatalog) -> impl Iterator<Item = Node> {
    let (key, mark) = (item_key(&row.part), mark(&row.part));
    let tasks = card.tasks.iter().enumerate().filter(move |(_, task)| task.state.is_over() == are_over);
    tasks.map(move |(at, task)| task_card(&format!("{key}:task-{at}"), task, (CONNECTOR_TASKS, mark + at), catalog))
}

/// What stands under the line of a call: what came of the tasks it went on with, and what opens the views of connectors.
fn under(one: Call<'_>, catalog: &I18nCatalog) -> Vec<Node> {
    let (row, card) = one;
    let (key, mark) = (item_key(&row.part), mark(&row.part));
    let views = card.connector_calls.iter().enumerate().filter(|(_, call)| call.view.is_some());
    let is_alone = views.clone().count() == 1;
    let views = views.map(|(at, call)| {
        let words = catalog.text(Message::ConnectorViewOpen);
        let words = if is_alone { words.to_owned() } else { format!("{words} · {}", call.tool) };
        Button::new(format!("{key}:view-{at}"), words).sm().press((VIEWS, mark + at)).into()
    });
    tasks(one, true, catalog).chain(views).collect()
}

/// How long the longest of `calls` took, if that is worth a word.
fn length(calls: &[Call<'_>], catalog: &I18nCatalog) -> Option<ChoiceLabel> {
    let longest = calls.iter().filter_map(|(_, card)| card.time.took).max();
    longest.filter(|took| *took > LONG).map(|took| catalog.duration(took).into())
}

/// The icon of the tool of a connector `card` is about; of a script that used more than one there is none for all of it.
fn picture(card: &ToolCardView) -> Option<Picture> {
    let (first, more) = card.connector_calls.split_first()?;
    let is_same = |other: &ConnectorCallView| (&other.connector, &other.tool) == (&first.connector, &first.tool);
    first.icon.clone().filter(|_| more.iter().all(is_same))
}

/// The line of one call.
fn call((row, card): Call<'_>, catalog: &I18nCatalog) -> TurnStep {
    let (icon, words) = lead(card);
    let (about, is_code) = object(card);
    let (state, end) = match card.status {
        ToolStatusView::Waiting => (TurnStepState::Waiting, Some(Message::StepWaits)),
        ToolStatusView::Running => (TurnStepState::Running, Some(Message::StepRunning)),
        ToolStatusView::Done => (TurnStepState::Done, None),
        ToolStatusView::Error if card.cause == Some(FailureCause::NotAnswered) => {
            (TurnStepState::Failed, Some(Message::StepNotAnswered))
        }
        ToolStatusView::Error if known(card).is_some_and(|(_, does)| does == Message::StepPage) => {
            (TurnStepState::Failed, Some(Message::StepNotOpened))
        }
        ToolStatusView::Error => (TurnStepState::Failed, Some(Message::StepFailed)),
        left @ (ToolStatusView::Unknown | ToolStatusView::NotRun) => (TurnStepState::Failed, left.left_behind()),
    };
    let looks_for = known(card).is_some_and(|(_, does)| matches!(does, Message::StepGlob | Message::StepGrep));
    let is_nothing = looks_for
        && match card.result.as_deref() {
            Some(StepResult::Files(files)) => files.all.is_empty(),
            Some(StepResult::Lines(lines)) => lines.all.is_empty(),
            _ => false,
        };
    let (words, changed, gave) = match card.result.as_deref() {
        _ if is_nothing => (words, None, Some(Message::StepNotFound.into())),
        Some(StepResult::Written { text, lines, .. }) if !text.is_cut => {
            (words, u32::try_from(*lines).ok().map(|lines| (lines, 0)), None)
        }
        Some(StepResult::Wrote { exit: Some(code), .. }) if *code != 0 => {
            (words, None, Some(catalog.filled(Message::StepExit, &code.to_string()).into()))
        }
        Some(StepResult::Changed { added, removed, .. }) => (words, Some((*added, *removed)), None),
        Some(StepResult::Answers(asked)) => (words, None, asked.first().and_then(|asked| chosen(asked, catalog))),
        // How many there are says more than that there are some.
        Some(StepResult::Files(files)) if known(card).is_some_and(|(_, does)| does == Message::StepPatch) => {
            let lines = files.all.iter().filter_map(|file| file.fate);
            let lines = lines.fold((0, 0), |(added, removed), (_, more, less)| (added + more, removed + less));
            let count = files.all.len().to_string();
            (Some(catalog.filled(Message::StepPatchFiles, &count).into()), Some(lines), None)
        }
        _ => (words, None, None),
    };
    let model = card.work_model.as_deref().map(|work| ChoiceLabel::from(work_model_words(work, catalog)));
    let place = card.is_remote.then_some(Message::StepRanInCloud).map(ChoiceLabel::from);
    let step = TurnStep::new(item_key(&row.part)).icon(icon).verb(words).object(about).code(is_code).state(state);
    let step = step.picture(picture(card)).changed(changed);
    let end = model
        .into_iter()
        .chain(place)
        .chain(end.map(ChoiceLabel::from))
        .chain(gave)
        .chain(length(&[(row, card)], catalog));
    let step = step.end(end.collect()).detail(behind((row, card), catalog)).under(under((row, card), catalog));
    match card.expanded {
        Some(is_open) => step.open(is_open, (STEPS, mark(&row.part))),
        None => step,
    }
}

/// The line of several calls of one kind.
fn calls(calls: &[Call<'_>], first: Call<'_>, catalog: &I18nCatalog) -> TurnStep {
    let (row, card) = first;
    let count = calls.len().to_string();
    let times = |words: &str| format!("{words} {}", catalog.filled(Message::StepTimes, &count));
    let (icon, words) = lead(card);
    let (words, about) = match (known(card), &card.source) {
        (Some((_, Message::StepRead)), _) => (Some(catalog.filled(Message::StepReadFiles, &count)), None),
        (Some((_, Message::StepEdit)), _) => (Some(catalog.filled(Message::StepEditFiles, &count)), None),
        (Some((_, Message::StepWrite)), _) => (Some(catalog.filled(Message::StepWriteFiles, &count)), None),
        (None, ToolSourceView::Connector(_) | ToolSourceView::Plugin | ToolSourceView::Unknown) => {
            (words.map(|words| said(&words, catalog)), Some(times(&card.name)))
        }
        _ => (words.map(|words| times(&said(&words, catalog))), None),
    };
    let failed = calls.iter().filter(|(_, card)| card.status == ToolStatusView::Error).count();
    let (state, end) = match failed {
        // They stand together only when that is so of all of them.
        0 => match card.status.left_behind() {
            Some(left) => (TurnStepState::Failed, Some(left.into())),
            None => (TurnStepState::Done, None),
        },
        all if all == calls.len() => (TurnStepState::Failed, Some(ChoiceLabel::from(Message::StepAllFailed))),
        some => (TurnStepState::Failed, Some(catalog.filled(Message::StepSomeFailed, &some.to_string()).into())),
    };
    let place = card.is_remote.then_some(Message::StepRanInCloud).map(ChoiceLabel::from);
    TurnStep::new(format!("{}:group", item_key(&row.part)))
        .icon(icon)
        .verb(words)
        .object(about.unwrap_or_default())
        .state(state)
        .end(place.into_iter().chain(end).chain(length(calls, catalog)).collect())
        .steps(calls.iter().map(|one| call(*one, catalog).into()).collect())
}

fn said(words: &ChoiceLabel, catalog: &I18nCatalog) -> String {
    match words {
        ChoiceLabel::Message(key) => catalog.text_or_key(key).to_owned(),
        ChoiceLabel::Text(text) => text.clone(),
    }
}

/// What is said in passing: it stands back behind the answer.
fn aside(row: &TimelineRowView, text: &str, has_recording: bool) -> Markdown {
    written(row, text, has_recording).quiet()
}

/// What the turn does now.
fn doing(steps: &[Step<'_>], catalog: &I18nCatalog) -> StepsNow {
    let calls = steps.iter().flat_map(|step| match step {
        Step::Calls(calls) => calls.as_slice(),
        Step::Thought { .. } | Step::Said(..) => &[],
    });
    let running: Vec<&ToolCardView> = calls.map(|(_, card)| *card).filter(|card| !is_over(card)).collect();
    let (words, about) = match (running.last(), steps.last()) {
        (Some(last), _) => {
            let count = running.iter().filter(|card| is_alike(card, last)).count();
            match &last.progress {
                Some(progress) if count == 1 => {
                    (progress.does.into(), Some(progress.amount.clone()).filter(|amount| !amount.is_empty()))
                }
                _ => (uses(last, count, catalog), None),
            }
        }
        (None, Some(Step::Thought { texts, is_over: false, .. })) => {
            (Message::StepNowThinking.into(), texts.last().and_then(|thought| heading(thought, false)))
        }
        (None, _) => (Message::StepNowThinking.into(), None),
    };
    // Calls that run side by side are one step, and what was said is none.
    let done = steps.iter().filter(|step| !matches!(step, Step::Said(..)) && step.is_over()).count();
    let number = done + usize::from(steps.iter().any(|step| !step.is_over()));
    let step = (number > 0).then(|| catalog.filled(Message::ConversationStepsAt, &number.to_string()).into());
    StepsNow::Doing { words, object: about, step }
}

/// That `count` calls like `card` run.
fn uses(card: &ToolCardView, count: usize, catalog: &I18nCatalog) -> ChoiceLabel {
    let count = (count > 1).then(|| count.to_string());
    let one_or_many = |one: Message, many: Message| match &count {
        Some(count) => catalog.filled(many, count).into(),
        None => one.into(),
    };
    let with = |doing: String, many: Message| match &count {
        Some(count) => format!("{doing} {}", catalog.filled(many, count)).into(),
        None => doing.into(),
    };
    match known(card) {
        Some((_, Message::StepSearch)) => one_or_many(Message::StepNowSearching, Message::StepNowSearches),
        Some((_, Message::StepCommand)) => one_or_many(Message::StepNowCommand, Message::StepNowCommands),
        Some((_, Message::StepPage)) => one_or_many(Message::StepNowPage, Message::StepNowPages),
        Some((_, does)) => with(catalog.filled(Message::StepNow, catalog.text(does)), Message::StepNowItems),
        None => with(catalog.filled(Message::StepNowCalling, &card.name), Message::StepNowCalls),
    }
}

/// The line over the steps `rows` with the steps behind it, keyed `key`, and what still goes on in the background after
/// them, which nobody has to open anything for. Nothing when a turn that is over took none.
pub(crate) fn node(key: String, rows: &[&TimelineRowView], course: Course, catalog: &I18nCatalog) -> Vec<Node> {
    let Course { goes_on, waits_for, held_up_by, is_answering, has_failed, has_recording, time, .. } = course;
    let steps = together(rows);
    if steps.is_empty() && !goes_on {
        return Vec::new();
    }
    let cards = rows.iter().filter_map(|row| match &row.item {
        TimelineItemView::ToolCard(card) => Some(card),
        _ => None,
    });
    let used = cards.clone().count();
    let failed = cards.filter(|card| card.status == ToolStatusView::Error).count();
    let words = match (used, goes_on, waits_for, &held_up_by) {
        (_, true, None, Some(why)) => why.clone(),
        (0, true, ..) if steps.is_empty() => Message::ConversationTurnRunning.into(),
        (0, ..) => ChoiceLabel::from(Message::ConversationSteps),
        (used, ..) => catalog.filled(Message::ConversationStepsDone, &used.to_string()).into(),
    };
    let missed =
        (failed > 0 && !has_failed).then(|| catalog.filled(Message::ConversationStepsFailed, &failed.to_string()));
    // Nothing of a turn that is over still runs, though its call may never have said so.
    let since = |time: &TimeView| time.since().filter(|_| goes_on);
    let lines = steps.iter().map(|step| -> Node {
        match step {
            Step::Thought { first, texts, time, is_over } => {
                let line = TurnStep::new(item_key(&first.part)).icon(StepIcon::Thought);
                let line = match time.took {
                    _ if !is_over => line.verb(Message::StepThinking).state(TurnStepState::Running).since(since(time)),
                    Some(took) => {
                        let seconds = (took + 500) / 1000;
                        line.verb(catalog.filled(Message::StepThoughtFor, &seconds.to_string()))
                    }
                    None => line.verb(Message::StepThought),
                };
                let about = if *is_over { heading(texts[0], true) } else { None };
                let detail = vec![StepDetail::Thought(texts.join("\n\n"))];
                line.object(about.unwrap_or_default()).detail(detail).into()
            }
            Step::Calls(all) => match all.as_slice() {
                [one] => call(*one, catalog).since(since(&one.1.time)).into(),
                several => calls(several, several[0], catalog).into(),
            },
            Step::Said(row, text) => aside(row, text, has_recording).into(),
        }
    });
    let line = TurnSteps::new(key, words).failed(missed).answering(is_answering).steps(lines.collect());
    let line = line.since(since(&time));
    let line = match (waits_for, held_up_by) {
        _ if !goes_on => line.took(time.took.map(|took| catalog.duration(took))),
        (None, None) => line.running(doing(&steps, catalog), Message::ConversationTurnRunning),
        (None, Some(why)) => line.running(StepsNow::Doing { words: why.clone(), object: None, step: None }, why),
        (Some(WaitsFor::Decision), _) => {
            waiting(line, Message::ConversationWaitsDecision, Message::ConversationWaitsDecisionHint, catalog)
        }
        (Some(WaitsFor::Answer), _) => {
            waiting(line, Message::ConversationWaitsAnswer, Message::ConversationWaitsAnswerHint, catalog)
        }
    };
    let calls = rows.iter().filter_map(|row| match &row.item {
        TimelineItemView::ToolCard(card) => Some((*row, card)),
        _ => None,
    });
    [line.into()].into_iter().chain(calls.flat_map(|one| tasks(one, false, catalog))).collect()
}

fn waiting(line: TurnSteps, words: Message, hint: Message, catalog: &I18nCatalog) -> TurnSteps {
    let status = format!("{} {}", catalog.text(words), catalog.text(hint));
    line.running(StepsNow::Waiting { words: words.into(), hint: hint.into() }, status)
}
