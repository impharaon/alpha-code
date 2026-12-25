//! Settings binding: projects the settings domain's published snapshot into the full settings
//! page and forwards page actions to the domain's serial queue. It merges, validates and commits
//! nothing itself; the section is the window's own choice and the memory text belongs to the memory
//! domain.

use std::collections::BTreeMap;
use std::path::Path;

use codepuppy_contracts::settings::{CodePuppySettings, EndpointOverridesV1, SettingsAuthority};
use codepuppy_models::{Snapshot as ModelsSnapshot, preferred_model_ref};
use codepuppy_platform::system::editors::EDITORS;
use codepuppy_settings::{
    CapabilityDocument, CapabilityEditError, DocumentState, DomainError as SettingsError, SettingsService,
    Snapshot as SettingsSnapshot,
};
use codepuppy_ui::host::KeyPlatform;
use codepuppy_ui::{I18nCatalog, Locale, Message, ShortcutReport, ThemeChoice};
use feature_settings::new_chat::{ModelOption, NewChatModel};
use feature_settings::{
    CapabilityDocumentStatus, CapabilityDocumentView, CapabilityProblemView, DocumentHealth, EditorChoice,
    EndpointKind, FeatureAction as SettingsAction, MemoryCandidateView, MemoryProjectionStatus, MemoryProjectionView,
    ProblemView, RowSave, SavedRuleView, SettingsSectionTab, SettingsTextField, ShortcutRecording, StartedView,
    VersionView, ViewProps as SettingsProps,
};

use super::status;
use crate::application::system::diagnosis::{EngineRestart, LogsExport};
use crate::application::{HostError, WindowMemory};
use crate::composition::SettingsPortsBox;

/// The notification sounds that ship with the desktop, in the order the page offers them. The
/// same ids and order as the current desktop's `SOUND_OPTIONS`
/// (`packages/app/src/shell/notifications/sound.ts`), so a stored choice keeps its meaning.
pub const BUILT_IN_SOUNDS: [&str; 45] = [
    "alert-01",
    "alert-02",
    "alert-03",
    "alert-04",
    "alert-05",
    "alert-06",
    "alert-07",
    "alert-08",
    "alert-09",
    "alert-10",
    "bip-bop-01",
    "bip-bop-02",
    "bip-bop-03",
    "bip-bop-04",
    "bip-bop-05",
    "bip-bop-06",
    "bip-bop-07",
    "bip-bop-08",
    "bip-bop-09",
    "bip-bop-10",
    "staplebops-01",
    "staplebops-02",
    "staplebops-03",
    "staplebops-04",
    "staplebops-05",
    "staplebops-06",
    "staplebops-07",
    "nope-01",
    "nope-02",
    "nope-03",
    "nope-04",
    "nope-05",
    "nope-06",
    "nope-07",
    "nope-08",
    "nope-09",
    "nope-10",
    "nope-11",
    "nope-12",
    "yup-01",
    "yup-02",
    "yup-03",
    "yup-04",
    "yup-05",
    "yup-06",
];

/// The settings serial queue of one channel data root.
pub type DesktopSettings = SettingsService<SettingsPortsBox>;

/// What a settings action did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsEffect {
    /// The domain accepted the request (`changed` is false when the value was already current).
    Committed { changed: bool },
    /// The document was read again. What is published says what came of it.
    Read,
    /// It was not made; the page shows the reason.
    Refused(HostError),
}

pub const fn health(state: DocumentState) -> DocumentHealth {
    match state {
        DocumentState::Unread => DocumentHealth::Unread,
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
            unavailable: choice.unavailable,
        })
        .collect()
}

