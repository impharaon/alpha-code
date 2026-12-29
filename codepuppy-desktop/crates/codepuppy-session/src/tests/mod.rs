//! Unit tests of the session domain on deterministic id ports and a scripted engine.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod asked;
mod attended;
mod called;
mod chats;
mod checkpoint;
mod comments;
mod composer;
mod dock;
mod elicitation;
mod facts;
mod files;
mod helpers;
mod identity;
mod kept_whole;
mod left_by_another;
mod media_prefetch;
mod model;
mod on_its_way;
mod outgoing_model;
mod prompt;
mod readers;
mod reading;
mod record;
mod recovery;
mod rows;
mod service;
mod stopped;
mod taken_back;
mod tier;
mod timeline;
mod tool_display;
mod tool_result;
mod turns;
mod unsent;

use std::collections::VecDeque;
use std::sync::Mutex;

use codepuppy_contracts::entities::{
    AccountEpoch, AccountId, CanonicalDirectory, MessageId, SessionId, WindowId, WorkspaceId,
};
use codepuppy_contracts::primitives::AmbiguousCause;
use codepuppy_contracts::session::{DefiniteSendError, PromptAdmission, PromptSubmissionSnapshot, SendFailure};

use crate::left_by_another::{AccountSeen, SignedIn};
use crate::{Command, DraftKey, PromptReconcilePort, PromptTransportPort, ReconcileOutcome, SessionService};

pub(crate) fn dir() -> CanonicalDirectory {
    CanonicalDirectory::new("/Users/a/project").unwrap()
}

pub(crate) fn session(value: &str) -> SessionId {
    SessionId::new(value).unwrap()
}

pub(crate) fn account(value: &str) -> Option<AccountId> {
    Some(AccountId::new(value).unwrap())
}

/// `account` is there since `epoch`.
pub(crate) fn here(epoch: u64, account: Option<AccountId>) -> SignedIn {
    SignedIn { epoch: AccountEpoch::new(epoch), account }
}

/// `account` signs in, or nobody is signed in any more, and that is announced.
pub(crate) fn signs_in(sessions: &mut SessionService, account: Option<AccountId>) {
    let epoch = match &sessions.account_seen {
        AccountSeen::Known(seen) => seen.epoch.next(),
        AccountSeen::NotYet | AccountSeen::Unread => AccountEpoch::new(1),
    };
    sessions.apply(Command::AccountChanged(SignedIn { epoch, account })).unwrap();
}

pub(crate) fn key(window: u64, session_id: Option<&str>) -> DraftKey {
    DraftKey {
        window: WindowId::new(window),
        workspace: WorkspaceId::new("ws_1").unwrap(),
        session: session_id.map(session),
    }
}

pub(crate) fn definite(error: DefiniteSendError) -> PromptAdmission {
    PromptAdmission::Rejected { failure: SendFailure::definite(error) }
}

pub(crate) fn ambiguous(cause: AmbiguousCause) -> PromptAdmission {
    PromptAdmission::Rejected { failure: SendFailure::Ambiguous { correlation_id: String::from("corr"), cause } }
}

/// Scripted engine: answers submissions in order (then `Admitted`) and probes with a fixed
/// outcome; records every call so tests can prove nothing is resent.
pub(crate) struct ScriptedEngine {
    answers: Mutex<VecDeque<PromptAdmission>>,
    probe: Mutex<ReconcileOutcome>,
    pub(crate) sent: Mutex<Vec<PromptSubmissionSnapshot>>,
    pub(crate) probed: Mutex<Vec<(SessionId, MessageId)>>,
    /// Both of them in the order they came in.
    pub(crate) heard: Mutex<Vec<Heard>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    Asked(MessageId),
    Sent(MessageId),
}

impl ScriptedEngine {
    pub(crate) fn new(answers: impl IntoIterator<Item = PromptAdmission>, probe: ReconcileOutcome) -> Self {
        Self {
            answers: Mutex::new(answers.into_iter().collect()),
            probe: Mutex::new(probe),
            sent: Mutex::new(Vec::new()),
            probed: Mutex::new(Vec::new()),
            heard: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn answer_next(&self, admission: PromptAdmission) {
        self.answers.lock().unwrap().push_back(admission);
    }

    pub(crate) fn set_probe(&self, outcome: ReconcileOutcome) {
        *self.probe.lock().unwrap() = outcome;
    }

    pub(crate) fn sent_ids(&self) -> Vec<MessageId> {
        self.sent.lock().unwrap().iter().map(|submission| submission.message_id.clone()).collect()
    }

    pub(crate) fn probe_count(&self) -> usize {
        self.probed.lock().unwrap().len()
    }
}

impl PromptTransportPort for ScriptedEngine {
    fn submit(&self, submission: &PromptSubmissionSnapshot) -> PromptAdmission {
        self.sent.lock().unwrap().push(submission.clone());
        self.heard.lock().unwrap().push(Heard::Sent(submission.message_id.clone()));
        self.answers.lock().unwrap().pop_front().unwrap_or(PromptAdmission::Admitted)
    }
}

impl PromptReconcilePort for ScriptedEngine {
    fn probe_admitted(&self, session: &SessionId, message: &MessageId) -> ReconcileOutcome {
        self.probed.lock().unwrap().push((session.clone(), message.clone()));
        self.heard.lock().unwrap().push(Heard::Asked(message.clone()));
        *self.probe.lock().unwrap()
    }
}
