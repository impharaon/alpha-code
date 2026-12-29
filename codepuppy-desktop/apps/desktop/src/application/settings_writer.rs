//! Background settings writes. A window's settings action is queued on a bounded lane and run by
//! one writer thread against the settings domain's serial queue, so a commit and its fsync never
//! run inside a frame or an input handler. A full or stopped lane refuses the edit; it is never
//! committed on the caller's thread. Results come back on a second channel that the
//! host drains when a window polls; until then every window keeps showing the last published
//! snapshot.
//!
//! A window may change the same setting again while the first change waits: it is written once, as the last one has it,
//! and both end as that did. What an edit is made to, when the window has not been shown its last one
//! yet, is the settings domain's to say ([`codepuppy_settings::ShownTo`]).
//!
//! Every edit is numbered in the order it was made, refused ones included: an edit the full queue
//! refused is known before the older ones ahead of it have landed, and the number is what tells
//! the host which of the two a window heard last.
//!
//! [`CapabilityDesk`] keeps what the windows know of the capability document (`config.jsonc`), which
//! another writer commits: the text as last read and which texts are on their way to it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::settings::{SettingsAuthority, SettingsWriteError};
use codepuppy_engine::configuration::InEffect;
use codepuppy_engine::{ConfigDiagnostic, retired_spellings};
use codepuppy_settings::{
    CapabilityDocument, CapabilityDraft, CapabilityEditError, CapabilityEditService, DomainError as SettingsError,
    Written,
};
use codepuppy_storage::CapabilityConfigFileStore;
use codepuppy_ui::I18nCatalog;
use feature_settings::{CapabilityDocumentView, FeatureAction as SettingsAction};

use super::HostError;
use super::memory_worker::MemorySyncOutcome;
use crate::bindings::settings::{
    DesktopSettings, SettingsEffect, apply, capability_view, configuration_fault, set_new_chat_model,
};
use crate::composition::local::MemoryContext;
use crate::runtime::{LaneGauge, LaneOutcome, LeftWork, SerialLane, TaskSubmitError, WriteGate};

/// Edits that can wait for the writer at once; a full queue refuses instead of blocking input.
pub const QUEUE_CAPACITY: usize = 64;

/// What a window has written into the settings.
#[derive(Debug)]
pub enum SettingsEdit {
    /// What their page asks for.
    Page(SettingsAction),
    /// The model new chats start on, which the page of the models offers.
    NewChatModel(String),
}

/// One queued settings edit of one window.
#[derive(Debug)]
pub struct WriteJob {
    pub window: WindowId,
    /// The authority the window showed when the user acted.
    pub base: Option<SettingsAuthority>,
    pub edit: SettingsEdit,
}

/// What a queued edit did, for the window that asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteDone {
    pub window: WindowId,
    /// The edit's place among every edit handed to the writer.
    pub seq: u64,
    /// The row of the page that says how it went; the page itself does for `None`.
    pub row: Option<&'static str>,
    pub effect: SettingsEffect,
    /// Whether `memory-context/` was brought into sync with the committed or reloaded memory settings.
    pub memory_sync: Option<MemorySyncOutcome>,
}

/// Outcome of one job on the settings writer lane.
#[derive(Clone, Debug)]
struct WriteOutcome {
    effect: SettingsEffect,
    memory_sync: Option<MemorySyncOutcome>,
}