/// What one window shows of the settings page besides the published snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowSettings {
    pub section: SettingsSectionTab,
    /// Why the window's last edit was refused.
    pub refused: Option<HostError>,
    /// What the window changed that is not stored, the oldest first: the rows show it already.
    pub unstored: Vec<SettingsAction>,
    /// How the last change of each row went.
    pub saves: BTreeMap<&'static str, RowSave>,
    /// The scheme picked in the window while the settings could not be read.
    pub unsaved_scheme: Option<ThemeChoice>,
    pub language: Locale,
    /// The editors of this computer.
    pub editors: Vec<EditorChoice>,
    pub can_try_sounds: bool,
    pub recording: Option<ShortcutRecording>,
    pub memory: MemoryProjectionView,
    pub capability: Option<CapabilityDocumentView>,
    /// What the user allowed for good where the window works.
    pub saved_rules: Vec<SavedRuleView>,
    /// Whether this system confines what the assistant runs.
    pub os_sandbox: bool,
    /// Whether what opens the stored credentials is in the keychain of the system, where a clear leaves it.
    pub keychain: bool,
    pub export: StartedView,
    pub restart: StartedView,
    pub problems: Vec<ProblemView>,
    pub clearing: bool,
    pub version: VersionView,
    /// What the window typed into text fields and has not applied.
    pub text_drafts: BTreeMap<SettingsTextField, String>,
    /// The input method's open composition and the field it is in.
    pub composing: Option<(SettingsTextField, String)>,
}

/// The capability document in `file` as one window shows it: `stored` as last read, and the window's own
/// `typed` text, which may be on its way to the disk.
pub fn capability_view(
    stored: &Result<CapabilityDocument, CapabilityEditError>,
    typed: Option<&String>,
    saving: bool,
    file: &Path,
) -> CapabilityDocumentView {
    let problem = |reason| Some(CapabilityProblemView { reason, file: file.display().to_string() });
    let stored = match stored {
        Ok(stored) => stored,
        Err(error) => {
            let (status, text) = (CapabilityDocumentStatus::Unavailable, String::new());
            return CapabilityDocumentView { status, text, problem: problem(status::capability_error(error)) };
        }
    };
    let text = typed.unwrap_or(&stored.text).clone();
    let status = if saving {
        CapabilityDocumentStatus::Saving
    } else if text == stored.text {
        CapabilityDocumentStatus::Stored
    } else {
        CapabilityDocumentStatus::Edited
    };
    // It is the text of this page that mends it.
    let problem = if stored.is_usable { None } else { problem(Message::SettingsCapabilityBroken) };
    CapabilityDocumentView { status, text, problem }
}

/// What the page says of the export of the logs; `downloads` is the folder the words have a name for.
pub fn export_view(export: &LogsExport, downloads: Option<&Path>, catalog: &I18nCatalog) -> StartedView {
    let outcome = match export {
        LogsExport::Idle | LogsExport::Exporting => None,
        LogsExport::Failed => Some(Message::LogsNotExported.into()),
        LogsExport::Done { place } => {
            let folder = place.parent().filter(|folder| Some(*folder) != downloads).and_then(Path::file_name);
            let folder = folder.map(|folder| folder.to_string_lossy().into_owned());
            let folder = folder.unwrap_or_else(|| catalog.text(Message::SettingsDownloads).to_owned());
            let name = place.file_name().unwrap_or_default().to_string_lossy();
            Some(format!("{}{name}", catalog.filled(Message::SettingsLogsSavedIn, &folder)).into())
        }
    };
    StartedView { is_running: *export == LogsExport::Exporting, outcome }
}

/// What the page says of the new start of the engine.
pub fn restart_view(restart: EngineRestart) -> StartedView {
    let outcome = match restart {
        EngineRestart::Idle | EngineRestart::Running => None,
        EngineRestart::Done => Some(Message::SettingsEngineRestarted.into()),
        EngineRestart::Failed => Some(Message::SettingsEngineNotRestarted.into()),
    };
    StartedView { is_running: restart == EngineRestart::Running, outcome }
}

/// What the page says of the window's last edit, which `refused` kept from being made. The document it asks
/// to repair may be whole again by now, repaired in another window: then it is one that changed.
pub fn last_error(refused: &HostError, health: DocumentHealth) -> Message {
    let needs_repair = matches!(refused, HostError::Settings(SettingsError::DocumentCorrupt));
    if needs_repair && health == DocumentHealth::Healthy {
        return Message::SettingsErrorRevisionConflict;
    }
    status::window_error(refused)
}

