//! 通知: what the system tells while the window is not looked at, and the sounds.

use codepuppy_contracts::settings::{CodePuppySettings, NotificationSettings, SoundSettings};
use codepuppy_ui::components::{Button, Item, Select, SettingGroup, SettingRow};
use codepuppy_ui::{Message, Node, nodes};

use crate::full::{FeatureAction, ViewProps};

/// An event the user can be told about, by notification and by sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlertKind {
    /// An answer finished.
    Agent,
    /// A tool request needs approval.
    Permissions,
    Errors,
}

impl AlertKind {
    pub const ALL: [AlertKind; 3] = [AlertKind::Agent, AlertKind::Permissions, AlertKind::Errors];

    pub(crate) const fn notify_key(self) -> &'static str {
        match self {
            Self::Agent => "settings/notify-agent",
            Self::Permissions => "settings/notify-permissions",
            Self::Errors => "settings/notify-errors",
        }
    }

    /// Command id of the notification switch.
    pub const fn notify_command(self) -> &'static str {
        match self {
            Self::Agent => "settings.notify.agent",
            Self::Permissions => "settings.notify.permissions",
            Self::Errors => "settings.notify.errors",
        }
    }

    const fn notify_message(self) -> Message {
        match self {
            Self::Agent => Message::SettingsNotifyAgent,
            Self::Permissions => Message::SettingsNotifyPermissions,
            Self::Errors => Message::SettingsNotifyErrors,
        }
    }

    pub(crate) const fn sound_switch_key(self) -> &'static str {
        match self {
            Self::Agent => "settings/sound-agent-enabled",
            Self::Permissions => "settings/sound-permissions-enabled",
            Self::Errors => "settings/sound-errors-enabled",
        }
    }

    /// Command id of the sound switch.
    pub const fn sound_command(self) -> &'static str {
        match self {
            Self::Agent => "settings.sound.agent-enabled",
            Self::Permissions => "settings.sound.permissions-enabled",
            Self::Errors => "settings.sound.errors-enabled",
        }
    }

    const fn sound_switch_message(self) -> Message {
        match self {
            Self::Agent => Message::SettingsSoundAgentEnabled,
            Self::Permissions => Message::SettingsSoundPermissionsEnabled,
            Self::Errors => Message::SettingsSoundErrorsEnabled,
        }
    }

    pub(crate) const fn sound_list_key(self) -> &'static str {
        match self {
            Self::Agent => "settings/sound-agent",
            Self::Permissions => "settings/sound-permissions",
            Self::Errors => "settings/sound-errors",
        }
    }

    /// Command id of the button that plays the sound that is chosen.
    pub const fn try_command(self) -> &'static str {
        match self {
            Self::Agent => "settings.sound.agent-try",
            Self::Permissions => "settings.sound.permissions-try",
            Self::Errors => "settings.sound.errors-try",
        }
    }

    const fn try_key(self) -> &'static str {
        match self {
            Self::Agent => "settings/sound-agent-try",
            Self::Permissions => "settings/sound-permissions-try",
            Self::Errors => "settings/sound-errors-try",
        }
    }

    const fn sound_list_message(self) -> Message {
        match self {
            Self::Agent => Message::SettingsSoundAgent,
            Self::Permissions => Message::SettingsSoundPermissions,
            Self::Errors => Message::SettingsSoundErrors,
        }
    }

    /// Whether the user wants a notice of it.
    pub const fn notified(self, notifications: &NotificationSettings) -> bool {
        match self {
            Self::Agent => notifications.agent,
            Self::Permissions => notifications.permissions,
            Self::Errors => notifications.errors,
        }
    }

    /// Whether they want to hear of it.
    pub const fn sound_enabled(self, sounds: &SoundSettings) -> bool {
        match self {
            Self::Agent => sounds.agent_enabled,
            Self::Permissions => sounds.permissions_enabled,
            Self::Errors => sounds.errors_enabled,
        }
    }

    /// The sound that is chosen for it.
    pub fn sound(self, sounds: &SoundSettings) -> &str {
        match self {
            Self::Agent => &sounds.agent,
            Self::Permissions => &sounds.permissions,
            Self::Errors => &sounds.errors,
        }
    }

    /// What the user notices when it happens, as `ui` has it; `None` while the settings cannot be read. The two are
    /// decided apart: the sound is heard wherever the user is, and a notice is left out in front of what it is about
    /// (`is_seen`), unless they want to know of it wherever they are (`is_always_shown`).
    pub fn told(self, ui: Option<&CodePuppySettings>, is_always_shown: bool, is_seen: bool) -> Told {
        let sound = ui.filter(|ui| self.sound_enabled(&ui.sounds)).map(|ui| self.sound(&ui.sounds).to_owned());
        let is_wanted = ui.is_some_and(|ui| self.notified(&ui.notifications)) && !is_seen;
        Told { sound, is_shown: is_always_shown || is_wanted }
    }
}

