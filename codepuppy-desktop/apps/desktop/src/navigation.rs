//! Navigation: the pages a window can show and where a delivered deep link takes it. A route
//! names a page and what to select on it; it never decides anything inside a domain.

use codepuppy_contracts::entities::SurfaceMode;
use codepuppy_ui::Message;
use codepuppy_workspace::{DeepLinkRoute, ExtensionDeepLinkTab, SettingsSectionId};
use feature_customization::CustomizationChannel;
use feature_settings::SettingsSectionTab;

/// A page of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Surface {
    Conversation,
    Models,
    Workspace,
    Customization,
    Automations,
    Account,
    Settings,
}

/// Where a window begins that was asked for no page: at home, the chat nothing was said in yet.
pub const FIRST_PAGE: Surface = Surface::Conversation;

impl Surface {
    pub const ALL: [Surface; 7] = [
        Surface::Conversation,
        Surface::Models,
        Surface::Workspace,
        Surface::Customization,
        Surface::Automations,
        Surface::Account,
        Surface::Settings,
    ];

    /// Accessibility key of what leads to the page: a mode, an entry of the settings, or the toggle of the
    /// rail.
    pub const fn tab_key(self) -> &'static str {
        match self {
            Self::Conversation => "nav/conversation",
            Self::Models => "nav/models",
            Self::Workspace => "nav/workspace",
            Self::Customization => "nav/customization",
            Self::Automations => "nav/automations",
            Self::Account => "nav/account",
            Self::Settings => "nav/settings",
        }
    }

    /// The mode of the window the page belongs to. The account and the models are pages of the settings, and
    /// the workspace stands beside the chat.
    pub const fn mode(self) -> SurfaceMode {
        match self {
            Self::Conversation | Self::Workspace => SurfaceMode::Chat,
            Self::Customization => SurfaceMode::Extensions,
            Self::Automations => SurfaceMode::Automations,
            Self::Account | Self::Models | Self::Settings => SurfaceMode::Settings,
        }
    }

    pub fn from_tab_key(key: &str) -> Option<Surface> {
        Self::ALL.into_iter().find(|surface| surface.tab_key() == key)
    }

    /// The name of the page.
    pub const fn label(self) -> Message {
        match self {
            Self::Conversation => Message::NavConversation,
            Self::Models => Message::SettingsTabModels,
            Self::Workspace => Message::NavWorkspace,
            Self::Customization => Message::NavCustomization,
            Self::Automations => Message::NavAutomations,
            Self::Account => Message::NavAccount,
            Self::Settings => Message::NavSettings,
        }
    }
}

/// One step along a [`Trail`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrailStep {
    Back,
    Forward,
}

/// The places a window was in, in the order it went to them, and which of them it is in.
#[derive(Debug)]
pub struct Trail<T> {
    stops: Vec<T>,
    at: usize,
    /// The one it is on its way to: a folder is opened in the background.
    going: Option<usize>,
}

impl<T> Default for Trail<T> {
    fn default() -> Self {
        Self { stops: Vec::new(), at: 0, going: None }
    }
}

impl<T: PartialEq + Clone> Trail<T> {
    /// The window is in `here`. Going anywhere but along the trail ends what was ahead.
    pub fn follow(&mut self, here: T) {
        if let Some(to) = self.going.filter(|to| self.stops.get(*to) == Some(&here)) {
            (self.at, self.going) = (to, None);
        }
        if self.stops.get(self.at) == Some(&here) {
            return;
        }
        self.going = None;
        self.stops.truncate(self.at + 1);
        self.stops.push(here);
        self.at = self.stops.len() - 1;
    }

    /// The place the window is in became `here` without anybody going there.
    pub fn stay(&mut self, here: T) {
        match self.stops.get_mut(self.at) {
            Some(stop) => *stop = here,
            None => self.stops.push(here),
        }
        // A step never leads to where the window is already.
        for beside in [Some(self.at + 1), self.at.checked_sub(1)].into_iter().flatten() {
            if self.stops.get(beside).is_some_and(|stop| Some(stop) == self.stops.get(self.at)) {
                self.stops.remove(beside);
                if beside < self.at {
                    self.at -= 1;
                }
            }
        }
    }

    /// The place one `step` away, for the window to go to; `None` at the end of the trail.
    pub fn step(&mut self, step: TrailStep) -> Option<T> {
        let from = self.going.unwrap_or(self.at);
        let to = match step {
            TrailStep::Back => from.checked_sub(1)?,
            TrailStep::Forward => from + 1,
        };
        let stop = self.stops.get(to)?.clone();
        self.going = Some(to);
        Some(stop)
    }
}

/// The page a section named by a deep link is, with the section of the settings when it is one of theirs.
pub const fn settings_landing(section: SettingsSectionId) -> (Surface, Option<SettingsSectionTab>) {
    let tab = match section {
        SettingsSectionId::Account => return (Surface::Account, None),
        SettingsSectionId::Models => return (Surface::Models, None),
        SettingsSectionId::General => SettingsSectionTab::General,
        SettingsSectionId::Appearance => SettingsSectionTab::Appearance,
        SettingsSectionId::Notifications => SettingsSectionTab::Notifications,
        SettingsSectionId::Shortcuts => SettingsSectionTab::Keybinds,
        SettingsSectionId::ToolsNetwork => SettingsSectionTab::Tools,
        SettingsSectionId::Memory => SettingsSectionTab::Memory,
        SettingsSectionId::Runtimes => SettingsSectionTab::Runtimes,
        SettingsSectionId::Diagnostics => SettingsSectionTab::Diagnostics,
    };
    (Surface::Settings, Some(tab))
}

