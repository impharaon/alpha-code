//! Background settings writes. A window's settings action is queued on a bounded lane and run by
//! one writer thread against the settings domain's serial queue, so a commit and its fsync never
//! run inside a frame or an input handler. A full or stopped lane refuses the edit; it is never
//! committed on the caller's thread. Results come back on a second channel that the
//! host drains when a window polls; until then every window keeps showing the last published
//! snapshot.
//!
//! A window that queues several edits before it has seen its first one land would otherwise
//! submit them all against the same, now stale, revision. The writer remembers what each window's
//! last commit produced and uses it as the base of the next edit that still names the old one.
//!
//! Every edit is numbered in the order it was made, refused ones included: an edit the full queue
//! refused is known before the older ones ahead of it have landed, and the number is what tells
//! the host which of the two a window heard last.
//!
//! [`CapabilityDesk`] keeps what the windows know of the capability document (`config.jsonc`), which
//! another writer commits: the text as last read and what each window's edit of it started from.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::primitives::RevisionToken;
use codepuppy_contracts::settings::{SettingsAuthority, SettingsWriteError};
use codepuppy_settings::{
    CapabilityDocument, CapabilityEditError, CapabilityEditService, DomainError as SettingsError,
};
use codepuppy_storage::CapabilityConfigFileStore;
use feature_settings::{CapabilityDocumentView, FeatureAction as SettingsAction};

use super::HostError;
use crate::bindings::settings::{DesktopSettings, SettingsEffect, apply, capability_view, set_new_chat_model};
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
}

