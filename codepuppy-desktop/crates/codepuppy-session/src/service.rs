//! The stateful session domain service: drafts per window, workspace and session, and the
//! admission of prompt submissions (design §4.2, §4.3).
//!
//! `submit_prompt` sends exactly once. An ambiguous outcome is reconciled read-only by the
//! pre-minted message id; while unconfirmed, the draft and the message id are kept so a user
//! retry reuses the same id and the engine admits the message at most once (S2).
//!
//! The service also owns the session timelines. A user message the engine reports, live or in a
//! history snapshot, proves its prompt was admitted: a kept submission with that id settles, and
//! its draft is cleared only if it still equals what was sent (AC-08).

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{CanonicalDirectory, InboxItemId, MessageId, SessionId};
use codepuppy_contracts::ports::IdMintPort;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{
    AmbiguousSendCause, DefiniteSendError, PromptAdmission, PromptPartSnapshotV1, PromptSubmissionSnapshot, SendFailure,
};

use crate::dock::{CancelQueuedRequest, request_stop};
use crate::media_prefetch::classify_attachment;
use crate::prompt::{PromptInput, PromptOrigin, prepare_submission};
use crate::recovery::{PromptRecoveryAction, ambiguous_recovery, definite_recovery};
use crate::timeline::{
    HistorySnapshot, LiveEvent, LiveOutcome, MergeReport, MessageRole, SessionTimeline, TimelineEvent,
};
use crate::tool_display::TrustedBindingSet;
use crate::{
    AttachmentRef, Command, DomainError, Draft, DraftKey, Ports, PromptReconcilePort, ReconcileOutcome, SessionEffect,
    Snapshot, SubmissionRecord, SubmissionState,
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

/// Owns the session drafts, submission state and timelines for one application instance.
#[derive(Debug, Default)]
pub struct SessionService {
    snapshot: Snapshot,
    trusted: TrustedBindingSet,
    effects: Vec<SessionEffect>,
}

impl SessionService {
    pub fn new() -> Self {
        Self::default()
    }

    pub const fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Work the host must do (start or cancel transcripts, ask the engine to steer or stop),
    /// in the order it arose.
    pub fn take_effects(&mut self) -> Vec<SessionEffect> {
        std::mem::take(&mut self.effects)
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
                self.release_attachments(&key);
            }
            Command::AdmissionSettled { message_id, admission } => self.settle(&message_id, admission)?,
            Command::AttachToDraft { key, attachment, content } => self.attach(key, attachment, content),
            Command::RemoveDraftAttachment { key, url } => {
                self.edit_draft(key, |draft| draft.attachments.retain(|attachment| attachment.url != url));
            }
            Command::TranscriptProgress { prefetch, state } => {
                self.snapshot.media.progress(&prefetch, state);
            }
            Command::SetTrustedToolBindings { bindings } => self.trusted = bindings,
            Command::StreamDisconnected => self.snapshot.timelines.values_mut().for_each(SessionTimeline::disconnect),
            Command::StreamReconnected { generation } => {
                self.snapshot.timelines.values_mut().for_each(|timeline| timeline.reconnect(generation));
            }
            Command::LiveEvent { session, event } => {
                self.apply_live_event(session, event);
            }
            Command::ApplyHistory { session, snapshot } => {
                self.apply_history(session, snapshot)?;
            }
            Command::SetScrollAnchor { viewport, anchor } => {
                self.snapshot.viewports.insert(viewport, anchor);
            }
            Command::RequestSteer { session, item } => {
                let timeline = self.snapshot.timelines.get_mut(&session).ok_or(DomainError::UnknownSession)?;
                let (dock, status) = timeline.dock_and_status_mut();
                if let Some(effect) = dock.request_steer(&session, &item, status).map_err(DomainError::Dock)? {
                    self.effects.push(SessionEffect::Dock(effect));
                }
            }
            Command::RequestStop { session } => {
                let timeline = self.snapshot.timelines.get_mut(&session).ok_or(DomainError::UnknownSession)?;
                if let Some(effect) = request_stop(&session, timeline.status_mut()).map_err(DomainError::Dock)? {
                    self.effects.push(SessionEffect::Dock(effect));
                }
            }
        }
        Ok(&self.snapshot)
    }

    /// The request that withdraws a queued follow-up of `session`. Nothing changes here: the item
    /// leaves the queue when the engine reports it cancelled.
    pub fn request_cancel_queued(
        &self,
        session: &SessionId,
        item: &InboxItemId,
    ) -> Result<CancelQueuedRequest, DomainError> {
        let timeline = self.snapshot.timelines.get(session).ok_or(DomainError::UnknownSession)?;
        timeline.dock().request_cancel(session, item).map_err(DomainError::Dock)
    }

    /// Applies one live event to the session's timeline. A user message it reports settles the
    /// kept submission with that id.
    pub fn apply_live_event(&mut self, session: SessionId, event: LiveEvent) -> LiveOutcome {
        let user_message = match &event.event {
            TimelineEvent::MessageStarted { message_id, role: MessageRole::User, .. } => Some(message_id.clone()),
            _ => None,
        };
        let timeline = self.snapshot.timelines.entry(session.clone()).or_insert_with(|| SessionTimeline::new(session));
        let outcome = timeline.apply_live(event, &self.trusted);
        if outcome == LiveOutcome::Applied
            && let Some(message_id) = user_message
        {
            self.settle_seen(&message_id);
        }
        outcome
    }

    /// Merges a history snapshot (snapshot first, then the buffered live events newer than it).
    /// Every user message it holds settles the kept submission with that id, so an admitted
    /// prompt is shown once and a draft edited while offline is kept.
    pub fn apply_history(&mut self, session: SessionId, snapshot: HistorySnapshot) -> Result<MergeReport, DomainError> {
        let timeline = self.snapshot.timelines.entry(session.clone()).or_insert_with(|| SessionTimeline::new(session));
        let report = timeline.apply_history(snapshot, &self.trusted).ok_or(DomainError::StaleSnapshot)?;
        for message_id in &report.user_messages {
            self.settle_seen(message_id);
        }
        Ok(report)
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
        let previous = self.snapshot.latest_submission(key).map(|record| &record.submission);
        let input = PromptInput {
            directory,
            session_id: key.session.clone(),
            origin,
            text: draft.text.clone(),
            parts: self.prompt_parts(key, &draft, previous),
            agent: draft.agent.clone(),
            model: draft.model.clone(),
            variant: draft.variant.clone(),
        };
        let submission = prepare_submission(previous, input, ids)?;
        let message_id = submission.message_id.clone();
        self.supersede_latest(key, &message_id);

        let admission = ports.submit(&submission);
        if !matches!(admission, PromptAdmission::Rejected { failure: SendFailure::Definite { .. } }) {
            // The file may have reached the engine: its transcript is no longer an orphan.
            self.snapshot.media.mark_sent(key, &message_id);
        }
        match admission {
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
            self.snapshot.drafts.insert(key.clone(), draft);
        }
        self.release_attachments(&key);
    }

    /// Adds a file to the draft; an audio or video file with its digest starts or joins its
    /// transcript prefetch at once.
    fn attach(&mut self, key: DraftKey, attachment: AttachmentRef, content: Option<Sha256Digest>) {
        let label = attachment.filename.clone().unwrap_or_else(|| attachment.url.clone());
        let media = classify_attachment(&label, &attachment.mime).media();
        let url = attachment.url.clone();
        self.edit_draft(key.clone(), |draft| {
            if !draft.attachments.iter().any(|existing| existing.url == attachment.url) {
                draft.attachments.push(attachment);
            }
        });
        if let (Some(kind), Some(digest)) = (media, content)
            && let Some(effect) = self.snapshot.media.attach(&key, &url, kind, digest)
        {
            self.effects.push(SessionEffect::Prefetch(effect));
        }
    }

    /// Lets go of the prefetches of attachments no longer in the draft of `key`.
    fn release_attachments(&mut self, key: &DraftKey) {
        let kept: BTreeSet<&str> = self
            .snapshot
            .drafts
            .get(key)
            .map(|draft| draft.attachments.iter().map(|attachment| attachment.url.as_str()).collect())
            .unwrap_or_default();
        let cancelled = self.snapshot.media.release(key, &kept);
        self.effects.extend(cancelled.into_iter().map(SessionEffect::Prefetch));
    }

    /// The parts of the next submission of `key`: each file, followed by its ready transcript.
    /// A resend of the same text and files reuses the parts sent before, so a transcript that got
    /// ready meanwhile never changes the content (and the message id) of a retry.
    fn prompt_parts(
        &self,
        key: &DraftKey,
        draft: &Draft,
        previous: Option<&PromptSubmissionSnapshot>,
    ) -> Vec<PromptPartSnapshotV1> {
        let files = draft.parts();
        if let Some(previous) = previous {
            let previous_files: Vec<&PromptPartSnapshotV1> =
                previous.parts.iter().filter(|part| matches!(part, PromptPartSnapshotV1::File { .. })).collect();
            if previous.text == draft.text && previous_files.iter().copied().eq(files.iter()) {
                return previous.parts.clone();
            }
        }
        let mut parts = Vec::with_capacity(files.len());
        for (attachment, file) in draft.attachments.iter().zip(files) {
            parts.push(file);
            let label = attachment.filename.as_deref().unwrap_or(&attachment.url);
            if let Some(binding) = self.snapshot.media.binding(key, &attachment.url, label) {
                parts.push(binding.prompt_part());
            }
        }
        parts
    }

    /// The engine reported a user message with this id: its kept submission was admitted.
    fn settle_seen(&mut self, message_id: &MessageId) {
        if self.snapshot.is_admitted(message_id) {
            return;
        }
        if let Some(record) = self.snapshot.submissions.remove(message_id) {
            self.record_admitted(&record.key, &record.submission, &record.confirmed);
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
            self.release_attachments(key);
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
