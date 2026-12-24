//! The terminals of the open folder: a tab for each, and the screen of the chosen one. Going to another
//! page of the rail ends none of them.

use std::sync::Arc;

use codepuppy_ui::components::{Button, EmptyState, IconButton, InlineNotice, Item, Stack, TerminalTabs};
use codepuppy_ui::{IconName, Message, Node, TerminalFoot, Tone, nodes};

use crate::{CLOSE_TERMINALS_KEY, NEW_TERMINAL_COMMAND, TERMINAL_SCREEN_KEY, TERMINALS_KEY, ViewProps};

/// The button of a page without a terminal. It has the keyboard once the last one is closed.
const FIRST: &str = "workspace/terminal-new";

pub(crate) fn view(props: &ViewProps) -> Node {
    if props.terminals.is_empty() {
        let new = Button::new(FIRST, Message::WorkspaceTerminalNew).sm().icon(IconName::Plus);
        return EmptyState::new("workspace/terminal-none", Message::WorkspaceTerminalNone)
            .icon(IconName::Terminal)
            .description(Message::WorkspaceTerminalNoneNext)
            .actions(nodes![new.press(NEW_TERMINAL_COMMAND)])
            .into();
    }
    let tab = |(index, terminal): (usize, &crate::TerminalTabView)| {
        Item::new(terminal.title.clone()).running(terminal.running).closes((CLOSE_TERMINALS_KEY, index))
    };
    let tabs = props.terminals.iter().enumerate().map(tab);
    let chosen = props.terminals.iter().position(|terminal| Some(terminal.lease.lease_id) == props.selected_terminal);
    let add = IconButton::new("workspace/terminal-add", IconName::Plus, Message::WorkspaceTerminalNew);
    let add = add.press(NEW_TERMINAL_COMMAND);
    let tabs = TerminalTabs::new(TERMINALS_KEY, Message::WorkspaceTerminalTab, tabs, chosen, add).leaves_to(FIRST);
    let mut children = nodes![tabs];
    if let (Some(terminal), Some(shown)) = (props.selected_terminal(), &props.terminal) {
        if terminal.ended {
            let ended = InlineNotice::new("workspace/terminal-ended", Tone::Neutral, Message::WorkspaceTerminalEnded);
            children.push(ended.into());
        }
        children.push(Node::Terminal {
            key: TERMINAL_SCREEN_KEY,
            label: terminal.title.clone(),
            view: Arc::clone(&shown.view),
            preedit: None,
            has_focus: shown.has_focus,
            foot: TerminalFoot { is_running: terminal.running, shell: shown.shell.clone(), is_fenced: shown.fenced },
        });
    }
    Stack::column("workspace/terminals-page").padding([8, 10, 10, 10]).grow().children(children).into()
}
