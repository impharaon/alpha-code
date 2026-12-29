//! How the start of a connector on this computer goes that the user wrote into the configuration themselves: its row says
//! how far it is or what it stopped at, has the button that helps, and what is written down of it folded below.

use std::sync::Arc;

use codepuppy_ui::components::{Button, CodeView, CollapsibleGroup, Stack};

use super::*;

/// The list a button names its row in.
pub(crate) const HELP: &str = "customization/start-help";

/// One start of one connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartRef {
    pub folder: String,
    pub connector: String,
    pub attempt: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartView {
    pub of: StartRef,
    /// How far it is, or what it stopped at.
    pub line: String,
    /// What there is about one that stopped.
    pub stopped: Option<StoppedView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoppedView {
    /// The word on the button that helps.
    pub way_on: Option<Message>,
    /// What is written down of it.
    pub details: Arc<str>,
}

impl StartView {
    /// The button beside the row `key`, which is at `index`.
    pub(crate) fn button(&self, key: &str, index: usize) -> Option<Node> {
        let word = self.stopped.as_ref()?.way_on?;
        let button = Button::new(format!("{key}:help"), word).sm();
        Some(button.press(UiIntent::Choose { listbox: HELP, index }).into())
    }

    /// What is written down of it, below the row `key`. A long one scrolls in its place, and the list goes on under it.
    pub(crate) fn details(&self, key: &str) -> Option<Node> {
        let details = Arc::clone(&self.stopped.as_ref()?.details);
        let text = CodeView::new(format!("{key}:details-text"), Message::SettingsToolsDetails, details);
        let fold = CollapsibleGroup::new(format!("{key}:details"), Message::SettingsToolsDetails);
        let text = Stack::column(format!("{key}:details-box")).scrolls_at(320).children(nodes![text]);
        Some(fold.children(nodes![text]).into())
    }
}

/// What a press on the button of a row asks for.
pub(crate) fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let UiIntent::Choose { listbox: HELP, index } = intent else { return None };
    let start = props.written.get(index)?.start.as_ref()?;
    start.stopped.as_ref()?.way_on.map(|_| FeatureAction::HelpStart(start.of.clone()))
}
