//! The turns of a chat: what the user asked, the steps to the answer behind one line, the answer, and what is to
//! be said when there is none.

use codepuppy_contracts::entities::{MessageId, PartId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_ui::components::{AnswerFoot, CompactionNote, Divider, Markdown, ModeDot, QuestionBubble, Stack};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Message, Node};

use crate::attachments::{self, AttachmentChipView};
use crate::comments::cards;
use crate::composer::{look, name};
use crate::ending::{Ending, rests};
use crate::failure::again as tried_again;
use crate::files;
use crate::given;
use crate::installs;
use crate::pictures;
use crate::steps::{self, Course};
use crate::{
    AgentView, EDIT, ExecutionView, FIGURES, LINKS, PICTURES, SendingView, SentComment, TABLES, TIMES,
    TimelineItemView, TimelineRowView, ToolCardView, ToolStatusView, TurnView, ViewProps,
};

/// The lower half of the index of a press: which link of a part, which picture. The upper half is [`mark`].
pub(crate) const NUMBER: usize = u32::MAX as usize;
/// The longest id that stands in a key as it is; what stands behind it in a key has room then.
const LONGEST: usize = 900;

/// A part without its words: 32 bits (FNV-1a).
pub(crate) fn digest(id: &str) -> u32 {
    id.bytes().fold(0x811c_9dc5, |digest: u32, byte| (digest ^ u32::from(byte)).wrapping_mul(0x0100_0193))
}

/// What the index of a press on something of `part` begins with. A press only carries a number, and other rows
/// may stand where it was drawn by the time it arrives.
pub(crate) fn mark(part: &PartId) -> usize {
    marked(part.as_str())
}

/// [`mark`] of the part called `id`.
pub(crate) fn marked(id: &str) -> usize {
    (digest(id) as usize) << 32
}

pub(crate) fn keyed(what: &str, id: &str) -> String {
    match id.len() {
        0..=LONGEST => format!("conversation/{what}-{id}"),
        _ => format!("conversation/{what}-#{:08x}", digest(id)),
    }
}

/// The key of what `part` shows. Its words have `:body` behind it.
pub fn item_key(part: &PartId) -> String {
    keyed("item", part.as_str())
}

/// The key of the turn that begins with `message`.
pub fn turn_key(message: &MessageId) -> String {
    keyed("turn", message.as_str())
}

/// Which of `rows` begin a turn. The first always does.
pub(crate) fn starts(rows: &[TimelineRowView]) -> impl Iterator<Item = usize> + '_ {
    rows.iter().enumerate().filter(|(index, row)| *index == 0 || row.begins_turn).map(|(index, _)| index)
}

/// The turns of the page, the first at the top.
pub(crate) fn nodes(props: &ViewProps, catalog: &I18nCatalog) -> Vec<Node> {
    let rows = &props.timeline;
    let starts: Vec<usize> = starts(rows).collect();
    let ends = starts.iter().skip(1).copied().chain([rows.len()]);
    // Only the last turn of a chat goes on, and it is only here when the page has the end of the chat.
    // A message that waits comes after it.
    let has_end = props.rows().end >= props.total_rows && props.sending.iter().all(|sending| sending.waits);
    // A chat begins without a line. What stands before the first row here ended with another question.
    let is_first = |start: usize| start == 0 && props.rows().start == 0;
    let unknown = TurnView::default();
    let turns = starts.iter().zip(ends).map(|(start, end)| {
        let rows = &rows[*start..end];
        let goes_on = has_end && end == props.timeline.len() && goes_on(props, rows);
        let facts = rows.first().and_then(|row| props.turns.get(&row.message)).unwrap_or(&unknown);
        let is_last = end == props.timeline.len() && rests(props);
        let is_cut_off = is_last && props.execution == ExecutionView::CutOff;
        let course = Course { goes_on, is_cut_off, time: facts.time, ..at(props, catalog) };
        turn(rows, facts, course, (props.moving, is_last), is_first(*start), catalog)
    });
    let turns: Vec<Node> = turns.collect();
    let sending = props.sending.iter().enumerate().map(|(index, sending)| {
        let course = Course { goes_on: !sending.waits, ..at(props, catalog) };
        begun(sending, course, index == 0 && props.total_rows == 0, catalog)
    });
    turns.into_iter().chain(sending).collect()
}