/// The model of new chats from the published snapshots. `models` is the resolution of the chat the window shows,
/// and `refused` why the window's last edit of the settings was not made.
pub fn new_chat_model(
    settings: &SettingsSnapshot,
    models: &ModelsSnapshot,
    refused: Option<&HostError>,
) -> NewChatModel {
    NewChatModel {
        saved: settings.ui.as_ref().map(|authority| authority.value.models.new_chat.clone()),
        options: new_chat_options(models),
        refused: refused.map(|refused| last_error(refused, health(settings.state))),
    }
}

/// `found`, and after them the one that is `chosen` and not there any more: a file is opened with what the system
/// has for it then.
fn editors(mut found: Vec<EditorChoice>, chosen: &str) -> Vec<EditorChoice> {
    let gone = EDITORS.iter().find(|(id, _)| *id == chosen && !found.iter().any(|editor| editor.id == chosen));
    found.extend(gone.map(|(id, name)| EditorChoice { id: (*id).to_owned(), name: (*name).to_owned(), icon: None }));
    found
}

/// Full page props from the published snapshot and the window's own state. While the settings are damaged the
/// rows show the defaults, which is what a change makes them anew from.
pub fn props(settings: &SettingsSnapshot, window: WindowSettings) -> SettingsProps {
    let health = health(settings.state);
    let stored = settings.ui.as_ref().map(|authority| authority.value.clone());
    let mut ui = stored.or_else(|| is_damaged(settings.state).then(CodePuppySettings::default));
    if let Some(ui) = &mut ui {
        for change in &window.unstored {
            change.edit_ui(ui);
        }
    }
    let editors = editors(window.editors, ui.as_ref().map_or("", |ui| &ui.general.open_files_with));
    let shortcuts = ShortcutReport::new(
        ui.as_ref().map(|ui| &ui.keybinds).unwrap_or(&CodePuppySettings::default().keybinds),
        KeyPlatform::current(),
    );
    SettingsProps {
        section: window.section,
        health,
        settings: ui,
        saves: window.saves,
        language: window.language,
        editors,
        endpoints: settings.endpoints.clone(),
        memory: window.memory,
        capability: window.capability,
        saved_rules: window.saved_rules,
        os_sandbox: window.os_sandbox,
        keychain: window.keychain,
        export: window.export,
        restart: window.restart,
        problems: window.problems,
        clearing: window.clearing,
        version: window.version,
        has_wsl: codepuppy_platform::host_target() == codepuppy_platform::HostTarget::Windows,
        last_error: window.refused.as_ref().map(|refused| last_error(refused, health)),
        unsaved_scheme: window.unsaved_scheme,
        sound_options: BUILT_IN_SOUNDS.iter().map(|sound| (*sound).to_owned()).collect(),
        can_try_sounds: window.can_try_sounds,
        shortcuts,
        recording: window.recording,
        text_drafts: window.text_drafts,
        composing: window.composing,
    }
}

