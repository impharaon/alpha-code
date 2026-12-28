//! The sidebar of a window: where its mode leads, as the released client has it in its contextual sidebar.
//! It is built from published facts, and everything that can be pressed in it carries what that does.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{AutomationId, CanonicalDirectory, SessionId};
use codepuppy_contracts::primitives::UtcTimestamp;
use codepuppy_session::{ChatAge, ProjectChat, ProjectEntry};
use codepuppy_ui::components::{Button, EmptyState, IconButton, Menu, MenuItem, Place, Skeleton};
use codepuppy_ui::{
    ChoiceLabel, ContextualSidebar, DrawnFor, I18nCatalog, IconName, Message, Node, SideButton, SideLevel, SideMark,
    SidePart, SideRow, SideSearch, SideSection, UiIntent, nodes,
};
use codepuppy_workspace::LayoutChange;
use feature_automation::TaskFilter;
use feature_customization::{CustomizationChannel, ItemRef};
use feature_settings::SettingsSectionTab;

use crate::navigation::Surface;

mod automations;
mod customization;

pub use automations::{ALLOW_LOGIN_KEY, FILTER_KEY, LOGIN_KEY, NEW_KEY, PAUSE_KEY, automations, task_key};
pub use customization::{PackageList, REREAD_KEY, channel_key, customization, package_key};

/// Key of the sidebar, and of the list a press in it names.
pub const SIDEBAR: &str = "app/sidebar-body";
/// Key of the button that starts a chat, of the one that adds a project and of the one that asks for the
/// list again.
pub const NEW_CHAT_KEY: &str = "app/new-chat";
pub const ADD_PROJECT_KEY: &str = "app/add-project";
pub const RETRY_KEY: &str = "app/sidebar-retry";
/// Key of what stands there without a list, and of the button in it that starts the first chat.
const STATE_KEY: &str = "app/sidebar-state";
const FIRST_CHAT_KEY: &str = "app/first-chat";
/// Key of what opens the search.
pub const SEARCH_KEY: &str = "app/search";
/// Key of the button whose menu brings the projects back that were put away.
pub const ARCHIVED_KEY: &str = "app/archived-projects";
/// Key of the button that leaves the settings.
pub const BACK_KEY: &str = "app/sidebar-back";

/// How many chats of a project are shown until the user asks for the others.
pub const CHATS_SHOWN: usize = 5;

/// Key of the row of `chat`; `part` names something else of it: its `menu`.
pub fn chat_key(chat: &SessionId) -> String {
    format!("app/chat/{}", chat.as_str())
}

pub fn chat_part_key(chat: &SessionId, part: &str) -> String {
    format!("{}:{part}", chat_key(chat))
}

/// Key of the name of the project in `folder`; `part` names something else of it: its `menu`.
pub fn project_key(folder: &CanonicalDirectory) -> String {
    format!("app/project{}", folder.as_str())
}

pub fn project_part_key(folder: &CanonicalDirectory, part: &str) -> String {
    format!("{}:{part}", project_key(folder))
}

/// What something in the sidebar does when it is pressed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarTarget {
    Page(Surface),
    Section(SettingsSectionTab),
    /// Back to where the settings were opened from.
    Back,
    /// A new chat, in the project in this folder if one is named.
    NewChat(Option<CanonicalDirectory>),
    AddProject,
    /// The search over everything.
    Search,
    Chat(SessionId),
    Rename(SessionId),
    Copy(SessionId),
    Delete(SessionId),
    /// Every chat of the project shows from now on.
    ShowAll(CanonicalDirectory),
    Arrange(LayoutChange),
    /// Asks for the list again.
    Retry,
    /// A part of the Customization Center.
    Channel(CustomizationChannel),
    /// An installed package, on the page of the center.
    Package(ItemRef),
    /// Reads the installed packages again.
    RereadPackages,
    Automation(AutomationId),
    NewAutomation,
    /// Which automations are listed.
    Automations(TaskFilter),
    /// All automations rest, or go on.
    PauseAutomations(bool),
    /// Whether the application starts when the user logs in.
    StartAtLogin(bool),
    /// The page of the system where the user allows that.
    AllowLogin,
}

