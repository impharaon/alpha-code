//! Settings binding: projects the settings domain's published snapshot into the full settings
//! page and forwards page actions to the domain's serial queue. It merges, validates and commits
//! nothing itself; the section is the window's own choice and the memory text belongs to the memory
//! domain.

use std::collections::BTreeMap;
use std::path::Path;

use codepuppy_contracts::settings::CodePuppySettings;
use codepuppy_contracts::storage::StorageFailure;
use codepuppy_engine::ConfigDiagnostic;
use codepuppy_engine::configuration::InEffect;
use codepuppy_models::preferred_model_ref;
use codepuppy_platform::system::editors::EDITORS;
use codepuppy_platform::system::sound_player::SOUNDS;
use codepuppy_settings::storage::{StorageFound, StorageKind, StorageReview, StorageStep};
use codepuppy_settings::{
    CapabilityDocument, CapabilityDraft, CapabilityEditError, DocumentState, DomainError as SettingsError, NoEffect,
    SettingsService, ShownTo, Snapshot as SettingsSnapshot, TextStanding,
};
use codepuppy_ui::host::KeyPlatform;
use codepuppy_ui::{I18nCatalog, Locale, Message, ShortcutReport, ThemeChoice};
use codepuppy_workspace::{
    MemoryContextKey, MemoryFilter, MemoryItem, MemoryListing, MemoryPage, MemoryScope, MemoryState,
};
use feature_settings::allowed::{AllowedView, SitesView};
use feature_settings::tool_rules::ToolsView;
use feature_settings::{
    CapabilityDocumentStatus, CapabilityDocumentView, CapabilityProblemView, ClashView, ComponentView, DocumentHealth,
    EditorChoice, FeatureAction as SettingsAction, MemoryCounts, MemoryDraftView, MemoryListView, MemoryRowView,
    MemoryScopeView, MemoryView, ProblemView, RowSave, SettingsSectionTab, SettingsTextField, ShortcutRecording,
    StartedView, StorageView, VersionView, ViewProps as SettingsProps,
};

use super::status;
use super::wall_time::WallTime;
use crate::application::HostError;
use crate::application::system::diagnosis::{EngineRestart, LogsExport};
use crate::composition::SettingsPortsBox;

/// The notification sounds that ship with the desktop, in the order the page offers them. The
/// same ids and order as the current desktop's `SOUND_OPTIONS`
/// (`packages/app/src/shell/notifications/sound.ts`), so a stored choice keeps its meaning.
pub const BUILT_IN_SOUNDS: [&str; SOUNDS.len()] = {
    let mut ids = [""; SOUNDS.len()];
    let mut at = 0;
    while at < ids.len() {
        ids[at] = SOUNDS[at].0;
        at += 1;
    }
    ids
};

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
    pub memory: MemoryView,
    pub capability: Option<CapabilityDocumentView>,
    pub tools: ToolsView,
    /// What the user allowed for good where the window works.
    pub allowed: AllowedView,
    pub sites: Option<SitesView>,
    /// Whether this system confines what the assistant runs.
    pub os_sandbox: bool,
    pub export: StartedView,
    pub restart: StartedView,
    pub storage: Option<StorageView>,
    pub problems: Vec<ProblemView>,
    pub components: Option<Vec<ComponentView>>,
    pub version: VersionView,
    /// The input method's open composition and the field it is in.
    pub composing: Option<(SettingsTextField, String)>,
}

