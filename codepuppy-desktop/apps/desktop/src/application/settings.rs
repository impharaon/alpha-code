//! Settings use cases: settings writes, the memory editor, the capability document and app-shell state.
//! A clear that is pressed for on the settings page is its own use case ([`super::data_clear`]).
//!
//! What is of the settings alone is on [`Own`] and [`SettingsScope`]. The host's part is where another use case is in it:
//! the page has a line or a list of nearly every one of them ([`HostCore::settings_props`], [`HostCore::open_section`]),
//! the models start on what was stored ([`HostCore::absorb`]), and the memory follows no file while a clear runs
//! ([`HostCore::follow_memory`]).

use std::time::Instant;

use codepuppy_contracts::settings::SettingsWriteError;
use codepuppy_settings::storage::StorageStep;
use codepuppy_settings::{CapabilityDocument, CapabilityDraft, CapabilityEditError, Written};
use codepuppy_ui::I18nCatalog;
use codepuppy_workspace::{MemoryError, MemoryProjection};
use feature_settings::{ComponentView, EditorChoice};

use super::memory_worker::{
    MemoryBatch, MemoryDone, MemoryJob, MemoryPurpose, MemoryRequest, MemorySyncOutcome, MemoryWorker,
};
use super::settings_writer::{DesktopCapabilities, SettingsEdit, SettingsWriter, WriteDone, WriteJob};
use super::*;
use crate::bindings::build_identity::version_view;
use crate::bindings::components;
use crate::bindings::settings::SettingsEffect as WriteEffect;
use crate::composition::local::MemoryContext;
use crate::runtime::LastRefusal;

mod editors;
mod language;
mod rows;
mod shortcuts;
mod sounds;

pub(super) use self::language::picked_language;
use self::rows::RowEdits;
use self::shortcuts::Recorder;

/// The settings of the data root, the memory and the app-shell state.
pub(super) struct SettingsScope {
    store: Arc<DesktopSettings>,
    /// Settings actions run on this lane, off the frame and input path.
    writer: SettingsWriter,
    app_state: AppStateFileStore,
    /// Memory reads and writes run on this lane, off the frame and input path.
    memory: MemoryWorker,
    memory_scope: MemoryScope,
    /// The language of the windows while none is picked: that of the system.
    system_language: Locale,
    /// What was picked was read, or is picked since.
    is_language_known: bool,
    /// The one a clear took, while it is not certain that it removes anything.
    left_language: Option<Locale>,
    /// The editors of this computer, as they were found last.
    editors: Vec<EditorChoice>,
    /// Highest `MemoryContext` refresh sequence number applied so far; older outcomes are ignored.
    memory_context_seq: u64,
    /// Why running engines have not yet heard the latest memory settings (`memory-context/` refresh failed).
    memory_context_error: Option<HostError>,
    /// What a test has happen right behind each read of the settings.
    #[cfg(test)]
    after_read: std::cell::RefCell<Option<Box<dyn FnMut()>>>,
}

/// What a window keeps of the settings page.
#[derive(Default)]
pub(crate) struct SettingsWindow {
    section: SettingsSectionTab,
    memory: WindowMemory,
    /// The edit that picks a scheme in this window and ends its switch once saved: its number and the
    /// scheme.
    scheme_edit: Option<(u64, ThemeChoice)>,
    /// The scheme picked in this window while the settings could not be read. It holds, for this window
    /// only, as long as they cannot.
    unsaved_scheme: Option<ThemeChoice>,
    /// What the window typed over the capability document, from the first letter until it is saved.
    capability: Option<CapabilityDraft>,
    /// The input method's open composition in a text field.
    composing: Option<(SettingsTextField, String)>,
    /// Why the window's last edit was refused, until a later edit commits. A row that says so itself is none of
    /// it.
    refused: LastRefusal<HostError>,
    rows: RowEdits,
    recorder: Option<Recorder>,
}

impl WindowPart for SettingsWindow {
    /// The page stays at its section, and an edit that is on its way still ends the switch of the scheme.
    fn forget(&mut self) -> Self {
        let (section, scheme_edit) = (self.section, self.scheme_edit);
        std::mem::replace(self, Self { section, scheme_edit, ..Self::default() })
    }

    fn take_back(&mut self, left: Self, _: bool) {
        if self.memory.draft.is_none() && self.memory.writing == 0 {
            self.memory = left.memory;
        }
        self.unsaved_scheme = self.unsaved_scheme.or(left.unsaved_scheme);
        self.capability = self.capability.take().or(left.capability);
        if self.refused.error().is_none() {
            self.refused = left.refused;
        }
        if self.rows.is_empty() {
            self.rows = left.rows;
        }
    }
}

impl SettingsWindow {
    pub(crate) const fn section(&self) -> SettingsSectionTab {
        self.section
    }

    /// The key of the field something is composed in.
    pub(crate) fn composed_at(&self) -> Option<&'static str> {
        self.composing.as_ref().map(|(field, _)| field.key())
    }

    pub(crate) const fn unsaved_scheme(&self) -> Option<ThemeChoice> {
        self.unsaved_scheme
    }

    /// What the window says of its last edit when that was not made; `settings` as they are now.
    pub(super) fn refusal(&self, settings: &SettingsSnapshot) -> Option<Message> {
        self.refused.error().map(|refused| settings_binding::last_error(refused, settings.state))
    }
}

/// What one window shows of the memory projection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowMemory {
    /// The projection the window's draft is based on; `None` while it cannot be read.
    pub base: Option<MemoryProjection>,
    /// Why it cannot be.
    pub unread: Option<HostError>,
    /// The window's unsaved text; `None` shows the base text.
    pub draft: Option<String>,
    /// The memory changed elsewhere while the window held a draft (or a save was refused for it).
    pub conflict: bool,
    /// The window's own writes still with the memory worker.
    pub writing: usize,
    /// The last write of this window refused for a reason other than a conflict.
    pub refused: LastRefusal<HostError>,
}

impl WindowMemory {
    /// Adopts a fresh read: a window without a draft simply shows it; a window with a draft keeps
    /// its text and is told the memory changed underneath it.
    pub fn observe(&mut self, current: Result<MemoryProjection, HostError>) {
        match current {
            Ok(projection) => {
                let moved = self.base.as_ref().is_some_and(|base| base.revision != projection.revision);
                if self.draft.is_some() && moved {
                    self.conflict = true;
                } else if self.draft.is_none() {
                    self.base = Some(projection);
                    self.conflict = false;
                }
            }
            Err(HostError::Memory(MemoryError::RevisionConflict { current })) => {
                self.conflict = true;
                if self.draft.is_none() {
                    self.base = Some(*current);
                }
            }
            Err(unread) => {
                if self.draft.is_none() {
                    self.base = None;
                    self.unread = Some(unread);
                }
            }
        }
    }

    /// Throws the draft away and shows `current`.
    pub fn reload(&mut self, current: Result<MemoryProjection, HostError>) {
        self.draft = None;
        self.conflict = false;
        self.refused.clear();
        (self.base, self.unread) = match current {
            Ok(projection) => (Some(projection), None),
            Err(unread) => (None, Some(unread)),
        };
    }

    /// The result of this window's own write `seq`. A text typed while the write was in flight stays.
    pub fn written(&mut self, seq: u64, saved_text: Option<&str>, result: Result<MemoryProjection, HostError>) {
        self.writing = self.writing.saturating_sub(1);
        match result {
            Ok(projection) => {
                if self.draft.as_deref() == saved_text {
                    self.draft = None;
                }
                self.base = Some(projection);
                self.conflict = false;
                self.refused.committed(seq);
            }
            Err(conflict @ HostError::Memory(MemoryError::RevisionConflict { .. })) => self.observe(Err(conflict)),
            Err(error) => self.refused.refused(seq, error),
        }
    }
}

/// What the settings do for others, and for their own receipts.
pub(super) enum SettingsEffect {
    /// Read the capability document again.
    ReadCapability,
    /// It was read behind a change of it.
    CapabilityRead(Result<CapabilityDocument, CapabilityEditError>),
}

impl SettingsScope {
    pub(super) fn start(
        store: Arc<DesktopSettings>,
        app_state: AppStateFileStore,
        memory: Arc<DesktopMemory>,
        (system_language, is_language_known): (Locale, bool),
        diagnostics: &RuntimeDiagnostics,
        writes: &Arc<WriteGate>,
    ) -> Self {
        let writer = SettingsWriter::start(Arc::clone(&store), Arc::clone(writes));
        let memory = MemoryWorker::start(memory, Arc::clone(writes));
        diagnostics.watch_lane("settings", writer.gauge());
        diagnostics.watch_lane("memory", memory.gauge());
        Self {
            store,
            writer,
            app_state,
            memory,
            memory_scope: MemoryScope::UserPrivate,
            system_language,
            is_language_known,
            left_language: None,
            editors: Vec::new(),
            memory_context_seq: 0,
            memory_context_error: None,
            #[cfg(test)]
            after_read: std::cell::RefCell::default(),
        }
    }

    pub(super) fn store(&self) -> Arc<DesktopSettings> {
        Arc::clone(&self.store)
    }

    pub(super) fn snapshot(&self) -> SettingsSnapshot {
        self.store.snapshot()
    }

    pub(super) fn shared_snapshot(&self) -> Arc<SettingsSnapshot> {
        let read = self.store.shared_snapshot();
        #[cfg(test)]
        if let Some(after) = self.after_read.borrow_mut().as_mut() {
            after();
        }
        read
    }

    /// Has `after` happen right behind each read of the settings.
    #[cfg(test)]
    pub(super) fn after_each_read(&self, after: impl FnMut() + 'static) {
        *self.after_read.borrow_mut() = Some(Box::new(after));
    }

    /// What is remembered, as it is stored.
    pub(super) fn memory(&self) -> Arc<DesktopMemory> {
        self.memory.service()
    }

    /// The writes and memory jobs whose end nobody took back.
    pub(super) fn pending(&self) -> usize {
        self.writer.pending() + self.memory.pending()
    }

    /// Accepts nothing more; what was accepted is still written.
    pub(super) fn close(&mut self) {
        self.writer.close();
        self.memory.close();
    }

    pub(super) fn stop_until(&mut self, deadline: Instant) {
        self.writer.stop_until(deadline);
        self.memory.stop_until(deadline);
    }

    /// Why what is stored as the capability document, as last read, has no effect, or not all of it.
    pub(super) fn configuration_fault(&self, catalog: &I18nCatalog) -> Option<String> {
        self.writer.capability.fault(catalog)
    }

    /// The connectors and agents the user has in the capability document, as the engines go by it.
    pub(super) const fn written(&self) -> &Written {
        self.writer.capability.written()
    }

    /// What edits it, once there is one to edit.
    pub(super) fn capabilities(&self) -> Option<Arc<DesktopCapabilities>> {
        self.writer.capability.service()
    }

    /// Reads the capability document, once there is one to edit.
    fn read_capability(&self) -> Option<Job<Self>> {
        let service = self.writer.capability.service()?;
        let read = move || -> Settle<Self> {
            let found = service.read_document();
            Box::new(move |own, _, effects| {
                own.capability_read(found, effects);
                None
            })
        };
        Some(Job::on(LaneName::Host, read).within(&[]))
    }
}

