//! The stateful session domain service: drafts per window, workspace and session, and the
//! admission of prompt submissions (design §4.2, §4.3).
//!
//! `submit_prompt` sends exactly once. An ambiguous outcome is reconciled read-only by the
//! pre-minted message id; while unconfirmed, the draft and the message id are kept so a user
//! retry reuses the same id and the engine admits the message at most once (S2).

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId, SessionId};
use codepuppy_contracts::ports::IdMintPort;
use codepuppy_contracts::session::{
    AmbiguousSendCause, DefiniteSendError, PromptAdmission, PromptSubmissionSnapshot, SendFailure,
};

use crate::prompt::{PromptInput, PromptOrigin, prepare_submission};
use crate::recovery::{PromptRecoveryAction, ambiguous_recovery, definite_recovery};
use crate::{
    Command, DomainError, Draft, DraftKey, Ports, PromptReconcilePort, ReconcileOutcome, Snapshot, SubmissionRecord,
    SubmissionState,
};

/// Result of one submission attempt as the page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubmitOutcome {
    Admitted {
        session_id: Option<SessionId>,
        message_id: MessageId,
        /// False when the draft was edited after the send and is therefore kept.
        draft_cleared: bool,
    },
    Rejected {
        message_id: MessageId,
        error: DefiniteSendError,
        recovery: PromptRecoveryAction,
    },
    Unconfirmed {
        message_id: MessageId,
        cause: AmbiguousSendCause,
        recovery: PromptRecoveryAction,
    },
}

/// Owns the session drafts and submission state for one application instance.
#[derive(Debug, Default)]
pub struct SessionService {
    snapshot: Snapshot,
}

impl SessionService {
    pub fn new() -> Self {
        Self::default()
    }

    pub const fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn apply(&mut self, command: Command) -> Result<&Snapshot, DomainError> {
        match command {
            Command::EditDraft { key, text } => self.edit_draft(key, |draft| draft.text = text),
            Command::SetDraftAttachments { key, attachments } => {
                self.edit_draft(key, |draft| draft.attachments = attachments);
            }
            Command::SetDraftModel { key, model, variant } => self.edit_draft(key, |draft| {
                draft.model = model;
                draft.variant = variant;
            }),
            Command::SetDraftAgent { key, agent } => self.edit_draft(key, |draft| draft.agent = agent),
            Command::DiscardDraft { key } => {
                self.snapshot.drafts.remove(&key);
            }
            Command::AdmissionSettled { message_id, admission } => self.settle(&message_id, admission)?,
        }
        Ok(&self.snapshot)
    }

    /// Submits the draft of `key` once. Never resends: an ambiguous outcome is only probed
    /// read-only, and the user decides whether to retry.
    pub fn submit_prompt(
        &mut self,
        key: &DraftKey,
        directory: CanonicalDirectory,
        origin: PromptOrigin,
        ports: &dyn Ports,
        ids: &dyn IdMintPort,
    ) -> Result<SubmitOutcome, DomainError> {
        let draft = self.snapshot.drafts.get(key).cloned().ok_or(DomainError::NoDraft)?;
        let input = PromptInput {
            directory,
            session_id: key.session.clone(),
            origin,
            text: draft.text.clone(),
            parts: draft.parts(),
            agent: draft.agent.clone(),
            model: draft.model.clone(),
            variant: draft.variant.clone(),
        };
        let previous = self.snapshot.latest_submission(key).map(|record| &record.submission);
        let submission = prepare_submission(previous, input, ids)?;
        let message_id = submission.message_id.clone();
        self.supersede_latest(key, &message_id);

        match ports.submit(&submission) {
            PromptAdmission::Admitted => Ok(self.admit(key, submission, &draft)),
            PromptAdmission::Rejected { failure: SendFailure::Definite { error } } => {
                self.keep(key, submission, draft, SubmissionState::Rejected { error });
                Ok(SubmitOutcome::Rejected { message_id, error, recovery: definite_recovery(error) })
            }
            PromptAdmission::Rejected { failure: SendFailure::Ambiguous { cause, .. } } => {
                if probe(ports, &submission) == ReconcileOutcome::Accepted {
                    return Ok(self.admit(key, submission, &draft));
                }
                self.keep(key, submission, draft, SubmissionState::Unconfirmed { cause });
                Ok(SubmitOutcome::Unconfirmed { message_id, cause, recovery: ambiguous_recovery(cause) })
            }
        }
    }

