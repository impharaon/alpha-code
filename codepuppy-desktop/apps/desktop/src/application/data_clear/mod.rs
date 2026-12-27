//! Clearing what is stored, as one use case backed by [`codepuppy_storage::data_clear::DataClearState`].
//!
//! [`DataClearState`] says what a clear ends and removes, in which order and what stayed, and keeps the
//! outcome until a settings window displays it. The host starts the clear, carries out its
//! [`ClearEffect`]s ([`steps`] off the frame, [`host`] in the windows), and shows what is left.

mod host;
mod steps;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests;

use codepuppy_storage::data_clear::{
    Around, CLEAR_RECHECK, ClearEffect, ClearFailure, ClearReceipt, ClearTicket, ClearWriterKind, DataClearState,
    QuiesceStep, StepEnded, WipeStep,
};

use super::use_cases::WindowPart;
use super::*;
use crate::bindings::dialog::ClearQuestion;
use crate::bindings::status::clear_error;
use crate::windows::LeftInWindow;
use steps::{Running, Shown};

type DesktopClearState = DataClearState<Running, Shown, HostError>;
pub(in crate::application) type DesktopClearReceipt = ClearReceipt<Shown, HostError>;
type DesktopClearEffect = ClearEffect<Running, Shown>;
type DesktopClearFailure = ClearFailure<HostError>;

/// The one-click data clear of the data root.
pub(super) struct ClearScope {
    wiper: DataRootWiper,
    clear: DesktopClearState,
    /// What a clear that was begun without a press ends once it is completed.
    direct: Option<Arc<Running>>,
    /// What the windows held of the data root as its removal began, until some of it was removed.
    left: Option<Left>,
    /// A clear closed the ledger of the packages and came to nothing: the data root was not there any more.
    is_ledger_closed: bool,
    /// Keeps this host's [`codepuppy_storage::ClearGate`] bound to its data root for background writers.
    _gate_reg: crate::composition::local::ClearGateRegistration,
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

pub(super) fn failure_to_host(failure: DesktopClearFailure) -> HostError {
    match failure {
        ClearFailure::ForeignRoot => HostError::OperationRefused(codepuppy_ui::Message::AppDataBlocked),
        ClearFailure::NotStopped(writers) => HostError::ClearNotStopped(writers),
        ClearFailure::Stayed(left) => HostError::ClearStayed(left),
        ClearFailure::StayedAfter(why, left) => HostError::ClearStayedAfter(Box::new(failure_to_host(*why)), left),
        ClearFailure::StoppedAt(reason) => HostError::OperationRefused(clear_error(&reason)),
        ClearFailure::Other(error) => error,
    }
}

impl ClearScope {
    pub(super) fn start(wiper: DataRootWiper, engine_database: &std::path::Path) -> Self {
        let wiper = wiper.with_engine_database(engine_database);
        let clear = DesktopClearState::new();
        let gate_reg = crate::composition::local::register_clear_gate(wiper.root(), Arc::clone(clear.gate()));
        Self { wiper, clear, direct: None, left: None, is_ledger_closed: false, _gate_reg: gate_reg }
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

    /// Whether new background work of `kind` is admitted right now.
    pub(super) fn allows_writer(&self, kind: ClearWriterKind) -> bool {
        self.clear.allows_writer(kind)
    }

    /// Takes any unshown clear failure waiting to be displayed on a settings window.
    pub(in crate::application) fn take_unshown_error(&mut self) -> Option<HostError> {
        self.clear.take_unshown().map(failure_to_host)
    }

    fn answer_again(&mut self) {
        if !self.clear.is_running() {
            self.direct = None;
        }
    }
}

/// What a clear has the host do.
pub(super) enum ClearDone {
    /// Go on by how a step of it ended.
    Step(DesktopClearReceipt),
}