impl Own<'_, SettingsScope> {
    /// `window` typed `text` over the capability document, which nobody can before it was read.
    pub(super) fn type_capability(&mut self, window: WindowId, text: String) {
        let shown = self.writer.capability.stored().ok().map(str::to_owned);
        if let Some(part) = self.window(window) {
            match (&mut part.capability, shown) {
                (Some(draft), _) => draft.type_on(text),
                (draft @ None, Some(shown)) => *draft = Some(CapabilityDraft::over(shown, text)),
                (None, None) => {}
            }
        }
        self.redraw(window);
    }

    /// The input method has `composing` open in a field of the settings page of `window`.
    pub(super) fn compose_setting(&mut self, window: WindowId, composing: Option<(SettingsTextField, String)>) {
        if let Some(part) = self.window(window) {
            part.composing = composing;
        }
        self.redraw(window);
    }

    /// Takes what `window` composes in a field of the settings, unless that is the field `now` typed in.
    pub(super) fn leave_setting(
        &mut self,
        window: WindowId,
        now: Option<SettingsTextField>,
    ) -> Option<(SettingsTextField, String)> {
        let left = self.window(window)?.composing.take_if(|(field, _)| now != Some(*field))?;
        self.redraw(window);
        Some(left)
    }

    /// Switches `window` to the other of light and dark for now. A scheme picked here before and still on
    /// its way to the disk does not end this later switch.
    pub(super) fn switch_scheme(&mut self, window: WindowId) -> Result<(), HostError> {
        let saved = self.shared_snapshot().ui.as_ref().map(|ui| ui.value.appearance.color_scheme);
        self.window(window).ok_or(HostError::UnknownWindow)?.scheme_edit = None;
        self.turn_scheme(window, saved);
        self.redraw(window);
        Ok(())
    }

    /// `opened` has the scheme that could not be saved in `window` too.
    pub(super) fn keep_unsaved_scheme(&mut self, window: WindowId, opened: WindowId) {
        let unsaved = self.window(window).and_then(|part| part.unsaved_scheme);
        if let Some(part) = self.window(opened) {
            part.unsaved_scheme = unsaved;
        }
    }

    /// `edit` as `window` makes it: of what it showed. One that showed none yet edits the current value.
    fn edit_of(&self, window: WindowId, edit: SettingsEdit) -> Result<WriteJob, HostError> {
        self.is_open(window).then_some(()).ok_or(HostError::UnknownWindow)?;
        let shown = self.presented(window).and_then(|presented| presented.settings.clone());
        let base = shown.or_else(|| self.shared_snapshot().ui.clone());
        Ok(WriteJob { window, base, edit })
    }

    /// Takes over the memory jobs that ended, in the windows they are for. Results of another scope are not
    /// this host's and are dropped.
    fn memory_ended(&mut self, ready: Vec<MemoryDone>) {
        for MemoryDone { purpose, seq, scope, saved_text, result } in ready {
            if scope != self.memory_scope {
                continue;
            }
            match purpose {
                MemoryPurpose::Observe(only) => {
                    for window in self.windows() {
                        if only.is_none_or(|only| only == window)
                            && let Some(part) = self.window(window)
                        {
                            part.memory.observe(result.clone());
                        }
                    }
                }
                MemoryPurpose::Reload(window) => {
                    if let Some(part) = self.window(window) {
                        part.memory.reload(result);
                    }
                }
                MemoryPurpose::Write(window) => {
                    // Every other window adopts what the write left, whatever the outcome.
                    let stored = match &result {
                        Ok(projection) => Some(projection.clone()),
                        Err(HostError::Memory(MemoryError::RevisionConflict { current })) => Some((**current).clone()),
                        Err(_) => None,
                    };
                    for other in self.windows() {
                        let Some(part) = self.window(other) else { continue };
                        if other == window {
                            part.memory.written(seq, saved_text.as_deref(), result.clone());
                        } else if let Some(stored) = &stored {
                            part.memory.observe(Ok(stored.clone()));
                        }
                    }
                }
            }
        }
    }

    /// Records the latest `memory-context/` refresh outcome if its sequence is newest, and redraws
    /// every window if the status changed.
    fn apply_memory_sync(&mut self, sync: MemorySyncOutcome) -> bool {
        if sync.seq < self.memory_context_seq {
            return false;
        }
        self.memory_context_seq = sync.seq;
        let next = sync.result.err();
        if self.memory_context_error == next {
            return false;
        }
        self.memory_context_error = next;
        for other in self.windows() {
            self.redraw(other);
        }
        true
    }

    /// Takes over the settings writes that ended, in the windows that asked for them. `published` is what they led
    /// to.
    fn writes_ended(&mut self, ready: Vec<WriteDone>, published: &SettingsSnapshot, now: MonotonicInstant) {
        for WriteDone { window, seq, row, effect, memory_sync } in ready {
            if let Some(sync) = memory_sync {
                self.apply_memory_sync(sync);
            }
            if effect != WriteEffect::Read {
                self.redraw(window);
            }
            let Some(part) = self.window(window) else { continue };
            if let Some(row) = row {
                let refused = match &effect {
                    WriteEffect::Refused(reason) => Some(reason.clone()),
                    WriteEffect::Committed { .. } | WriteEffect::Read => None,
                };
                let is_refused = refused.is_some();
                part.rows.settle(row, seq, refused, now);
                if is_refused {
                    continue;
                }
            }
            // The edit that picked the scheme, if this was it.
            let picked = part.scheme_edit.take_if(|(edit, _)| *edit == seq).map(|(_, picked)| picked);
            let mut is_saved = false;
            match effect {
                WriteEffect::Committed { .. } => {
                    // An older edit landing after a newer one was refused does not answer for it.
                    part.refused.committed(seq);
                    is_saved = picked.is_some();
                    // The window now shows its own commit; its next edit is based on it.
                    self.settings_shown(window, &published.ui);
                }
                // What is published says how that went.
                WriteEffect::Read => {}
                // The page says it beside the control, once: the scheme holds for this window, unsaved.
                WriteEffect::Refused(_) if published.ui.is_none() && picked.is_some() => {
                    part.unsaved_scheme = picked;
                }
                WriteEffect::Refused(reason) => {
                    part.scheme_edit = picked.map(|picked| (seq, picked));
                    part.refused.refused(seq, reason);
                    continue;
                }
            }
            if is_saved {
                // One that was not saved is over for every window: they all follow this one.
                for other in self.windows() {
                    if self.window(other).is_some_and(|part| part.unsaved_scheme.take().is_some()) {
                        self.redraw(other);
                    }
                }
            }
            if picked.is_some() {
                // The window follows the settings from now on, or its own unsaved pick.
                self.follow_scheme(window);
            }
        }
    }

    /// The rows that said long enough that their change is stored are quiet again.
    fn settle_rows(&mut self, now: MonotonicInstant) {
        for window in self.windows() {
            if self.window(window).is_some_and(|part| part.rows.expire(now)) {
                self.redraw(window);
            }
        }
    }

    /// Stores `text` as the capability document, on behalf of `window`. The window keeps its text until
    /// the save lands; a refused one stays as typed and the page says why.
    fn save_capability(&mut self, window: WindowId, text: String) -> Result<Job<SettingsScope>, HostError> {
        let unread = HostError::Settings(SettingsError::Write(SettingsWriteError::ReadFailed));
        let desk = &self.writer.capability;
        if desk.is_saving(window) {
            // One text at a time: the window keeps what it typed since and saves it after.
            return Err(TaskSubmitError::QueueFull.into());
        }
        let Some(service) = desk.service() else { return Err(unread) };
        desk.stored()?;
        self.type_capability(window, text);
        let part = self.window(window).ok_or(HostError::UnknownWindow)?;
        let (base, text) = part.capability.as_mut().ok_or(unread)?.hand_over();
        self.writer.capability.begin_save(window, text.clone());
        let seq = self.writer.number_edit();
        let save = move || -> Settle<SettingsScope> {
            let saved = service.replace(&base, &text).map(|_| ());
            let found = service.read_document();
            Box::new(move |own, _, effects| {
                own.capability_saved(window, seq, text, saved);
                own.capability_read(found, effects);
                None
            })
        };
        // Whether it landed is not known when the worker ended first: the document is read again.
        Ok(Job::on(LaneName::Host, save).asked_in(window).within(&[]).if_lost(move |own, _, effects| {
            own.writer.capability.save_ended(window);
            effects.look_again(SettingsEffect::ReadCapability);
        }))
    }

    /// The capability document as it was read now, by which the engines that run are to work when they can.
    fn capability_read(&mut self, found: Result<CapabilityDocument, CapabilityEditError>, effects: &mut Effects) {
        if let Some(usable) = found.as_ref().ok().filter(|document| document.is_usable) {
            effects.look_again(ExtensionsEffect::FollowConfiguration(usable.written.connectors_on()));
        }
        self.writer.capability.read(found);
    }

    /// Takes over the end of the save `seq` of the capability document that `window` asked for with `text`.
    fn capability_saved(&mut self, window: WindowId, seq: u64, text: String, saved: Result<(), CapabilityEditError>) {
        self.writer.capability.save_ended(window);
        let Some(part) = self.window(window) else { return };
        part.capability = part.capability.take().and_then(|draft| draft.after(text, &saved));
        match saved {
            Ok(()) => part.refused.committed(seq),
            Err(error) => part.refused.refused(seq, error.into()),
        }
    }
}

impl HostCore {
    pub(super) fn settings_effect(&mut self, effect: SettingsEffect) -> Result<(), HostError> {
        match effect {
            SettingsEffect::ReadCapability => self.observe_capability(),
            SettingsEffect::CapabilityRead(found) => {
                return self.with_own::<SettingsScope, _>(|own, effects| own.capability_read(found, effects)).1;
            }
        }
        Ok(())
    }

    pub(super) fn settings_props(
        &self,
        window: WindowId,
        state: &WindowState,
        settings: &SettingsSnapshot,
    ) -> feature_settings::ViewProps {
        let part = state.parts.settings();
        let is_tools = part.section == SettingsSectionTab::Tools;
        let tools = is_tools.then(|| self.tools_view(state));
        let allowed = tools.as_ref().map(|tools| self.allowed_view(state, tools.is_everywhere)).unwrap_or_default();
        let sites = if is_tools { self.sites_view(state) } else { None };
        let (diagnosis, catalog) = (self.system.diagnosis(), I18nCatalog::new(state.summary.locale));
        let mut saves = part.rows.saves(settings.state);
        if let Some(reason) = &self.settings.memory_context_error {
            let error = Some(settings_binding::last_error(reason, settings.state));
            for key in [feature_settings::MEMORY_INJECT_KEY, feature_settings::MEMORY_LIMIT_KEY] {
                if saves.get(key).is_none_or(|save| save.status != codepuppy_ui::components::SaveStatus::Saving) {
                    saves.insert(
                        key,
                        feature_settings::RowSave { status: codepuppy_ui::components::SaveStatus::Error, error },
                    );
                }
            }
        }
        let own = WindowSettings {
            section: part.section,
            refused: part.refused.error().cloned(),
            unstored: part.rows.unstored(),
            saves,
            unsaved_scheme: part.unsaved_scheme,
            language: state.summary.locale,
            editors: self.settings.editors.clone(),
            can_try_sounds: self.system.sounds().is_some(),
            recording: part.recorder.as_ref().map(|recorder| recorder.shown.clone()),
            memory: settings_binding::memory_view(&part.memory),
            capability: self
                .settings
                .writer
                .capability
                .view(part.capability.as_ref(), self.extensions.view().configuration),
            tools: tools.unwrap_or_default(),
            allowed,
            sites,
            os_sandbox: codepuppy_platform::host_target() == codepuppy_platform::HostTarget::MacOs,
            export: settings_binding::export_view(diagnosis.export(), diagnosis.downloads(), &catalog),
            restart: settings_binding::restart_view(diagnosis.restart()),
            storage: self.system.storage().review().map(|review| settings_binding::storage_view(&review, &catalog)),
            problems: self.problem_views(state),
            components: self.component_views(window, &catalog),
            version: version_view(&catalog, state.parts.account().has_copied()),
            composing: part.composing.clone(),
        };
        settings_binding::props(settings, own)
    }

    /// What of 运行环境 the user of `window` can have installed, once it is known what of all of it is here.
    fn component_views(&self, window: WindowId, say: &I18nCatalog) -> Option<Vec<ComponentView>> {
        let mut views = self.runtimes.views(window, say)?;
        views.push(components::command_line_view(self.system.command_line(), say)?);
        Some(views)
    }

    /// Hands an edit of `window` to the writer, which gives it a number. The window shows what became of it once
    /// the host has absorbed that.
    fn write_setting(&mut self, window: WindowId, edit: SettingsEdit) -> Result<u64, HostError> {
        let job = self.own::<SettingsScope>().edit_of(window, edit)?;
        self.kernel.count_work();
        Ok(self.settings.writer.submit(job))
    }

    /// The model new chats start on is `reference` from now on; empty: the one the platform recommends.
    pub(super) fn set_new_chat_model(&mut self, window: WindowId, reference: String) -> Result<(), HostError> {
        self.write_setting(window, SettingsEdit::NewChatModel(reference))?;
        let ready = self.settings.writer.drain();
        self.absorb(ready);
        Ok(())
    }