/// The window an accepted edit is of, its number and its row ([`WriteDone`]).
type Edit = (WindowId, u64, Option<&'static str>);

/// What the writer writes through.
struct WriterState {
    service: Arc<DesktopSettings>,
    /// What running engines read of the memory; `None` until the composition connects it.
    context: Option<Arc<MemoryContext>>,
}

/// The changes a window made of one setting while none of them was written.
#[derive(Default)]
enum SameSetting {
    /// The last of them.
    Waits(Box<WriteJob>),
    #[default]
    Begun,
    Ended(WriteOutcome),
}

impl WriteDone {
    /// An edit that did not reach the disk as far as anyone knows, for `reason`: it was not accepted, or the
    /// writer ended before it. The next edit names the revision the window shows, so one that did
    /// commit is never overwritten blind.
    const fn refused((window, seq, row): Edit, reason: HostError) -> WriteDone {
        WriteDone { window, seq, row, effect: SettingsEffect::Refused(reason), memory_sync: None }
    }
}

impl WriterState {
    fn run(&self, job: WriteJob) -> WriteOutcome {
        let shown = self.service.shown_to(job.window, job.base);
        let effect = match &job.edit {
            SettingsEdit::Page(action) => apply(&self.service, shown, action),
            SettingsEdit::NewChatModel(reference) => set_new_chat_model(shown, reference),
        };
        // Whether and how much memory goes along holds for engines that run already.
        let carries = matches!(&job.edit, SettingsEdit::Page(action) if action.sets_memory());
        let can_sync = match &effect {
            SettingsEffect::Committed { .. } => true,
            SettingsEffect::Read => self.service.shared_snapshot().ui.is_some(),
            SettingsEffect::Refused(_) => false,
        };
        let memory_sync = self.context.as_ref().filter(|_| carries && can_sync).map(|context| {
            let (seq, res) = context.refresh_numbered();
            MemorySyncOutcome { seq, result: res.map_err(|failure| SettingsError::Unwritten(failure).into()) }
        });
        WriteOutcome { effect, memory_sync }
    }

    /// Writes what `same` has by now, unless an earlier one of these changes did.
    fn run_same(&self, same: &Mutex<SameSetting>) -> WriteOutcome {
        let lock = || same.lock().unwrap_or_else(PoisonError::into_inner);
        let first = std::mem::replace(&mut *lock(), SameSetting::Begun);
        let outcome = match first {
            SameSetting::Waits(job) => self.run(*job),
            SameSetting::Ended(outcome) => outcome,
            // The worker ended on it.
            SameSetting::Begun => {
                WriteOutcome { effect: SettingsEffect::Refused(HostError::Interrupted), memory_sync: None }
            }
        };
        *lock() = SameSetting::Ended(outcome.clone());
        outcome
    }
}

/// The capability editor of one data root.
pub type DesktopCapabilities = CapabilityEditService<CapabilityConfigFileStore>;

/// The capability document as the windows edit it. A window's text is its own draft; what is known here
/// is the stored text it is compared with. Reads and saves run on a background lane, never here.
#[derive(Default)]
pub struct CapabilityDesk {
    /// `None` until the composition connects the editor: no page then offers one.
    service: Option<Arc<DesktopCapabilities>>,
    /// The document as last read; `None` until a window asked for it.
    stored: Option<Result<CapabilityDocument, CapabilityEditError>>,
    /// What the engine is not given of it.
    ignored: Vec<ConfigDiagnostic>,
    /// The connectors and agents of the last one that had an effect, by which the engines go on.
    written: Written,
    /// The texts on their way to the disk.
    saving: Vec<(WindowId, String)>,
}

impl CapabilityDesk {
    pub fn connect(&mut self, service: DesktopCapabilities) {
        self.service = Some(Arc::new(service));
    }

    pub fn service(&self) -> Option<Arc<DesktopCapabilities>> {
        self.service.clone()
    }

    /// The document with what was typed over it in the window it is shown in. What is stored counts from
    /// `in_effect` on.
    pub fn view(&self, draft: Option<&CapabilityDraft>, in_effect: InEffect) -> Option<CapabilityDocumentView> {
        let saving = draft.is_some_and(|draft| self.saving.iter().any(|(_, text)| text == draft.text()));
        let file = self.service.as_ref()?.ports().path();
        self.stored.as_ref().map(|stored| capability_view(stored, draft, saving, file, in_effect))
    }

    /// Why what was last read has no effect, or not all of it: the engine goes on with the last one it could use, or
    /// without the parts it does not know.
    pub fn fault(&self, catalog: &I18nCatalog) -> Option<String> {
        configuration_fault(self.stored.as_ref()?, &self.ignored, catalog)
    }

    /// The document was read again.
    pub fn read(&mut self, found: Result<CapabilityDocument, CapabilityEditError>) {
        self.ignored = found.as_ref().map(|document| retired_spellings(&document.text)).unwrap_or_default();
        if let Some(usable) = found.as_ref().ok().filter(|document| document.is_usable) {
            self.written.clone_from(&usable.written);
        }
        self.stored = Some(found);
    }

    pub const fn written(&self) -> &Written {
        &self.written
    }

    /// The text of the document, which is what is typed over; the reason why there is none while none was read.
    pub fn stored(&self) -> Result<&str, HostError> {
        match &self.stored {
            None => Err(SettingsError::Write(SettingsWriteError::ReadFailed).into()),
            Some(Err(error)) => Err(error.clone().into()),
            Some(Ok(stored)) => Ok(&stored.text),
        }
    }

    /// Whether an earlier text of `window` is still on its way.
    pub fn is_saving(&self, window: WindowId) -> bool {
        self.saving.iter().any(|(saving, _)| *saving == window)
    }

    /// `text` of `window` is on its way to the disk.
    pub fn begin_save(&mut self, window: WindowId, text: String) {
        self.saving.push((window, text));
    }

    /// The save of `window` ended, however it did.
    pub fn save_ended(&mut self, window: WindowId) {
        self.saving.retain(|(saving, _)| *saving != window);
    }

    /// Forgets the document and every edit of it; the editor stays connected.
    pub fn reset(&mut self) {
        *self = Self { service: self.service.take(), ..Self::default() };
    }
}

/// The host's handle on the background writer.
pub struct SettingsWriter {
    lane: SerialLane<WriteOutcome, Edit>,
    /// Only the lane's worker uses it, one job at a time.
    state: Arc<Mutex<WriterState>>,
    /// The last changes of each setting a window made.
    same: BTreeMap<(WindowId, &'static str), Arc<Mutex<SameSetting>>>,
    /// Refusals of jobs the lane did not accept.
    local: Vec<WriteDone>,
    /// The number of the last edit handed over.
    seq: u64,
    /// The capability document, whose edits are numbered with the others.
    pub capability: CapabilityDesk,
}

impl SettingsWriter {
    /// Starts the writer of what lies behind `writes`.
    pub fn start(service: Arc<DesktopSettings>, writes: Arc<WriteGate>) -> SettingsWriter {
        SettingsWriter {
            lane: SerialLane::start_behind("codepuppy-settings-writer", QUEUE_CAPACITY, Some(writes)),
            state: Arc::new(Mutex::new(WriterState { service, context: None })),
            same: BTreeMap::new(),
            local: Vec::new(),
            seq: 0,
            capability: CapabilityDesk::default(),
        }
    }

    /// Brings `context` up to date with every memory setting this writer saves from now on.
    pub fn connect_memory(&self, context: Arc<MemoryContext>) {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).context = Some(context);
    }

    /// The number of an edit another writer commits, so its refusal keeps its place among the others.
    pub const fn number_edit(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// Queues `job` and returns its number. Never waits for a commit; a full or stopped writer refuses the
    /// job.
    pub fn submit(&mut self, job: WriteJob) -> u64 {
        let row = match &job.edit {
            SettingsEdit::Page(action) => action.saving_row(),
            SettingsEdit::NewChatModel(_) => None,
        };
        let edit = (job.window, self.number_edit(), row);
        let state = Arc::clone(&self.state);
        let accepted = match row {
            None => {
                // It may be of several settings: what is changed after it stays after it.
                self.same.retain(|(window, _), _| *window != job.window);
                self.lane.submit(edit, move || state.lock().unwrap_or_else(PoisonError::into_inner).run(job))
            }
            Some(row) => {
                let known = self.same.entry((job.window, row)).or_default();
                // Held from the look until the change is in it, for the writer may be at it at any moment.
                let mut same = known.lock().unwrap_or_else(PoisonError::into_inner);
                if !matches!(*same, SameSetting::Waits(_)) {
                    drop(same);
                    *known = Arc::default();
                    same = known.lock().unwrap_or_else(PoisonError::into_inner);
                }
                let of_all = Arc::clone(known);
                let write = move || state.lock().unwrap_or_else(PoisonError::into_inner).run_same(&of_all);
                self.lane.submit(edit, write).inspect(|()| *same = SameSetting::Waits(Box::new(job)))
            }
        };
        if let Err(refused) = accepted {
            self.local.push(WriteDone::refused(refused.meta, refused.reason.into()));
        }
        edit.1
    }

    /// Has the settings read once more behind the edits before it: another program may have written them. A full or
    /// stopped writer leaves what is known. `window` is where the user is.
    pub fn read_again(&mut self, window: WindowId) {
        let state = Arc::clone(&self.state);
        let job = WriteJob { window, base: None, edit: SettingsEdit::Page(SettingsAction::Reload) };
        let run = move || state.lock().unwrap_or_else(PoisonError::into_inner).run(job);
        let look = (window, self.number_edit(), None);
        self.lane.submit(look, run).ok();
    }

    /// What `ended` and the refusals since the last drain did, in the order the edits were made.
    fn settled(&mut self, ended: Vec<LaneOutcome<WriteOutcome, Edit>>) -> Vec<WriteDone> {
        let mut ready = std::mem::take(&mut self.local);
        ready.extend(ended.into_iter().map(|outcome| match outcome {
            LaneOutcome::Completed { meta: (window, seq, row), result: WriteOutcome { effect, memory_sync } } => {
                WriteDone { window, seq, row, effect, memory_sync }
            }
            LaneOutcome::Aborted { meta } => WriteDone::refused(meta, HostError::Interrupted),
            LaneOutcome::NotBegun { meta } => WriteDone::refused(meta, TaskSubmitError::WorkerStopped.into()),
        }));
        ready.sort_by_key(|done| done.seq);
        if self.lane.pending() == 0 {
            self.same.clear();
        }
        ready
    }

    /// Results that are ready now, in submission order. Never waits.
    pub fn drain(&mut self) -> Vec<WriteDone> {
        let ended = self.lane.drain();
        self.settled(ended)
    }

    /// Waits for every queued job and returns all results. Off the frame path only: tests,
    /// the headless smoke run and shutdown.
    pub fn finish(&mut self) -> Vec<WriteDone> {
        let ended = self.lane.finish();
        self.settled(ended)
    }

    /// [`Self::finish`] for as long as `deadline` allows. For the end of the application.
    pub fn finish_until(&mut self, deadline: Instant) -> Vec<WriteDone> {
        let ended = self.lane.finish_until(deadline);
        self.settled(ended)
    }

    /// How every job ended that is left once the writer was stopped, counted in `left`.
    pub fn end(&mut self, left: &mut LeftWork) -> Vec<WriteDone> {
        let ended = self.lane.end();
        left.count(&ended);
        self.settled(ended)
    }

    /// Accepts nothing more; what was accepted still runs.
    pub fn close(&mut self) {
        self.lane.close();
    }

    /// Waits until `deadline` for the worker to end and leaves it behind if it does not.
    pub fn stop_until(&mut self, deadline: Instant) -> bool {
        self.lane.stop_until(deadline)
    }

    /// Where the writer's edits are, for the diagnostics.
    pub fn gauge(&self) -> Arc<LaneGauge> {
        self.lane.gauge()
    }

    /// Jobs queued and not yet drained.
    pub fn pending(&self) -> usize {
        self.lane.pending() + self.local.len()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::primitives::MutationFailure;
    use codepuppy_contracts::storage::{RawReadOutcome, StorageFailure};

    use super::*;
    use crate::composition::SettingsPortsBox;

    /// A settings document that is written as fast as it can be.
    #[derive(Default)]
    struct InMemory(Mutex<Option<Vec<u8>>>);

    impl codepuppy_settings::Ports for InMemory {
        fn read_document(&self) -> Result<RawReadOutcome, StorageFailure> {
            Ok(self.0.lock().unwrap().clone().map_or(RawReadOutcome::Missing, RawReadOutcome::Bytes))
        }

        fn commit_document(&self, bytes: &[u8]) -> Result<(), MutationFailure<StorageFailure>> {
            *self.0.lock().unwrap() = Some(bytes.to_vec());
            Ok(())
        }
    }

    /// The writer takes the first change at any moment, also while the second one is handed over: whichever it is, the
    /// last change is the one that is kept, and what is said of it is true.
    #[test]
    fn of_two_quick_changes_of_one_row_the_later_one_is_kept_wherever_the_writer_is_with_the_first() {
        let service = Arc::new(DesktopSettings::new(SettingsPortsBox::new(Box::new(InMemory::default()))));
        service.reload().unwrap();
        let mut writer = SettingsWriter::start(Arc::clone(&service), Arc::default());
        let window = WindowId::new(1);
        let kept = || service.shared_snapshot().ui.clone().unwrap();
        let mut lost = Vec::new();
        for round in 0..60_000_u32 {
            let base = kept();
            let limits = [round % 13 + 1, round % 13 + 20];
            for (limit, after) in limits.into_iter().zip([0, round % 400]) {
                (0..after).for_each(|_| std::hint::spin_loop());
                let edit = SettingsEdit::Page(SettingsAction::SetMemoryMaxItems(limit));
                writer.submit(WriteJob { window, base: Some(base.clone()), edit });
            }
            let done = writer.finish();
            assert!(done.iter().all(|done| matches!(done.effect, SettingsEffect::Committed { .. })), "{done:?}");
            if kept().value.memory.max_items != limits[1] {
                lost.push(round);
            }
        }
        assert!(lost.is_empty(), "told as kept and lost: {} of 60000, first {:?}", lost.len(), lost.first());
    }
}
