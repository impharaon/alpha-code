//! What became of an extension the assistant looked for or installed: its card under the answer
//! (`cards/hub-install-card.tsx` of the released client). The call itself stays a step like any other.

use codepuppy_contracts::entities::{InstallScope, PackageId};
use codepuppy_ui::components::{
    Align, ApprovalProvenance, Button, ExtensionCard, Glyph, LogoSize, Mark, Stack, Status, StatusMark, Text, TextSize,
};
use codepuppy_ui::{IconName, Message, Node, UiIntent, nodes};

use crate::turns::{item_key, mark};
use crate::{INSTALLS, PageAction, TimelineItemView, TimelineRowView};

/// The button that helps, and the one that opens the page of the extension, by the number behind the [`mark`].
const HELPS: usize = 0;
const SHOWS: usize = 1;

/// What helps with an install or an extension that does not work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallHelp {
    /// What the button beside a problem of the extension does.
    Solve,
    /// To go to the page of the extensions.
    OpenPage,
}

/// What the card of such a call says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallView {
    /// Whether it only looks for one.
    pub is_search: bool,
    /// What the extension is called, or what is looked for.
    pub name: String,
    pub mark: Mark,
    /// Where it comes from and runs.
    pub from: Option<(IconName, String)>,
    /// What is said in the place of its name.
    pub title: Option<String>,
    /// What it is, after its name.
    pub about: Option<String>,
    pub lines: Vec<Message>,
    /// How the install ended, where how the extension is now is said beside it.
    pub outcome: Option<(Message, Status)>,
    /// How the install goes, or how the extension is now.
    pub state: Option<(Message, Status)>,
    pub dot: Status,
    pub help: Option<(Message, InstallHelp)>,
    /// The installed extension, which has a page of its own.
    pub package: Option<(PackageId, InstallScope)>,
}

impl InstallView {
    /// What the button with this number asks for.
    pub(crate) fn pressed(&self, number: usize) -> Option<PageAction> {
        let package = || self.package.clone();
        match (number, self.help) {
            (HELPS, Some((_, InstallHelp::OpenPage))) => Some(PageAction::OpenPlugins),
            (HELPS, Some((_, InstallHelp::Solve))) => {
                package().map(|(package, scope)| PageAction::SolvePackage { package, scope })
            }
            (SHOWS, _) => package().map(|(package, scope)| PageAction::ShowPackage { package, scope }),
            _ => None,
        }
    }
}

/// The key of the card of the call `part` stands for, and of what is on it.
fn part_of(row: &TimelineRowView) -> impl Fn(&str) -> String {
    let key = format!("{}:extension", item_key(&row.part));
    move |part| format!("{key}{part}")
}

fn card(row: &TimelineRowView, install: &InstallView) -> Node {
    let key = part_of(row);
    let press = |number| UiIntent::Choose { listbox: INSTALLS, index: mark(&row.part) | number };
    let (icon, does) = match install.is_search {
        true => (IconName::Search, Message::InstallCardSearch),
        false => (IconName::Package, Message::InstallCardInstall),
    };
    let from =
        install.from.as_ref().map(|(icon, words)| ApprovalProvenance::new(key("/from"), words.clone()).mark(*icon));
    let words = install.state.as_ref().map(|(words, _)| *words);
    let dot = StatusMark::new(key("/dot"), install.dot.clone()).label(words).only();
    let pill = |part: &str, (words, status): &(Message, Status)| {
        StatusMark::new(key(part), status.clone()).label(*words).pill()
    };
    let fact = |part: &str, name: Message, is: &(Message, Status)| {
        let name = Text::new(key(&format!("{part}-name")), name).size(TextSize::Caption).muted();
        let line = nodes![name, pill(part, is)];
        Stack::row(key(&format!("{part}-line"))).gap(8).align(Align::Center).one_line().children(line)
    };
    let state = match (&install.outcome, &install.state) {
        (Some(outcome), Some(state)) => {
            let both = nodes![
                fact("/outcome", Message::InstallCardOutcome, outcome),
                fact("/now", Message::InstallCardNow, state),
            ];
            nodes![Stack::column(key("/facts")).gap(4).align(Align::End).children(both)]
        }
        (None, Some(state)) => nodes![pill("/now", state)],
        _ => Vec::new(),
    };
    let help = install.help.map(|(words, _)| Button::new(key("/help"), words).xs().press(press(HELPS)).into());
    let show = install.package.as_ref().map(|_| {
        let show = Button::ghost(key("/show"), Message::InstallCardShow).xs();
        show.trailing(IconName::ArrowUpRight).press(press(SHOWS)).into()
    });
    ExtensionCard::new(key(""), icon, does, install.name.clone())
        .title(install.title.clone())
        .about(install.about.clone())
        .lines(install.lines.iter().map(|line| (*line).into()).collect())
        .meta(from.into_iter().map(Node::from).chain([dot.into()]).collect())
        .lead(nodes![Glyph::new(key("/mark"), install.mark.clone()).framed(LogoSize::Small)])
        .state(state)
        .actions(help.into_iter().chain(show).collect())
        .into()
}

/// The cards of those of `rows` that look for an extension or installed one.
pub(crate) fn nodes(rows: &[&TimelineRowView]) -> Vec<Node> {
    let card = |row: &&TimelineRowView| match &row.item {
        TimelineItemView::ToolCard(call) => call.install.as_deref().map(|install| card(row, install)),
        _ => None,
    };
    rows.iter().filter_map(card).collect()
}
