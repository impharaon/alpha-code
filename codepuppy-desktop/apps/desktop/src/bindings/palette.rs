//! What the search of a window finds and where each entry leads: the sources of the released client
//! (`shell/palette-sources.ts`). Which of them fit, and in which order, `codepuppy_ui` ranks.

use codepuppy_contracts::entities::InstallScope;
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_session::{ChatDay, ProjectEntry};
use codepuppy_storage::packages_db::LedgerPackage;
use codepuppy_ui::components::{CommandPalette, PaletteGroup, PaletteItem, PaletteSends, PaletteState, shortcut_word};
use codepuppy_ui::{ChoiceLabel, Command, I18nCatalog, IconName, Message, Node, UiIntent};
use feature_customization::{CustomizationChannel, ItemRef};
use feature_settings::ProblemView;

use super::customization::{channel_of, name_of};
use super::sidebar::{SidebarTarget, settings_pages};
use crate::navigation::Surface;

/// Key of the field, and of the list below it.
pub const PALETTE: &str = "app/palette";
/// The list the pointer moves over.
const OVER: &str = "app/palette-over";
const OPEN: &str = "app.palette.open";
const UP: &str = "app.palette.up";
const DOWN: &str = "app.palette.down";
const RETRY: &str = "app.palette.retry";
const CLOSE: &str = "app.palette.close";

/// Where an entry leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteTarget {
    /// Where an entry of a sidebar leads: a chat, a page or a section of the settings.
    Place(SidebarTarget),
    /// A file of the folder the window is in, by its path there.
    File(String),
    Extension(CustomizationChannel, ItemRef),
    /// What the button beside the problem with this key does.
    Problem(String),
    Command(Command),
}

/// An entry with what it leads to.
pub type PaletteEntry = (PaletteItem, PaletteTarget);

/// Where the rows of the search lead, for what is typed in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteRows {
    pub query: String,
    pub targets: Vec<PaletteTarget>,
    /// The one Return opens.
    pub active: usize,
}

impl PaletteRows {
    /// Where a press on the row at `at` leads that was made on the rows as they were `drawn`, or Return on the active
    /// one of them. What was typed since counts, and so do the keys that went on in the same rows.
    pub fn pressed<'a>(&'a self, drawn: Option<&'a Self>, at: Option<usize>) -> Option<&'a PaletteTarget> {
        let is_meant = |drawn: &&Self| at.is_some() || drawn.query == self.query && drawn.targets != self.targets;
        let rows = drawn.filter(is_meant).unwrap_or(self);
        rows.targets.get(at.unwrap_or(rows.active))
    }
}

/// What a press or a key in the search asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PalettePress {
    /// The entry at this index, or the active one.
    Open(Option<usize>),
    /// That many entries further down.
    Move(isize),
    /// The pointer is on this entry.
    Point(usize),
    Retry,
    Close,
}

/// What `intent`, which the search sent, asks for.
pub fn press(intent: UiIntent) -> Option<PalettePress> {
    Some(match intent {
        UiIntent::Choose { listbox: PALETTE, index } => PalettePress::Open(Some(index)),
        UiIntent::Choose { listbox: OVER, index } => PalettePress::Point(index),
        UiIntent::Command(OPEN) => PalettePress::Open(None),
        UiIntent::Command(UP) => PalettePress::Move(-1),
        UiIntent::Command(DOWN) => PalettePress::Move(1),
        UiIntent::Command(RETRY) => PalettePress::Retry,
        UiIntent::Command(CLOSE) => PalettePress::Close,
        _ => return None,
    })
}

/// Draws the search for `query` with the entries it found.
pub fn view(query: &str, rows: &[PaletteEntry], active: usize, state: PaletteState) -> Node {
    let sends = PaletteSends {
        open: OPEN.into(),
        steps: [UP.into(), DOWN.into()],
        over: OVER,
        retry: RETRY.into(),
        close: CLOSE.into(),
    };
    let rows = rows.iter().map(|(item, _)| item.clone()).collect();
    CommandPalette::new(PALETTE, query, sends).rows(rows).active(active).state(state).into()
}

/// The settings: every section, and everything that can be set in one.
pub fn settings(catalog: &I18nCatalog) -> Vec<PaletteEntry> {
    let settings = catalog.text(Message::SettingsTitle);
    let mut found = Vec::new();
    for (target, label, icon) in settings_pages() {
        let contents = match &target {
            SidebarTarget::Section(section) => section.contents(),
            SidebarTarget::Page(Surface::Models) => feature_models::providers::contents(),
            _ => Vec::new(),
        };
        let contents: Vec<String> = contents.into_iter().map(|words| catalog.text(words).to_owned()).collect();
        let label = catalog.text(label);
        let entry = |label: String, place: String| {
            let item = PaletteItem::new(PaletteGroup::Settings, icon, label);
            (PaletteItem { place: Some(place), ..item }, PaletteTarget::Place(target.clone()))
        };
        let (section, target) = entry(label.to_owned(), settings.to_owned());
        found.push((PaletteItem { keywords: contents.clone(), ..section }, target));
        found.extend(contents.into_iter().map(|item| entry(item, format!("{settings} › {label}"))));
    }
    found
}