impl SidebarTarget {
    /// What of the sidebar it was pressed in it counts for. A chat, a package and an automation are each named.
    pub const fn depends_on(&self) -> &'static [DrawnFor] {
        match self {
            Self::PauseAutomations(_) => &[DrawnFor::Account],
            Self::Page(_) | Self::Section(_) | Self::Back | Self::Search | Self::Arrange(_) | Self::ShowAll(_) => &[],
            Self::NewChat(_) | Self::AddProject | Self::Chat(_) | Self::Rename(_) | Self::Copy(_) => &[],
            Self::Delete(_) | Self::Retry | Self::Channel(_) | Self::Package(_) | Self::RereadPackages => &[],
            Self::Automation(_) | Self::NewAutomation | Self::Automations(_) => &[],
            Self::StartAtLogin(_) | Self::AllowLogin => &[],
        }
    }
}

/// What stands left of a page, with where everything in it leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sidebar {
    pub drawn: ContextualSidebar,
    targets: Vec<SidebarTarget>,
    /// The second it was drawn in, if it says how long something runs.
    drawn_in: Option<i64>,
}

impl Sidebar {
    fn new(title: ChoiceLabel) -> Sidebar {
        Sidebar { drawn: ContextualSidebar::new(SIDEBAR, title), targets: Vec::new(), drawn_in: None }
    }

    /// A sidebar that only has a name.
    pub fn named(title: Message) -> Sidebar {
        Sidebar::new(ChoiceLabel::Message(title.key()))
    }

    /// Has the search over everything at its head, which `keys` open as well.
    pub fn with_search(mut self, keys: String) -> Sidebar {
        let press = self.to(SidebarTarget::Search);
        self.drawn.search = Some(SideSearch { key: SEARCH_KEY, label: says(Message::ShellSearch), keys, press });
        self
    }

    /// Whether it would say another time at `now` than it does.
    pub fn is_late(&self, now: UtcTimestamp) -> bool {
        self.drawn_in.is_some_and(|second| second != second_of(now))
    }

    /// The press that does `target`.
    fn to(&mut self, target: SidebarTarget) -> UiIntent {
        self.targets.push(target);
        UiIntent::Choose { listbox: SIDEBAR, index: self.targets.len() - 1 }
    }

    /// What `intent` does, which this sidebar was drawn with.
    pub fn target(&self, intent: UiIntent) -> Option<&SidebarTarget> {
        match intent {
            UiIntent::Choose { listbox: SIDEBAR, index } => self.targets.get(index),
            UiIntent::Choose { listbox: FILTER_KEY, index } => automations::PLACES.get(index),
            _ => None,
        }
    }
}

const fn second_of(at: UtcTimestamp) -> i64 {
    at.epoch_millis().div_euclid(1000)
}

/// Draws `sidebar`.
pub fn view(sidebar: &Sidebar) -> Node {
    Node::Sidebar(Box::new(sidebar.drawn.clone()))
}

/// What is known of the projects and their chats.
pub enum ChatList<'a> {
    /// The engine that knows them starts, or reads them.
    Loading,
    Failed,
    Known(Projects<'a>),
}

/// The projects as a window shows them.
pub struct Projects<'a> {
    pub listed: Vec<ProjectEntry>,
    pub folded: &'a BTreeSet<CanonicalDirectory>,
    /// Those the window shows every chat of.
    pub expanded: &'a BTreeSet<CanonicalDirectory>,
    /// Those that were put away, by folder and name.
    pub archived: Vec<(CanonicalDirectory, String)>,
    /// The chat the window is in.
    pub shown: Option<&'a SessionId>,
    pub now: UtcTimestamp,
    /// How far the clock on the wall is ahead of UTC.
    pub offset_minutes: i16,
}

const fn says(message: Message) -> ChoiceLabel {
    ChoiceLabel::Message(message.key())
}