/// The window an accepted edit is of, its number and its row ([`WriteDone`]).
type Edit = (WindowId, u64, Option<&'static str>);

/// The writer's own state: the queue it writes through and the per-window chain of commits.
struct WriterState {
    service: Arc<DesktopSettings>,
    /// window → (the base revision its last commit was queued against, what that commit produced).
    chain: BTreeMap<WindowId, (Option<RevisionToken>, SettingsAuthority)>,
    /// What running engines read of the memory; `None` until the composition connects it.
    context: Option<Arc<MemoryContext>>,
}

impl WriteDone {
    /// An edit that did not reach the disk as far as anyone knows, for `reason`: it was not accepted, or the
    /// writer ended before it. The next edit names the revision the window shows, so one that did
    /// commit is never overwritten blind.
    const fn refused((window, seq, row): Edit, reason: HostError) -> WriteDone {
        WriteDone { window, seq, row, effect: SettingsEffect::Refused(reason) }
    }
}

impl WriterState {
    fn run(&mut self, job: WriteJob) -> SettingsEffect {
        let named = job.base.as_ref().map(|base| base.revision.clone());
        let stored = self.service.shared_snapshot().ui.as_ref().map(|ui| ui.revision.clone());
        let base = match self.chain.get(&job.window) {
            // The window has not shown its own last commit yet: build on what it produced. What the window
            // names may be what is stored once more, as after a clear: then that commit is gone.
            Some((from, produced)) if *from == named && stored != named => Some(produced.clone()),
            _ => job.base,
        };
        let (effect, produced) = match &job.edit {
            SettingsEdit::Page(action) => apply(&self.service, base.as_ref(), action),
            SettingsEdit::NewChatModel(reference) => set_new_chat_model(&self.service, base.as_ref(), reference),
        };
        if let Some(produced) = produced {
            self.chain.insert(job.window, (named, produced));
        }
        // Whether and how much memory goes along holds for engines that run already. A choice they do
        // not hear of did not take effect, and making it again tries again.
        let carries = matches!(
            job.edit,
            SettingsEdit::Page(
                SettingsAction::SetMemoryInject(_) | SettingsAction::SetMemoryMaxItems(_) | SettingsAction::Repair
            )
        );
        let context = self.context.as_ref().filter(|_| carries && matches!(effect, SettingsEffect::Committed { .. }));
        match context.map(|context| context.refresh()) {
            Some(Err(failure)) => SettingsEffect::Refused(SettingsError::Unwritten(failure).into()),
            _ => effect,
        }
    }
}

/// The capability editor of one data root.
pub type DesktopCapabilities = CapabilityEditService<CapabilityConfigFileStore>;

/// The capability document as the windows edit it. A window's text is its own draft; what is known here
/// is the stored text it is compared with and the revision it was typed over. Reads and saves run on a
/// background lane, never here.
#[derive(Default)]
pub struct CapabilityDesk {
    /// `None` until the composition connects the editor: no page then offers one.
    service: Option<Arc<DesktopCapabilities>>,
    /// The document as last read; `None` until a window asked for it.
    stored: Option<Result<CapabilityDocument, CapabilityEditError>>,
    /// window → the revision its text was typed over, once the stored document moved on from it.
    typed_over: BTreeMap<WindowId, RevisionToken>,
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

    /// The document with `typed`, the text of the window it is shown in.
    pub fn view(&self, typed: Option<&String>) -> Option<CapabilityDocumentView> {
        let saving = typed.is_some_and(|typed| self.saving.iter().any(|(_, text)| text == typed));
        let file = self.service.as_ref()?.ports().path();
        self.stored.as_ref().map(|stored| capability_view(stored, typed, saving, file))
    }

    /// Whether what was last read has no effect: the engine goes on with the last one it could use.
    pub fn is_broken(&self) -> bool {
        match &self.stored {
            None => false,
            Some(Ok(stored)) => !stored.is_usable,
            Some(Err(_)) => true,
        }
    }

    /// The document was read again. Every window of `typing` has a text of its own: it stays an edit of
    /// what that window showed when it was typed, so saving it over anything newer is a conflict.
    pub fn read(
        &mut self,
        found: Result<CapabilityDocument, CapabilityEditError>,
        typing: impl IntoIterator<Item = WindowId>,
    ) {
        let typing: Vec<WindowId> = typing.into_iter().collect();
        self.typed_over.retain(|window, _| typing.contains(window));
        if let Some(Ok(before)) = &self.stored {
            for window in typing {
                self.typed_over.entry(window).or_insert_with(|| before.revision.clone());
            }
        }
        self.stored = Some(found);
    }

    /// Whether an earlier text of `window` is still on its way.
    pub fn is_saving(&self, window: WindowId) -> bool {
        self.saving.iter().any(|(saving, _)| *saving == window)
    }

    /// Takes `text` of `window` for saving and returns the revision it is an edit of; the reason why there
    /// is none while no document it could be an edit of was read.
    pub fn begin_save(&mut self, window: WindowId, text: &str) -> Result<RevisionToken, HostError> {
        let shown = match &self.stored {
            None => return Err(SettingsError::Write(SettingsWriteError::ReadFailed).into()),
            Some(Err(error)) => return Err(error.clone().into()),
            Some(Ok(stored)) => stored.revision.clone(),
        };
        let base = self.typed_over.get(&window).cloned().unwrap_or(shown);
        self.saving.push((window, text.to_owned()));
        Ok(base)
    }

    /// The save of `window` ended, however it did. Its text is an edit of the document read since.
    pub fn save_ended(&mut self, window: WindowId) {
        self.saving.retain(|(saving, _)| *saving != window);
        self.typed_over.remove(&window);
    }

    /// Forgets the document and every edit of it; the editor stays connected.
    pub fn reset(&mut self) {
        *self = Self { service: self.service.take(), ..Self::default() };
    }
}

/// The host's handle on the background writer.
pub struct SettingsWriter {
    lane: SerialLane<SettingsEffect, Edit>,
    /// The writer's chain of commits; only the lane's worker uses it, one job at a time.
    state: Arc<Mutex<WriterState>>,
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
            state: Arc::new(Mutex::new(WriterState { service, chain: BTreeMap::new(), context: None })),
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
        let run = move || state.lock().unwrap_or_else(PoisonError::into_inner).run(job);
        if let Err(refused) = self.lane.submit(edit, run) {
            self.local.push(WriteDone::refused(refused.meta, refused.reason.into()));
        }
        edit.1
    }

    /// What `ended` and the refusals since the last drain did, in the order the edits were made.
    fn settled(&mut self, ended: Vec<LaneOutcome<SettingsEffect, Edit>>) -> Vec<WriteDone> {
        let mut ready = std::mem::take(&mut self.local);
        ready.extend(ended.into_iter().map(|outcome| match outcome {
            LaneOutcome::Completed { meta: (window, seq, row), result: effect } => {
                WriteDone { window, seq, row, effect }
            }
            LaneOutcome::Aborted { meta } => WriteDone::refused(meta, HostError::Interrupted),
            LaneOutcome::NotBegun { meta } => WriteDone::refused(meta, TaskSubmitError::WorkerStopped.into()),
        }));
        ready.sort_by_key(|done| done.seq);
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