/// The line over the turn `key` that says that another question begins there, asked at `hour`.
fn again(key: &str, is_first: bool, hour: Option<&str>, catalog: &I18nCatalog) -> Option<Node> {
    let new = catalog.text(Message::ConversationTurnNew);
    let words = hour.map_or_else(|| new.to_owned(), |hour| format!("{hour} · {new}"));
    (!is_first).then(|| Divider::new(format!("{key}:begins")).label(words).into())
}

/// What `agent` is called.
fn called(agent: &AgentView) -> ChoiceLabel {
    match agent {
        AgentView::Tier(tier) => name(*tier).into(),
        AgentView::Plan => Message::ComposerPlanChip.into(),
        AgentView::Named(name) => name.clone().into(),
    }
}

/// The line under a question: as what it was answered, with which model, and when it was asked.
fn sent(turn: &TurnView, catalog: &I18nCatalog) -> (Option<String>, Option<ModeDot>) {
    let (words, dot) = match &turn.agent {
        None => (None, None),
        Some(AgentView::Named(name)) => (Some(catalog.filled(Message::ConversationSentTo, name)), None),
        Some(AgentView::Plan) => (Some(catalog.text(Message::ComposerPlanChip).to_owned()), Some(ModeDot::Grey)),
        Some(AgentView::Tier(tier)) => {
            let dot = match tier {
                PermissionTier::FullUnsandboxed => ModeDot::Grey,
                tier => ModeDot::Tier(look(*tier)),
            };
            (Some(catalog.text(name(*tier)).to_owned()), Some(dot))
        }
    };
    let words: Vec<String> = words.into_iter().chain(turn.model.clone()).chain(turn.hour.clone()).collect();
    ((!words.is_empty()).then(|| words.join(" · ")), dot)
}

fn is_unfinished(row: &TimelineRowView) -> bool {
    let TimelineItemView::ToolCard(ToolCardView { status, .. }) = &row.item else { return false };
    matches!(status, ToolStatusView::Running | ToolStatusView::Waiting)
}

/// Whether the last turn goes on.
fn goes_on(props: &ViewProps, rows: &[TimelineRowView]) -> bool {
    match props.execution {
        ExecutionView::Running | ExecutionView::Stopping => true,
        // Nothing arrives for a moment. What did not say that it is done goes on.
        ExecutionView::Disconnected { pending_reconcile: true } => rows.iter().any(is_unfinished),
        // Nobody works on it any more, whatever it was at.
        ExecutionView::Disconnected { pending_reconcile: false } | ExecutionView::CutOff | ExecutionView::Idle => false,
    }
}

/// What a turn that goes on is at.
fn at(props: &ViewProps, catalog: &I18nCatalog) -> Course {
    let retries = || props.retries.as_ref().map(|retry| tried_again(retry, catalog).into());
    let held_up_by = props.held_up_by.map(ChoiceLabel::from).or_else(retries).filter(|_| props.running());
    let has_recording = props.has_recording;
    Course { goes_on: true, waits_for: props.waits_for, held_up_by, has_recording, ..Course::default() }
}

/// The turn of a message that is on its way: it looks like one that has just begun, or says that it waits.
fn begun(sending: &SendingView, course: Course, is_first: bool, catalog: &I18nCatalog) -> Node {
    let key = turn_key(&sending.message);
    // The engine calls the text of a message like this, so the bubble stays when it arrives.
    let text = keyed("item", &format!("{}:text:0", sending.message));
    let files: Vec<&AttachmentChipView> = sending.attachments.iter().collect();
    let (pictures, files) = attachments::of_message(&files, false, catalog);
    let waits = sending.waits.then_some(Message::ConversationWaitsToGo);
    let question = QuestionBubble::new(text.clone(), sending.text.clone()).pictures(pictures).files(files).meta(waits);
    let question = commented(question, &text, &sending.comments.iter().collect::<Vec<_>>(), catalog);
    let steps = steps::node(format!("{key}:steps"), &[], course, catalog);
    let asked = again(&key, is_first, None, catalog).into_iter().chain([question.into()]);
    // Nobody said anything when a turn only goes on.
    let nodes = asked.filter(|_| !sending.goes_on).chain(steps).collect();
    Stack::column(key).gap(16).children(nodes).into()
}