/// Every project with its chats.
pub fn chats(list: ChatList<'_>, catalog: &I18nCatalog) -> Sidebar {
    let mut sidebar = Sidebar::new(ChoiceLabel::Text(String::from("Code Puppy")));
    sidebar.drawn.is_branded = true;
    let start = sidebar.to(SidebarTarget::NewChat(None));
    sidebar.drawn.buttons = vec![SideButton::new(NEW_CHAT_KEY, IconName::Plus, says(Message::ConversationNew), start)];
    match list {
        ChatList::Loading => {
            sidebar.drawn.parts = vec![SidePart::Page(Skeleton::new("app/sidebar-loading").lines(5).into())];
        }
        ChatList::Failed => {
            let again = sidebar.to(SidebarTarget::Retry);
            let again = Button::new(RETRY_KEY, Message::ShellRetry).sm().icon(IconName::Refresh).press(again);
            let state = EmptyState::new(STATE_KEY, Message::ShellChatsFailed).icon(IconName::CircleAlert);
            sidebar.drawn.parts = vec![SidePart::Page(state.actions(nodes![again]).into())];
        }
        ChatList::Known(projects) if projects.listed.is_empty() => {
            let first = Button::primary(FIRST_CHAT_KEY, Message::ConversationNew).sm().icon(IconName::Plus);
            let state = EmptyState::new(STATE_KEY, Message::ShellChatsNone).icon(IconName::Message);
            sidebar.drawn.parts = vec![SidePart::Page(state.actions(nodes![first.press(start)]).into())];
            sidebar.drawn.foot = archived(&mut sidebar, &projects, catalog);
        }
        ChatList::Known(projects) => {
            let add = sidebar.to(SidebarTarget::AddProject);
            let add = SideButton::new(ADD_PROJECT_KEY, IconName::Plus, says(Message::ShellProjectAdd), add);
            let heading = SideSection::new("app/projects", says(Message::ShellProjects), Vec::new());
            let mut parts = vec![SidePart::Section(SideSection { buttons: vec![add], ..heading })];
            for project in &projects.listed {
                parts.push(SidePart::Section(section(&mut sidebar, project, &projects, catalog)));
            }
            sidebar.drawn.parts = parts;
            sidebar.drawn.foot = archived(&mut sidebar, &projects, catalog);
        }
    }
    sidebar
}

/// One project with the chats of it that show.
fn section(sidebar: &mut Sidebar, project: &ProjectEntry, all: &Projects<'_>, catalog: &I18nCatalog) -> SideSection {
    let folder = &project.folder;
    let is_folded = all.folded.contains(folder);
    let fold = LayoutChange::FoldProject { folder: folder.clone(), is_folded: !is_folded };
    let fold = sidebar.to(SidebarTarget::Arrange(fold));
    let start = sidebar.to(SidebarTarget::NewChat(Some(folder.clone())));
    let archive = sidebar.to(SidebarTarget::Arrange(LayoutChange::ArchiveProject(folder.clone())));
    let actions = catalog.filled(Message::ShellProjectActions, &project.name);
    let menu = Menu::new(IconButton::new(project_part_key(folder, "menu"), IconName::More, actions).sm())
        .item(MenuItem::new(Message::ShellProjectNewChat).icon(IconName::Plus).press(start))
        .item(MenuItem::new(Message::ShellProjectArchive).icon(IconName::Archive).press(archive));
    let mut parts = Vec::new();
    if !is_folded {
        let shown = if all.expanded.contains(folder) { usize::MAX } else { CHATS_SHOWN };
        parts.extend(project.chats.iter().take(shown).map(|chat| SidePart::Row(row(sidebar, chat, all, catalog))));
        let others = project.total.saturating_sub(shown);
        if others > 0 {
            let more = ChoiceLabel::Text(catalog.filled(Message::ShellChatsMore, &others.to_string()));
            let more = SideRow::new(
                project_part_key(folder, "more"),
                more,
                sidebar.to(SidebarTarget::ShowAll(folder.clone())),
            );
            parts.push(SidePart::Row(SideRow { level: SideLevel::More, ..more }));
        }
    }
    SideSection {
        hint: Some(folder.as_str().to_owned()),
        fold: Some((is_folded, fold)),
        menu: Some(menu.into()),
        ..SideSection::new(project_key(folder), ChoiceLabel::Text(project.name.clone()), parts)
    }
}

