//! Settings binding: projects the settings domain's published snapshot into the settings page
//! and forwards page actions to the domain's serial queue. It merges, validates and commits
//! nothing itself; the theme is the window's own choice and is handed back to the shell.

use codepuppy_contracts::settings::{CodePuppySettings, SettingsAuthority, SettingsWriteError};
use codepuppy_models::{Snapshot as ModelsSnapshot, preferred_model_ref};
use codepuppy_settings::{DocumentState, SettingsService, Snapshot as SettingsSnapshot};
use codepuppy_ui::ThemeChoice;
use feature_settings::{DocumentHealth, FeatureAction, ModelOption, Values, ViewProps};

use crate::composition::{SettingsPortsBox, short_revision};

/// The settings serial queue of one channel data root.
pub type DesktopSettings = SettingsService<SettingsPortsBox>;

/// What a settings action did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsEffect {
    /// The window's own theme choice; nothing is written.
    Theme(ThemeChoice),
    /// The domain accepted the request (`changed` is false when the value was already current).
    Committed { changed: bool },
    /// The domain refused it; the page shows the reason.
    Refused(SettingsWriteError),
}

pub const fn health(state: DocumentState) -> DocumentHealth {
    match state {
        DocumentState::Unread => DocumentHealth::Loading,
        DocumentState::Missing | DocumentState::Valid => DocumentHealth::Healthy,
        DocumentState::UiInvalid => DocumentHealth::UiInvalid,
        DocumentState::Corrupt => DocumentHealth::Corrupt,
    }
}

fn values(ui: &CodePuppySettings) -> Values {
    Values {
        followup: ui.general.followup,
        font_size: ui.appearance.font_size,
        auto_save: ui.general.auto_save,
        new_chat: ui.models.new_chat.clone(),
    }
}

/// Page props from the two published snapshots and the window's own state.
pub fn props(
    settings: &SettingsSnapshot,
    models: &ModelsSnapshot,
    theme: ThemeChoice,
    last_error: Option<SettingsWriteError>,
) -> ViewProps {
    ViewProps {
        health: health(settings.state),
        values: settings.ui.as_ref().map(|authority| values(&authority.value)),
        theme,
        revision: settings.ui.as_ref().map(|authority| short_revision(&authority.revision)),
        last_error,
        new_chat_options: models
            .choices
            .iter()
            .map(|choice| ModelOption {
                reference: format!("{}/{}", choice.key.provider_id.as_str(), choice.key.model_id.as_str()),
                name: choice.name.clone(),
            })
            .collect(),
    }
}

/// Forwards `action` to the serial queue. `base` is the authority the window showed: it is the
/// expected revision and, when another window committed meanwhile, the rebase base.
pub fn apply(service: &DesktopSettings, base: Option<&SettingsAuthority>, action: FeatureAction) -> SettingsEffect {
    apply_with(service, base, action).0
}

/// [`apply`], also returning the authority the queue now holds after an accepted request.
pub fn apply_with(
    service: &DesktopSettings,
    base: Option<&SettingsAuthority>,
    action: FeatureAction,
) -> (SettingsEffect, Option<SettingsAuthority>) {
    let edit: fn(&mut CodePuppySettings, &FeatureAction) = |ui, action| match action {
        FeatureAction::SetFollowup(delivery) => ui.general.followup = *delivery,
        FeatureAction::SetFontSize(size) => ui.appearance.font_size = *size,
        FeatureAction::SetAutoSave(on) => ui.general.auto_save = *on,
        FeatureAction::SetNewChatModel(reference) => ui.models.new_chat.clone_from(reference),
        FeatureAction::SetTheme(_) | FeatureAction::Repair => {}
    };
    match &action {
        FeatureAction::SetTheme(choice) => return (SettingsEffect::Theme(*choice), None),
        FeatureAction::Repair => return committed(service.repair(None)),
        // The persisted new-chat model is read back with the models domain's parser; a value it
        // cannot parse is refused before the queue.
        FeatureAction::SetNewChatModel(reference)
            if !reference.is_empty() && preferred_model_ref(reference).is_none() =>
        {
            return (SettingsEffect::Refused(SettingsWriteError::InvalidInput), None);
        }
        _ => {}
    }
    let Some(base) = base else { return (SettingsEffect::Refused(SettingsWriteError::ReadFailed), None) };
    let mut candidate = base.value.clone();
    edit(&mut candidate, &action);
    committed(service.submit_ui(Some(&base.value), &base.revision, candidate))
}

fn committed(
    result: codepuppy_contracts::settings::SettingsWriteResult,
) -> (SettingsEffect, Option<SettingsAuthority>) {
    match result {
        Ok(success) => (SettingsEffect::Committed { changed: success.changed }, Some(success.authority)),
        Err(rejection) => (SettingsEffect::Refused(rejection.code), None),
    }
}