/// `question`, which is `key` on the page, with the comments that go along.
fn commented(question: QuestionBubble, key: &str, comments: &[&SentComment], catalog: &I18nCatalog) -> QuestionBubble {
    if comments.is_empty() {
        return question;
    }
    let label = catalog.filled(Message::ConversationComments, &comments.len().to_string());
    question.comments(label, cards(key, comments.iter().copied()))
}

/// What the user said, with what went along.
fn question(rows: &[&TimelineRowView], turn: &TurnView, is_moving: bool, catalog: &I18nCatalog) -> Option<Node> {
    let (sent, dot) = sent(turn, catalog);
    let (mut first, mut call, mut texts) = (None, None, Vec::new());
    let (mut comments, mut files) = (Vec::new(), Vec::new());
    for row in rows {
        match &row.item {
            TimelineItemView::UserText { text } if !text.is_empty() => {
                first.get_or_insert(*row);
                texts.push(text.as_str());
            }
            TimelineItemView::Commented { text, comments: sent } => {
                first.get_or_insert(*row);
                texts.extend(Some(text.as_str()).filter(|text| !text.is_empty()));
                comments.extend(sent);
            }
            TimelineItemView::Called { call: called, made, comments: sent } => {
                first.get_or_insert(*row);
                call = Some(called.clone());
                texts.extend(Some(made.as_str()).filter(|text| !text.is_empty()));
                comments.extend(sent);
            }
            TimelineItemView::Attachment(file) => files.push(file),
            _ => {}
        }
    }
    let (pictures, files) = attachments::of_message(&files, !is_moving, catalog);
    let edited = |question: QuestionBubble, key: &str, row: &TimelineRowView| {
        question.edit(format!("{key}:edit"), Message::ConversationEditResend, (EDIT, mark(&row.part)))
    };
    let Some(first) = first else {
        let file = rows.iter().find(|row| matches!(row.item, TimelineItemView::Attachment(_)))?;
        let key = format!("{}:files", item_key(&rows.first()?.part));
        let question = QuestionBubble::new(key.clone(), "").pictures(pictures).files(files).meta(sent).dot(dot);
        // Without a file that goes out once more nothing would be left of it to edit.
        let can_be_edited = turn.files_go_again && !is_moving;
        return Some(if can_be_edited { edited(question, &key, file) } else { question }.into());
    };
    let key = item_key(&first.part);
    let question = QuestionBubble::new(key.clone(), texts.join("\n")).call(call).pictures(pictures).files(files);
    let question = commented(question.meta(sent).dot(dot), &key, &comments, catalog);
    Some(if is_moving { question } else { edited(question, &key, first) }.into())
}

/// The line under the answers `texts` of a turn that is over: who gave the last one, and a button that copies all.
fn foot(key: &str, texts: &[&str], turn: &TurnView, catalog: &I18nCatalog) -> Node {
    let kept = turn.kept.map(|percent| {
        let much = match percent {
            60.. => Message::ConversationKeptMuch,
            25.. => Message::ConversationKeptSome,
            _ => Message::ConversationKeptLittle,
        };
        (much.into(), catalog.filled(Message::ConversationKept, &percent.to_string()).into())
    });
    let used = turn.tokens.map(|tokens| catalog.filled(Message::ConversationUsed, &catalog.compact(tokens)));
    AnswerFoot::new(format!("{key}:foot"), texts.join("\n\n"))
        .provider(turn.provider.clone())
        .agent(turn.agent.as_ref().map(called))
        .model(turn.model.clone())
        .kept(kept)
        .used(used)
        .into()
}

