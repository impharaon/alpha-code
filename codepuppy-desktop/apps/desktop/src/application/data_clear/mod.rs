//! Clearing what is stored, as one use case with a state of its own.
//!
//! A clear a window presses for never holds up a frame: engines and terminals are ended, credentials
//! forgotten and the data root emptied on a background lane, step by step ([`steps`]). What a step comes
//! back with is a [`ClearReceipt`]. It reaches [`DataClear`] and nothing else of the host, and names as
//! [`ClearEffect`]s what the host is to do next ([`host`]). A receipt of a clear that is over does nothing.
//!
//! A clear of the credentials takes those of the account and what the user gave the connectors. The keys are in
//! the data root. The sign-ins are the engine's, which alone removes them, so one is started for that once
//! everything else has ended.
//!
//! What this use case works with stays where it belongs: the workspace domain keeps the state machine and
//! hands out the leave to wipe, the runtime ends what runs, the storage removes and the composition reads
//! every domain again.

mod host;
mod steps;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_workspace::{ClearAbortReason, ClearError, WipeAuthorization};

use super::extensions_host::ExtensionsLook;
use super::sidecar_answers::ShutAnswers;
use super::use_cases::WindowPart;
use super::*;
use crate::bindings::dialog::ClearQuestion;
use crate::bindings::status::clear_error;
use crate::windows::LeftInWindow;
use steps::{ClearedDomains, Emptied, Forgotten, Quiesce, Running, clear_abort_reason};

/// How long a pressed clear waits for what still writes before it gives up with nothing removed, and
/// again for what was started while it removed.
const CLEAR_WITHIN: Duration = Duration::from_secs(20);
/// The pause between two looks at whether everything has come to rest.
const CLEAR_RECHECK: Duration = Duration::from_millis(20);
/// How long terminals may take to end once a data clear closed them.
const TERMINALS_WITHIN: Duration = Duration::from_secs(3);
/// The one leave to wipe: held where the step that wipes and the receipt that ends the clear both reach
/// it, also when the worker ended in between.
type HeldWipe = Arc<Mutex<Option<WipeAuthorization>>>;

/// The one-click data clear of the data root.
pub(super) struct ClearScope {
    wiper: DataRootWiper,
    /// Not there as long as no engine ran on the data root: then there is no sign-in either.
    engine_database: PathBuf,
    clear: DataClear,
    /// What the windows held of the data root as its removal began, until some of it was removed.
    left: Option<Left>,
    /// Keeps this host's [`WriteGate`] bound to its data root for background writers (`pinned-file`, `login-shell`).
    _root_writes: crate::composition::local::RootWriteRegistration,
}

/// What a window asks before it clears anything.
#[derive(Default)]
pub(crate) struct ClearWindow {
    question: Option<ClearQuestion>,
}

impl WindowPart for ClearWindow {
    fn take_back(&mut self, left: Self, _: bool) {
        self.question = self.question.or(left.question);
    }
}

impl ClearWindow {
    pub(crate) const fn question(&self) -> Option<ClearQuestion> {
        self.question
    }
}

/// What the windows held of the data root.
struct Left {
    chats: LeftChats,
    windows: BTreeMap<WindowId, LeftInWindow>,
}

impl ClearScope {
    pub(super) fn start(
        wiper: DataRootWiper,
        engine_database: PathBuf,
        root_writes: crate::composition::local::RootWriteRegistration,
    ) -> Self {
        Self { wiper, engine_database, clear: DataClear::default(), left: None, _root_writes: root_writes }
    }

    /// The folder a clear empties.
    pub(super) fn root(&self) -> &std::path::Path {
        self.wiper.root()
    }

    /// Whether a clear is under way.
    pub(super) fn is_running(&self) -> bool {
        self.clear.is_running()
    }

    /// Which clear level is currently under way, if any.
    pub(super) fn running_level(&self) -> Option<ClearLevel> {
        self.clear.running_level()
    }
}

/// What a clear has the host do.
pub(super) enum ClearDone {
    /// Go on by how a step of it ended.
    Step(ClearReceipt),
}

/// The state of this use case.
#[derive(Default)]
struct DataClear {
    coordinator: DataClearCoordinator,
    /// The clear a window pressed for, until it ended.
    pressed: Option<PressedClear>,
    /// Keeps the questions of engines out while a clear begun by [`DesktopHost::begin_clear`] runs.
    answers_shut: Option<ShutAnswers>,
}