/// The capability document in `file` as one window shows it: `stored` as last read, and the window's own
/// `typed` text, which may be on its way to the disk or say something else in `clashes`. What is stored counts from
/// `in_effect` on.
pub fn capability_view(
    stored: &Result<CapabilityDocument, CapabilityEditError>,
    draft: Option<&CapabilityDraft>,
    saving: bool,
    file: &Path,
    in_effect: InEffect,
) -> CapabilityDocumentView {
    let problem = |reason| Some(CapabilityProblemView { reason, file: file.display().to_string() });
    let stored = match stored {
        Ok(stored) => stored,
        Err(error) => {
            let (status, text) = (CapabilityDocumentStatus::Unavailable, String::new());
            let problem = problem(status::capability_error(error));
            return CapabilityDocumentView { status, text, counts: None, problem, clashes: Vec::new() };
        }
    };
    let text = draft.map_or(stored.text.as_str(), CapabilityDraft::text).to_owned();
    let standing = stored.standing_of(draft, saving);
    let status = match standing {
        TextStanding::Stored => CapabilityDocumentStatus::Stored,
        TextStanding::Edited => CapabilityDocumentStatus::Edited,
        TextStanding::Saving => CapabilityDocumentStatus::Saving,
    };
    let counts = match in_effect {
        InEffect::Now => None,
        InEffect::OnceIdle => Some(Message::SettingsCapabilityCountsOnceIdle),
        InEffect::NextMessage => Some(Message::SettingsCapabilityCountsNextMessage),
        InEffect::NextStart => Some(Message::SettingsCapabilityCountsNextStart),
    };
    // Of a text that is not stored, or has no effect at all, that says nothing.
    let counts = counts.filter(|_| standing == TextStanding::Stored && stored.is_usable);
    // It is the text of this page that mends it.
    let problem = if stored.is_usable { None } else { problem(Message::SettingsCapabilityBroken) };
    // Taken back to what is stored, the text meets nothing.
    let clashes =
        draft.map_or(&[][..], CapabilityDraft::clashes).iter().filter(|_| standing == TextStanding::Edited).map(
            |place| ClashView { place: place.name.clone(), stored: place.stored.clone(), typed: place.typed.clone() },
        );
    CapabilityDocumentView { status, text, counts, problem, clashes: clashes.collect() }
}

/// Why the engine does not go by the capability document: one sentence, wherever that is told.
pub fn not_loaded(why: &NoEffect, catalog: &I18nCatalog) -> String {
    let why = match why {
        NoEffect::Broken => Message::ConfigurationMalformed,
        NoEffect::Unread(CapabilityEditError::NotText { .. }) => Message::ConfigurationNoText,
        NoEffect::Unread(CapabilityEditError::ReadFailed(StorageFailure::PermissionDenied)) => {
            Message::ConfigurationNoPermission
        }
        NoEffect::Unread(_) => Message::ConfigurationUnread,
    };
    catalog.filled(Message::ConfigurationNotLoaded, catalog.text(why))
}

/// What home says of a capability document that has an effect but for the parts that are `ignored`, each with what the
/// engine reads instead.
pub fn parts_ignored(ignored: &[ConfigDiagnostic], catalog: &I18nCatalog) -> Option<String> {
    let parts: Vec<String> = ignored.iter().map(|part| format!("{} → {}", part.legacy, part.replacement)).collect();
    let and = match catalog.locale() {
        Locale::ZhCn => "，",
        Locale::EnUs => ", ",
    };
    let is_whole = parts.is_empty();
    (!is_whole).then(|| catalog.filled(Message::ConfigurationPartsIgnored, &parts.join(and)))
}