    /// The text of `field` in the settings of `window`, when the field takes typing now.
    pub(super) fn setting_text(&self, window: WindowId, field: SettingsTextField) -> Option<String> {
        let settings = self.settings.shared_snapshot();
        let props = self.settings_props(window, self.windows.get(&window)?, &settings);
        props.editable(field).then(|| props.field_text(field))?
    }

    /// The settings page of `window` is at `section`, which shows what it reads as that is now.
    pub(super) fn open_section(&mut self, window: WindowId, section: SettingsSectionTab) {
        if let Some(part) = self.own::<SettingsScope>().window(window) {
            part.section = section;
        }
        match section {
            SettingsSectionTab::Memory => {
                self.observe_memory(Some(window));
                // Where a lane takes nothing now, the next visit asks again.
                self.review_storage(StorageStep::Check).ok();
            }
            SettingsSectionTab::Tools => {
                self.observe_capability();
                self.open_saved_rules(window);
                self.open_tool_rules(window);
                self.follow_sites();
            }
            section => self.look_for(section),
        }
    }

    /// Looks what of this computer `section` shows is there now.
    fn look_for(&mut self, section: SettingsSectionTab) {
        match section {
            SettingsSectionTab::General => self.look_for_editors(),
            SettingsSectionTab::Runtimes => {
                // Where a lane takes nothing now, the next visit asks again.
                self.look_at_runtimes().ok();
                self.look_at_command_line().ok();
            }
            _ => {}
        }
    }

    /// The user is back in the application, in `window`: what they wrote with another one into the files of the settings
    /// counts from here on.
    pub(super) fn look_at_own_files(&mut self, window: WindowId) {
        self.settings.writer.read_again(window);
        self.observe_capability();
        self.look_at_endpoints();
    }

    /// `window` went to the settings page: it shows what is there now, and of what is looked up for its section.
    pub(super) fn settings_page_opened(&mut self, window: WindowId) {
        if let Some(error) = self.data_clear.take_unshown_error() {
            self.windows.tell(window, error);
        }
        self.settings.writer.read_again(window);
        if let Some(section) = self.windows.get(&window).map(|state| state.parts.settings().section) {
            self.look_for(section);
        }
    }

    // ── the writer and the memory ────────────────────────────────────────────────────────────

    /// Queues a memory job of this host's scope.
    fn submit_memory(&mut self, purpose: MemoryPurpose, request: MemoryRequest) {
        let job = MemoryJob { purpose, scope: self.settings.memory_scope.clone(), request };
        self.kernel.count_work();
        self.settings.memory.submit(job);
    }

    /// Applies finished memory jobs and background `memory-context/` refresh outcomes to every window.
    fn absorb_memory(&mut self, batch: MemoryBatch) -> bool {
        if batch.jobs.is_empty() && batch.context_sync.is_none() {
            return false;
        }
        let had_jobs = !batch.jobs.is_empty();
        let mut own = self.own::<SettingsScope>();
        if had_jobs {
            own.memory_ended(batch.jobs);
        }
        let sync_changed = batch.context_sync.is_some_and(|sync| own.apply_memory_sync(sync));
        if had_jobs {
            self.kernel.redraw();
        }
        had_jobs || sync_changed
    }

    /// Applies finished settings writes to the windows that asked for them. What the settings are by then is no news
    /// of theirs: every window is drawn again that showed others ([`DesktopHost::is_stale`]), whoever wrote them.
    fn absorb(&mut self, ready: Vec<WriteDone>) -> bool {
        if ready.is_empty() {
            return false;
        }
        let (published, now) = (self.settings.shared_snapshot(), self.kernel.clock.monotonic());
        self.own::<SettingsScope>().writes_ended(ready, &published, now);
        true
    }

    /// Asks for a fresh read of the memory for every window (or only `only`); the windows take it
    /// when it arrives.
    pub(super) fn observe_memory(&mut self, only: Option<WindowId>) {
        self.submit_memory(MemoryPurpose::Observe(only), MemoryRequest::Read);
    }

    /// What engines read of the memory follows the settings, the open projects and the files.
    fn follow_memory(&mut self) {
        if self.may_begin().is_ok() {
            self.settings.memory.follow();
        }
    }

    /// Takes back the settings writes and memory jobs that ended, without waiting. Returns whether any did.
    pub(super) fn absorb_settings(&mut self) -> bool {
        let writes = self.settings.writer.drain();
        let written = self.absorb(writes);
        let now = self.kernel.clock.monotonic();
        self.own::<SettingsScope>().settle_rows(now);
        self.follow_memory();
        let jobs = self.settings.memory.drain();
        self.absorb_memory(jobs) | written
    }

    /// [`Self::absorb_settings`], waiting for all of them until `deadline`.
    pub(super) fn finish_settings_until(&mut self, deadline: Instant) {
        let writes = self.settings.writer.finish_until(deadline);
        self.absorb(writes);
        let jobs = self.settings.memory.finish_until(deadline);
        self.absorb_memory(jobs);
    }

    /// Ends what the stopped writers have left, counted in `left`.
    pub(super) fn end_settings(&mut self, left: &mut LeftWork) {
        let writes = self.settings.writer.end(left);
        self.absorb(writes);
        let jobs = self.settings.memory.end(left);
        self.absorb_memory(jobs);
    }

    /// The data root was emptied: every window reads the memory and the capability document again.
    pub(super) fn settings_cleared(&mut self) {
        self.settings.memory_context_seq = 0;
        self.settings.memory_context_error = None;
        self.observe_memory(None);
        self.settings.writer.capability.reset();
        self.observe_capability();
    }

    // ── the capability document ──────────────────────────────────────────────────────────────

    /// Reads the capability document in the background; every window takes it when it arrives. A lane
    /// that is full leaves what is shown, and opening the section again asks again.
    pub(super) fn observe_capability(&mut self) {
        if let Some(read) = self.settings.read_capability() {
            self.submit(read).ok();
        }
    }

    /// Reads what home has to say of the capability document, which may be mended by now, while `window` is there.
    pub(super) fn observe_home(&mut self, window: WindowId) {
        let is_home = self.windows.get(&window).is_some_and(|state| {
            state.summary.surface == Surface::Conversation
                && state.chat.as_ref().is_none_or(|chat| chat.session.is_none())
        });
        if is_home {
            self.observe_capability();
        }
    }

    /// Opens the file of the capability document with the user's editor, for them to mend it.
    pub(super) fn open_configuration(&mut self, window: WindowId) -> Result<(), HostError> {
        let Some(service) = self.settings.writer.capability.service() else { return Ok(()) };
        self.open_own_file(window, service.ports().path().to_owned())
    }

    /// Stores `text` as the capability document, on behalf of `window`.
    fn save_capability(&mut self, window: WindowId, text: String) -> Result<(), HostError> {
        let save = self.own::<SettingsScope>().save_capability(window, text)?;
        let queued = self.submit(save);
        if queued.is_err() {
            self.settings.writer.capability.save_ended(window);
        }
        queued.map_err(HostError::from)
    }
}

impl DesktopHost {
    /// Absorbs settings writes that have finished, without waiting. Returns whether any did.
    pub fn poll_settings(&self) -> bool {
        let mut core = self.core.borrow_mut();
        let ready = core.settings.writer.drain();
        core.absorb(ready)
    }

    /// Waits for every queued settings write and absorbs the results. Never called from a frame:
    /// tests, the headless smoke run and shutdown use it.
    pub fn flush_settings(&self) {
        let mut core = self.core.borrow_mut();
        let ready = core.settings.writer.finish();
        core.absorb(ready);
    }

    /// Settings writes queued and not yet absorbed.
    pub fn pending_settings_writes(&self) -> usize {
        self.core.borrow().settings.writer.pending()
    }

    /// Waits for every queued memory job and absorbs the results. Never called from a frame.
    pub fn flush_memory(&self) {
        let mut core = self.core.borrow_mut();
        let ready = core.settings.memory.finish();
        core.absorb_memory(ready);
    }

    /// Memory jobs queued and not yet absorbed.
    pub fn pending_memory_jobs(&self) -> usize {
        self.core.borrow().settings.memory.pending()
    }

    /// Connects what the settings page edits that running engines read from this data root's files: the
    /// capability document (`config.jsonc`) through `service`, the one
    /// [`crate::Composition::capability_service`] builds, and the memory. Until then the page offers no
    /// document and engines carry no memory. Nothing is read or written here: the document is read when
    /// a window opens its section, and the memory files follow once a window polls.
    pub fn connect_capability_editor(&self, service: DesktopCapabilities) {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.settings.writer.capability.connect(service);
        let context = Arc::new(MemoryContext::new(
            core.data_clear.root(),
            Arc::clone(&core.settings.store),
            core.settings.memory.service(),
            Arc::clone(core.workspace.service()),
        ));
        core.settings.writer.connect_memory(Arc::clone(&context));
        core.settings.memory.connect(context);
    }