/// A clear a window pressed for.
struct PressedClear {
    window: WindowId,
    generation: ClearGeneration,
    level: ClearLevel,
    /// When the step under way gives up.
    until: Instant,
    /// What has to end before anything is removed.
    running: Arc<Running>,
    /// Empty until nothing could write any more.
    held: HeldWipe,
    /// Whether the data root was emptied for this clear already.
    is_emptied: bool,
    /// How much work the host had been given as the last wipe was queued; `None` when some of it was
    /// still on its way then.
    wiped_at: Option<u64>,
}

/// The step of a pressed clear that a background job does, by which its end is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClearTicket {
    window: WindowId,
    generation: ClearGeneration,
}

/// How a step of a pressed clear ended.
pub(super) struct ClearReceipt {
    ticket: ClearTicket,
    ended: StepEnded,
}

enum StepEnded {
    /// Whether every engine, terminal and answer under way has ended.
    Quiesced { quiet: bool },
    /// Something ran again as the wipe began, so it removed nothing: what is named by `subsystem`. `domains` is
    /// what the data root holds if an earlier wipe of this clear had emptied it.
    Kept { subsystem: ClearSubsystem, domains: Option<Box<ClearedDomains>> },
    /// The credentials were to go and nothing else.
    Forgotten(Box<Forgotten>),
    /// The credentials went, or did not; `emptied` is what became of the data root.
    Wiped { credentials_gone: bool, emptied: Emptied },
    /// The step was not done, for this reason if it is not that of the clear, or nobody heard its end.
    Lost(Option<HostError>),
}

/// What goes on in the host as a receipt arrives.
#[derive(Clone, Copy, Debug)]
struct Around {
    /// Whether anything still runs that could write to the data root, a terminal aside.
    writing: bool,
    /// Whether a window has a terminal.
    terminals: bool,
    /// How much work the host was ever given.
    submitted: u64,
    now: MonotonicInstant,
    at: Instant,
}

/// What a clear asks of the host.
enum ClearEffect {
    /// Do this step in the background.
    Quiesce(Quiesce),
    /// What the windows hold of the data root is forgotten, right before it is emptied: what is typed from
    /// then on is not of it. When it is emptied `again`, only what was begun in it beside goes.
    Leave { again: bool },
    /// Nothing was removed after all: the windows have again what they forgot.
    Return,
    /// Forget the credentials and, for a data clear, empty the data root, in the background after `pause`.
    Wipe(Wipe),
    /// The step that wipes was lost, and the lane takes no other: do here what the leave still allows.
    WipeHere { leave: WipeAuthorization, running: Arc<Running> },
    /// The installed packages have no credential any more, or have those that stayed.
    ShowExtensions(Box<ExtensionsLook>),
    /// Show every window what is left. No engine asks anything before that.
    Show { domains: Option<Box<ClearedDomains>>, running: Arc<Running> },
    /// Tell the window that pressed why its clear did not finish; `None` is what the clear stopped at.
    Tell(WindowId, Option<HostError>),
}

/// The wipe of a pressed clear, for the host to add what it wipes.
struct Wipe {
    ticket: ClearTicket,
    level: ClearLevel,
    /// Whether it empties the data root once more.
    again: bool,
    until: Instant,
    pause: Duration,
    running: Arc<Running>,
    held: HeldWipe,
}

impl PressedClear {
    const fn ticket(&self) -> ClearTicket {
        ClearTicket { window: self.window, generation: self.generation }
    }

    fn quiesce(&self, pause: Duration) -> ClearEffect {
        let (ticket, running) = (self.ticket(), Arc::clone(&self.running));
        ClearEffect::Quiesce(Quiesce { ticket, running, until: self.until, pause })
    }

    fn wipe(&self, pause: Duration) -> ClearEffect {
        ClearEffect::Wipe(Wipe {
            ticket: self.ticket(),
            level: self.level,
            again: self.is_emptied,
            until: self.until,
            pause,
            running: Arc::clone(&self.running),
            held: Arc::clone(&self.held),
        })
    }
}

