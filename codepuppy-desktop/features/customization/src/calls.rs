//! The last tab of an installed package with a connector: which of its tools were called lately, how that went and how
//! long it took.

use codepuppy_ui::components::{
    Button, DataCell, DataColumn, DataTable, EmptyState, InlineNotice, Skeleton, StatusMark,
};
use codepuppy_ui::{IconName, Tone};

use super::*;

/// The button for more of them, and the one that reads them again.
pub const CALLS_MORE: &str = "customization/calls-more";
pub const CALLS_AGAIN: &str = "customization/calls-again";

/// A press on them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallsPress {
    /// The page turns to them.
    Show,
    More,
    /// Reads those again that could not be read.
    Again,
}

/// One call of a tool of a connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallView {
    /// When it was, on the clock on the wall.
    pub at: String,
    pub tool: String,
    /// How it went, in a word.
    pub went: (Message, Status),
    /// How long it took; empty while that is not known.
    pub took: String,
}

/// The calls the page is turned to, the newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallsView {
    pub rows: Vec<CallView>,
    /// There are others, or may be.
    pub has_more: bool,
    pub is_reading: bool,
    /// They, or the rest of them, could not be read.
    pub is_unread: bool,
}

/// What stands under the tab.
pub(crate) fn panel(say: &I18nCatalog, calls: &CallsView) -> Vec<Node> {
    let mut children = Vec::new();
    if calls.is_unread {
        let again = Button::new(CALLS_AGAIN, Message::CommonRetry).xs().press(CALLS_AGAIN);
        let unread = InlineNotice::new("customization/calls-unread", Tone::Danger, Message::CustomizationCallsUnread);
        children.push(unread.actions(nodes![again]).into());
    }
    if calls.rows.is_empty() {
        if calls.is_reading {
            children.push(Skeleton::new("customization/calls-reading").lines(3).into());
        } else if !calls.is_unread {
            let none = EmptyState::new("customization/calls-none", Message::CustomizationCallsNone);
            children.push(none.icon(IconName::Clock).into());
        }
        return children;
    }
    let columns = [
        DataColumn::new(Message::CustomizationCallTime).digits(),
        DataColumn::new(Message::CustomizationTool),
        DataColumn::new(Message::CustomizationCallResult),
        DataColumn::new(Message::CustomizationCallTook).end(),
    ];
    let table = DataTable::new("customization/calls", Message::CustomizationCalls, columns).dense();
    let table = calls.rows.iter().enumerate().fold(table, |table, (at, call)| {
        let (word, status) = call.went.clone();
        let went = StatusMark::new(format!("customization/call{at}"), status).label(word);
        let [time, tool, took] = [&call.at, &call.tool, &call.took].map(|words| DataCell::new(words.clone()));
        table.row([time, tool, DataCell::nodes(nodes![went]), took])
    });
    let table = table.footer(say.filled(Message::CustomizationCallsRecent, &calls.rows.len().to_string()));
    let more = Button::ghost(CALLS_MORE, Message::CustomizationCallsMore).xs().busy(calls.is_reading);
    // After a read that failed the way on is the button beside the reason.
    let has_more = calls.has_more && !calls.is_unread;
    children.push(if has_more { table.footer_actions(nodes![more.press(CALLS_MORE)]) } else { table }.into());
    children
}

/// The press `id` on what stands there.
pub(crate) fn pressed(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    props.calls.as_ref()?;
    match id {
        CALLS_MORE => Some(FeatureAction::Calls(CallsPress::More)),
        CALLS_AGAIN => Some(FeatureAction::Calls(CallsPress::Again)),
        _ => None,
    }
}
