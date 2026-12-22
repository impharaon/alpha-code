//! Background settings writes. A window's settings action is queued on a bounded channel and run
//! by one writer thread against the settings domain's serial queue, so a commit and its fsync
//! never run inside a frame or an input handler. Results come back on a second channel that the
//! host drains when a window polls; until then every window keeps showing the last published
//! snapshot.
//!
//! A window that queues several edits before it has seen its first one land would otherwise
//! submit them all against the same, now stale, revision. The writer remembers what each window's
//! last commit produced and uses it as the base of the next edit that still names the old one.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::JoinHandle;

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::primitives::RevisionToken;
use codepuppy_contracts::settings::{SettingsAuthority, SettingsWriteError};
use feature_settings::FeatureAction as SettingsAction;

use crate::bindings::settings::{DesktopSettings, SettingsEffect, apply};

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
    pub effect: SettingsEffect,
}

/// The writer's own state: the queue it writes through and the per-window chain of commits.
struct WriterState {
    service: Arc<DesktopSettings>,
    /// window → (the base revision its last commit was queued against, what that commit produced).
    chain: BTreeMap<WindowId, (Option<RevisionToken>, SettingsAuthority)>,
}

impl WriterState {
    fn run(&mut self, job: WriteJob) -> WriteDone {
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
        WriteDone { window: job.window, effect }
    }
}

enum Mode {
    /// The writer thread owns the state; jobs go to it.
    Thread(SyncSender<WriteJob>),
    /// No thread could be started: jobs run when they are submitted.
    Inline(WriterState),
    /// Shutting down: no further jobs.
    Stopped,
}

/// The host's handle on the background writer.
pub struct SettingsWriter {
    mode: Mode,
    thread: Option<JoinHandle<()>>,
    done: Receiver<WriteDone>,
    /// Inline results, and refusals of jobs that never reached the writer.
    local: Vec<WriteDone>,
    /// Jobs handed to the writer whose result has not been drained.
    in_flight: usize,
}

impl SettingsWriter {
    pub fn start(service: Arc<DesktopSettings>) -> SettingsWriter {
        let (jobs, inbox) = mpsc::sync_channel::<WriteJob>(QUEUE_CAPACITY);
        let (results, done) = mpsc::channel::<WriteDone>();
        let mut state = WriterState { service: Arc::clone(&service), chain: BTreeMap::new() };
        let spawned = std::thread::Builder::new().name(String::from("codepuppy-settings-writer")).spawn(move || {
            for job in inbox {
                if results.send(state.run(job)).is_err() {
                    break;
                }
            }
        });
        let (mode, thread) = match spawned {
            Ok(handle) => (Mode::Thread(jobs), Some(handle)),
            Err(_) => (Mode::Inline(WriterState { service, chain: BTreeMap::new() }), None),
        };
        SettingsWriter { mode, thread, done, local: Vec::new(), in_flight: 0 }
    }

    /// Queues `job`. Never waits for a commit; a full or stopped writer refuses the job.
    pub fn submit(&mut self, job: WriteJob) {
        match &mut self.mode {
            Mode::Thread(jobs) => match jobs.try_send(job) {
                Ok(()) => self.in_flight += 1,
                Err(TrySendError::Full(job) | TrySendError::Disconnected(job)) => self.local.push(WriteDone {
                    window: job.window,
                    effect: SettingsEffect::Refused(SettingsWriteError::WriteFailed),
                }),
            },
            Mode::Inline(state) => self.local.push(state.run(job)),
            Mode::Stopped => self.local.push(WriteDone {
                window: job.window,
                effect: SettingsEffect::Refused(SettingsWriteError::WriteFailed),
            }),
        }
    }

    /// Results that are ready now, in submission order. Never waits.
    pub fn drain(&mut self) -> Vec<WriteDone> {
        let mut ready = std::mem::take(&mut self.local);
        while let Ok(done) = self.done.try_recv() {
            self.in_flight = self.in_flight.saturating_sub(1);
            ready.push(done);
        }
        ready
    }

    /// Waits for every queued job and returns all results. Off the frame path only: tests,
    /// the headless smoke run and shutdown.
    pub fn finish(&mut self) -> Vec<WriteDone> {
        let mut ready = self.drain();
        while self.in_flight > 0 {
            match self.done.recv() {
                Ok(done) => {
                    self.in_flight -= 1;
                    ready.push(done);
                }
                // The writer stopped; nothing more will come.
                Err(_) => self.in_flight = 0,
            }
        }
        ready
    }

    /// Jobs queued and not yet drained.
    pub fn pending(&self) -> usize {
        self.in_flight + self.local.len()
    }
}

impl Drop for SettingsWriter {
    /// Queued edits still land: closing the queue lets the writer finish them, and the host
    /// waits for it before the process can exit.
    fn drop(&mut self) {
        self.mode = Mode::Stopped;
        if let Some(thread) = self.thread.take() {
            // A writer that panicked has nothing left to finish.
            thread.join().ok();
        }
    }
}