/// The turn of `rows`, which is at what `course` says; `can_go_on` whether it is the last one of a chat that rests, and
/// `is_first` whether the chat begins with it.
fn turn(
    rows: &[TimelineRowView],
    facts: &TurnView,
    course: Course,
    (is_moving, can_go_on): (bool, bool),
    is_first: bool,
    catalog: &I18nCatalog,
) -> Node {
    let key = rows.first().map(|row| turn_key(&row.message)).unwrap_or_default();
    let (asked, done): (Vec<&TimelineRowView>, Vec<&TimelineRowView>) = rows.iter().partition(|row| row.is_users);
    // A call that stands over the composer has no line here.
    let is_shown = |row: &&TimelineRowView| match &row.item {
        TimelineItemView::ToolCard(card) => steps::is_step(card),
        _ => true,
    };
    let done: Vec<&TimelineRowView> = done.into_iter().filter(is_shown).collect();
    let text = |row: &TimelineRowView| match &row.item {
        TimelineItemView::AssistantText { text, .. } => !text.trim().is_empty(),
        _ => false,
    };
    // What is said after the last call is the answer. A turn that ends with a call was answered before it.
    let last_call = done.iter().rposition(|row| matches!(row.item, TimelineItemView::ToolCard(_)));
    let after = last_call.map_or(0, |call| call + 1);
    let mut answered: Vec<usize> = (after..done.len()).filter(|index| text(done[*index])).collect();
    if answered.is_empty() && !course.goes_on {
        answered.extend((0..after).rev().find(|index| text(done[*index])));
    }
    let is_step = |(index, row): &(usize, &&TimelineRowView)| match &row.item {
        TimelineItemView::AssistantText { .. } => text(row) && !answered.contains(index),
        TimelineItemView::Reasoning { .. } | TimelineItemView::ToolCard(_) => true,
        _ => false,
    };
    let steps: Vec<&TimelineRowView> = done.iter().enumerate().filter(is_step).map(|(_, row)| *row).collect();
    let ending = Ending::of(rows, facts, &course);
    let has_failed = matches!(ending, Some(Ending::Failed(..)));
    let is_over = !course.goes_on;
    let course = Course { is_answering: !answered.is_empty(), has_failed, ..course };
    let has_recording = course.has_recording;

    let compacted = done.iter().filter_map(|row| match &row.item {
        TimelineItemView::CompactionSummary { summary } => Some(compacted(row, summary, course.has_recording)),
        _ => None,
    });
    let mut nodes: Vec<Node> = compacted.collect();
    let question = question(&asked, facts, is_moving, catalog);
    nodes.extend(question.as_ref().and_then(|_| again(&key, is_first, facts.hour.as_deref(), catalog)));
    nodes.extend(question);
    nodes.extend(steps::node(format!("{key}:steps"), &steps, course, catalog));
    for row in answered.iter().map(|index| done[*index]) {
        if let TimelineItemView::AssistantText { text, is_streaming } = &row.item {
            nodes.push(written(row, text, has_recording).streaming(*is_streaming).into());
        }
    }
    nodes.extend(done.iter().filter_map(|row| match &row.item {
        TimelineItemView::Attachment(file) => Some(attachments::given(file, catalog)),
        TimelineItemView::ToolCard(card) => pictures::card(&row.part, card.picture.as_deref()?, card.time, catalog),
        _ => None,
    }));
    nodes.extend(given::node(&key, &done, catalog));
    nodes.extend(installs::nodes(&done));
    let is_work = |row: &&TimelineRowView| {
        !matches!(row.item, TimelineItemView::CompactionSummary { .. } | TimelineItemView::Stopped { .. })
    };
    let has_answer = ending.as_ref().is_none_or(Ending::leaves_an_answer);
    if facts.is_whole && done.iter().any(is_work) && is_over && has_answer {
        let texts = done.iter().filter_map(|row| match &row.item {
            TimelineItemView::AssistantText { text, .. } => Some(text.trim()).filter(|text| !text.is_empty()),
            _ => None,
        });
        nodes.push(foot(&key, &texts.collect::<Vec<_>>(), facts, catalog));
    }
    nodes.extend(rows.first().filter(|_| is_over).and_then(|first| files::node(&key, first, facts, catalog)));
    nodes.extend(ending.map(|ending| ending.notice(&key, can_go_on, catalog).into()));
    Stack::column(key).gap(16).children(nodes).into()
}

/// `text` as it is written in `row`. Its links, the blocks that open by themselves, and the tables and pictures that
/// are kept as a file arrive with the number of the part. So do its times, with the second instead, while there is a
/// recording that plays from there.
pub(crate) fn written(row: &TimelineRowView, text: &str, has_recording: bool) -> Markdown {
    let written = Markdown::new(LINKS, text).among(format!("{}:body", item_key(&row.part)), mark(&row.part));
    let written = written.opens(FIGURES).export(TABLES).pictures(PICTURES);
    if has_recording { written.times(TIMES) } else { written }
}

fn compacted(row: &TimelineRowView, summary: &str, has_recording: bool) -> Node {
    let kept = (!summary.trim().is_empty()).then(|| written(row, summary, has_recording));
    let key = item_key(&row.part);
    CompactionNote::new(key, Message::ConversationCompacted, Message::ConversationCompactedKept, kept).into()
}
