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

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::primitives::RevisionToken;
use codepuppy_contracts::settings::{SettingsAuthority, SettingsWriteError};
use feature_settings::FeatureAction as SettingsAction;

use crate::bindings::settings::{DesktopSettings, SettingsEffect, apply};
use crate::runtime::{DrainOutcome, LaneOutcome, SerialLane};

/// Edits that can wait for the writer at once; a full queue refuses instead of blocking input.
pub const QUEUE_CAPACITY: usize = 64;

/// One queued settings action of one window.
#[derive(Debug)]
pub struct WriteJob {
    pub window: WindowId,
    /// The authority the window showed when the user acted.
    pub base: Option<SettingsAuthority>,
    pub action: SettingsAction,
}

/// What a queued action did, for the window that asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteDone {
    pub window: WindowId,
    /// The edit's place among every edit handed to the writer.
    pub seq: u64,
    pub effect: SettingsEffect,
}

/// The writer's own state: the queue it writes through and the per-window chain of commits.
struct WriterState {
    service: Arc<DesktopSettings>,
    /// window → (the base revision its last commit was queued against, what that commit produced).
    chain: BTreeMap<WindowId, (Option<RevisionToken>, SettingsAuthority)>,
}

impl WriteDone {
    /// An edit that did not reach the disk as far as anyone knows: it was not accepted, or the
    /// writer ended before it. The next edit names the revision the window shows, so one that did
    /// commit is never overwritten blind.
    const fn refused((window, seq): (WindowId, u64)) -> WriteDone {
        WriteDone { window, seq, effect: SettingsEffect::Refused(SettingsWriteError::WriteFailed) }
    }
}

impl WriterState {
    fn run(&mut self, job: WriteJob) -> SettingsEffect {
        let named = job.base.as_ref().map(|base| base.revision.clone());
        let base = match self.chain.get(&job.window) {
            // The window has not shown its own last commit yet: build on what it produced.
            Some((from, produced)) if *from == named => Some(produced.clone()),
            _ => job.base,
        };
        let (effect, produced) = apply(&self.service, base.as_ref(), &job.action);
        if let Some(produced) = produced {
            self.chain.insert(job.window, (named, produced));
        }
        effect
    }
}

/// The host's handle on the background writer.
pub struct SettingsWriter {
    /// Each accepted edit is known by its window and number.
    lane: SerialLane<SettingsEffect, (WindowId, u64)>,
    /// The writer's chain of commits; only the lane's worker uses it, one job at a time.
    state: Arc<Mutex<WriterState>>,
    /// Refusals of jobs the lane did not accept.
    local: Vec<WriteDone>,
    /// The number of the last edit handed over.
    seq: u64,
}

impl SettingsWriter {
    pub fn start(service: Arc<DesktopSettings>) -> SettingsWriter {
        SettingsWriter {
            lane: SerialLane::start("codepuppy-settings-writer", QUEUE_CAPACITY),
            state: Arc::new(Mutex::new(WriterState { service, chain: BTreeMap::new() })),
            local: Vec::new(),
            seq: 0,
        }
    }

    /// Queues `job`. Never waits for a commit; a full or stopped writer refuses the job.
    pub fn submit(&mut self, job: WriteJob) {
        self.seq += 1;
        let edit = (job.window, self.seq);
        let state = Arc::clone(&self.state);
        let run = move || state.lock().unwrap_or_else(PoisonError::into_inner).run(job);
        if self.lane.submit(edit, run).is_err() {
            self.local.push(WriteDone::refused(edit));
        }
    }

    /// What `ended` and the refusals since the last drain did, in the order the edits were made.
    fn settled(&mut self, ended: Vec<LaneOutcome<SettingsEffect, (WindowId, u64)>>) -> Vec<WriteDone> {
        let mut ready = std::mem::take(&mut self.local);
        ready.extend(ended.into_iter().map(|outcome| match outcome {
            LaneOutcome::Completed { meta: (window, seq), result: effect } => WriteDone { window, seq, effect },
            LaneOutcome::Aborted { meta } => WriteDone::refused(meta),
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

    /// [`Self::finish`] for as long as `deadline` allows; the jobs left are counted. For the end of
    /// the application.
    pub fn finish_until(&mut self, deadline: Instant) -> DrainOutcome<WriteDone> {
        let DrainOutcome { ended, unconfirmed } = self.lane.finish_until(deadline);
        DrainOutcome { ended: self.settled(ended), unconfirmed }
    }

    /// Accepts nothing more; what was accepted still runs.
    pub fn close(&mut self) {
        self.lane.close();
    }

    /// Waits until `deadline` for the worker to end and leaves it behind if it does not.
    pub fn stop_until(&mut self, deadline: Instant) -> bool {
        self.lane.stop_until(deadline)
    }

    /// Jobs queued and not yet drained.
    pub fn pending(&self) -> usize {
        self.lane.pending() + self.local.len()
    }
}
