//! The steps of a turn: what the model thought, which tools it used and what it said in passing. Each is a
//! line, and all of them stand behind one that says how much it was. While the turn runs that one says what it
//! is at.

use codepuppy_ui::components::{Markdown, StepDetail, StepIcon, StepsNow, TurnStep, TurnStepState, TurnSteps};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Message, Node};

use crate::turns::{item_key, mark, written};
use crate::{STEPS, TimeView, TimelineItemView, TimelineRowView, ToolCardView, ToolSourceView, ToolStatusView};

/// How many calls stand behind one line at most.
const MOST_TOGETHER: usize = 24;
/// A call that took more milliseconds says how long it took.
const LONG: i64 = 10_000;

/// What a turn that runs is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Going {
    On,
    /// The user has to allow something or not.
    WaitsForDecision,
    WaitsForAnswer,
    /// It cannot go on by itself just now, for this reason.
    HeldUp(Message),
}

/// The turn the steps belong to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Course {
    /// `None` for one that is over.
    pub(crate) going: Option<Going>,
    /// Whether its answer has begun.
    pub(crate) is_answering: bool,
    /// Whether it broke off, which its notice says.
    pub(crate) has_failed: bool,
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
    !matches!(card.status, ToolStatusView::Running)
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
    let is_unknown = |card: &ToolCardView| card.status == ToolStatusView::Unknown;
    one.source == other.source
        && is_unknown(one) == is_unknown(other)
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

/// What the line of `card` opens to.
fn behind(card: &ToolCardView, catalog: &I18nCatalog) -> Vec<StepDetail> {
    let about = card.summary.as_ref().filter(|about| !about.is_empty()).zip(known(card));
    let about = about.map(|(about, (_, does))| match does {
        // What it wrote does not arrive here.
        Message::StepCommand => StepDetail::Command { line: about.clone(), wrote: String::new() },
        _ => StepDetail::Output(about.clone()),
    });
    let why = card.error.clone().filter(|why| !why.is_empty()).map(StepDetail::Error);
    let hidden = (about.is_none() && why.is_none()).then(|| {
        StepDetail::Note(
            match card.source {
                ToolSourceView::Builtin | ToolSourceView::Bundled | ToolSourceView::Cloud => Message::StepHiddenOwn,
                ToolSourceView::Plugin => Message::StepHiddenPlugin,
                ToolSourceView::Connector(_) | ToolSourceView::Unknown => Message::StepHiddenConnector,
            }
            .into(),
        )
    });
    let origin = StepDetail::Origin(origin(card, catalog).into());
    about.into_iter().chain(why).chain(hidden).chain([origin]).collect()
}