    /// The window's unsaved memory text, typed by the user.
    pub fn set_memory_draft(&self, window: WindowId, text: &str) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let mut own = core.own::<SettingsScope>();
        let part = own.window(window).ok_or(HostError::UnknownWindow)?;
        if part.memory.base.is_none() {
            return Err(HostError::MemoryUnavailable);
        }
        part.memory.draft = Some(text.to_owned());
        core.windows.redraw(window);
        Ok(())
    }

    /// Re-reads the memory after it changed outside the desktop (the user edited the file). A
    /// window without a draft shows the new text; one with a draft is told it changed.
    pub fn refresh_memory(&self) {
        self.core.borrow_mut().observe_memory(None);
    }

    /// Queues `request` as `window`'s own memory write, guarded by the revision it showed.
    pub(super) fn write_memory(
        &self,
        window: WindowId,
        request: impl FnOnce(RevisionToken) -> MemoryRequest,
    ) -> Result<(), HostError> {
        let mut core = self.core.borrow_mut();
        let mut own = core.own::<SettingsScope>();
        let part = own.window(window).ok_or(HostError::UnknownWindow)?;
        let revision =
            part.memory.base.as_ref().map(|base| base.revision.clone()).ok_or(HostError::MemoryUnavailable)?;
        let request = request(revision);
        if let MemoryRequest::Edit { text, .. } = &request {
            // The window keeps showing what it saves until the write lands.
            part.memory.draft = Some(text.clone());
        }
        part.memory.writing += 1;
        part.memory.refused.clear();
        core.submit_memory(MemoryPurpose::Write(window), request);
        core.kernel.redraw();
        Ok(())
    }

    /// The app-shell state as stored.
    pub fn app_state(&self) -> Result<AppStateDocument, codepuppy_contracts::storage::StorageFailure> {
        self.core.borrow().settings.app_state.read()
    }

    /// A press on the settings page.
    pub fn settings_intent(&self, window: WindowId, intent: UiIntent) -> Result<(), HostError> {
        let (action, listed, tools) = {
            let core = self.core.borrow();
            let state = core.windows.get(&window).ok_or(HostError::UnknownWindow)?;
            let settings = core.settings.shared_snapshot();
            let mut props = core.settings_props(window, state, &settings);
            let drawn = state.pressed(|drawn| drawn.page.as_ref()?.settings());
            let drawn = drawn.filter(|drawn| drawn.props.section == props.section);
            let waiting = props.memory.candidates.clone();
            if let Some(drawn) = drawn {
                // The press was made on the lists as they were drawn.
                props.tools.clone_from(&drawn.props.tools);
                props.allowed.clone_from(&drawn.props.allowed);
                props.sites.clone_from(&drawn.props.sites);
                props.memory.candidates.clone_from(&drawn.props.memory.candidates);
                props.problems.clone_from(&drawn.props.problems);
                props.editors.clone_from(&drawn.props.editors);
            }
            let action = feature_settings::intent_action(&props, intent);
            let action = action.filter(|action| match action {
                // One that was kept or dropped since does not wait any more.
                SettingsAction::ConfirmMemoryCandidate(id) | SettingsAction::DismissMemoryCandidate(id) => {
                    waiting.iter().any(|candidate| candidate.id == *id)
                }
                _ => true,
            });
            (action, drawn.and_then(|drawn| drawn.rules.clone()), drawn.and_then(|drawn| drawn.tools.clone()))
        };
        match action.filter(|action| self.accepts(window, action.depends_on())) {
            Some(SettingsAction::RevokeRule(rule)) => self.core.borrow_mut().revoke_rule(window, rule, listed),
            Some(SettingsAction::Tools(action)) => self.core.borrow_mut().tools_action(window, action, tools.as_ref()),
            Some(action) => self.settings_action(window, action),
            None => Ok(()),
        }
    }

    pub(super) fn is_open(&self, window: WindowId) -> Result<(), HostError> {
        let is_open = self.core.borrow().windows.contains_key(&window);
        is_open.then_some(()).ok_or(HostError::UnknownWindow)
    }

    /// Forwards a settings page action: the section stays in the window, the memory
    /// text and the memory candidates go to the memory worker, the capability document to its own
    /// editor, everything else to the settings writer.
    pub fn settings_action(&self, window: WindowId, action: SettingsAction) -> Result<(), HostError> {
        let action = match action {
            SettingsAction::SaveMemory(text) => {
                return self.write_memory(window, |expected| MemoryRequest::Edit { expected, text });
            }
            SettingsAction::ConfirmMemoryCandidate(id) => {
                let id = MemoryEntryId::new(id).ok_or(HostError::MemoryUnavailable)?;
                return self.write_memory(window, |expected| MemoryRequest::Confirm { expected, id });
            }
            SettingsAction::DismissMemoryCandidate(id) => {
                let id = MemoryEntryId::new(id).ok_or(HostError::MemoryUnavailable)?;
                return self.write_memory(window, |expected| MemoryRequest::Dismiss { expected, id });
            }
            SettingsAction::SaveCapability(text) => {
                self.is_open(window)?;
                return self.core.borrow_mut().save_capability(window, text);
            }
            SettingsAction::OpenCapabilityFile => {
                self.is_open(window)?;
                return self.core.borrow_mut().open_configuration(window);
            }
            SettingsAction::RevokeRule(rule) => {
                self.is_open(window)?;
                return self.core.borrow_mut().revoke_rule(window, rule, None);
            }
            SettingsAction::RevokeSite(site) => {
                self.is_open(window)?;
                return self.core.borrow_mut().revoke_site(window, site);
            }
            SettingsAction::Tools(action) => return self.core.borrow_mut().tools_action(window, action, None),
            SettingsAction::CheckStorage => return self.core.borrow_mut().review_storage(StorageStep::Check),
            SettingsAction::FreeStorage => return self.core.borrow_mut().review_storage(StorageStep::Free),
            SettingsAction::ExportLogs => return self.core.borrow_mut().export_logs(window),
            SettingsAction::RestartEngine => {
                self.is_open(window)?;
                return self.core.borrow_mut().restart_engine(window);
            }
            SettingsAction::SolveProblem(problem) => return self.solve_problem(window, &problem),
            SettingsAction::CheckForUpdates => {
                self.is_open(window)?;
                return self.core.borrow_mut().ask_for_updates(window);
            }
            SettingsAction::CopyVersion => return self.copy_version(window),
            SettingsAction::InstallComponent(part) => {
                self.is_open(window)?;
                return match components::fetched(part) {
                    Some(part) => {
                        self.fetch_runtime(window, part);
                        Ok(())
                    }
                    None => self.core.borrow_mut().install_command_line(window),
                };
            }
            SettingsAction::StopComponent(part) => {
                if let Some(part) = components::fetched(part) {
                    self.stop_runtime(part);
                }
                return Ok(());
            }
            other => other,
        };
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.mark(StartupMilestone::InputReady);
        if !core.windows.contains_key(&window) {
            return Err(HostError::UnknownWindow);
        }
        match action {
            SettingsAction::SelectSection(section) => {
                core.open_section(window, section);
                core.windows.redraw(window);
                return Ok(());
            }
            SettingsAction::ReloadMemory => {
                core.submit_memory(MemoryPurpose::Reload(window), MemoryRequest::Read);
                core.kernel.redraw();
                return Ok(());
            }
            SettingsAction::RecordShortcut(command) => {
                core.own::<SettingsScope>().record_shortcut(window, command);
                return Ok(());
            }
            SettingsAction::SetLanguage(locale) => {
                core.pick_language(window, locale);
                return Ok(());
            }
            SettingsAction::TrySound(kind) => return core.try_sound(window, kind),
            SettingsAction::Retry(row) => {
                let mut again = core.own::<SettingsScope>().window(window).and_then(|part| part.rows.refused(row));
                if again.is_none() && core.settings.memory_context_error.is_some() {
                    let snapshot = core.settings.shared_snapshot();
                    if let Some(ui) = snapshot.ui.as_ref() {
                        again = match row {
                            feature_settings::MEMORY_INJECT_KEY => {
                                Some(SettingsAction::SetMemoryInject(ui.value.memory.inject))
                            }
                            feature_settings::MEMORY_LIMIT_KEY => {
                                Some(SettingsAction::SetMemoryMaxItems(ui.value.memory.max_items))
                            }
                            _ => None,
                        };
                    }
                }
                drop(guard);
                return again.map_or(Ok(()), |action| self.settings_action(window, action));
            }
            _ => {}
        }
        let scheme = match action {
            SettingsAction::SetTheme(scheme) => Some(scheme),
            _ => None,
        };
        let row = action.saving_row();
        let edit = core.write_setting(window, SettingsEdit::Page(action.clone()))?;
        if let Some(part) = core.own::<SettingsScope>().window(window) {
            if let Some(scheme) = scheme {
                part.scheme_edit = Some((edit, scheme));
            }
            if let Some(row) = row {
                // The row shows the change at once.
                part.rows.begin(row, edit, action);
            }
        }
        core.windows.redraw(window);
        let ready = core.settings.writer.drain();
        core.absorb(ready);
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::{Duration, Instant};

    use codepuppy_automation::{AutomationTask, CatchUpPolicy, EngineRefusal, ScheduleSpec, StageRequest, StagedProbe};
    use codepuppy_contracts::entities::{
        AccountEpoch, ApprovalRequestId, AutomationId, EnginePurpose, MessageId, ServerOwner, StagedPromptRef,
    };
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::primitives::{AmbiguousCause, EpochFence, MutationFailure, Sha256Digest, UtcTimestamp};
    use codepuppy_contracts::session::{PromptAdmission, PromptSubmissionSnapshot};
    use codepuppy_contracts::settings::SettingsWriteError;
    use codepuppy_contracts::storage::RawReadOutcome;
    use codepuppy_engine::configuration::HandOver;
    use codepuppy_engine::projection::EngineConfigStore;
    use codepuppy_engine::{EngineApproval, EngineLiveNotification, EngineReadError};
    use codepuppy_models::EngineModelsSnapshot;
    use codepuppy_platform::{PtyError, PtyOutputChunk, PtySessionHandle, PtySessionSpec, PtySize};
    use codepuppy_session::{ControlFailure, EngineControl, HistorySnapshot, ReconcileOutcome};
    use codepuppy_settings::CapabilityConfigPorts;
    use codepuppy_ui::Node;
    use codepuppy_workspace::MemoryPorts;
    use feature_settings::CAPABILITY_CLASHES;

    use super::*;
    use crate::application::extensions_host::{
        ConnectorInstance, ConnectorLaunch, ConnectorLauncher, CustomizationServices,
    };
    use crate::composition::engine::{
        Aspect, EngineActivatorPort, EngineDemand, EngineInstanceId, EngineLivePort, EngineRuntimePorts, EngineSite,
        EngineStart,
    };
    use crate::runtime::resource_registry::DataRootKey;
    use crate::runtime::{ResourceKind, StartContext, StartFailure, StopReport};

    /// Terminals that run nothing. `left` is what a shutdown leaves; each one waits for the next of
    /// `until_told`, and ends its worker when the test went away instead.
    #[derive(Default)]
    struct Terminals {
        left: usize,
        until_told: Mutex<VecDeque<Receiver<()>>>,
        shutdowns: Mutex<Vec<std::thread::ThreadId>>,
        released: Mutex<Vec<PtySessionHandle>>,
    }

    impl PtySupervisor for Terminals {
        fn open(&self, lease: &ResourceLease, _: &PtySessionSpec) -> Result<PtySessionHandle, PtyError> {
            Ok(PtySessionHandle::from(lease))
        }

        fn write(&self, _: PtySessionHandle, _: &[u8]) -> Result<(), PtyError> {
            Err(PtyError::UnknownSession)
        }

        fn resize(&self, _: PtySessionHandle, _: PtySize) -> Result<(), PtyError> {
            Err(PtyError::UnknownSession)
        }

        fn take_output(&self, _: PtySessionHandle) -> Result<Vec<PtyOutputChunk>, PtyError> {
            Err(PtyError::UnknownSession)
        }

        fn release(&self, session: PtySessionHandle, _: Duration) -> Result<(), PtyError> {
            self.released.lock().unwrap().push(session);
            Ok(())
        }

        fn shutdown(&self, _: Instant) -> usize {
            self.shutdowns.lock().unwrap().push(std::thread::current().id());
            let told = self.until_told.lock().unwrap().pop_front();
            if let Some(told) = told {
                told.recv().expect("the test tells the terminals to end");
            }
            self.left
        }
    }

    /// An engine that does nothing but run.
    #[derive(Clone, Default)]
    struct Idle(Arc<Mutex<Vec<EnginePurpose>>>, Arc<Mutex<usize>>);

    impl Idle {
        fn started(&self) -> usize {
            self.0.lock().unwrap().len()
        }

        fn stopped(&self) -> usize {
            *self.1.lock().unwrap()
        }
    }

    impl codepuppy_session::PromptTransportPort for Idle {
        fn submit(&self, _: &PromptSubmissionSnapshot) -> PromptAdmission {
            PromptAdmission::Admitted
        }
    }

    impl codepuppy_session::PromptReconcilePort for Idle {
        fn probe_admitted(&self, _: &SessionId, _: &MessageId) -> ReconcileOutcome {
            ReconcileOutcome::StillUnknown
        }
    }

    impl EngineControlPort for Idle {
        fn control(&self, _: &EngineControl) -> Result<(), ControlFailure> {
            Ok(())
        }
    }

    impl ApprovalReplyPort for Idle {
        fn reply_once(
            &self,
            _: &ApprovalRequestId,
            _: &EpochFence,
        ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
            Ok(())
        }

        fn reply_reject(
            &self,
            _: &ApprovalRequestId,
            _: &EpochFence,
        ) -> Result<(), MutationFailure<codepuppy_permissions::DomainError>> {
            Ok(())
        }
    }

    impl RegistrationSource for Idle {
        fn snapshot(&self) -> Result<EngineModelsSnapshot, codepuppy_models::CatalogError> {
            Err(codepuppy_models::CatalogError::Unavailable)
        }
    }

    impl codepuppy_automation::AutomationEnginePort for Idle {
        fn stage(&self, _: &StageRequest) -> Result<(), MutationFailure<EngineRefusal>> {
            Ok(())
        }

        fn steer(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            Ok(())
        }

        fn cancel(&self, _: &StagedPromptRef) -> Result<(), MutationFailure<EngineRefusal>> {
            Ok(())
        }

        fn probe(&self, _: &StagedPromptRef) -> StagedProbe {
            StagedProbe::Unreachable { cause: AmbiguousCause::Transport }
        }
    }

    impl EngineLivePort for Idle {
        fn next_notification(&self) -> Option<EngineLiveNotification> {
            None
        }

        fn history(&self, _: &SessionId) -> Result<HistorySnapshot, EngineReadError> {
            Err(EngineReadError::SessionNotFound)
        }

        fn pending_approvals(&self, _: &SessionId) -> Result<Vec<EngineApproval>, EngineReadError> {
            Ok(Vec::new())
        }
    }

    impl EngineActivatorPort for Idle {
        fn engine_owner(&self) -> ServerOwner {
            ServerOwner::Managed
        }

        fn activate_engine(&self, start: &EngineStart) -> Result<EngineRuntimePorts, StartFailure> {
            self.0.lock().unwrap().push(start.purpose);
            let port = Arc::new(self.clone());
            Ok(EngineRuntimePorts {
                instance: EngineInstanceId(self.started() as u64),
                generation: start.generation,
                prompts: port.clone(),
                control: port.clone(),
                approvals: port.clone(),
                registration: port.clone(),
                automation: port.clone(),
                live: port,
            })
        }

        fn deactivate_engine(&self, _: EngineInstanceId, _: u32) -> StopReport {
            *self.1.lock().unwrap() += 1;
            StopReport::Released
        }

        fn disconnect_engine(&self, _: EngineInstanceId) {}

        fn is_behind(&self, _: EngineInstanceId, _: Aspect) -> bool {
            false
        }
    }

    /// The data root of one test of this checkout, empty before and after it.
    struct Root(crate::Composition);

    impl Root {
        fn new(name: &str) -> Self {
            let checkout = Sha256Digest::hash_bytes(env!("CARGO_MANIFEST_DIR").as_bytes()).to_string();
            let root = std::env::temp_dir().join(format!("cp-settings-{}-{name}", &checkout[..12]));
            let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
            let root = Self(crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap());
            root.empty();
            root
        }

        fn empty(&self) {
            let host = crate::desktop_host(&self.0, None).unwrap();
            host.clear_as_asked(host.open_window(Surface::Settings).window(), ClearLevel::Data).unwrap();
            host.flush_background();
            assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
        }

        /// Puts what a clear has to take into the data root.
        fn fill(&self) {
            self.0.memory.commit_memory(&MemoryScope::UserPrivate, None, b"- [x] of the user").unwrap();
            self.0.capability_config.commit_config(b"{}").unwrap();
        }

        /// Whether what [`Self::fill`] put there is all there (`Some(true)`) or all gone (`Some(false)`).
        fn is_filled(&self) -> Option<bool> {
            let memory = self.0.memory.read_memory(&MemoryScope::UserPrivate).unwrap() != RawReadOutcome::Missing;
            let config = self.0.capability_config.read_config().unwrap() != RawReadOutcome::Missing;
            (memory == config).then_some(memory)
        }

        fn config_text(&self) -> String {
            match self.0.capability_config.read_config().unwrap() {
                RawReadOutcome::Bytes(bytes) => String::from_utf8(bytes).unwrap(),
                other => panic!("there is a document: {other:?}"),
            }
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            if !std::thread::panicking() {
                self.empty();
            }
        }
    }

    /// A host over `root` that runs `terminals` and starts `engine` on demand, with something in its
    /// data root.
    fn clearing_host(root: &Root, terminals: &Arc<Terminals>, engine: &Idle) -> (DesktopHost, Arc<LazyEngine>) {
        root.fill();
        let mut environment = HostEnvironment::system(|_| None);
        let site = EngineSite {
            channel: BuildChannel::Dev,
            data_root: DataRootKey::of_path(root.0.layout.root()),
            account_epoch: AccountEpoch::new(1),
            generation: EngineGeneration::new(1),
        };
        let lazy = Arc::new(LazyEngine::new(
            Arc::new(engine.clone()),
            site,
            environment.clock.clone(),
            environment.ids.clone(),
            environment.diagnostics.clone(),
        ));
        environment.engine = Some(lazy.clone());
        environment.pty = Some(terminals.clone());
        let config = crate::bootstrap::launch_config(Some(Path::new("/tmp/cp-settings-workspace"))).unwrap();
        (root.0.desktop_host(config, environment), lazy)
    }

    fn node(host: &DesktopHost, window: WindowId, key: &str) -> Option<Node> {
        host.page(window).unwrap().find(key).cloned()
    }

    #[test]
    fn a_pressed_data_clear_ends_engines_and_terminals_and_empties_the_data_root_without_holding_the_caller() {
        let root = Root::new("data-clear");
        let (tell, told): (Sender<()>, _) = channel();
        let terminals = Arc::new(Terminals { until_told: Mutex::new([told].into()), ..Terminals::default() });
        let engine = Idle::default();
        let (host, lazy) = clearing_host(&root, &terminals, &engine);
        let (window, other) =
            (host.open_window(Surface::Settings).window(), host.open_window(Surface::Settings).window());
        host.workspace_action(other, WorkspaceAction::NewTerminal).unwrap();
        // The engine runs and is in use.
        let used = lazy.request_blocking(LeaseOwner::Window { id: other }, EngineDemand::user("test")).unwrap();
        assert_eq!(engine.started(), 1);

        // The terminals have not ended yet: the press has returned and nothing is removed.
        host.clear_as_asked(window, ClearLevel::Data).unwrap();
        assert!(matches!(host.clear_phase(), ClearPhase::Quiescing { level: ClearLevel::Data, .. }));
        host.poll_background();
        assert!(host.clear_as_asked(other, ClearLevel::Data).is_err(), "one clear at a time");
        assert_eq!(root.is_filled(), Some(true));

        tell.send(()).unwrap();
        host.flush_background();
        assert!(matches!(host.clear_phase(), ClearPhase::Completed { level: ClearLevel::Data, .. }));
        assert_eq!((engine.stopped(), lazy.registry().is_dormant(ResourceKind::Engine)), (1, true));
        assert!(host.window_leases(other).is_empty(), "no terminal is left in any window");
        assert_eq!(terminals.released.lock().unwrap().len(), 1);
        let waited = terminals.shutdowns.lock().unwrap().clone();
        assert!(!waited.is_empty() && !waited.contains(&std::thread::current().id()), "not waited for in a frame");
        assert_eq!(root.is_filled(), Some(false), "nothing is left of the user");
        assert_eq!((host.job_error(window), host.job_error(other)), (None, None));
        // An engine starts again when it is needed.
        drop(used);
        lazy.give_back(lazy.request_blocking(LeaseOwner::Window { id: window }, EngineDemand::user("test")).unwrap());
        assert_eq!(engine.started(), 2);
    }

    /// The data root is emptied on a worker while the windows go on: whatever one of them saves beside
    /// that, before or after the files went, goes too.
    #[test]
    fn what_a_window_saves_while_the_data_root_is_emptied_is_gone_with_it() {
        let root = Root::new("clear-beside");
        let (terminals, engine) = (Arc::new(Terminals::default()), Idle::default());
        let (host, _) = clearing_host(&root, &terminals, &engine);
        let [window, other] = [(); 2].map(|()| host.open_window(Surface::Settings).window());
        let unsaved = host.settings_snapshot().ui.map(|ui| ui.value);
        host.clear_as_asked(window, ClearLevel::Data).unwrap();
        while !matches!(host.clear_phase(), ClearPhase::Wiping { .. }) {
            host.poll_background();
        }
        // The step that empties it is on its way; its end is only heard of once the host looks again.
        while host.runtime_diagnostics().lane_loads()["engine"].unread == 0 {
            std::thread::yield_now();
        }
        host.settings_action(other, SettingsAction::SetFontSize(19)).unwrap();
        host.flush_settings();
        assert_eq!(host.settings_snapshot().ui.map(|ui| ui.value.appearance.font_size), Some(19));

        host.flush_background();
        assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
        assert_eq!(root.is_filled(), Some(false));
        assert!(!root.0.settings.path().exists(), "saved after the files went, and gone as well");
        assert_eq!(host.settings_snapshot().ui.map(|ui| ui.value), unsaved);
    }

    #[test]
    fn a_pressed_credentials_clear_leaves_the_files_and_the_terminals_alone() {
        let root = Root::new("credentials-clear");
        let (terminals, engine) = (Arc::new(Terminals::default()), Idle::default());
        let (host, lazy) = clearing_host(&root, &terminals, &engine);
        let window = host.open_window(Surface::Settings).window();
        host.workspace_action(window, WorkspaceAction::NewTerminal).unwrap();
        lazy.give_back(lazy.request_blocking(LeaseOwner::Window { id: window }, EngineDemand::user("test")).unwrap());

        host.clear_as_asked(window, ClearLevel::Credentials).unwrap();
        host.flush_background();
        assert!(matches!(host.clear_phase(), ClearPhase::Completed { level: ClearLevel::Credentials, .. }));
        assert_eq!(engine.stopped(), 1, "an engine works for the account that was signed in");
        assert!(terminals.shutdowns.lock().unwrap().is_empty() && terminals.released.lock().unwrap().is_empty());
        assert_eq!(host.window_leases(window).len(), 1);
        assert_eq!(root.is_filled(), Some(true));
    }

    #[test]
    fn a_pressed_clear_that_cannot_end_the_terminals_removes_nothing_and_says_so() {
        // A terminal that stays, and one whose end is never heard of because the worker went first.
        for stays in [true, false] {
            let root = Root::new(if stays { "clear-stays" } else { "clear-aborted" });
            let until_told = Mutex::new((!stays).then(|| channel().1).into_iter().collect());
            let terminals = Arc::new(Terminals { left: usize::from(stays), until_told, ..Terminals::default() });
            let (host, _) = clearing_host(&root, &terminals, &Idle::default());
            let window = host.open_window(Surface::Settings).window();
            host.clear_as_asked(window, ClearLevel::Data).unwrap();
            host.flush_background();
            assert!(matches!(host.clear_phase(), ClearPhase::Aborted { .. }), "{:?}", host.clear_phase());
            let not_started = HostError::ClearNotStopped(BTreeSet::from([ClearWriterKind::Terminal]));
            assert_eq!(host.job_error(window), Some(if stays { not_started } else { HostError::Interrupted }));
            assert_eq!(root.is_filled(), Some(true), "nothing goes while something may still write");
            if !stays {
                // It can be tried again.
                host.clear_as_asked(window, ClearLevel::Data).unwrap();
                host.flush_background();
                assert!(matches!(host.clear_phase(), ClearPhase::Completed { .. }), "{:?}", host.clear_phase());
                assert_eq!(root.is_filled(), Some(false), "without starting the application again");
            }
        }
    }

    /// The worker of a clear ends while it wipes, and the files go without it, unless something still runs that
    /// may write beside that. What another lane had done for the user until then is heard of only after that, and
    /// is not shown again.
    #[test]
    fn what_was_done_before_a_clear_lost_its_worker_does_not_come_back_with_its_receipt() {
        for (lane, stays) in [(LaneName::Files, false), (LaneName::Automation, true)] {
            loses_its_worker_beside("clear-late", lane, stays);
        }
    }

    /// Nothing had gone when the worker did, so the windows have what they held, typed text and all; what is really
    /// gone is not shown again.
    #[test]
    fn what_was_typed_comes_back_when_a_clear_lost_its_worker_before_anything_went() {
        assert_eq!(loses_its_worker_beside("clear-late-typed", LaneName::Automation, true), TYPED);
        assert_eq!(loses_its_worker_beside("clear-late-typed", LaneName::Files, false), "");
    }

    const TYPED: &str = "/project/plugin.zip";

    /// Returns what a window has of [`TYPED`], which it did not save, once the clear is over.
    fn loses_its_worker_beside(name: &str, lane: LaneName, stays: bool) -> String {
        let root = Root::new(name);
        let ((mut tell, told), (hear, heard), (begin, begun)) = (channel(), channel::<()>(), channel());
        let terminals = Arc::new(Terminals { until_told: Mutex::new([told].into()), ..Terminals::default() });
        let (host, _) = clearing_host(&root, &terminals, &Idle::default());
        let window = host.open_window(Surface::Settings).window();
        let clock = host.core.borrow().kernel.clock.clone();
        host.upsert_automation(hourly(clock.now_utc())).unwrap();
        let tasks = || host.automation_snapshot().map(|automations| automations.tasks.len());
        assert_eq!(tasks(), Some(1));
        let until = |there: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(30);
            while !there() {
                assert!(Instant::now() < deadline, "the clear stands at {:?}", host.clear_phase());
                host.poll_background();
            }
        };
        host.core.borrow_mut().own::<ExtensionsScope>().type_import(window, String::from(TYPED));
        host.clear_as_asked(window, ClearLevel::Data).unwrap();
        // The clear may look at the terminals more than once before it wipes, and does as it begins to.
        for looks in 1.. {
            until(&|| terminals.shutdowns.lock().unwrap().len() == looks);
            if matches!(host.clear_phase(), ClearPhase::Wiping { .. }) {
                break;
            }
            let (next, told) = channel();
            terminals.until_told.lock().unwrap().push_back(told);
            tell.send(()).unwrap();
            tell = next;
        }
        let late = Job::<SettingsScope>::on(lane, move || {
            begin.send(()).ok();
            heard.recv().ok();
            super::super::receipts::nothing()
        });
        host.core.borrow_mut().submit(late.asked_in(window)).unwrap();
        drop(tell);
        // The gate opens as the worker goes, and nobody has heard of that yet: what begins now can still write.
        begun.recv_timeout(Duration::from_secs(10)).unwrap();
        until(&|| matches!(host.clear_phase(), ClearPhase::Aborted { .. }));
        assert_eq!((host.job_error(window), root.is_filled()), (Some(HostError::Interrupted), Some(stays)));
        let left = Some(usize::from(stays));
        assert!(tasks() == left && host.pending_background_jobs() > 0);
        drop(hear);
        host.flush_background();
        assert_eq!((tasks(), host.pending_background_jobs()), (left, 0), "it ended, and brought nothing back");
        host.core.borrow().windows.get(&window).unwrap().parts.extensions().import_input().to_owned()
    }

    fn hourly(anchor: UtcTimestamp) -> AutomationTask {
        AutomationTask {
            id: AutomationId::new("daily").unwrap(),
            name: String::from("daily"),
            prompt: String::from("brief"),
            enabled: true,
            schedule: ScheduleSpec::Interval { every_minutes: 60 },
            catch_up: CatchUpPolicy::SkipMissed,
            anchor,
            next_due: None,
        }
    }

    /// A host over `root` with its capability editor connected, and two windows on the settings page.
    fn editing(root: &Root) -> (DesktopHost, [WindowId; 2]) {
        let host = crate::desktop_host(&root.0, None).unwrap();
        let windows = [(); 2].map(|()| host.open_window(Surface::Settings).window());
        for window in windows {
            host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Tools)).unwrap();
        }
        host.flush_background();
        (host, windows)
    }

    /// Types `text` over the capability document `window` shows.
    fn typed(host: &DesktopHost, window: WindowId, text: &str) {
        let mut core = host.core.borrow_mut();
        core.own::<SettingsScope>().type_capability(window, text.to_owned());
    }

    fn capability_text(host: &DesktopHost, window: WindowId) -> Option<String> {
        match node(host, window, SettingsTextField::Capability.key())? {
            Node::TextInput { value, .. } => Some(value),
            other => panic!("the capability document is a text field: {other:?}"),
        }
    }

    /// What the page says of the last edit that `window` did not get made.
    fn refusal(host: &DesktopHost, window: WindowId) -> Option<codepuppy_ui::Message> {
        let core = host.core.borrow();
        let refused = core.windows.get(&window).unwrap().parts.settings().refused.error();
        refused.map(crate::bindings::status::window_error)
    }

    fn save(host: &DesktopHost, window: WindowId, text: &str) -> Option<codepuppy_ui::Message> {
        typed(host, window, text);
        host.settings_action(window, SettingsAction::SaveCapability(text.to_owned())).unwrap();
        host.flush_background();
        refusal(host, window)
    }

    /// Presses save on the page of `window` as it stands.
    fn press_save(host: &DesktopHost, window: WindowId) -> Option<codepuppy_ui::Message> {
        host.settings_intent(window, UiIntent::Command("settings.capability.apply")).unwrap();
        host.flush_background();
        refusal(host, window)
    }

    #[test]
    fn a_capability_document_is_saved_as_typed_and_a_place_another_window_changed_too_is_shown_first() {
        const FIRST: &str = "{\n  // mine\n  \"model\": \"a/one\"\n}\n";
        const SECOND: &str = "{ \"model\": \"b/two\" }";
        let root = Root::new("capability");
        let (host, [window, other]) = editing(&root);
        let clashes = |window| match node(&host, window, CAPABILITY_CLASHES) {
            Some(Node::Code { text, .. }) => Some(text),
            _ => None,
        };

        // The other window types first and saves last: it hears what is stored where it typed something else.
        typed(&host, other, SECOND);
        assert_eq!(save(&host, window, FIRST), None);
        assert_eq!(root.config_text(), FIRST, "every byte as typed, the comment too");
        assert_eq!(capability_text(&host, window).as_deref(), Some(FIRST));
        assert_eq!(save(&host, other, SECOND), Some(codepuppy_ui::Message::SettingsCapabilityClash));
        assert_eq!((root.config_text().as_str(), clashes(window)), (FIRST, None));
        assert_eq!(clashes(other).as_deref(), Some("model\n- \"a/one\"\n+ \"b/two\""));
        let both = FIRST.replace("a/one", "b/two");
        assert_eq!(capability_text(&host, other).as_ref(), Some(&both), "its text, with the rest as it is stored");

        // What was stored there since is shown as well before anything is written over it.
        let third = FIRST.replace("a/one", "c/three");
        assert_eq!(save(&host, window, &third), None);
        assert_eq!(press_save(&host, other), Some(codepuppy_ui::Message::SettingsCapabilityClash));
        assert_eq!((root.config_text(), clashes(other).unwrap().contains("c/three")), (third, true));

        // It has seen it: saving again is its decision.
        assert_eq!(press_save(&host, other), None);
        assert_eq!(root.config_text(), both);
        for window in [window, other] {
            assert_eq!((capability_text(&host, window).as_ref(), clashes(window)), (Some(&both), None));
        }
    }

    /// One window adds a connector while the other changes the model.
    #[test]
    fn trying_again_keeps_what_the_other_window_saved_in_the_meantime() {
        const BEFORE: &str = "{\n  // mine\n  \"model\": \"a/one\"\n}\n";
        let root = Root::new("both-windows");
        root.0.capability_config.commit_config(BEFORE.as_bytes()).unwrap();
        let (host, [adds, changes]) = editing(&root);
        typed(&host, changes, &BEFORE.replace("a/one", "b/two"));
        let connector = "\"a/one\",\n  \"mcp\": { \"servers\": { \"docs\": { \"type\": \"remote\" } } }";
        assert_eq!(save(&host, adds, &BEFORE.replace("\"a/one\"", connector)), None);

        assert_eq!(press_save(&host, changes), None, "they changed different places");
        let stored = root.config_text();
        assert_eq!(stored, BEFORE.replace("\"a/one\"", &connector.replace("a/one", "b/two")));
        assert_eq!([adds, changes].map(|window| capability_text(&host, window)), [Some(stored.clone()), Some(stored)]);
    }

    #[test]
    fn a_refused_text_stays_an_edit_of_the_document_it_was_typed_over() {
        let root = Root::new("typed-over");
        root.0.capability_config.commit_config(b"{ \"model\": \"a/one\" }").unwrap();
        let (host, [adds, changes]) = editing(&root);
        typed(&host, changes, "{ \"model\": ");
        assert_eq!(save(&host, adds, "{ \"model\": \"a/one\", \"share\": \"manual\" }"), None);
        assert_eq!(press_save(&host, changes), Some(codepuppy_ui::Message::SettingsCapabilityInvalid));
        assert_eq!(capability_text(&host, changes).as_deref(), Some("{ \"model\": "));
        assert_eq!(save(&host, changes, "{ \"model\": \"b/two\" }"), None);
        assert_eq!(root.config_text(), "{ \"model\": \"b/two\", \"share\": \"manual\" }");
    }

    /// The engine that runs, as far as it is told of the configuration.
    struct Running {
        /// What handing it over comes to.
        comes_to: Mutex<HandOver>,
        /// How often it was asked to load it.
        asked: Mutex<u64>,
    }

    impl ConnectorLauncher for Running {
        fn launch(&self, _: &ConnectorLaunch, _: &StartContext) -> Result<Arc<dyn ConnectorInstance>, StartFailure> {
            Err(StartFailure::clean("no-connector"))
        }

        fn load_packages(&self, _: serde_json::Map<String, serde_json::Value>, _: bool) -> Option<u64> {
            let mut asked = self.asked.lock().unwrap();
            *asked += 1;
            Some(*asked)
        }

        fn hand_over_configuration(&self, _: serde_json::Map<String, serde_json::Value>) -> HandOver {
            *self.comes_to.lock().unwrap()
        }
    }

    #[test]
    fn a_saved_capability_document_says_from_when_the_engine_that_runs_works_by_it() {
        let root = Root::new("counts");
        let (host, [window, _]) = editing(&root);
        let running = Arc::new(Running { comes_to: Mutex::new(HandOver::Same), asked: Mutex::new(0) });
        let services = CustomizationServices { launcher: Some(running.clone()), ..Default::default() };
        host.connect_customization(services).unwrap();
        let says = || match node(&host, window, "settings/capability-counts") {
            Some(Node::Notice { message, .. }) => message,
            None => "",
            other => panic!("{other:?}"),
        };
        let asked = || *running.asked.lock().unwrap();
        let comes_to = |came| *running.comes_to.lock().unwrap() = came;
        let loaded = |change| host.core.borrow_mut().extensions_inline(|host, _| host.engine_loaded(change));
        const ONCE_IDLE: &str = codepuppy_ui::Message::SettingsCapabilityCountsOnceIdle.key();
        const NEXT_START: &str = codepuppy_ui::Message::SettingsCapabilityCountsNextStart.key();
        const NEXT_MESSAGE: &str = codepuppy_ui::Message::SettingsCapabilityCountsNextMessage.key();

        comes_to(HandOver::Changed);
        assert_eq!(save(&host, window, "{ \"model\": \"a/one\" }"), None);
        assert_eq!((says(), asked()), (ONCE_IDLE, 1));
        comes_to(HandOver::Same);
        host.window_focused(window);
        host.flush_background();
        assert_eq!((says(), asked()), (ONCE_IDLE, 1), "it was asked already");
        typed(&host, window, "{ \"model\": ");
        assert_eq!(says(), "", "what is typed is not saved");
        typed(&host, window, "{ \"model\": \"a/one\" }");
        assert!(loaded(1));
        assert_eq!(says(), "");

        // It has the one before when it could not be handed this one, until that works or another starts.
        comes_to(HandOver::Failed);
        assert_eq!(save(&host, window, "{ \"model\": \"b/two\" }"), None);
        assert_eq!((says(), asked()), (NEXT_START, 1));
        comes_to(HandOver::Same);
        host.window_focused(window);
        host.flush_background();
        assert_eq!((says(), asked()), (ONCE_IDLE, 2));
        assert!(loaded(2));

        // Nor does it work by one it could not load. The next message finds another engine, which has it.
        let failed = |change| host.core.borrow_mut().extensions_inline(|host, _| host.engine_failed(change));
        comes_to(HandOver::Changed);
        assert_eq!(save(&host, window, "{ \"model\": \"b/three\" }"), None);
        assert_eq!((says(), asked()), (ONCE_IDLE, 3));
        assert!(failed(3));
        assert_eq!(says(), NEXT_MESSAGE);
        assert!(loaded(3));
        assert_eq!(says(), "");

        // What the user breaks in another application is not handed over: the page says that it has no effect.
        comes_to(HandOver::Changed);
        root.0.capability_config.commit_config(b"[").unwrap();
        host.window_focused(window);
        host.flush_background();
        assert_eq!((says(), asked()), ("", 3));
        assert!(node(&host, window, "settings/capability-problem").is_some());
        comes_to(HandOver::NoneRuns);
        assert_eq!(save(&host, window, "{ \"model\": \"c/three\" }"), None);
        assert_eq!((says(), asked()), ("", 3), "the next engine starts with it");
    }

    #[test]
    fn a_broken_capability_document_is_mended_in_the_page_and_the_engine_keeps_its_last_good() {
        let root = Root::new("last-good");
        root.0.capability_config.commit_config(b"{ \"model\": ").unwrap();
        let (host, [window, _]) = editing(&root);
        let last_good = || match root.0.engine_config.read_last_good().unwrap() {
            RawReadOutcome::Bytes(bytes) => Some(String::from_utf8(bytes).unwrap()),
            _ => None,
        };
        let start = || {
            root.0.project_engine_config();
            last_good()
        };

        // The first start finds a broken document, so there is no last good one yet.
        assert_eq!(start(), None);
        assert_eq!(capability_text(&host, window).as_deref(), Some("{ \"model\": "), "shown, so it can be mended");
        assert_eq!(save(&host, window, "{ \"model\": \"a/one\" }"), None);
        assert!(start().unwrap().contains("a/one"));

        // Broken again outside the desktop: a start keeps the last one it could use.
        root.0.capability_config.commit_config(b"[").unwrap();
        assert!(start().unwrap().contains("a/one"));

        host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Tools)).unwrap();
        host.flush_background();
        assert_eq!(save(&host, window, "{ \"model\": \"b/two\" }"), None);
        assert!(start().unwrap().contains("b/two"));

        // An edit that is no document never reaches the disk, so the engine loses nothing.
        assert_eq!(save(&host, window, "{ broken"), Some(codepuppy_ui::Message::SettingsCapabilityInvalid));
        assert!(start().unwrap().contains("b/two"));
    }

    #[test]
    fn a_composed_host_edits_its_capability_document_and_reads_it_only_when_its_section_opens() {
        const STORED: &str = "{ \"permission\": \"ask\" }";
        let root = Root::new("connected");
        root.0.capability_config.commit_config(STORED.as_bytes()).unwrap();
        let host = crate::desktop_host(&root.0, None).unwrap();
        assert_eq!(host.pending_background_jobs(), 0, "building the host reads nothing");
        let window = host.open_window(Surface::Settings).window();
        let refused = host.settings_action(window, SettingsAction::SaveCapability(String::from("{}")));
        let unread = SettingsError::Write(SettingsWriteError::ReadFailed);
        assert_eq!(refused, Err(HostError::Settings(unread)), "a document nobody saw is not replaced");

        host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Tools)).unwrap();
        host.flush_background();
        assert_eq!(capability_text(&host, window).as_deref(), Some(STORED));
        host.settings_action(window, SettingsAction::SaveCapability(String::from("{}"))).unwrap();
        host.flush_background();
        assert_eq!(root.config_text(), "{}");
    }

    /// The files a running engine reads its memories from before every model call, by name.
    fn carried(root: &Root) -> BTreeMap<String, String> {
        let folder = root.0.layout.root().join("memory-context");
        let Ok(found) = codepuppy_platform::directory_identity(&folder) else { return BTreeMap::new() };
        let real = CanonicalDirectory::new(found.canonical.to_string_lossy()).unwrap();
        let files = codepuppy_platform::filesystem::list_tree(&real, &BTreeSet::new()).unwrap();
        // What is gone since it was listed was the temporary file of a write.
        let text = |name: &str| match codepuppy_storage::read_raw(&folder.join(name)).unwrap() {
            RawReadOutcome::Bytes(bytes) => Some(String::from_utf8(bytes).unwrap()),
            RawReadOutcome::Missing => None,
        };
        files.into_iter().filter_map(|file| Some((file.name.clone(), text(&file.name)?))).collect()
    }

    #[test]
    fn a_running_engine_is_given_the_memory_as_it_is_now_and_as_the_settings_allow() {
        const ITEM: &str = "<!-- codepuppy-memory item -->\n";
        const OWN: &str = "fbe36458120d71342f60b678619dd8fc.md";
        let own_header = "<!-- codepuppy-memory projectKey:user-private -->\n";
        let root = Root::new("carried");
        let config = crate::bootstrap::launch_config(Some(Path::new("/tmp/cp-settings-workspace"))).unwrap();
        let host = root.0.desktop_host(config, HostEnvironment::system(|_| None));
        let window = host.open_window(Surface::Conversation).window();
        let act = |action| {
            host.settings_action(window, action).unwrap();
            host.flush_background();
        };
        act(SettingsAction::SelectSection(SettingsSectionTab::Memory));
        assert_eq!(carried(&root), BTreeMap::new(), "a data root with nothing to carry gets no files");

        // The project's own memory is the user's file; the page edits what goes along everywhere.
        let open = host.workspaces_snapshot().open;
        let project = MemoryScope::Project(open[0].project.clone());
        root.0.memory.commit_memory(&project, None, b"- [x] of the project\n- [ ] only proposed\n").unwrap();
        act(SettingsAction::SaveMemory(String::from("- of the user\n")));
        let theirs = format!("<!-- codepuppy-memory projectKey:{} -->\n", open[0].directory.as_str());
        let files = carried(&root);
        assert_eq!(files.len(), 3, "{files:?}");
        assert_eq!(files["limit.json"], "{\"maxItems\":5}\n");
        assert_eq!(files[OWN], format!("{own_header}{ITEM}of the user\n"));
        assert!(files.values().any(|text| *text == format!("{theirs}{ITEM}of the project\n")), "{files:?}");

        // Each setting holds once it is saved: nothing but the settings writer has run since.
        let set = |action| {
            host.settings_action(window, action).unwrap();
            host.flush_settings();
        };
        set(SettingsAction::SetMemoryMaxItems(1));
        assert_eq!(carried(&root)["limit.json"], "{\"maxItems\":1}\n");
        set(SettingsAction::SetMemoryInject(false));
        let mut silent: Vec<String> = carried(&root).into_values().collect();
        silent.sort();
        let mut headers = vec![own_header.to_owned(), theirs, String::from("{\"maxItems\":1}\n")];
        headers.sort();
        assert_eq!(silent, headers, "no memory is left for the engine to read");
        let kept = root.0.memory.read_memory(&project).unwrap();
        assert!(matches!(kept, RawReadOutcome::Bytes(kept) if kept.starts_with(b"- [x] of the project")));

        // An edit made while it is off is not carried either, and is there once it is on again.
        act(SettingsAction::SaveMemory(String::from("- changed\n")));
        assert_eq!(carried(&root)[OWN], own_header);
        set(SettingsAction::SetMemoryInject(true));
        assert_eq!(carried(&root)[OWN], format!("{own_header}{ITEM}changed\n"));
        act(SettingsAction::SaveMemory(String::new()));
        assert_eq!(carried(&root)[OWN], own_header, "what the user removed is gone from the next call on");
    }

    /// The file a chat in `directory` is given, below its header.
    fn carried_in(root: &Root, directory: &str) -> Option<String> {
        let key = codepuppy_workspace::MemoryContextKey::of_directory(&CanonicalDirectory::new(directory).unwrap());
        carried(root).get(&key.file_name()).map(|text| text.split_once('\n').unwrap().1.to_owned())
    }

    /// Opens `directory` in `window` and stores `text` as its project's memory.
    fn open_with_memory(host: &DesktopHost, root: &Root, window: WindowId, directory: &str, text: &str) {
        let attach = WorkspaceCommand::Attach {
            owner: ServerOwner::Managed,
            endpoint: None,
            directory: directory.to_owned(),
            window,
        };
        let open = host.core.borrow().workspace.service().handle(attach).unwrap().snapshot.open;
        let open = open.iter().find(|open| open.directory.as_str() == directory).unwrap();
        root.0.memory.commit_memory(&MemoryScope::Project(open.project.clone()), None, text.as_bytes()).unwrap();
        // Written outside the desktop, so it is told.
        host.refresh_memory();
    }

    #[test]
    fn a_closed_project_stops_and_starts_carrying_its_memory_with_the_others() {
        let root = Root::new("carried-closed");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        open_with_memory(&host, &root, window, "/work/open", "- [x] kept open\n");
        open_with_memory(&host, &root, WindowId::new(900), "/work/closed", "- [x] of a chat still running\n");
        host.flush_background();
        let close = WorkspaceCommand::CloseWindow { window: WindowId::new(900) };
        host.core.borrow().workspace.service().handle(close).unwrap();
        host.flush_background();

        let item = |text: &str| Some(format!("<!-- codepuppy-memory item -->\n{text}\n"));
        let both = || ["/work/open", "/work/closed"].map(|directory| carried_in(&root, directory));
        let all = [item("kept open"), item("of a chat still running")];
        assert_eq!(both(), all);
        for (inject, expected) in [(false, [(); 2].map(|()| Some(String::new()))), (true, all)] {
            host.settings_action(window, SettingsAction::SetMemoryInject(inject)).unwrap();
            host.flush_settings();
            assert_eq!(both(), expected);
        }
    }

    /// The user edits these files in other programs too. Nobody tells the application: it finds out by
    /// itself, as long as it is polled. A file that is removed is `foundation_proof_c5`'s.
    #[test]
    fn a_memory_file_that_is_changed_outside_is_followed_without_being_told() {
        const OWN: &str = "fbe36458120d71342f60b678619dd8fc.md";
        let root = Root::new("carried-outside");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        root.0.memory.commit_memory(&MemoryScope::UserPrivate, None, b"- [x] of the user\n").unwrap();
        open_with_memory(&host, &root, window, "/work/open", "- [x] of the project\n");
        host.flush_background();
        let project = MemoryScope::Project(host.workspaces_snapshot().open[0].project.clone());
        let own = || carried(&root).get(OWN).map(|text| text.split_once('\n').unwrap().1.to_owned());
        let both = || (own(), carried_in(&root, "/work/open"));
        let item = |text: &str| Some(format!("<!-- codepuppy-memory item -->\n{text}\n"));
        let nothing = || Some(String::new());
        let follows = |expected: (Option<String>, Option<String>)| {
            let deadline = Instant::now() + Duration::from_secs(30);
            while both() != expected {
                assert!(Instant::now() < deadline, "{:?} did not become {expected:?}", both());
                std::thread::sleep(Duration::from_millis(5));
                host.poll_background();
            }
        };
        assert_eq!(both(), (item("of the user"), item("of the project")));

        // Past the memory domain, as another program writes them.
        let edit = |scope: &MemoryScope, text: &str| {
            root.0.memory.commit_memory(scope, None, text.as_bytes()).unwrap();
        };
        // As long as before, so only what it says is different.
        edit(&project, "- [x] of the PROJECT\n");
        follows((item("of the user"), item("of the PROJECT")));
        // The last entry goes, in one file and then in the other.
        edit(&project, "");
        follows((item("of the user"), nothing()));
        edit(&MemoryScope::UserPrivate, "");
        follows((nothing(), nothing()));
        // What is written anew is carried again.
        edit(&MemoryScope::UserPrivate, "- [x] once more\n");
        follows((item("once more"), nothing()));

        // At rest nothing is left to do, and a memory that is switched off is not even followed.
        host.settings_action(window, SettingsAction::SetMemoryInject(false)).unwrap();
        host.flush_settings();
        edit(&MemoryScope::UserPrivate, "- [x] while it is off\n");
        let watched = Instant::now() + 3 * crate::application::background::TICK_EVERY;
        while Instant::now() < watched {
            host.poll_background();
            assert_eq!(both(), (nothing(), nothing()));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A look at a memory file that goes wrong says nothing about the memory: the engine keeps what it was given.
    #[test]
    fn a_memory_that_cannot_be_read_for_a_moment_stays_with_the_running_engine() {
        let root = Root::new("carried-closed-file");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        open_with_memory(&host, &root, window, "/work/open", "- [x] of the project\n");
        root.0.memory.commit_memory(&MemoryScope::UserPrivate, None, b"- [x] of the user\n").unwrap();
        host.refresh_memory();
        host.flush_background();
        let item = |text: &str| Some(format!("<!-- codepuppy-memory item -->\n{text}\n"));
        assert_eq!(carried_in(&root, "/work/open"), item("of the project"));

        let project = MemoryScope::Project(host.workspaces_snapshot().open[0].project.clone());
        let file = root.0.memory.path(&project);
        let [file, aside] = [file.clone(), file.with_extension("aside")].map(|path| path.to_str().unwrap().to_owned());
        let tool = |program, args: &[&str]| super::input::tests::run_tool(program, args, root.0.layout.root());
        // Another thing is in its place, and what it says there now nobody can read.
        tool("/bin/mv", &[&file, &aside]);
        tool("/bin/mkdir", &[&file]);
        host.settings_action(window, SettingsAction::SetMemoryMaxItems(7)).unwrap();
        host.refresh_memory();
        host.flush_background();
        assert_eq!(carried_in(&root, "/work/open"), item("of the project"), "it is no empty memory");
        // Off is off, whatever can be read.
        for inject in [false, true] {
            host.settings_action(window, SettingsAction::SetMemoryInject(inject)).unwrap();
            host.flush_background();
            assert_eq!(carried_in(&root, "/work/open").as_deref(), Some(""));
        }
        tool("/bin/rmdir", &[&file]);
        tool("/bin/mv", &[&aside, &file]);
        let deadline = Instant::now() + Duration::from_secs(30);
        while carried_in(&root, "/work/open") != item("of the project") {
            assert!(Instant::now() < deadline, "it is looked at again by itself");
            std::thread::sleep(Duration::from_millis(5));
            host.poll_background();
        }
    }

    /// The files of closed projects are known by what is in them alone. One that cannot be looked into may still tell a
    /// memory that was turned off: that is said, and it is made good by itself.
    #[test]
    fn a_memory_that_may_still_be_carried_after_it_was_turned_off_is_said_and_taken_back() {
        let root = Root::new("carried-closed-copy");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Memory)).unwrap();
        open_with_memory(&host, &root, WindowId::new(900), "/work/closed", "- [x] of a chat still running\n");
        host.flush_background();
        host.core
            .borrow()
            .workspace
            .service()
            .handle(WorkspaceCommand::CloseWindow { window: WindowId::new(900) })
            .unwrap();
        host.flush_background();
        let key =
            codepuppy_workspace::MemoryContextKey::of_directory(&CanonicalDirectory::new("/work/closed").unwrap());
        let copy = root.0.layout.root().join("memory-context").join(key.file_name());
        let mode =
            |mode| super::input::tests::run_tool("/bin/chmod", &[mode, copy.to_str().unwrap()], root.0.layout.root());
        let row = || match node(&host, window, "settings/memory-inject:row") {
            Some(Node::Component(codepuppy_ui::components::Component::SettingRow(row))) => row.status,
            other => panic!("{other:?}"),
        };
        mode("000");
        host.settings_action(window, SettingsAction::SetMemoryInject(false)).unwrap();
        host.flush_background();
        let said = row();
        mode("600");
        assert_eq!(said, codepuppy_ui::components::SaveStatus::Error, "{:?}", carried_in(&root, "/work/closed"));
        let deadline = Instant::now() + Duration::from_secs(30);
        while carried_in(&root, "/work/closed").as_deref() != Some("") || row() == said {
            assert!(Instant::now() < deadline, "{:?} {:?}", carried_in(&root, "/work/closed"), row());
            std::thread::sleep(Duration::from_millis(5));
            host.poll_background();
        }
    }

    #[test]
    fn memory_that_was_turned_off_stays_off_while_the_settings_cannot_be_read() {
        let root = Root::new("carried-unread");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        open_with_memory(&host, &root, window, "/work/open", "- [x] mine\n");
        host.flush_background();
        host.settings_action(window, SettingsAction::SetMemoryInject(false)).unwrap();
        host.flush_background();
        assert_eq!(carried_in(&root, "/work/open").as_deref(), Some(""));

        codepuppy_settings::Ports::commit_document(&root.0.settings, b"{ broken").unwrap();
        host.settings_action(window, SettingsAction::Reload).unwrap();
        host.flush_settings();
        host.refresh_memory();
        host.flush_background();
        assert!(host.settings_snapshot().ui.is_none());
        assert_eq!(carried_in(&root, "/work/open").as_deref(), Some(""));
    }

    #[test]
    fn a_choice_running_engines_cannot_hear_of_is_refused_and_can_be_made_again() {
        let root = Root::new("carried-refused");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        let other = host.open_window(Surface::Settings).window();
        for win in [window, other] {
            host.settings_action(win, SettingsAction::SelectSection(SettingsSectionTab::Memory)).unwrap();
        }
        host.flush_background();
        // A file where the folder belongs: nothing can be written where the engine reads.
        let folder = root.0.layout.root().join("memory-context");
        let ordinary = codepuppy_contracts::storage::Confidentiality::Ordinary;
        codepuppy_storage::write_durable(&folder, b"in the way", ordinary, &crate::PlatformWriteHardening).unwrap();
        let row_state = |win: WindowId, key: &str| {
            let Some(Node::Component(codepuppy_ui::components::Component::SettingRow(row))) = node(&host, win, key)
            else {
                panic!("missing setting row {key}");
            };
            (row.status, row.error.clone(), row.retry.is_some())
        };
        let blocked = codepuppy_ui::Message::AppDataBlocked;

        host.settings_action(window, SettingsAction::SetMemoryInject(false)).unwrap();
        host.flush_background();
        // Both windows show the sync error + retry button on both memory rows.
        for win in [window, other] {
            for key in ["settings/memory-inject:row", "settings/memory-max-items:row"] {
                assert_eq!(
                    row_state(win, key),
                    (codepuppy_ui::components::SaveStatus::Error, Some(blocked.into()), true),
                    "win={win:?} key={key}"
                );
            }
        }
        // Changing an unrelated setting must not clear the memory sync error.
        host.settings_action(window, SettingsAction::SetFontSize(19)).unwrap();
        host.flush_background();
        assert_eq!(refusal(&host, window), None);
        assert_eq!(row_state(other, "settings/memory-inject:row").0, codepuppy_ui::components::SaveStatus::Error);
        host.settings_action(window, SettingsAction::SaveMemory(String::from("- of the user\n"))).unwrap();
        host.flush_background();
        let said = node(&host, window, "settings/memory-status");
        assert!(
            matches!(said, Some(Node::Notice { message, .. }) if message == codepuppy_ui::Message::SettingsMemorySynced.key()),
            "saved memory text must be shown as saved even when engine copy sync fails: {said:?}"
        );

        // Retrying from the other window re-applies the stored value (`false`), never flipping it back to `true`.
        host.settings_action(other, SettingsAction::Retry(feature_settings::MEMORY_INJECT_KEY)).unwrap();
        host.flush_background();
        assert!(!host.settings_snapshot().ui.unwrap().value.memory.inject);
        assert_eq!(row_state(other, "settings/memory-inject:row").0, codepuppy_ui::components::SaveStatus::Error);

        // Once writable, Retry brings running engines into sync and clears the error across every window.
        super::input::tests::run_tool("/bin/rm", &["-f", "memory-context"], root.0.layout.root());
        host.settings_action(other, SettingsAction::Retry(feature_settings::MEMORY_INJECT_KEY)).unwrap();
        host.flush_background();
        assert!(!host.settings_snapshot().ui.unwrap().value.memory.inject);
        for win in [window, other] {
            assert_ne!(
                row_state(win, "settings/memory-inject:row").0,
                codepuppy_ui::components::SaveStatus::Error,
                "win={win:?}"
            );
        }

        // External hand-edit + Reload while memory-context/ is blocked surfaces the same row error.
        codepuppy_storage::write_durable(&folder, b"in the way", ordinary, &crate::PlatformWriteHardening).unwrap();
        let edited = serde_json::json!({
            "v": 1,
            "ui": {
                "general": { "releaseNotes": true, "followup": "queue", "showCustomAgents": false, "openFilesWith": "" },
                "appearance": { "fontSize": 19, "colorScheme": "system" },
                "keybinds": {},
                "memory": { "inject": true, "maxItems": 9 },
                "models": { "newChat": "" },
                "notifications": { "agent": true, "permissions": true, "errors": false },
                "sounds": {
                    "agentEnabled": true, "agent": "staplebops-01",
                    "permissionsEnabled": true, "permissions": "staplebops-02",
                    "errorsEnabled": true, "errors": "nope-03"
                }
            }
        });
        codepuppy_settings::Ports::commit_document(&root.0.settings, &serde_json::to_vec(&edited).unwrap()).unwrap();
        host.settings_action(window, SettingsAction::Reload).unwrap();
        host.flush_background();
        for win in [window, other] {
            assert_eq!(
                row_state(win, "settings/memory-max-items:row"),
                (codepuppy_ui::components::SaveStatus::Error, Some(blocked.into()), true),
                "external reload win={win:?}"
            );
        }

        // Once writable again, the background refresh (without Retry/Reload) syncs running engines and clears
        // the error on every open settings window.
        super::input::tests::run_tool("/bin/rm", &["-f", "memory-context"], root.0.layout.root());
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut cleared = false;
        while Instant::now() < deadline {
            host.poll_background();
            let all_ok = [window, other].into_iter().all(|win| {
                ["settings/memory-inject:row", "settings/memory-max-items:row"]
                    .into_iter()
                    .all(|key| row_state(win, key).0 != codepuppy_ui::components::SaveStatus::Error)
            });
            if all_ok {
                cleared = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(cleared, "background refresh must clear stale memory-context error once writable");
        let limit_file = folder.join(codepuppy_workspace::MEMORY_CONTEXT_LIMIT_FILE);
        let codepuppy_contracts::storage::RawReadOutcome::Bytes(bytes) =
            codepuppy_storage::read_raw(&limit_file).unwrap()
        else {
            panic!("expected limit.json after background refresh");
        };
        assert_eq!(String::from_utf8(bytes).unwrap().trim(), r#"{"maxItems":9}"#);
    }

    #[test]
    fn an_older_background_refresh_success_never_clears_a_newer_settings_sync_failure() {
        let root = Root::new("older-good-newer-bad");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        host.settings_action(window, SettingsAction::SelectSection(SettingsSectionTab::Memory)).unwrap();
        host.settings_action(window, SettingsAction::SetMemoryMaxItems(7)).unwrap();
        host.flush_background();

        // Queue a memory read whose run_and_carry refresh succeeds on the memory worker, leaving its completion unread.
        {
            let mut core = host.core.borrow_mut();
            core.settings.memory.submit(MemoryJob {
                purpose: MemoryPurpose::Observe(Some(window)),
                scope: MemoryScope::UserPrivate,
                request: MemoryRequest::Read,
            });
        }
        std::thread::sleep(Duration::from_millis(40));

        // Now block memory-context/ and submit a newer memory setting change on SettingsWriter without draining MemoryWorker first.
        let folder = root.0.layout.root().join("memory-context");
        super::input::tests::run_tool("/bin/rm", &["-rf", "memory-context"], root.0.layout.root());
        let ordinary = codepuppy_contracts::storage::Confidentiality::Ordinary;
        codepuppy_storage::write_durable(&folder, b"in the way", ordinary, &crate::PlatformWriteHardening).unwrap();
        host.settings_action(window, SettingsAction::SetMemoryMaxItems(3)).unwrap();
        host.flush_settings();

        // Now drain everything (including the older unread MemoryWorker success): the newer failure must remain!
        host.flush_background();
        let Some(Node::Component(codepuppy_ui::components::Component::SettingRow(row))) =
            node(&host, window, "settings/memory-max-items:row")
        else {
            panic!("missing memory-max-items row");
        };
        assert_eq!(
            row.status,
            codepuppy_ui::components::SaveStatus::Error,
            "older unread memory worker success must not clear newer settings sync failure"
        );
    }

    #[test]
    fn a_saved_scheme_ends_the_switch_it_was_picked_over_and_not_a_later_one() {
        let root = Root::new("scheme");
        let host = crate::desktop_host(&root.0, None).unwrap();
        let window = host.open_window(Surface::Settings).window();
        let mut core = host.core.borrow_mut();
        let switched = |core: &HostCore| core.windows.get(&window).unwrap().summary.theme;
        let picked = |core: &mut HostCore, edit, scheme| {
            core.own::<SettingsScope>().window(window).unwrap().scheme_edit = Some((edit, scheme));
        };
        let saved = |core: &mut HostCore, seq| {
            core.absorb(vec![WriteDone {
                window,
                seq,
                row: None,
                effect: WriteEffect::Committed { changed: true },
                memory_sync: None,
            }]);
        };
        core.windows.get_mut(&window).unwrap().switch_scheme(Some(ThemeChoice::Dark));
        assert_eq!(switched(&core), Some(ThemeChoice::Light));
        picked(&mut core, 7, ThemeChoice::Dark);
        saved(&mut core, 6);
        assert_eq!(switched(&core), Some(ThemeChoice::Light), "an earlier edit was not the pick");
        saved(&mut core, 7);
        assert_eq!(switched(&core), None);

        // Switched again while the next pick was on its way to the disk: the last thing done holds.
        core.own::<SettingsScope>().switch_scheme(window).unwrap();
        let first = switched(&core);
        picked(&mut core, 8, ThemeChoice::Light);
        core.own::<SettingsScope>().switch_scheme(window).unwrap();
        let last = switched(&core);
        assert_ne!(last, first);
        saved(&mut core, 8);
        assert_eq!(switched(&core), last);
    }
}