    /// Read-only check of a kept submission by its message id. Never resends.
    pub fn reconcile(
        &mut self,
        message_id: &MessageId,
        ports: &dyn PromptReconcilePort,
    ) -> Result<ReconcileOutcome, DomainError> {
        if self.snapshot.is_admitted(message_id) {
            return Ok(ReconcileOutcome::Accepted);
        }
        let record = self.snapshot.submissions.get(message_id).ok_or(DomainError::UnknownSubmission)?;
        let outcome = probe(ports, &record.submission);
        if outcome == ReconcileOutcome::Accepted
            && let Some(record) = self.snapshot.submissions.remove(message_id)
        {
            self.record_admitted(&record.key, &record.submission, &record.confirmed);
        }
        Ok(outcome)
    }

    fn edit_draft(&mut self, key: DraftKey, edit: impl FnOnce(&mut Draft)) {
        let mut draft = self.snapshot.drafts.remove(&key).unwrap_or_default();
        edit(&mut draft);
        if draft != Draft::default() {
            self.snapshot.drafts.insert(key, draft);
        }
    }

    /// An outcome learned outside a submit call (event stream). Replays are idempotent.
    fn settle(&mut self, message_id: &MessageId, admission: PromptAdmission) -> Result<(), DomainError> {
        if self.snapshot.is_admitted(message_id) {
            return Ok(());
        }
        match admission {
            PromptAdmission::Admitted => {
                let record = self.snapshot.submissions.remove(message_id).ok_or(DomainError::UnknownSubmission)?;
                self.record_admitted(&record.key, &record.submission, &record.confirmed);
            }
            PromptAdmission::Rejected { failure: SendFailure::Definite { error } } => {
                let record = self.snapshot.submissions.get_mut(message_id).ok_or(DomainError::UnknownSubmission)?;
                record.state = SubmissionState::Rejected { error };
            }
            PromptAdmission::Rejected { failure: SendFailure::Ambiguous { .. } } => {
                if !self.snapshot.submissions.contains_key(message_id) {
                    return Err(DomainError::UnknownSubmission);
                }
            }
        }
        Ok(())
    }

    /// Points `key` at `message_id`. A superseded refused submission has nothing left to
    /// reconcile and is dropped; a superseded unconfirmed one stays reconcilable.
    fn supersede_latest(&mut self, key: &DraftKey, message_id: &MessageId) {
        if let Some(previous) = self.snapshot.latest.insert(key.clone(), message_id.clone())
            && &previous != message_id
            && matches!(
                self.snapshot.submissions.get(&previous).map(|record| &record.state),
                Some(SubmissionState::Rejected { .. })
            )
        {
            self.snapshot.submissions.remove(&previous);
        }
    }

    fn keep(&mut self, key: &DraftKey, submission: PromptSubmissionSnapshot, confirmed: Draft, state: SubmissionState) {
        let record = SubmissionRecord { key: key.clone(), submission, confirmed, state };
        self.snapshot.submissions.insert(record.submission.message_id.clone(), record);
    }

    fn admit(&mut self, key: &DraftKey, submission: PromptSubmissionSnapshot, confirmed: &Draft) -> SubmitOutcome {
        self.snapshot.submissions.remove(&submission.message_id);
        let draft_cleared = self.record_admitted(key, &submission, confirmed);
        SubmitOutcome::Admitted { session_id: submission.session_id, message_id: submission.message_id, draft_cleared }
    }

    /// Records the admitted message once in the session projection and clears the draft of
    /// `key` only if it still equals the submitted draft. Other windows are never touched.
    fn record_admitted(&mut self, key: &DraftKey, submission: &PromptSubmissionSnapshot, confirmed: &Draft) -> bool {
        let message_id = &submission.message_id;
        if let Some(session) = &submission.session_id {
            let admitted = self.snapshot.admitted.entry(session.clone()).or_default();
            if !admitted.contains(message_id) {
                admitted.push(message_id.clone());
            }
        }
        if self.snapshot.latest.get(key) == Some(message_id) {
            self.snapshot.latest.remove(key);
        }
        let cleared = self.snapshot.drafts.get(key) == Some(confirmed);
        if cleared {
            self.snapshot.drafts.remove(key);
        }
        cleared
    }
}

/// A submission without a session id cannot be located, so its outcome stays unknown.
fn probe(ports: &dyn PromptReconcilePort, submission: &PromptSubmissionSnapshot) -> ReconcileOutcome {
    match &submission.session_id {
        Some(session) => ports.probe_admitted(session, &submission.message_id),
        None => ReconcileOutcome::StillUnknown,
    }
}