/// The endpoint patch that turns `current` into the result of `action`: changed endpoints only,
/// a cleared pin as a blank value. `None` when the action does not edit endpoints.
fn endpoint_patch(current: &EndpointOverridesV1, action: &SettingsAction) -> Option<EndpointOverridesV1> {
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

/// Whether there is a document that nothing can be read from.
const fn is_damaged(state: DocumentState) -> bool {
    matches!(state, DocumentState::UiInvalid | DocumentState::Corrupt)
}

/// The defaults with the change of `action`, when that rebuilds a damaged document: a row that is changed does,
/// after a copy of what was there is kept. A scheme that is picked holds in its window instead.
fn rebuilt(action: &SettingsAction) -> Option<CodePuppySettings> {
    let mut anew = CodePuppySettings::default();
    (action.saving_row().is_some() && action.edit_ui(&mut anew)).then_some(anew)
}

/// Forwards a written settings action to the serial queue. `base` is the authority the window
/// showed: the expected revision and, when another window committed meanwhile, the rebase base.
/// Returns the effect and the authority the queue holds after an accepted request.
pub fn apply(
    service: &DesktopSettings,
    base: Option<&SettingsAuthority>,
    action: &SettingsAction,
) -> (SettingsEffect, Option<SettingsAuthority>) {
    match action {
        SettingsAction::Repair => committed(service.repair(None)),
        SettingsAction::Reload => {
            // One that cannot be read is published as that.
            service.reload().ok();
            (SettingsEffect::Read, None)
        }
        _ => {
            let published = service.shared_snapshot();
            if let Some(anew) = rebuilt(action).filter(|_| is_damaged(published.state)) {
                return committed(service.repair(Some(anew)));
            }
            // A window that showed the defaults of a document that is whole by now changes what is stored.
            let base = base.or(published.ui.as_ref());
            let Some(patch) = endpoint_patch(&published.endpoints.clone().unwrap_or_default(), action) else {
                return committed(service.edit_ui(base, |ui| reads_back(action) && action.edit_ui(ui)));
            };
            match service.patch_endpoints(&patch) {
                Ok(snapshot) => (SettingsEffect::Committed { changed: true }, snapshot.ui),
                Err(error) => (SettingsEffect::Refused(error.into()), None),
            }
        }
    }
}

/// Whether what `action` stores can be read back. The new-chat model is, with the models domain's
/// parser: a reference it cannot read is no edit.
fn reads_back(action: &SettingsAction) -> bool {
    match action {
        SettingsAction::SetNewChatModel(reference) => reference.is_empty() || preferred_model_ref(reference).is_some(),
        _ => true,
    }
}

fn committed(
    result: codepuppy_contracts::settings::SettingsWriteResult,
) -> (SettingsEffect, Option<SettingsAuthority>) {
    match result {
        Ok(success) => (SettingsEffect::Committed { changed: success.changed }, Some(success.authority)),
        Err(rejection) => (SettingsEffect::Refused(SettingsError::from(rejection).into()), None),
    }
}

/// The memory section of the settings page, as one window shows it.
pub fn memory_view(memory: &WindowMemory) -> MemoryProjectionView {
    let Some(base) = &memory.base else {
        let reason = memory.unread.as_ref().map_or(Message::SettingsMemoryUnavailable, status::window_error);
        return MemoryProjectionView {
            status: MemoryProjectionStatus::Unavailable(reason),
            text: String::new(),
            candidates: Vec::new(),
        };
    };
    let status = if memory.conflict {
        MemoryProjectionStatus::Conflict
    } else if memory.writing > 0 {
        MemoryProjectionStatus::Pending
    } else if let Some(refused) = memory.refused.error() {
        MemoryProjectionStatus::NotSaved(status::window_error(refused))
    } else {
        MemoryProjectionStatus::Synced
    };
    let candidates = base
        .candidates
        .iter()
        .map(|entry| MemoryCandidateView { id: entry.id.as_str().to_owned(), text: entry.text.clone() })
        .collect();
    MemoryProjectionView { status, text: memory.draft.clone().unwrap_or_else(|| base.text.clone()), candidates }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn an_endpoint_patch_names_only_what_changed_and_clears_with_a_blank() {
        let current = EndpointOverridesV1 { platform: Some(String::from("https://p.test")), ..Default::default() };
        let set = SettingsAction::SetEndpoint(EndpointKind::Account, Some(String::from("https://a.test")));
        assert_eq!(
            endpoint_patch(&current, &set),
            Some(EndpointOverridesV1 { account: Some(String::from("https://a.test")), ..Default::default() })
        );
        let reset = endpoint_patch(&current, &SettingsAction::ResetEndpoints).unwrap();
        assert_eq!(reset, EndpointOverridesV1 { platform: Some(String::new()), ..Default::default() });
        assert_eq!(endpoint_patch(&current, &SettingsAction::SetFontSize(14)), None);
    }

    /// Trying again never helps a damaged document, and it is no matter of this window alone who repairs it.
    #[test]
    fn a_damaged_document_is_to_be_repaired_until_it_is() {
        let damaged = HostError::Settings(SettingsError::DocumentCorrupt);
        for health in [DocumentHealth::UiInvalid, DocumentHealth::Corrupt] {
            assert_eq!(last_error(&damaged, health), Message::SettingsErrorNeedsRepair, "{health:?}");
        }
        assert_eq!(last_error(&damaged, DocumentHealth::Healthy), Message::SettingsErrorRevisionConflict);
    }
}