impl DataClear {
    fn phase(&self) -> &ClearPhase {
        self.coordinator.phase()
    }

    fn running_level(&self) -> Option<ClearLevel> {
        match self.phase() {
            ClearPhase::Quiescing { level, .. }
            | ClearPhase::ReadyToWipe { level, .. }
            | ClearPhase::Wiping { level, .. } => Some(*level),
            _ => None,
        }
    }

    fn is_running(&self) -> bool {
        self.running_level().is_some()
    }

    /// Starts the clear of `level` that `window` pressed for: `running` has to end first.
    fn press(
        &mut self,
        window: WindowId,
        level: ClearLevel,
        running: Running,
        (now, at): (MonotonicInstant, Instant),
    ) -> Result<ClearEffect, ClearError> {
        let within = u64::try_from(CLEAR_WITHIN.as_millis()).unwrap_or(u64::MAX);
        let generation = self.coordinator.begin(level, now, within)?;
        let pressed = self.pressed.insert(PressedClear {
            window,
            generation,
            level,
            until: at + CLEAR_WITHIN,
            running: Arc::new(running),
            held: HeldWipe::default(),
            is_emptied: false,
            wiped_at: None,
        });
        Ok(pressed.quiesce(Duration::ZERO))
    }

    /// The wipe of `ticket` was queued. `alone` is how much work the host had been given by then, if none
    /// of the rest was still on its way.
    fn wipe_queued(&mut self, ticket: ClearTicket, alone: Option<u64>) {
        if let Some(pressed) = self.pressed.as_mut().filter(|pressed| pressed.ticket() == ticket) {
            pressed.wiped_at = alone;
        }
    }

    /// Settles a step against the clear it belongs to.
    fn settle(&mut self, receipt: ClearReceipt, around: &Around, effects: &mut Vec<ClearEffect>) {
        let ClearReceipt { ticket, ended } = receipt;
        let Some(pressed) = self.pressed.take_if(|pressed| pressed.ticket() == ticket) else { return };
        // Put back by whatever goes on with the clear; without that it is over.
        match ended {
            StepEnded::Quiesced { quiet } => self.quiesced(pressed, quiet, around, effects),
            StepEnded::Kept { domains, .. } if pressed.is_emptied => {
                let left = ClearLeftBehind { data: true, ..ClearLeftBehind::default() };
                self.end(pressed, Err(ClearAbortReason::WipeFailed), Some(left), domains, effects);
            }
            StepEnded::Kept { subsystem, .. } => {
                if let Some(leave) = take(&pressed.held) {
                    self.coordinator.stopped(leave, subsystem).ok();
                }
                effects.extend([ClearEffect::Return, ClearEffect::Tell(ticket.window, None)]);
            }
            StepEnded::Forgotten(forgotten) => {
                let stays = forgotten.stays();
                effects.push(ClearEffect::ShowExtensions(Box::new(forgotten.extensions)));
                self.end(pressed, went(stays.is_none()), stays, None, effects);
            }
            StepEnded::Wiped { credentials_gone, emptied } => {
                self.emptied(pressed, credentials_gone, emptied, around, effects);
            }
            StepEnded::Lost(error) => {
                match take(&pressed.held) {
                    Some(leave) => effects.push(ClearEffect::WipeHere { leave, running: pressed.running }),
                    None => {
                        self.coordinator.report_failed(ticket.generation, ClearSubsystem::EngineSidecars).ok();
                    }
                }
                effects.push(ClearEffect::Tell(ticket.window, error));
            }
        }
    }

    /// The engines, terminals and answers ended, or did not. The writes queued before land first; once
    /// nothing is left the coordinator hands out the leave to wipe.
    fn quiesced(&mut self, mut pressed: PressedClear, quiet: bool, around: &Around, effects: &mut Vec<ClearEffect>) {
        if quiet && around.writing && around.at < pressed.until {
            effects.push(pressed.quiesce(CLEAR_RECHECK));
            self.pressed = Some(pressed);
            return;
        }
        let generation = pressed.generation;
        for (subsystem, drained) in [
            (ClearSubsystem::EngineSidecars, quiet),
            (ClearSubsystem::PackageStore, !around.writing),
            (ClearSubsystem::BackgroundWriters, !around.writing),
        ] {
            if !drained {
                self.coordinator.report_failed(generation, subsystem).ok();
                break;
            }
            // Refused when the deadline of the clear passed meanwhile: then there is no leave below.
            self.coordinator.report_drained(generation, subsystem, around.now).ok();
        }
        let Ok(leave) = self.coordinator.authorize_wipe(generation) else {
            effects.push(ClearEffect::Tell(pressed.window, None));
            return;
        };
        pressed.running.ended();
        pressed.until = around.at + CLEAR_WITHIN;
        pressed.held = Arc::new(Mutex::new(Some(leave)));
        if pressed.level == ClearLevel::Data {
            effects.push(ClearEffect::Leave { again: false });
        }
        effects.push(pressed.wipe(Duration::ZERO));
        self.pressed = Some(pressed);
    }

