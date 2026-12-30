//! The end of a turn that has no whole answer: it failed, it was stopped, or the model said nothing. The rules are those
//! of the released client (`turnErrorOf` and `isEmptyTurn` of `timeline-model.ts`).

use codepuppy_contracts::session::FailureCause;
use codepuppy_ui::components::{TurnEnd, TurnNotice};
use codepuppy_ui::{I18nCatalog, Message, UiIntent};

use crate::steps::Course;
use crate::turns::{item_key, starts};
use crate::{
    CUT_OFF, ExecutionView, GO_ON_COMMAND, TimelineItemView, TimelineRowView, TurnErrorView, TurnView, ViewProps,
    WRITE_COMMAND, failure,
};

pub(crate) enum Ending<'a> {
    Failed(&'a TimelineRowView, &'a TurnErrorView),
    Stopped { key: String, by_user: bool },
    Empty,
}

impl<'a> Ending<'a> {
    /// How the turn of `rows` ended that is at what `course` says. What failed or was stopped before its last answer was
    /// made up for by that.
    pub(crate) fn of(rows: &'a [TimelineRowView], facts: &TurnView, course: &Course) -> Option<Self> {
        if course.is_cut_off {
            return Some(Self::Stopped { key: CUT_OFF.to_owned(), by_user: facts.is_stopped_by_user });
        }
        let done = || rows.iter().filter(|row| !row.is_users);
        let last = done().next_back().map(|row| &row.message);
        let told = done().filter(|row| Some(&row.message) == last).find_map(|row| match &row.item {
            TimelineItemView::TurnError(failed) => Some(Self::Failed(row, failed)),
            TimelineItemView::Stopped { by_user } if !course.goes_on => {
                Some(Self::Stopped { key: item_key(&row.part), by_user: *by_user })
            }
            _ => None,
        });
        let is_something = |row: &TimelineRowView| match &row.item {
            TimelineItemView::AssistantText { text, .. } => !text.trim().is_empty(),
            TimelineItemView::Reasoning { .. } => false,
            _ => true,
        };
        told.or_else(|| (facts.is_whole && !course.goes_on && !done().any(is_something)).then_some(Self::Empty))
    }

    /// Whether there is what was answered until then, which may be copied.
    pub(crate) const fn leaves_an_answer(&self) -> bool {
        matches!(self, Self::Stopped { .. })
    }

    /// The words of what has the turn go on, where that helps.
    fn goes_on(&self) -> Option<Message> {
        match self {
            Self::Stopped { .. } => Some(Message::ConversationTurnGoOn),
            Self::Failed(_, failed) => failure::goes_on(failed.cause.as_ref()),
            Self::Empty => None,
        }
    }

    /// What stands at the end of the turn keyed `turn`. It `can_go_on` when it is the last one of a chat that rests.
    pub(crate) fn notice(&self, turn: &str, can_go_on: bool, catalog: &I18nCatalog) -> TurnNotice {
        let notice = match self {
            Self::Failed(_, TurnErrorView { cause: Some(FailureCause::AnswerEmpty), .. }) | Self::Empty => {
                let key = format!("{turn}:empty");
                let again = (format!("{key}:write"), Message::ConversationTurnAgain, UiIntent::Command(WRITE_COMMAND));
                let notice = TurnNotice::new(key, TurnEnd::Empty, Message::ConversationTurnEmpty);
                notice.detail(Message::ConversationTurnEmptyWhy).way(again.0, again.1, again.2)
            }
            Self::Failed(row, failed) => failure::notice(item_key(&row.part), failed, catalog),
            Self::Stopped { key, by_user } => {
                let words = if *by_user { Message::ConversationTurnStopped } else { Message::ConversationTurnCutOff };
                TurnNotice::new(key.clone(), TurnEnd::Stopped, words)
            }
        };
        match self.goes_on().filter(|_| can_go_on) {
            Some(words) => notice.way(format!("{turn}:go-on"), words, UiIntent::Command(GO_ON_COMMAND)),
            None => notice,
        }
    }
}

/// Whether the page has the end of a chat that rests there.
pub(crate) fn rests(props: &ViewProps) -> bool {
    let is_at_end = props.rows().end >= props.total_rows && props.sending.is_empty();
    let is_taken_back = props.checkpoint.is_some() || props.moving;
    is_at_end && !is_taken_back && matches!(props.execution, ExecutionView::Idle | ExecutionView::CutOff)
}

/// Whether the last turn of the chat ended so that the page offers to have it go on.
pub(crate) fn can_go_on(props: &ViewProps) -> bool {
    let rows = starts(&props.timeline).last().map(|start| &props.timeline[start..]).unwrap_or_default();
    let unknown = TurnView::default();
    let facts = rows.first().and_then(|row| props.turns.get(&row.message)).unwrap_or(&unknown);
    let course = Course { is_cut_off: props.execution == ExecutionView::CutOff, ..Course::default() };
    rests(props) && Ending::of(rows, facts, &course).is_some_and(|ending| ending.goes_on().is_some())
}
