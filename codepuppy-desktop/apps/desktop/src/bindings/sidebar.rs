//! The sidebar of a window: where its mode leads, as the released client has it in its contextual sidebar.
//! It is built from published facts, and every entry carries what a press on it opens.

use codepuppy_contracts::entities::SessionId;
use codepuppy_ui::{ChoiceLabel, HeadButton, IconName, Message, NavEntry, Node};
use feature_conversation::ChatView;
use feature_settings::SettingsSectionTab;

use crate::navigation::Surface;

/// Key of the head of the sidebar.
pub const HEAD_KEY: &str = "app/sidebar-head";
/// Key of the button that starts a chat, and the command it names.
pub const NEW_CHAT_KEY: &str = "app/new-chat";
pub const NEW_CHAT: &str = "app.chat.new";
/// Key of the list with the chats.
pub const CHATS_KEY: &str = "app/sidebar-chats";

/// Where an entry of the sidebar leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarTarget {
    Page(Surface),
    Section(SettingsSectionTab),
    Chat(SessionId),
}

/// Entries under one another, with where each leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarList {
    pub key: &'static str,
    pub label: Message,
    pub entries: Vec<(NavEntry, SidebarTarget)>,
}

/// What stands left of a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sidebar {
    pub title: ChoiceLabel,
    /// What is started from here.
    pub start: Option<HeadButton>,
    pub lists: Vec<SidebarList>,
}

impl Sidebar {
    /// A sidebar that only has a name.
    pub const fn named(title: Message) -> Sidebar {
        Sidebar { title: ChoiceLabel::Message(title.key()), start: None, lists: Vec::new() }
    }

    /// Where the entry at `index` of the list keyed `list` leads.
    pub fn target(&self, list: &str, index: usize) -> Option<&SidebarTarget> {
        let list = self.lists.iter().find(|shown| shown.key == list)?;
        list.entries.get(index).map(|(_, target)| target)
    }
}

/// Draws `sidebar`.
pub fn view(sidebar: &Sidebar) -> Node {
    let head = Node::Head { key: HEAD_KEY, title: sidebar.title.clone(), buttons: sidebar.start.into_iter().collect() };
    let lists = sidebar.lists.iter().map(|list| Node::NavList {
        key: list.key,
        label_message: list.label.key(),
        is_titled: true,
        entries: list.entries.iter().map(|(entry, _)| entry.clone()).collect(),
    });
    Node::Column { key: "app/sidebar-body", children: std::iter::once(head).chain(lists).collect() }
}

/// The chats of the folder a window is in, the one used last first; `shown` is the one it is in.
pub fn chats(chats: Vec<ChatView>, shown: Option<&SessionId>) -> Sidebar {
    let entries: Vec<_> = chats
        .into_iter()
        .map(|chat| {
            let is_selected = shown == Some(&chat.session);
            let entry = NavEntry { key: None, label: ChoiceLabel::Text(chat.title), icon: None, is_selected };
            (entry, SidebarTarget::Chat(chat.session))
        })
        .collect();
    let lists = if entries.is_empty() {
        Vec::new()
    } else {
        vec![SidebarList { key: CHATS_KEY, label: Message::NavConversation, entries }]
    };
    let start = HeadButton {
        key: NEW_CHAT_KEY,
        icon: IconName::Plus,
        message: Message::ConversationNew.key(),
        command: NEW_CHAT,
    };
    Sidebar { title: ChoiceLabel::Text(String::from("Code Puppy")), start: Some(start), lists }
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
            SidebarTarget::Section(SettingsSectionTab::Sounds),
            SidebarTarget::Section(SettingsSectionTab::Keybinds),
        ],
    ),
    (
        "settings/nav-account",
        Message::SettingsGroupAccount,
        &[
            SidebarTarget::Page(Surface::Account),
            SidebarTarget::Page(Surface::Models),
            SidebarTarget::Section(SettingsSectionTab::Models),
            SidebarTarget::Section(SettingsSectionTab::Endpoints),
        ],
    ),
    ("settings/nav-safety", Message::SettingsGroupSafety, &[SidebarTarget::Section(SettingsSectionTab::Permissions)]),
    ("settings/nav-data", Message::SettingsGroupData, &[SidebarTarget::Section(SettingsSectionTab::Memory)]),
];