fn row(sidebar: &mut Sidebar, listed: &ProjectChat, all: &Projects<'_>, catalog: &I18nCatalog) -> SideRow {
    let chat = &listed.chat.session;
    let title = match &listed.chat.title {
        Some(title) => ChoiceLabel::Text(title.clone()),
        None => says(Message::ConversationUntitled),
    };
    let open = sidebar.to(SidebarTarget::Chat(chat.clone()));
    let rename = sidebar.to(SidebarTarget::Rename(chat.clone()));
    let copy = sidebar.to(SidebarTarget::Copy(chat.clone()));
    let delete = sidebar.to(SidebarTarget::Delete(chat.clone()));
    let menu = Menu::new(IconButton::new(chat_part_key(chat, "menu"), IconName::More, Message::ShellChatActions).sm())
        .item(MenuItem::new(Message::ShellChatRename).icon(IconName::Pencil).press(rename))
        .item(MenuItem::new(Message::ShellChatCopy).icon(IconName::Copy).press(copy))
        .separator()
        .item(MenuItem::new(Message::ShellChatDelete).icon(IconName::Trash).danger().press(delete));
    let end = if listed.is_running {
        SideMark::Running(says(Message::ShellChatRunning))
    } else {
        let age = listed.updated.map_or(ChatAge::JustNow, |updated| ChatAge::of(updated, all.now, all.offset_minutes));
        SideMark::Words(ChoiceLabel::Text(age_text(age, catalog)))
    };
    SideRow {
        end: vec![end],
        menu: Some(menu.into()),
        level: SideLevel::Nested,
        is_selected: all.shown == Some(chat),
        ..SideRow::new(chat_key(chat), title, open)
    }
}

/// How long ago something was, as the released client says it.
pub fn age_text(age: ChatAge, catalog: &I18nCatalog) -> String {
    match age {
        ChatAge::JustNow => catalog.text(Message::ShellAgeNow).to_owned(),
        ChatAge::Minutes(minutes) => catalog.filled(Message::ShellAgeMinutes, &minutes.to_string()),
        ChatAge::Hours(hours) => catalog.filled(Message::ShellAgeHours, &hours.to_string()),
        ChatAge::Yesterday => catalog.text(Message::ShellAgeYesterday).to_owned(),
        ChatAge::Days(days) => catalog.filled(Message::ShellAgeDays, &days.to_string()),
        ChatAge::Date { month, day } => format!("{month:02}-{day:02}"),
        ChatAge::DateOfYear { year, month, day } => format!("{year}-{month:02}-{day:02}"),
    }
}

/// The way back for the projects that were put away.
fn archived(sidebar: &mut Sidebar, all: &Projects<'_>, catalog: &I18nCatalog) -> Vec<SidePart> {
    if all.archived.is_empty() {
        return Vec::new();
    }
    let how_many = catalog.filled(Message::ShellProjectsArchived, &all.archived.len().to_string());
    let mut restore = |label: ChoiceLabel, change| {
        let back = sidebar.to(SidebarTarget::Arrange(change));
        MenuItem::new(label).icon(IconName::Undo).press(back)
    };
    let one = |(folder, name): &(CanonicalDirectory, String)| {
        let label = catalog.filled(Message::ShellProjectRestore, name);
        restore(label.into(), LayoutChange::RestoreProject(folder.clone()))
    };
    let items: Vec<MenuItem> = all.archived.iter().map(one).collect();
    let button = Button::ghost(ARCHIVED_KEY, how_many).sm().icon(IconName::Archive);
    let mut menu = Menu::new(button).place(Place::BottomStart).items(items);
    if all.archived.len() > 1 {
        menu = menu.separator().item(restore(Message::ShellProjectsRestore.into(), LayoutChange::RestoreEveryProject));
    }
    vec![SidePart::Page(menu.into())]
}

