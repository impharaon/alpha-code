//! Settings binding: projects the settings domain's published snapshot into the full settings
//! page and forwards page actions to the domain's serial queue. It merges, validates and commits
//! nothing itself; the theme and the section are the window's own choices and the memory text
//! belongs to the memory domain.

use codepuppy_contracts::settings::{CodePuppySettings, EndpointOverridesV1, SettingsAuthority, SettingsWriteError};
use codepuppy_models::{Snapshot as ModelsSnapshot, preferred_model_ref};
use codepuppy_settings::{DocumentState, DomainError, SettingsService, Snapshot as SettingsSnapshot};
use codepuppy_ui::host::KeyPlatform;
use codepuppy_ui::{ShortcutReport, ThemeChoice};
use feature_settings::{
    DocumentHealth, EndpointKind, FullSettingsAction, FullSettingsProps, MemoryProjectionView, ModelOption,
    SettingsSectionTab,
};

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

fn new_chat_options(models: &ModelsSnapshot) -> Vec<ModelOption> {
    models
        .choices
        .iter()
        .map(|choice| ModelOption {
            reference: format!("{}/{}", choice.key.provider_id.as_str(), choice.key.model_id.as_str()),
            name: choice.name.clone(),
        })
        .collect()
}

/// What one window shows of the settings page besides the published snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowSettings {
    pub section: SettingsSectionTab,
    pub theme: ThemeChoice,
    pub last_error: Option<SettingsWriteError>,
    pub memory: MemoryProjectionView,
}

/// Full page props from the published snapshots and the window's own state.
pub fn props(settings: &SettingsSnapshot, models: &ModelsSnapshot, window: WindowSettings) -> FullSettingsProps {
    let ui = settings.ui.as_ref().map(|authority| authority.value.clone());
    let shortcuts = ShortcutReport::new(
        ui.as_ref().map(|ui| &ui.keybinds).unwrap_or(&CodePuppySettings::default().keybinds),
        KeyPlatform::current(),
    );
    FullSettingsProps {
        section: window.section,
        health: health(settings.state),
        settings: ui,
        endpoints: settings.endpoints.clone(),
        memory: window.memory,
        theme: window.theme,
        revision: settings.ui.as_ref().map(|authority| short_revision(&authority.revision)),
        last_error: window.last_error,
        new_chat_options: new_chat_options(models),
        sound_options: Vec::new(),
        shortcuts,
    }
}

/// The endpoint patch that turns `current` into the result of `action`: changed endpoints only,
/// a cleared pin as a blank value. `None` when the action does not edit endpoints.
fn endpoint_patch(current: &EndpointOverridesV1, action: &FullSettingsAction) -> Option<EndpointOverridesV1> {
    let mut next = current.clone();
    if !action.edit_endpoints(&mut next) {
        return None;
    }
    let mut patch = EndpointOverridesV1::default();
    for kind in EndpointKind::ALL {
        let (before, after) = (kind.get(current), kind.get(&next));
        if before != after {
            let value = Some(after.cloned().unwrap_or_default());
            match kind {
                EndpointKind::Web => patch.web = value,
                EndpointKind::Platform => patch.platform = value,
                EndpointKind::Account => patch.account = value,
                EndpointKind::Cloud => patch.cloud = value,
                EndpointKind::Mcp => patch.mcp = value,
            }
        }
    }
    Some(patch)
}

/// Forwards a written settings action to the serial queue. `base` is the authority the window
/// showed: the expected revision and, when another window committed meanwhile, the rebase base.
/// Returns the effect and the authority the queue holds after an accepted request.
pub fn apply(
    service: &DesktopSettings,
    base: Option<&SettingsAuthority>,
    action: &FullSettingsAction,
) -> (SettingsEffect, Option<SettingsAuthority>) {
    match action {
        FullSettingsAction::SetTheme(choice) => return (SettingsEffect::Theme(*choice), None),
        FullSettingsAction::Repair => return committed(service.repair(None)),
        // The persisted new-chat model is read back with the models domain's parser; a value it
        // cannot parse is refused before the queue.
        FullSettingsAction::SetNewChatModel(reference)
            if !reference.is_empty() && preferred_model_ref(reference).is_none() =>
        {
            return (SettingsEffect::Refused(SettingsWriteError::InvalidInput), None);
        }
        _ => {}
    }
    let published = service.shared_snapshot();
    if let Some(patch) = endpoint_patch(&published.endpoints.clone().unwrap_or_default(), action) {
        return match service.patch_endpoints(&patch) {
            Ok(snapshot) => (SettingsEffect::Committed { changed: true }, snapshot.ui),
            Err(DomainError::Write(code)) => (SettingsEffect::Refused(code), None),
            Err(DomainError::DocumentCorrupt) => (SettingsEffect::Refused(SettingsWriteError::ReadFailed), None),
        };
    }
    let Some(base) = base else { return (SettingsEffect::Refused(SettingsWriteError::ReadFailed), None) };
    let mut candidate = base.value.clone();
    if !action.edit_ui(&mut candidate) {
        return (SettingsEffect::Refused(SettingsWriteError::InvalidInput), None);
    }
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn an_endpoint_patch_names_only_what_changed_and_clears_with_a_blank() {
        let current = EndpointOverridesV1 { platform: Some(String::from("https://p.test")), ..Default::default() };
        let set = FullSettingsAction::SetEndpoint(EndpointKind::Account, Some(String::from("https://a.test")));
        assert_eq!(
            endpoint_patch(&current, &set),
            Some(EndpointOverridesV1 { account: Some(String::from("https://a.test")), ..Default::default() })
        );
        let reset = endpoint_patch(&current, &FullSettingsAction::ResetEndpoints).unwrap();
        assert_eq!(reset, EndpointOverridesV1 { platform: Some(String::new()), ..Default::default() });
        assert_eq!(endpoint_patch(&current, &FullSettingsAction::SetFontSize(14)), None);
    }
}