    /// The data root was emptied and read again. It is not done while a credential could not be removed for
    /// certain. Whatever a window started beside that lands first and is
    /// wiped too: only contents that were read with nothing else running are the first-run state the
    /// windows show.
    fn emptied(
        &mut self,
        mut pressed: PressedClear,
        credentials_gone: bool,
        emptied: Emptied,
        around: &Around,
        effects: &mut Vec<ClearEffect>,
    ) {
        let alone = !around.writing && !around.terminals && pressed.wiped_at == Some(around.submitted);
        pressed.is_emptied = true;
        if !alone && around.at < pressed.until {
            effects.push(ClearEffect::Leave { again: true });
            effects.push(pressed.wipe(CLEAR_RECHECK));
            self.pressed = Some(pressed);
            return;
        }
        let Emptied { files_gone, wallets_gone, wakes_gone, domains } = emptied;
        let left = ClearLeftBehind {
            data: !files_gone || !alone,
            credentials: !credentials_gone,
            connectors: false,
            wallet: !wallets_gone,
            wakes: !wakes_gone,
        };
        let stays = (!left.is_empty()).then_some(left);
        self.end(pressed, clear_abort_reason(left), stays, Some(domains), effects);
    }

    /// Ends `pressed`, `done` or with what is left of it, and has every window show that. The window that pressed
    /// says what `stays`, which without a name of its own is what the clear stopped at.
    fn end(
        &mut self,
        pressed: PressedClear,
        done: Result<(), ClearAbortReason>,
        stays: Option<ClearLeftBehind>,
        domains: Option<Box<ClearedDomains>>,
        effects: &mut Vec<ClearEffect>,
    ) {
        let done = done.is_ok() & take(&pressed.held).is_some_and(|leave| self.finish(leave, done).is_ok());
        effects.push(ClearEffect::Show { domains, running: pressed.running });
        if !done {
            effects.push(ClearEffect::Tell(pressed.window, stays.map(HostError::ClearStayed)));
        }
    }

    /// What a window says of the clear that stopped last.
    fn failure(&self) -> HostError {
        let reason = match self.phase() {
            ClearPhase::Aborted { reason, .. } => reason,
            _ => &ClearAbortReason::Cancelled,
        };
        HostError::OperationRefused(clear_error(reason))
    }

    /// Ends the clear `leave` was given for.
    fn finish(
        &mut self,
        leave: WipeAuthorization,
        done: Result<(), ClearAbortReason>,
    ) -> Result<ClearPhase, ClearError> {
        self.coordinator.finish(leave, done).cloned()
    }

    /// Lets engines ask again once no clear of [`DesktopHost::begin_clear`] runs any more.
    fn answer_again(&mut self) {
        if !self.is_running() {
            self.answers_shut = None;
        }
    }
}

/// What a clear says of a part that went, or did not.
const fn went(is_gone: bool) -> Result<(), ClearAbortReason> {
    if is_gone { Ok(()) } else { Err(ClearAbortReason::WipeFailed) }
}

fn take(held: &HeldWipe) -> Option<WipeAuthorization> {
    held.lock().unwrap_or_else(PoisonError::into_inner).take()
}

impl ClearTicket {
    /// The window that pressed, which hears how it ended.
    const fn window(self) -> WindowId {
        self.window
    }

    /// What is known of the step once its worker ended before it.
    const fn lost(self) -> ClearReceipt {
        ClearReceipt { ticket: self, ended: StepEnded::Lost(Some(HostError::Interrupted)) }
    }
}