/// What the page says of the export of the logs; `downloads` is the folder the words have a name for.
pub fn export_view(export: &LogsExport, downloads: Option<&Path>, catalog: &I18nCatalog) -> StartedView {
    let outcome = match export {
        LogsExport::Idle | LogsExport::Exporting => None,
        LogsExport::Failed { why } => Some((*why).into()),
        LogsExport::Done { place, left_out } => {
            let folder = place.parent().filter(|folder| Some(*folder) != downloads).and_then(Path::file_name);
            let folder = folder.map(|folder| folder.to_string_lossy().into_owned());
            let folder = folder.unwrap_or_else(|| catalog.text(Message::SettingsDownloads).to_owned());
            let name = place.file_name().unwrap_or_default().to_string_lossy();
            let mut said = format!("{}{name}", catalog.filled(Message::SettingsLogsSavedIn, &folder));
            if !left_out.is_empty() {
                let and = match catalog.locale() {
                    Locale::ZhCn => "、",
                    Locale::EnUs => ", ",
                };
                said += &catalog.filled(Message::SettingsLogsLeftOut, &left_out.join(and));
            }
            Some(said.into())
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

/// How much the application keeps on this computer, and what the last look at the contents of the extensions came to.
pub fn storage_view(review: &StorageReview, say: &I18nCatalog) -> StorageView {
    let name = |kind| match kind {
        StorageKind::Chats => Message::SettingsStorageChats,
        StorageKind::Extensions => Message::SettingsStorageExtensions,
        StorageKind::Cache => Message::SettingsStorageCache,
        StorageKind::Backups => Message::SettingsStorageBackups,
    };
    let many = |words, count: usize| say.filled(words, &count.to_string());
    let said = match (review.step(), review.found()) {
        (Some(StorageStep::Check), _) => say.text(Message::SettingsStorageChecking).to_owned(),
        (Some(StorageStep::Free), _) => say.text(Message::SettingsStorageFreeing).to_owned(),
        (None, None) => say.text(Message::SettingsStorageUnaffected).to_owned(),
        (None, Some(StorageFound::Changing)) => say.text(Message::SettingsStorageBusy).to_owned(),
        (None, Some(StorageFound::Unreadable)) => say.text(Message::SettingsStorageUnreadable).to_owned(),
        (None, Some(StorageFound::Unfinished)) => say.text(Message::SettingsStorageUnfinished).to_owned(),
        (None, Some(StorageFound::Counted { content, freed })) => {
            let left = many(Message::SettingsStorageLeft, content.unneeded);
            let first = match freed.filter(|freed| *freed > 0) {
                Some(freed) => many(Message::SettingsStorageFreed, freed),
                None => many(Message::SettingsStorageCanGo, content.unneeded),
            };
            let mut parts = vec![first, many(Message::SettingsStorageAll, content.all)];
            parts.extend((freed.is_some() && content.unneeded > 0).then_some(left));
            parts.push(say.text(Message::SettingsStorageUnaffected).to_owned());
            parts.join(" · ")
        }
    };
    StorageView {
        kinds: review.usage().map(|usage| usage.kinds().map(|(kind, bytes)| (name(kind), bytes)).collect()),
        said,
        is_checking: review.step() == Some(StorageStep::Check),
        is_freeing: review.step() == Some(StorageStep::Free),
        can_free: review.can_free(),
    }
}

/// What the page says of the window's last edit, which `refused` kept from being made, while the settings are in the
/// state `now`.
pub fn last_error(refused: &HostError, now: DocumentState) -> Message {
    match refused {
        HostError::Settings(refused) => status::window_error(&refused.while_it_is(now).into()),
        other => status::window_error(other),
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
/// rows show the defaults; only an explicit repair replaces the file.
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
        memory: window.memory,
        capability: window.capability,
        tools: window.tools,
        allowed: window.allowed,
        sites: window.sites,
        os_sandbox: window.os_sandbox,
        export: window.export,
        restart: window.restart,
        storage: window.storage,
        problems: window.problems,
        components: window.components,
        version: window.version,
        has_wsl: codepuppy_platform::host_target() == codepuppy_platform::HostTarget::Windows,
        last_error: window.refused.as_ref().map(|refused| last_error(refused, settings.state)),
        unsaved_scheme: window.unsaved_scheme,
        sound_options: BUILT_IN_SOUNDS.iter().map(|sound| (*sound).to_owned()).collect(),
        can_try_sounds: window.can_try_sounds,
        shortcuts,
        recording: window.recording,
        composing: window.composing,
    }
}

/// Whether there is a document that nothing can be read from.
const fn is_damaged(state: DocumentState) -> bool {
    matches!(state, DocumentState::UiInvalid | DocumentState::Corrupt)
}

/// Forwards a written settings action of the window to the serial queue, for the settings as `shown` there. What a
/// change does where nothing can be read from the document is for the service to decide, under its lock against the
/// file on disk.
pub fn apply(
    service: &DesktopSettings,
    shown: ShownTo<'_, SettingsPortsBox>,
    action: &SettingsAction,
) -> SettingsEffect {
    match action {
        SettingsAction::Repair => committed(shown.repair(None)),
        SettingsAction::Reload => {
            // One that cannot be read is published as that.
            service.reload().ok();
            SettingsEffect::Read
        }
        _ => committed(shown.edit_ui(|ui| action.edit_ui(ui))),
    }
}

/// Like [`apply`] for the model new chats start on: `provider/model`, or empty for the recommendation of the
/// platform. One the models domain cannot read back is no edit.
pub fn set_new_chat_model(shown: ShownTo<'_, SettingsPortsBox>, reference: &str) -> SettingsEffect {
    committed(shown.edit_ui(|ui| {
        let is_read_back = reference.is_empty() || preferred_model_ref(reference).is_some();
        if is_read_back {
            reference.clone_into(&mut ui.models.new_chat);
        }
        is_read_back
    }))
}

fn committed(result: codepuppy_contracts::settings::SettingsWriteResult) -> SettingsEffect {
    match result {
        Ok(success) => SettingsEffect::Committed { changed: success.changed },
        Err(rejection) => SettingsEffect::Refused(SettingsError::from(rejection).into()),
    }
}

/// Which chats use a memory, for a window that works in `project`.
pub fn memory_scope(scope: &MemoryScope, project: Option<&MemoryContextKey>) -> MemoryScopeView {
    match scope {
        MemoryScope::Project(key) if Some(key) == project => MemoryScopeView::Here,
        MemoryScope::Project(key) => MemoryScopeView::Project(key.name().to_owned()),
        MemoryScope::UserPrivate => MemoryScopeView::Everywhere,
        MemoryScope::Unassigned => MemoryScopeView::Nowhere,
    }
}

/// The memories as a window shows them that works in `project`.
pub fn memory_view(
    listing: Option<&Result<MemoryListing, HostError>>,
    page: &MemoryPage,
    project: Option<&MemoryContextKey>,
) -> MemoryView {
    let row = |item: &MemoryItem| {
        let offset = i16::try_from(item.utc_offset / 60).unwrap_or_default();
        let WallTime { month, day, .. } = WallTime::at(item.updated_at, offset);
        MemoryRowView {
            file: item.file.clone(),
            revision: item.revision.clone(),
            title: item.title.clone(),
            scope: memory_scope(&item.scope, project),
            day: format!("{month:02}-{day:02}"),
            waits: item.state == MemoryState::Candidate,
        }
    };
    let list = |listing: &MemoryListing| MemoryListView {
        rows: listing.shown(page.filter, project).into_iter().map(row).collect(),
        unread: listing.unread.iter().map(|(file, why)| (file.clone(), status::memory_unread(why))).collect(),
        waiting: listing.waiting(),
        counts: project.map(|project| MemoryCounts {
            all: listing.items.len(),
            of_project: listing.shown(MemoryFilter::Project, Some(project)).len(),
        }),
        is_of_project: page.filter == MemoryFilter::Project,
    };
    let draft = page.draft.as_ref().map(|draft| MemoryDraftView {
        is_new: draft.of.is_none(),
        title: draft.title.clone(),
        body: draft.body.clone(),
        scope: memory_scope(&draft.scope, project),
        scopes: draft.scopes(project).iter().map(|scope| memory_scope(scope, project)).collect(),
        is_saving: draft.is_saving(),
    });
    MemoryView { list: listing.map(|listing| listing.as_ref().map(list).map_err(status::window_error)), draft }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// Trying again never helps a damaged document, and it is no matter of this window alone who repairs it.
    #[test]
    fn a_damaged_document_is_to_be_repaired_until_it_is() {
        let damaged = HostError::Settings(SettingsError::DocumentCorrupt);
        for state in [DocumentState::UiInvalid, DocumentState::Corrupt] {
            assert_eq!(last_error(&damaged, state), Message::SettingsErrorNeedsRepair, "{state:?}");
        }
        assert_eq!(last_error(&damaged, DocumentState::Valid), Message::SettingsErrorRevisionConflict);
    }

    /// Home and the page of the extensions both say this.
    #[test]
    fn why_the_configuration_has_no_effect_is_told_with_what_helps() {
        let catalog = I18nCatalog::new(Locale::ZhCn);
        let unread = |failure| NoEffect::Unread(CapabilityEditError::ReadFailed(failure));
        for (why, reason) in [
            (NoEffect::Broken, "格式有误"),
            (unread(StorageFailure::PermissionDenied), "没有读取权限"),
            (unread(StorageFailure::Other), "文件读不出来"),
        ] {
            assert_eq!(not_loaded(&why, &catalog), format!("引擎无法加载此配置（{reason}）"));
        }
    }
}