/// The settings: their sections, and the account and the models between them. `surface` is the page the
/// window shows and `section` where its settings page is.
pub fn settings(surface: Surface, section: SettingsSectionTab) -> Sidebar {
    let lists = SETTINGS.iter().map(|(key, label, targets)| SidebarList {
        key,
        label: *label,
        entries: targets.iter().filter_map(|target| settings_entry(target, surface, section)).collect(),
    });
    Sidebar { lists: lists.collect(), ..Sidebar::named(Message::SettingsTitle) }
}

fn settings_entry(
    target: &SidebarTarget,
    surface: Surface,
    section: SettingsSectionTab,
) -> Option<(NavEntry, SidebarTarget)> {
    let (key, label, icon, is_selected) = match target {
        SidebarTarget::Page(page) => {
            let icon = if *page == Surface::Account { IconName::Gauge } else { IconName::Cpu };
            (page.tab_key(), page.label(), icon, surface == *page)
        }
        SidebarTarget::Section(tab) => {
            (tab.tab_key(), tab.message(), section_icon(*tab), surface == Surface::Settings && section == *tab)
        }
        SidebarTarget::Chat(_) => return None,
    };
    let entry = NavEntry { key: Some(key), label: ChoiceLabel::Message(label.key()), icon: Some(icon), is_selected };
    Some((entry, target.clone()))
}

const fn section_icon(section: SettingsSectionTab) -> IconName {
    match section {
        SettingsSectionTab::General => IconName::Settings,
        SettingsSectionTab::Appearance => IconName::Sun,
        SettingsSectionTab::Keybinds => IconName::Keyboard,
        SettingsSectionTab::Permissions => IconName::Wrench,
        SettingsSectionTab::Memory => IconName::Notebook,
        SettingsSectionTab::Models => IconName::Message,
        SettingsSectionTab::Notifications => IconName::Bell,
        SettingsSectionTab::Sounds => IconName::Volume,
        SettingsSectionTab::Endpoints => IconName::Link,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn every_section_of_the_settings_has_one_entry_and_the_one_shown_is_selected() {
        let sidebar = settings(Surface::Settings, SettingsSectionTab::Memory);
        let entries: Vec<_> = sidebar.lists.iter().flat_map(|list| &list.entries).collect();
        for section in SettingsSectionTab::ALL {
            let to = SidebarTarget::Section(section);
            let found: Vec<_> = entries.iter().filter(|(_, target)| *target == to).collect();
            assert_eq!(found.len(), 1, "{section:?}");
            assert_eq!(found[0].0.is_selected, section == SettingsSectionTab::Memory, "{section:?}");
        }
        view(&sidebar).validate().unwrap();

        let account = settings(Surface::Account, SettingsSectionTab::Memory);
        let selected = account.lists.iter().flat_map(|list| &list.entries).filter(|(entry, _)| entry.is_selected);
        let targets: Vec<_> = selected.map(|(_, target)| target.clone()).collect();
        assert_eq!(targets, [SidebarTarget::Page(Surface::Account)], "the settings page is not shown then");
    }

    #[test]
    fn an_entry_leads_where_it_was_drawn_to() {
        let chat = |id: &str| ChatView { session: SessionId::new(id).unwrap(), title: id.to_owned() };
        let sidebar = chats(vec![chat("ses_new"), chat("ses_old")], Some(&SessionId::new("ses_old").unwrap()));
        let target = |index| sidebar.target(CHATS_KEY, index).cloned();
        assert_eq!(target(1), Some(SidebarTarget::Chat(SessionId::new("ses_old").unwrap())));
        assert_eq!(target(2), None);
        assert_eq!(sidebar.target("settings/nav-data", 0), None, "a list that is not in it");
        view(&sidebar).validate().unwrap();
    }
}