/// How long the longest of `calls` took, if that is worth a word.
fn length(calls: &[Call<'_>], catalog: &I18nCatalog) -> Option<ChoiceLabel> {
    let longest = calls.iter().filter_map(|(_, card)| card.time.took).max();
    longest.filter(|took| *took > LONG).map(|took| catalog.duration(took).into())
}

/// The line of one call. `waits` for one the user is asked about.
fn call((row, card): Call<'_>, waits: bool, catalog: &I18nCatalog) -> TurnStep {
    let (icon, words) = lead(card);
    let (about, is_code) = object(card);
    let (state, end) = match card.status {
        ToolStatusView::Running if waits => (TurnStepState::Waiting, Some(Message::StepWaits)),
        ToolStatusView::Running => (TurnStepState::Running, Some(Message::StepRunning)),
        ToolStatusView::Done => (TurnStepState::Done, None),
        ToolStatusView::Error if known(card).is_some_and(|(_, does)| does == Message::StepPage) => {
            (TurnStepState::Failed, Some(Message::StepNotOpened))
        }
        ToolStatusView::Error => (TurnStepState::Failed, Some(Message::StepFailed)),
        // It is marked like one that failed, and is counted as none.
        ToolStatusView::Unknown => (TurnStepState::Failed, Some(Message::ConversationToolUnknown)),
    };
    let place = card.is_remote.then_some(Message::StepRanInCloud);
    let step = TurnStep::new(item_key(&row.part)).icon(icon).verb(words).object(about).code(is_code).state(state);
    let end = place.into_iter().chain(end).map(ChoiceLabel::from).chain(length(&[(row, card)], catalog));
    let step = step.end(end.collect()).detail(behind(card, catalog));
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
        0 if card.status == ToolStatusView::Unknown => {
            (TurnStepState::Failed, Some(Message::ConversationToolUnknown.into()))
        }
        0 => (TurnStepState::Done, None),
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
        .steps(calls.iter().map(|one| call(*one, false, catalog).into()).collect())
}

fn said(words: &ChoiceLabel, catalog: &I18nCatalog) -> String {
    match words {
        ChoiceLabel::Message(key) => catalog.text_or_key(key).to_owned(),
        ChoiceLabel::Text(text) => text.clone(),
    }
}

/// What is said in passing: it stands back behind the answer.
fn aside(row: &TimelineRowView, text: &str) -> Markdown {
    written(row, text).quiet()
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
            (uses(last, count, catalog), None)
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

/// The line over the steps `rows` with the steps behind it, keyed `key`; `None` when a turn that is over took
/// none.
pub(crate) fn node(key: String, rows: &[&TimelineRowView], course: Course, catalog: &I18nCatalog) -> Option<Node> {
    let Course { going, is_answering, has_failed, time } = course;
    let steps = together(rows);
    if steps.is_empty() && going.is_none() {
        return None;
    }
    let cards = rows.iter().filter_map(|row| match &row.item {
        TimelineItemView::ToolCard(card) => Some(card),
        _ => None,
    });
    let used = cards.clone().count();
    let failed = cards.clone().filter(|card| card.status == ToolStatusView::Error).count();
    let mut unfinished = cards.filter(|card| !is_over(card));
    // Which call the user is asked about is not said. With one that runs there is no doubt.
    let asks = going == Some(Going::WaitsForDecision) && unfinished.next().is_some() && unfinished.next().is_none();
    let words = match (used, going) {
        (0, Some(_)) if steps.is_empty() => Message::ConversationTurnRunning.into(),
        (0, _) => ChoiceLabel::from(Message::ConversationSteps),
        (used, _) => catalog.filled(Message::ConversationStepsDone, &used.to_string()).into(),
    };
    let missed =
        (failed > 0 && !has_failed).then(|| catalog.filled(Message::ConversationStepsFailed, &failed.to_string()));
    // Nothing of a turn that is over still runs, though its call may never have said so.
    let since = |time: &TimeView| going.and_then(|_| time.since());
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
                [one] => call(*one, asks && !is_over(one.1), catalog).since(since(&one.1.time)).into(),
                several => calls(several, several[0], catalog).into(),
            },
            Step::Said(row, text) => aside(row, text).into(),
        }
    });
    let line = TurnSteps::new(key, words).failed(missed).answering(is_answering).steps(lines.collect());
    let line = line.since(since(&time));
    let line = match going {
        None => line.took(time.took.map(|took| catalog.duration(took))),
        Some(Going::On) => line.running(doing(&steps, catalog), Message::ConversationTurnRunning),
        Some(Going::HeldUp(why)) => line.running(StepsNow::Doing { words: why.into(), object: None, step: None }, why),
        Some(Going::WaitsForDecision) => {
            waiting(line, Message::ConversationWaitsDecision, Message::ConversationWaitsDecisionHint, catalog)
        }
        Some(Going::WaitsForAnswer) => {
            waiting(line, Message::ConversationWaitsAnswer, Message::ConversationWaitsAnswerHint, catalog)
        }
    };
    Some(line.into())
}

fn waiting(line: TurnSteps, words: Message, hint: Message, catalog: &I18nCatalog) -> TurnSteps {
    let status = format!("{} {}", catalog.text(words), catalog.text(hint));
    line.running(StepsNow::Waiting { words: words.into(), hint: hint.into() }, status)
}
