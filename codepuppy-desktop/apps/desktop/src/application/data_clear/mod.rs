//! Clearing what is stored, as one use case backed by [`codepuppy_storage::data_clear::DataClearState`].
//!
//! [`DataClearState`] holds the clear's scope, scoped [`ClearGate`], single deadline, stayed-parts
//! set across retry passes, and unshown failure outcome until a settings window displays it. The
//! host starts the clear, carries out [`ClearEffect`]s off the frame ([`steps`], [`host`]), and
//! shows what is left.

mod host;
mod steps;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests;

use std::path::PathBuf;

use codepuppy_storage::data_clear::{
    Around, CLEAR_RECHECK, CLEAR_WITHIN, ClearEffect, ClearFailure, ClearReceipt, ClearTicket, ClearWriterKind,
    DataClearState, EmptiedOutcome, ForgottenOutcome, QuiesceStep, StepEnded, TERMINALS_WITHIN, WipeStep,
    clear_abort_reason, went,
};

use super::extensions_host::ExtensionsLook;
use super::sidecar_answers::ShutAnswers;
use super::use_cases::WindowPart;
use super::*;
use crate::bindings::dialog::ClearQuestion;
use crate::bindings::status::clear_error;
use crate::windows::LeftInWindow;
use steps::{ClearedDomains, Running};

type DesktopClearState = DataClearState<Running, Box<ClearedDomains>, Box<ExtensionsLook>, HostError>;
pub(in crate::application) type DesktopClearReceipt = ClearReceipt<Box<ClearedDomains>, Box<ExtensionsLook>, HostError>;
type DesktopClearEffect = ClearEffect<Running, Box<ClearedDomains>, Box<ExtensionsLook>>;
type DesktopClearFailure = ClearFailure<HostError>;

/// The one-click data clear of the data root.
pub(super) struct ClearScope {
    wiper: DataRootWiper,
    /// Not there as long as no engine ran on the data root: then there is no sign-in either.
    engine_database: PathBuf,
    clear: DesktopClearState,
    answers_shut: Option<ShutAnswers>,
    /// What the windows held of the data root as its removal began, until some of it was removed.
    left: Option<Left>,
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
        ClearFailure::StoppedAt(reason) => HostError::OperationRefused(clear_error(&reason)),
        ClearFailure::Other(error) => error,
    }
}

impl ClearScope {
    pub(super) fn start(wiper: DataRootWiper, engine_database: PathBuf) -> Self {
        let clear = DesktopClearState::new();
        let gate_reg = crate::composition::local::register_clear_gate(wiper.root(), Arc::clone(clear.gate()));
        Self { wiper, engine_database, clear, answers_shut: None, left: None, _gate_reg: gate_reg }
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
            self.answers_shut = None;
        }
    }
}

/// What a clear has the host do.
pub(super) enum ClearDone {
    /// Go on by how a step of it ended.
    Step(DesktopClearReceipt),
}