/// Where a delivered deep link takes the window, or `None` when its domain is not connected in
/// this build (the link is still consumed: it is never replayed). Every route has a page now: a
/// chat link opens the conversation, an extensions link the Customization Center, an automations
/// link the automations page and a settings link the page of its section.
pub fn landing(route: &DeepLinkRoute) -> Option<(Surface, Option<SettingsSectionTab>)> {
    match route {
        DeepLinkRoute::OpenChat { .. } => Some((Surface::Conversation, None)),
        DeepLinkRoute::OpenSettings { section } => Some(section.map_or((Surface::Settings, None), settings_landing)),
        DeepLinkRoute::OpenExtensions { .. } => Some((Surface::Customization, None)),
        DeepLinkRoute::OpenAutomations { .. } => Some((Surface::Automations, None)),
        // The account flow takes the callback before any window sees it.
        DeepLinkRoute::AuthCallback { .. } => Some((Surface::Account, None)),
    }
}

/// The Customization Center channel an extensions link's tab opens.
pub const fn extension_channel(tab: ExtensionDeepLinkTab) -> CustomizationChannel {
    match tab {
        ExtensionDeepLinkTab::Connectors => CustomizationChannel::Connectors,
        ExtensionDeepLinkTab::Skills => CustomizationChannel::Skills,
        ExtensionDeepLinkTab::Agents => CustomizationChannel::Agents,
        ExtensionDeepLinkTab::Packages => CustomizationChannel::Packages,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// Goes one `step` along `trail`, and arrives.
    fn go(trail: &mut Trail<char>, step: TrailStep) -> Option<char> {
        let to = trail.step(step)?;
        trail.follow(to);
        Some(to)
    }

    #[test]
    fn a_trail_leads_back_and_forward_until_the_window_goes_elsewhere() {
        use TrailStep::{Back, Forward};
        let mut trail = Trail::default();
        assert_eq!([Back, Forward].map(|step| go(&mut trail, step)), [None, None]);
        for here in ['a', 'b', 'b', 'c'] {
            trail.follow(here);
        }
        assert_eq!([Back, Back, Back].map(|step| go(&mut trail, step)), [Some('b'), Some('a'), None]);
        assert_eq!([Forward, Forward, Forward].map(|step| go(&mut trail, step)), [Some('b'), Some('c'), None]);
        go(&mut trail, Back);
        trail.follow('d');
        assert_eq!([Forward, Back, Back].map(|step| go(&mut trail, step)), [None, Some('b'), Some('a')]);
    }

    #[test]
    fn a_window_that_has_not_arrived_yet_is_where_it_was() {
        let mut trail = Trail::default();
        for here in ['a', 'b', 'c'] {
            trail.follow(here);
        }
        // Two presses before the first folder is open lead two steps back.
        assert_eq!([TrailStep::Back; 2].map(|step| trail.step(step)), [Some('b'), Some('a')]);
        trail.follow('c');
        trail.follow('a');
        assert_eq!(go(&mut trail, TrailStep::Forward), Some('b'));
        // It went elsewhere before it arrived.
        assert_eq!(trail.step(TrailStep::Forward), Some('c'));
        trail.follow('d');
        assert_eq!([TrailStep::Forward, TrailStep::Back].map(|step| go(&mut trail, step)), [None, Some('b')]);
    }

    #[test]
    fn a_place_that_became_another_is_no_step() {
        let mut trail = Trail::default();
        for here in ['a', 'n'] {
            trail.follow(here);
        }
        trail.stay('s');
        assert_eq!([TrailStep::Back, TrailStep::Forward].map(|step| go(&mut trail, step)), [Some('a'), Some('s')]);
        // It became the one before it: there is one of them.
        trail.stay('a');
        assert_eq!([TrailStep::Back, TrailStep::Forward].map(|step| go(&mut trail, step)), [None, None]);
    }

    #[test]
    fn every_surface_round_trips_through_its_tab_key() {
        for surface in Surface::ALL {
            assert_eq!(Surface::from_tab_key(surface.tab_key()), Some(surface));
        }
        assert_eq!(Surface::from_tab_key("nav/unknown"), None);
    }

    #[test]
    fn a_settings_link_lands_on_the_page_of_its_section() {
        use SettingsSectionTab as Tab;
        let to = |section| landing(&DeepLinkRoute::OpenSettings { section });
        assert_eq!(to(None), Some((Surface::Settings, None)));
        for (section, surface, tab) in [
            (SettingsSectionId::General, Surface::Settings, Some(Tab::General)),
            (SettingsSectionId::Appearance, Surface::Settings, Some(Tab::Appearance)),
            (SettingsSectionId::Notifications, Surface::Settings, Some(Tab::Notifications)),
            (SettingsSectionId::Shortcuts, Surface::Settings, Some(Tab::Keybinds)),
            (SettingsSectionId::Account, Surface::Account, None),
            (SettingsSectionId::Models, Surface::Models, None),
            (SettingsSectionId::ToolsNetwork, Surface::Settings, Some(Tab::Tools)),
            (SettingsSectionId::Memory, Surface::Settings, Some(Tab::Memory)),
            (SettingsSectionId::Runtimes, Surface::Settings, Some(Tab::Runtimes)),
            (SettingsSectionId::Diagnostics, Surface::Settings, Some(Tab::Diagnostics)),
        ] {
            assert_eq!(to(Some(section)), Some((surface, tab)), "{section:?}");
        }
        let chat = DeepLinkRoute::OpenChat { directory: None, session_id: None, prompt: None };
        assert_eq!(landing(&chat), Some((Surface::Conversation, None)));
    }
}