/// The groups of the settings with their entries, in the order of the released client.
const SETTINGS: [(&str, Message, &[SidebarTarget]); 4] = [
    (
        "settings/nav-general",
        Message::SettingsGroupGeneral,
        &[
            SidebarTarget::Section(SettingsSectionTab::General),
            SidebarTarget::Section(SettingsSectionTab::Appearance),
            SidebarTarget::Section(SettingsSectionTab::Notifications),
            SidebarTarget::Section(SettingsSectionTab::Keybinds),
        ],
    ),
    (
        "settings/nav-account",
        Message::SettingsGroupAccount,
        &[SidebarTarget::Page(Surface::Account), SidebarTarget::Page(Surface::Models)],
    ),
    ("settings/nav-safety", Message::SettingsGroupSafety, &[SidebarTarget::Section(SettingsSectionTab::Tools)]),
    (
        "settings/nav-data",
        Message::SettingsGroupData,
        &[
            SidebarTarget::Section(SettingsSectionTab::Memory),
            SidebarTarget::Section(SettingsSectionTab::Runtimes),
            SidebarTarget::Section(SettingsSectionTab::Diagnostics),
        ],
    ),
];

/// The settings: their sections, and the account and the models between them. `surface` is the page the
/// window shows and `section` where its settings page is. The page that lists the `problems` says how many there
/// are.
pub fn settings(surface: Surface, section: SettingsSectionTab, problems: usize, catalog: &I18nCatalog) -> Sidebar {
    let mut sidebar = Sidebar::named(Message::SettingsTitle);
    let back = sidebar.to(SidebarTarget::Back);
    sidebar.drawn.back = Some(SideButton::new(BACK_KEY, IconName::ArrowLeft, says(Message::ShellBack), back));
    for (key, label, targets) in SETTINGS {
        let mut rows = Vec::new();
        for target in targets {
            let Some((key, label, icon)) = settings_page(target) else { continue };
            let is_selected = match target {
                SidebarTarget::Section(tab) => surface == Surface::Settings && section == *tab,
                target => *target == SidebarTarget::Page(surface),
            };
            let mut row = SideRow::new(key, says(label), sidebar.to(target.clone()));
            if problems > 0 && *target == SidebarTarget::Section(SettingsSectionTab::Diagnostics) {
                let words = catalog.filled(Message::ProblemsCount, &problems.to_string());
                row.end.push(SideMark::Count(problems, words.into()));
            }
            rows.push(SidePart::Row(row.lead(SideMark::Icon(icon)).selected(is_selected)));
        }
        sidebar.drawn.parts.push(SidePart::Section(SideSection::new(key, says(label), rows)));
    }
    sidebar
}

/// The key, the name and the icon of what `target` names, for a part of the settings.
const fn settings_page(target: &SidebarTarget) -> Option<(&'static str, Message, IconName)> {
    Some(match target {
        SidebarTarget::Page(page) => {
            let icon = if matches!(page, Surface::Account) { IconName::Gauge } else { IconName::Cpu };
            (page.tab_key(), page.label(), icon)
        }
        SidebarTarget::Section(tab) => (tab.tab_key(), tab.message(), section_icon(*tab)),
        _ => return None,
    })
}

/// Every part of the settings with its name and icon, in the order they stand in.
pub fn settings_pages() -> impl Iterator<Item = (SidebarTarget, Message, IconName)> {
    let targets = SETTINGS.into_iter().flat_map(|(_, _, targets)| targets);
    targets.filter_map(|target| settings_page(target).map(|(_, label, icon)| (target.clone(), label, icon)))
}

const fn section_icon(section: SettingsSectionTab) -> IconName {
    match section {
        SettingsSectionTab::General => IconName::Settings,
        SettingsSectionTab::Appearance => IconName::Sun,
        SettingsSectionTab::Notifications => IconName::Bell,
        SettingsSectionTab::Keybinds => IconName::Keyboard,
        SettingsSectionTab::Tools => IconName::Wrench,
        SettingsSectionTab::Memory => IconName::Notebook,
        SettingsSectionTab::Runtimes => IconName::Package,
        SettingsSectionTab::Diagnostics => IconName::Activity,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(super) mod tests;