/// The chats of all `projects`, the one that went on last first.
pub fn chats(
    projects: &[ProjectEntry],
    now: UtcTimestamp,
    offset_minutes: i16,
    catalog: &I18nCatalog,
) -> Vec<PaletteEntry> {
    let mut chats: Vec<_> =
        projects.iter().flat_map(|project| project.chats.iter().map(move |chat| (project, chat))).collect();
    chats.sort_by_key(|(_, chat)| std::cmp::Reverse(chat.updated.unwrap_or(now)));
    let entry = |(project, listed): (&ProjectEntry, &codepuppy_session::ProjectChat)| {
        let title = listed.chat.title.clone();
        let title = title.unwrap_or_else(|| catalog.text(Message::ConversationUntitled).to_owned());
        let when = match ChatDay::of(listed.updated.unwrap_or(now), now, offset_minutes) {
            ChatDay::Today { hour, minute } => format!("{hour:02}:{minute:02}"),
            ChatDay::Yesterday => catalog.text(Message::ShellAgeYesterday).to_owned(),
            ChatDay::Date { month, day } => format!("{month:02}-{day:02}"),
        };
        let item = PaletteItem::new(PaletteGroup::Chats, IconName::Message, title);
        let target = SidebarTarget::Chat(listed.chat.session.clone());
        (PaletteItem { place: Some(project.name.clone()), end: Some(when), ..item }, PaletteTarget::Place(target))
    };
    chats.into_iter().map(entry).collect()
}

/// What the engine found among the files of the folder.
pub fn files(paths: &[String], catalog: &I18nCatalog) -> Vec<PaletteEntry> {
    let entry = |path: &String| {
        let (folder, name) = path.rsplit_once('/').map_or((None, path.as_str()), |(folder, name)| (Some(folder), name));
        let item = PaletteItem::new(PaletteGroup::Files, IconName::File, name);
        let end = Some(catalog.text(Message::PaletteFileOpens).to_owned());
        (PaletteItem { place: folder.map(str::to_owned), end, ..item }, PaletteTarget::File(path.clone()))
    };
    paths.iter().map(entry).collect()
}

/// The extensions that are installed, each once.
pub fn extensions<'a>(
    installed: impl Iterator<Item = &'a LedgerPackage>,
    language: &str,
    catalog: &I18nCatalog,
) -> Vec<PaletteEntry> {
    let entry = |package: &LedgerPackage| {
        let channel = channel_of(package);
        let icon = match channel {
            CustomizationChannel::Connectors => IconName::Plug,
            CustomizationChannel::Skills => IconName::Zap,
            CustomizationChannel::Agents | CustomizationChannel::Packages => IconName::Bot,
        };
        let place = match package.key.scope {
            InstallScope::Global => Message::PaletteInstalled,
            InstallScope::Project { .. } => Message::PaletteInProject,
        };
        let words = |message: Message| Some(catalog.text(message).to_owned());
        let item = PaletteItem::new(PaletteGroup::Extensions, icon, name_of(package, language));
        let target = ItemRef { id: package.key.id.clone(), scope: package.key.scope.clone() };
        let item = PaletteItem { place: words(place), end: words(channel.message()), ..item };
        (item, PaletteTarget::Extension(channel, target))
    };
    installed.map(entry).collect()
}

/// What does not work, each with what can be done about it.
pub fn problems(problems: Vec<ProblemView>, catalog: &I18nCatalog) -> Vec<PaletteEntry> {
    let words = |message: Message| catalog.text(message).to_owned();
    let entry = |problem: ProblemView| {
        let item = PaletteItem::new(PaletteGroup::Commands, IconName::CircleAlert, problem.title);
        let place = Some(match problem.detail {
            Some(ChoiceLabel::Text(words)) => words,
            Some(ChoiceLabel::Message(key)) => catalog.text_or_key(key).to_owned(),
            None => words(Message::ProblemsTitle),
        });
        let item = PaletteItem {
            place,
            end: Some(words(problem.action)),
            keywords: vec![words(Message::ProblemsTitle)],
            ..item
        };
        (item, PaletteTarget::Problem(problem.key))
    };
    problems.into_iter().map(entry).collect()
}

/// The commands the search offers, by the names it has for them.
const COMMANDS: [(Command, Message); 11] = [
    (Command::ConversationStop, Message::ConversationStop),
    (Command::SessionNew, Message::ConversationNew),
    (Command::WorkspaceChoose, Message::PaletteOpenProject),
    (Command::SurfaceSettings, Message::PaletteOpenSettings),
    (Command::SidebarToggle, Message::CommandSidebarToggle),
    (Command::RailToggle, Message::CommandRailToggle),
    (Command::SurfaceConversation, Message::PaletteToChat),
    (Command::SurfaceCustomization, Message::PaletteToExtensions),
    (Command::SurfaceAutomations, Message::PaletteToAutomations),
    (Command::GoBack, Message::CommandGoBack),
    (Command::GoForward, Message::CommandGoForward),
];

/// The commands that `can_run` now, each with its shortcut.
pub fn commands(
    can_run: impl Fn(Command) -> bool,
    shortcut: impl Fn(Command) -> String,
    catalog: &I18nCatalog,
) -> Vec<PaletteEntry> {
    let entry = |(command, title): (Command, Message)| {
        let item = PaletteItem::new(PaletteGroup::Commands, IconName::Command, catalog.text(title));
        let end = Some(shortcut_word(&shortcut(command))).filter(|keys| !keys.is_empty());
        (PaletteItem { end, ..item }, PaletteTarget::Command(command))
    };
    COMMANDS.into_iter().filter(|(command, _)| can_run(*command)).map(entry).collect()
}