/// What the user notices of something that happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    /// The sound they hear.
    pub sound: Option<String>,
    /// Whether they are shown a notice.
    pub is_shown: bool,
}

pub(super) fn contents() -> Vec<Message> {
    let sounds = AlertKind::ALL.into_iter().map(AlertKind::sound_list_message);
    AlertKind::ALL.into_iter().map(AlertKind::notify_message).chain(sounds).collect()
}

/// The controls whose rows say how their last change went.
pub(super) fn saving_rows() -> impl Iterator<Item = &'static str> {
    AlertKind::ALL.into_iter().flat_map(|kind| [kind.notify_key(), kind.sound_switch_key(), kind.sound_list_key()])
}

/// The sounds offered, and after them the one that is saved when it is none of them.
fn sounds_with(offered: &[String], saved: &str) -> Vec<String> {
    let mut sounds = offered.to_vec();
    if !saved.is_empty() && !sounds.iter().any(|sound| sound == saved) {
        sounds.push(saved.to_owned());
    }
    sounds
}

pub(super) fn cards(props: &ViewProps) -> Vec<Node> {
    let Some(ui) = &props.settings else { return Vec::new() };
    let notified = AlertKind::ALL.into_iter().map(|kind| {
        let (key, is_on) = (kind.notify_key(), kind.notified(&ui.notifications));
        props.saving(key, SettingRow::switch(key, kind.notify_message(), is_on, kind.notify_command())).into()
    });
    let mut sounds = Vec::new();
    for kind in AlertKind::ALL {
        let (key, is_on) = (kind.sound_switch_key(), kind.sound_enabled(&ui.sounds));
        let row = SettingRow::switch(key, kind.sound_switch_message(), is_on, kind.sound_command());
        sounds.push(props.saving(key, row).into());
        let saved = kind.sound(&ui.sounds);
        let offered = sounds_with(&props.sound_options, saved);
        let chosen = offered.iter().position(|sound| sound == saved);
        let offered = offered.into_iter().map(|sound| {
            let is_offered = props.sound_options.contains(&sound);
            Item::new(sound).enabled(is_offered)
        });
        let (key, words) = (kind.sound_list_key(), kind.sound_list_message());
        let list = Select::new(key, words, offered, chosen).label_hidden().width(200).enabled(is_on);
        let mut control = nodes![list];
        if props.can_try_sounds {
            let play = Button::new(kind.try_key(), Message::SettingsSoundTry).sm().press(kind.try_command());
            control.push(play.enabled(!saved.is_empty()).into());
        }
        let row = SettingRow::new(format!("{key}:row"), words).nested().control(control);
        sounds.push(props.saving(key, row).into());
    }
    nodes![
        SettingGroup::new("settings/notified", Message::SettingsGroupNotifications).children(notified.collect()),
        SettingGroup::new("settings/sounds", Message::SettingsGroupSounds).children(sounds),
    ]
}

pub(super) fn command(props: &ViewProps, id: &str) -> Option<FeatureAction> {
    let ui = props.settings.as_ref()?;
    AlertKind::ALL.into_iter().find_map(|kind| {
        if kind.notify_command() == id {
            Some(FeatureAction::SetNotification(kind, !kind.notified(&ui.notifications)))
        } else if kind.sound_command() == id {
            Some(FeatureAction::SetSoundEnabled(kind, !kind.sound_enabled(&ui.sounds)))
        } else if kind.try_command() == id && props.can_try_sounds && !kind.sound(&ui.sounds).is_empty() {
            Some(FeatureAction::TrySound(kind))
        } else {
            None
        }
    })
}

pub(super) fn choose(props: &ViewProps, list: &str, index: usize) -> Option<FeatureAction> {
    let sounds = &props.settings.as_ref()?.sounds;
    let kind = AlertKind::ALL.into_iter().find(|kind| kind.sound_list_key() == list && kind.sound_enabled(sounds))?;
    let sound = props.sound_options.get(index)?.clone();
    Some(FeatureAction::SetSound(kind, sound))
}
