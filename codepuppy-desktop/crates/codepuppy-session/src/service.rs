//! The stateful session domain service: drafts per window, workspace and session, and the
//! admission of prompt submissions (design §4.2, §4.3).
//!
//! A submission is sent exactly once. An ambiguous outcome is reconciled read-only by the
//! pre-minted message id; while unconfirmed, the text is in the draft again and the message id is kept so a user
//! retry reuses the same id and the engine admits the message at most once (S2).
//!
//! Sending is three steps, so the engine call can run off the frame: the service prepares a
//! submission, which takes it out of the draft ([`crate::on_its_way`]), and records it as on its way,
//! [`send_prepared`] calls the engine and touches no state, and the service settles what came back by message id.
//! `submit_prompt` runs all three in place.
//!
//! The service also owns the session timelines. A user message the engine reports, live or in a
//! history snapshot, proves its prompt was admitted: a kept submission with that id settles, and
//! what was typed since it was sent stays in the draft (AC-08).

use std::collections::{BTreeMap, BTreeSet};

use codepuppy_contracts::entities::{
    AccountEpoch, CanonicalDirectory, CanonicalToolId, ElicitationRequestId, InboxItemId, MessageId, SessionId,
    ToolOrigin, WindowId,
};
use codepuppy_contracts::models::{EngineModelRef, ReasoningVariantId};
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_contracts::ports::IdMintPort;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{
    AmbiguousSendCause, CommentedLine, DefiniteSendError, ElicitationOwner, PromptAdmission, PromptPartSnapshotV1,
    PromptSubmissionSnapshot, SendFailure,
};

use crate::attended::Attended;
use crate::comments::{Claim, OpenClaims, is_comments, without_comments};
use crate::composer::{
    CallKind, ENGINE_AGENT, Looked, Mentioned, Picked, SentCommand, SlashCall, Then, files_named_in, mention_parts,
    slash_call,
};
use crate::dock::{CancelQueuedRequest, SendNow};
use crate::elicitation::{ElicitationReply, ElicitationVerdict};
use crate::engine_control::{ControlFailure, EngineControl};
use crate::left_by_another::{AccountSeen, Whose};
use crate::media_prefetch::classify_attachment;
use crate::on_its_way::{Repeated, Unclear, joined, send_what_did_not_arrive};
use crate::outgoing::{ActiveStep, ChatWas, LeavingStep, OutgoingPlace, OutgoingRecord, OutgoingWish, UnknownFence};
use crate::prompt::{FileVersion, PromptInput, PromptOrigin, prepare_submission};
use crate::recovery::{PromptRecoveryAction, ambiguous_recovery, definite_recovery};
use crate::timeline::{
    AttachmentPart, HistorySnapshot, LiveEvent, LiveOutcome, MergeReport, MessageRole, PartPayload, SessionTimeline,
    TimelineEvent, TimelineMessage,
};
use crate::tool_display::{ToolDisplaySnapshotV1, ToolProvenance, TrustedBindingSet};
use crate::unsent::beside::Lifted;
use crate::unsent::{Aside, ShownChats, TypedTexts};
use crate::{
    AttachmentRef, CallsUnread, CheckpointDropReason, CheckpointNotice, Command, CommandSent, DomainError, Draft,
    DraftKey, HandOver, LastAgent, LastModel, LastPress, MovingChat, MovingPhase, Ports, Press, PromptReconcilePort,
    QueuedProbe, ReconcileOutcome, SessionEffect, Snapshot, StartedChat, SubmissionRecord, SubmissionState, TierAsked,
    is_wider, tier_of_submission,
};

/// Result of one submission attempt as the page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubmitOutcome {
    Admitted {
        session_id: Option<SessionId>,
        message_id: MessageId,
    },
    /// `is_shown`: the composer it is in again is about it and says so. Any other is told where the user is.
    Rejected {
        message_id: MessageId,
        error: DefiniteSendError,
        recovery: PromptRecoveryAction,
        is_shown: bool,
    },
    Unconfirmed {
        message_id: MessageId,
        cause: AmbiguousSendCause,
        recovery: PromptRecoveryAction,
    },
}

/// A submission ready to go out: its content and ids, and the draft it was made from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedPrompt {
    pub(crate) key: DraftKey,
    /// The press it is of: one that is sent once more has the same id, and is of another press.
    pub(crate) pressed: Press,
    pub(crate) whose: Whose,
    pub(crate) submission: PromptSubmissionSnapshot,
    pub(crate) confirmed: Draft,
    /// It is the first of a new chat.
    pub(crate) starts_chat: bool,
    /// What it goes out as, if it is a command, and what those went out as whose words it repeats.
    pub(crate) commands: BTreeMap<MessageId, SentCommand>,
    /// It is made of an old message.
    pub(crate) ends_edit: bool,
    /// The comments on lines it takes along.
    pub(crate) comments: Claim,
    /// The messages that came back whose words it repeats.
    pub(crate) repeats: Vec<Repeated>,
    /// Those of them nobody knows the outcome of, to be asked for before it goes out.
    pub(crate) unclear: Vec<Unclear>,
    /// And those of these that are known to be in the chat by now.
    pub(crate) there: BTreeSet<MessageId>,
    /// It was sent before itself, and nobody knows what became of that.
    pub(crate) is_unclear: bool,
}

impl PreparedPrompt {
    /// `read` says what is in its files where a message it repeats may have arrived: what is the same is not sent again.
    /// And what is in a clip that may be another one than its transcript is of. Returns that ([`PromptReceipt::files`]).
    pub(crate) fn compares_files(
        &mut self,
        read: impl FnOnce(&BTreeMap<String, FileVersion>) -> BTreeMap<String, FileVersion>,
    ) -> BTreeMap<String, FileVersion> {
        let mut asked = self.confirmed.revisions.clone();
        let is_heard = |url: &str| transcript_of(&self.submission.parts, url).is_some();
        asked.retain(|url, file| file.read.is_none() && (!self.unclear.is_empty() || is_heard(url)));
        let files = if asked.is_empty() { asked } else { read(&asked) };
        self.confirmed.files_read(&mut self.submission.parts, &files);
        files
    }

    /// The last look at its files: what is `read` in them ([`Self::compares_files`]), and whether one of them `holds_back` the
    /// message. That is asked last: of one that was written once more since nobody knows what was said in it.
    pub fn looks_last(
        &mut self,
        read: impl FnOnce(&BTreeMap<String, FileVersion>) -> BTreeMap<String, FileVersion>,
        holds_back: impl FnOnce() -> Option<HeldBack>,
    ) -> (BTreeMap<String, FileVersion>, Option<HeldBack>) {
        (self.compares_files(read), holds_back())
    }

    /// The draft it was made from.
    pub const fn key(&self) -> &DraftKey {
        &self.key
    }

    pub const fn submission(&self) -> &PromptSubmissionSnapshot {
        &self.submission
    }

    pub fn command(&self) -> Option<&SentCommand> {
        self.commands.get(&self.submission.message_id)
    }

    /// What is known of the command it goes out as.
    pub(crate) fn looked(&self) -> Option<Looked<'_>> {
        let command = self.command()?;
        Some(if self.is_unclear { Looked::WentOut(command) } else { Looked::Kept(command) })
    }

    /// `sent` as it was prepared.
    pub(crate) fn again(sent: &SubmissionRecord) -> Self {
        Self {
            key: sent.key.clone(),
            pressed: sent.pressed,
            whose: sent.whose.clone(),
            submission: sent.submission.clone(),
            confirmed: sent.confirmed.clone(),
            starts_chat: false,
            commands: BTreeMap::new(),
            ends_edit: sent.ends_edit,
            comments: sent.comments.clone(),
            repeats: sent.repeats.clone(),
            unclear: sent.unclear.clone(),
            there: BTreeSet::new(),
            is_unclear: false,
        }
    }

    /// It runs on `model`, which was not known yet as it was prepared.
    pub fn decide_model(&mut self, model: Option<EngineModelRef>, variant: Option<ReasoningVariantId>) {
        (self.confirmed.model, self.confirmed.variant) = (model.clone(), variant.clone());
        (self.submission.model, self.submission.variant) = (model, variant);
    }

    /// The new chat it was written in is a session now, started by a prompt before it.
    pub fn follow(&mut self, started: &StartedChat) {
        if self.key == started.slot && self.submission.session_id.as_ref() == Some(&started.session) {
            self.key.session = Some(started.session.clone());
        }
    }
}

/// Why a submission was not handed to the engine after all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeldBack {
    /// The engine did not say whether it calls something, or what its chat has.
    CommandUnread,
    /// It calls this command, whose chat was looked at just now. That is written down before it goes out: the engine
    /// takes no id for a command, so nothing else would tell later whether it ran.
    Command(SentCommand),
    File(RefusedFile),
    /// The engine still has a folder that was taken back by now.
    OldFence,
}

/// A file a message names or carries that does not go along.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedFile {
    pub name: String,
    pub why: FileRefusal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileRefusal {
    Gone,
    NoPermission,
    /// Larger than [`crate::MAX_ATTACHMENT_BYTES`].
    TooLarge,
    /// It really is where the application keeps its credentials.
    Credentials,
    /// Neither a file nor a folder.
    Unusable,
    Unread,
}

/// What sending one submission came back with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptReceipt {
    pub admission: PromptAdmission,
    /// What the read-only check found; made only after an ambiguous admission.
    pub probed: Option<ReconcileOutcome>,
    /// The command it went out as.
    pub command: Option<SentCommand>,
    /// Messages it repeats which the engine had already. It went out without what they say.
    pub arrived: Vec<MessageId>,
    /// Whether it went out as something it calls; `None` while nobody knows.
    pub called: Option<bool>,
    /// Nothing was sent, and why.
    pub held_back: Option<HeldBack>,
    /// Read-only probe found an earlier attempt of this id already admitted, so nothing was sent again.
    pub found_before_send: bool,
    /// What was in its files, where that was read before it went out.
    pub files: BTreeMap<String, FileVersion>,
}

impl From<PromptAdmission> for PromptReceipt {
    fn from(admission: PromptAdmission) -> Self {
        Self {
            admission,
            probed: None,
            command: None,
            arrived: Vec::new(),
            called: None,
            held_back: None,
            found_before_send: false,
            files: BTreeMap::new(),
        }
    }
}

impl PromptReceipt {
    /// The send ended without an answer: it may have reached the engine or not.
    pub fn unanswered() -> Self {
        let failure =
            SendFailure::Ambiguous { correlation_id: String::new(), cause: AmbiguousSendCause::DurabilityUnconfirmed };
        Self::from(PromptAdmission::Rejected { failure })
    }

    /// Nothing was sent, because of `why`.
    pub fn held_back(why: HeldBack) -> Self {
        let failure = SendFailure::Definite { error: DefiniteSendError::Conflict };
        Self { held_back: Some(why), ..Self::from(PromptAdmission::Rejected { failure }) }
    }

    /// Whether the engine definitely refused it: certain, whoever asks and whenever.
    pub const fn definitely_refused(&self) -> bool {
        matches!(self.admission, PromptAdmission::Rejected { failure: SendFailure::Definite { .. } })
    }

    /// Whether the engine has the message, as far as that is known by now: by its own answer, or by what was looked up
    /// where it gave none.
    pub fn found(&self) -> ReconcileOutcome {
        match self.admission {
            PromptAdmission::Admitted => ReconcileOutcome::Accepted,
            _ if self.definitely_refused() => ReconcileOutcome::Absent,
            _ => self.probed.unwrap_or(ReconcileOutcome::StillUnknown),
        }
    }
}

/// Where `parts` have what is said in the attached clip `url`: right behind it.
pub(crate) fn transcript_of(parts: &[PromptPartSnapshotV1], url: &str) -> Option<usize> {
    let is_it = |part: &PromptPartSnapshotV1| matches!(part, PromptPartSnapshotV1::File { url: of, .. } if of == url);
    let at = parts.iter().position(is_it)? + 1;
    let part = parts.get(at)?;
    (matches!(part, PromptPartSnapshotV1::Text { .. }) && !is_comments(part)).then_some(at)
}

/// Sends `submission` once and, only when the outcome is ambiguous, checks it read-only by its message id, or
/// by what it left in its chat when it is a command. Never resends and touches no session state, so it can run
/// on any thread.
///
/// The engine takes a message it has already for the same one, but runs a command every time. So one of which nobody
/// knows what became goes out again only once it is known that it left nothing, and none goes out before what its chat
/// has is [kept](Looked::Kept): that comes back as [`HeldBack::Command`], also when the chat has something else by now.
pub fn send_prepared(
    ports: &dyn Ports,
    submission: &PromptSubmissionSnapshot,
    looked: Option<Looked<'_>>,
) -> PromptReceipt {
    let Some((name, said)) = slash_call(&submission.text) else {
        return looked_up(ports, submission, None, ports.submit(submission), false);
    };
    if let Some(Looked::WentOut(earlier)) = looked {
        let found = probe_submission(ports, submission, Some(earlier));
        if found != ReconcileOutcome::Absent {
            let command = Some(earlier.clone());
            return PromptReceipt {
                probed: Some(found),
                command,
                called: Some(true),
                found_before_send: found == ReconcileOutcome::Accepted,
                ..PromptReceipt::unanswered()
            };
        }
    }
    let kind = match looked {
        Some(_) => Some(CallKind::Command),
        None => {
            let picked = submission.parts.iter().find_map(|part| match part {
                PromptPartSnapshotV1::Call { kind } => Some(*kind),
                _ => None,
            });
            match ports.called(&submission.directory, name, picked) {
                Ok(kind) => kind,
                Err(CallsUnread) => return PromptReceipt::held_back(HeldBack::CommandUnread),
            }
        }
    };
    let Some(kind) = kind else { return looked_up(ports, submission, None, ports.submit(submission), false) };
    let command = match kind {
        CallKind::Skill => None,
        CallKind::Command => match looked {
            Some(Looked::WentOut(earlier)) => Some(earlier.clone()),
            looked => match (ports.before_command(submission, name), looked) {
                (None, _) => return PromptReceipt::held_back(HeldBack::CommandUnread),
                (Some(now), Some(Looked::Kept(kept))) if kept.has_seen_all(&now) => Some(kept.clone()),
                (Some(now), _) => return PromptReceipt::held_back(HeldBack::Command(now)),
            },
        },
    };
    let admission = ports.call(&without_comments(submission), &SlashCall { kind, name, said });
    looked_up(ports, submission, command, admission, true)
}

/// The receipt of `submission`, which went out as `command` and came back with `admission`. `called`: it went to
/// something it calls.
fn looked_up(
    ports: &dyn Ports,
    submission: &PromptSubmissionSnapshot,
    command: Option<SentCommand>,
    admission: PromptAdmission,
    called: bool,
) -> PromptReceipt {
    let ambiguous = matches!(admission, PromptAdmission::Rejected { failure: SendFailure::Ambiguous { .. } });
    let probed = ambiguous.then(|| probe_submission(ports, submission, command.as_ref()));
    PromptReceipt { probed, command, called: Some(called), ..PromptReceipt::from(admission) }
}

/// Read-only check of a sent submission, which went out as `command` if it is one. One without a session id
/// cannot be located, so its outcome stays unknown.
pub fn probe_submission(
    ports: &dyn PromptReconcilePort,
    submission: &PromptSubmissionSnapshot,
    command: Option<&SentCommand>,
) -> ReconcileOutcome {
    match (&submission.session_id, command) {
        (None, _) => ReconcileOutcome::StillUnknown,
        (Some(_), Some(command)) => ports.probe_command(submission, command),
        (Some(session), None) => ports.probe_admitted(session, &submission.message_id),
    }
}

/// Read-only: where the engine has `prepared`. A command has no id there, so it is asked for by what its chat had
/// before it, and has arrived or is nowhere.
pub fn probe_outgoing(ports: &dyn PromptReconcilePort, prepared: &PreparedPrompt) -> QueuedProbe {
    match (&prepared.submission.session_id, prepared.command()) {
        (None, _) => QueuedProbe::StillUnknown,
        (Some(session), None) => ports.probe_queued(session, &prepared.submission.message_id),
        (Some(session), command) => match probe_submission(ports, &prepared.submission, command) {
            ReconcileOutcome::Accepted => QueuedProbe::Delivered,
            // The chat it was to begin is there or is not, whatever it left there.
            ReconcileOutcome::Absent if prepared.starts_chat => {
                match ports.probe_queued(session, &prepared.submission.message_id) {
                    QueuedProbe::NoChat => QueuedProbe::NoChat,
                    _ => QueuedProbe::Absent,
                }
            }
            ReconcileOutcome::Absent => QueuedProbe::Absent,
            ReconcileOutcome::StillUnknown => QueuedProbe::StillUnknown,
        },
    }
}

/// Owns the session drafts, submission state and timelines for one application instance.
#[derive(Clone, Debug, Default)]
pub struct SessionService {
    pub(crate) snapshot: Snapshot,
    trusted: TrustedBindingSet,
    pub(crate) effects: Vec<SessionEffect>,
    started: Vec<StartedChat>,
    /// The commands nobody knows the outcome of whose chat has something new.
    lost: BTreeSet<MessageId>,
    /// When what was sent in this run went to an engine last.
    handed_over: BTreeMap<MessageId, HandOver>,
    /// What was on its way [then](Self::nothing_goes_on_by_itself), until the user goes on in its chat.
    pub(crate) outlived: BTreeSet<MessageId>,
    pub(crate) shown: ShownChats,
    pub(crate) typed: TypedTexts,
    /// The composers in which an input method composes letters right now.
    pub(crate) composing: BTreeSet<DraftKey>,
    /// The windows that were closed.
    pub(crate) closed: BTreeSet<WindowId>,
    /// What came back into each draft and was not changed since, in the order it is there.
    pub(crate) back: BTreeMap<DraftKey, Vec<Repeated>>,
    /// How many comments were written on lines.
    pub(crate) comments_written: u64,
    pub(crate) open_claims: OpenClaims,
    /// What the user has in a composer while a message that was set aside goes out through it.
    pub(crate) lifted: Option<Lifted>,
    /// Plain notices for waiting go-back wishes that failed or were dropped.
    checkpoint_notices: Vec<CheckpointNotice>,
    /// Chat keys whose outgoing messages were returned on account change or loss of their engine, so the host says why.
    pub(crate) returned_queued: Vec<DraftKey>,
    /// The chats an engine let go of a request to sum up in, as another account had made it.
    pub(crate) dropped_summaries: Vec<SessionId>,
    /// The chats that have their name from an earlier run and were named by no engine when that ended.
    pub(crate) unproven: BTreeSet<SessionId>,
    /// Those of them no engine has: what was there is [in the new chat](Self::chat_never_began).
    pub(crate) never_began: Vec<SessionId>,
    /// Whether it was read who is signed in. Until then what an earlier run kept is that of whoever it says.
    pub(crate) account_seen: AccountSeen,
    /// The sign-in that was there as this run got to know of one: what was pressed before that is of it.
    pub(crate) first_sign_in: Option<AccountEpoch>,
    pub(crate) attended: Attended,
}

impl SessionService {
    pub fn new() -> Self {
        Self::default()
    }

    pub const fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Whose the tool is that a request is about: what the card of its own call says, and before that has one the
    /// authority the request [states](ToolProvenance::stated). No other call of the same name counts: a connector of
    /// that name may have taken the place of the tool since.
    pub fn whose(
        &self,
        card: Option<&ToolDisplaySnapshotV1>,
        (origin, tool): (ToolOrigin, &CanonicalToolId),
        stated: &serde_json::Value,
    ) -> ToolProvenance {
        let stated = || ToolProvenance::stated(origin, tool, stated, &self.trusted);
        card.map_or_else(stated, ToolDisplaySnapshotV1::provenance)
    }

    /// Whether an input method composes letters in the composer of `key` right now.
    pub fn set_composing(&mut self, key: &DraftKey, is_composing: bool) {
        if is_composing {
            self.composing.insert(key.clone());
        } else {
            self.composing.remove(key);
        }
    }

    /// Drains [the chat keys](Self::returned_queued) whose outgoing messages returned to draft.
    pub fn take_returned_queued(&mut self) -> Vec<DraftKey> {
        std::mem::take(&mut self.returned_queued)
    }

    /// Drains [the chats](Self::dropped_summaries) that are not summed up.
    pub fn take_dropped_summaries(&mut self) -> Vec<SessionId> {
        std::mem::take(&mut self.dropped_summaries)
    }

    /// Drains the chats that [never began](Self::chat_never_began): a window that shows one is in a new chat.
    pub fn take_never_begun(&mut self) -> Vec<SessionId> {
        std::mem::take(&mut self.never_began)
    }

    /// Work the host must do (start or cancel transcripts, ask the engine to steer or stop),
    /// in the order it arose.
    pub fn take_effects(&mut self) -> Vec<SessionEffect> {
        std::mem::take(&mut self.effects)
    }

    /// The new chats that became sessions since this was asked last.
    pub fn take_started_chats(&mut self) -> Vec<StartedChat> {
        std::mem::take(&mut self.started)
    }

    /// The messages to be looked for since this was asked last ([`probe_submission`]): their chat has something new.
    pub fn take_lost(&mut self) -> Vec<MessageId> {
        std::mem::take(&mut self.lost).into_iter().collect()
    }

    /// Nobody took the question what became of `message`: it is to be looked for as before.
    pub fn is_still_lost(&mut self, message: MessageId) {
        self.lost.insert(message);
    }

    pub fn apply(&mut self, command: Command) -> Result<&Snapshot, DomainError> {
        match command {
            Command::EditDraft { key, text } => self.edit_draft(key, |draft| draft.text = text),
            Command::AppendToDraft { key, typed } => self.edit_draft(key, |draft| draft.text.push_str(&typed)),
            Command::AddToDraft { key, words } => self.edit_draft(key, |draft| {
                if !draft.text.trim_end().ends_with(&words) {
                    draft.text = joined(&draft.text, &words);
                }
            }),
            Command::DeleteBackward { key } => self.edit_draft(key, |draft| {
                draft.text.pop();
            }),
            Command::SetDraftAttachments { key, attachments } => {
                self.edit_draft(key, |draft| {
                    draft.attachments = attachments;
                    draft.prune_revisions();
                });
            }
            Command::SetDraftModel { key, model, variant } => self.edit_draft(key, |draft| {
                draft.model = model;
                draft.variant = variant;
            }),
            Command::SetDraftAgent { key, agent } => self.edit_draft(key, |draft| draft.works_as(agent)),
            Command::PickOffer { key, picked } => self.offer_picked(key, picked),
            Command::SelectTier { key, tier } => {
                self.snapshot.chosen_tiers.insert(key.clone(), tier);
                self.keep_draft(&key);
            }
            Command::PickModel { key, pick } => {
                self.snapshot.picked_models.insert(key.clone(), pick);
                self.keep_draft(&key);
            }
            Command::WindowClosed { window } => self.window_closed(window),
            Command::UnsentRead { texts } => {
                let of_this_run = self.snapshot.outgoing.keys().cloned().collect();
                let given_back = self.given_back_of(&texts);
                let texts = self.for_this_account(texts);
                self.unsent_read(texts);
                given_back.into_iter().for_each(|sent| self.is_as_it_was_sent(sent));
                self.finds_who_made_it();
                self.nothing_goes_on_by_itself(&of_this_run);
            }
            Command::ChatShown { key } => {
                self.chat_shown(&key);
                key.session.iter().for_each(|session| self.settle_undone(session));
            }
            Command::NewChatMoved { from, to } => self.move_new_chat(&from, &to),
            Command::CheckpointAnswered { session, result } => self.checkpoint_answered(&session, result),
            Command::AdmissionSettled { message_id, admission } => self.settle(&message_id, admission)?,
            Command::AttachToDraft { key, attachment, content } => self.attach(key, attachment, content),
            Command::AttachUnread { key, attachment } => {
                let url = attachment.url.clone();
                self.attach(key.clone(), attachment, None);
                self.snapshot.media.set_reading(&key, &url, true);
            }
            Command::AttachmentRead { key, url, content } => self.attachment_read(&key, &url, content),
            Command::RemoveDraftAttachment { key, url } => {
                self.edit_draft(key, |draft| {
                    draft.attachments.retain(|attachment| attachment.url != url);
                    draft.revisions.remove(&url);
                });
            }
            Command::TranscriptProgress { prefetch, state } => {
                self.snapshot.media.progress(&prefetch, state);
            }
            Command::SetTrustedToolBindings { bindings } => self.trusted = bindings,
            Command::StreamDisconnected => {
                self.snapshot.timelines.values_mut().for_each(SessionTimeline::disconnect);
            }
            Command::EngineGone => {
                self.snapshot.timelines.values_mut().for_each(SessionTimeline::disconnect);
                self.drop_waiting_reverts(
                    |moving| moving.phase == MovingPhase::WaitingForTurnEnd,
                    CheckpointDropReason::EngineChanged,
                );
            }
            Command::EndUnanswered { session, calls } => {
                if let Some(timeline) = self.snapshot.timelines.get_mut(&session) {
                    timeline.end_unanswered(&calls);
                }
            }
            Command::StreamReconnected { generation } => {
                self.snapshot.timelines.values_mut().for_each(|timeline| timeline.reconnect(generation));
                self.snapshot.elicitations_of(generation);
                self.snapshot.engines.answers(generation);
                self.drop_waiting_reverts(
                    |moving| {
                        moving.phase != MovingPhase::InFlight && moving.generation.is_some_and(|had| had != generation)
                    },
                    CheckpointDropReason::EngineChanged,
                );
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
            Command::SendNow { key, directory, item } => self.send_now(key, directory, item)?,
            Command::SendNowAnswered { request: SendNow { key, session, item, tier, is_chosen, .. }, result } => {
                if let Some(timeline) = self.snapshot.timelines.get_mut(&session) {
                    timeline.dock_mut().send_now_answered(&item);
                }
                let asked = self.tier_answered(&session, Some(&item), result);
                if let (Some(tier), Ok(())) = (tier.filter(|_| is_chosen), result) {
                    let seq = asked.map_or_else(|| self.next_tier_seq(), |asked| asked.seq);
                    self.confirm_tier(Some(&key), &session, Some(&item), tier, seq);
                }
            }
            Command::CompactAnswered { session, tier, result } => {
                if matches!(result, Ok(()) | Err(ControlFailure::Unconfirmed)) {
                    self.snapshot.unsent.summaries.insert(session.clone(), self.whose_is_pressed_now());
                }
                let asked = self.tier_answered(&session, None, result);
                if let (Some(tier), Ok(())) = (tier, result) {
                    let (key, seq) = match asked {
                        Some(asked) => (Some(asked.key), asked.seq),
                        None => (None, self.next_tier_seq()),
                    };
                    self.confirm_tier(key.as_ref(), &session, None, tier, seq);
                }
            }
            Command::RequestStop { session } => {
                self.effects.extend(self.snapshot.request_stop(&session)?.map(SessionEffect::Dock));
            }
            Command::ChatsListed(listing) => self.snapshot.chats_listed(listing),
            Command::ChatRenamed { session, name } => {
                self.snapshot.helper_renamed(&session, &name);
                self.snapshot.chat_renamed(&session, name);
            }
            Command::HelperFound(helper) => self.snapshot.helper_found(helper),
            Command::ChatGone { session, is_deleted } => {
                self.nobody_attends(&session);
                self.unproven.remove(&session);
                self.drop_moving_revert(&session, CheckpointDropReason::ChatChanged);
                self.snapshot.moving.remove(&session);
                self.snapshot.outgoing.retain(|_, rec| {
                    (rec.place.is_here() && !rec.from_restart)
                        || (rec.key.session.as_ref() != Some(&session)
                            && rec.submission.session_id.as_ref() != Some(&session))
                });
                self.snapshot.engines.left.remove(&session);
                self.snapshot.chat_gone(&session);
                if is_deleted {
                    self.snapshot.writing.retain(|_, writing| !writing.is_in(&session));
                    self.snapshot.unsent.forget(session);
                }
                self.snapshot.sync_outgoing_to_unsent();
            }
            Command::AccountIs(here) => self.account_is(here),
            Command::AccountUnread => self.account_unread(),
            Command::UnsentLooked { is_all } => self.unsent_looked(is_all),
            Command::AccountChanged(here) => {
                self.drop_waiting_reverts(|_| true, CheckpointDropReason::AccountChanged);
                self.snapshot.moving.clear();
                self.account_is(here);
                self.snapshot.engines.folders_are_others();
                self.snapshot.timelines.clear();
                self.snapshot.begun.clear();
                self.snapshot.tiers_asked.clear();
                self.snapshot.turns.clear();
                self.snapshot.sync_outgoing_to_unsent();
            }
            Command::ChatOpened { session, directory } => self.snapshot.chat_used(session, directory, None),
            Command::ElicitationAsked { generation, prompt } => self.snapshot.elicitation_asked(generation, prompt),
            Command::ElicitationSettled { id, resolution } => self.snapshot.elicitation_settled(&id, &resolution),
            Command::EditElicitation { id, field, edit } => {
                if let Some(asked) = self.snapshot.elicitations.get_mut(&id).filter(|asked| asked.is_open()) {
                    asked.edit(field, edit);
                }
            }
            Command::ElicitationReplied { reply, result } => self.snapshot.elicitation_replied(&reply, result),
        }
        Ok(&self.snapshot)
    }

    /// What the engine is to be told about the question `id`, once. `None` when there is nothing to tell: it
    /// is over, already being settled, or not filled in. [`Command::ElicitationReplied`] says how it went.
    pub fn settle_elicitation(
        &mut self,
        id: &ElicitationRequestId,
        verdict: ElicitationVerdict,
    ) -> Option<ElicitationReply> {
        self.snapshot.settle_elicitation(id, verdict)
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
        let is_all_carried_out = event.event == TimelineEvent::ExecutionIdle;
        let is_stopped = matches!(event.event, TimelineEvent::PartUpserted { part: PartPayload::Stopped(_), .. });
        let is_turn_ended = matches!(
            event.event,
            TimelineEvent::ExecutionIdle | TimelineEvent::ExecutionInterrupted | TimelineEvent::ExecutionCutOff
        );
        let checkpoint_moved = match &event.event {
            TimelineEvent::CheckpointMoved { message_id } => Some(message_id.clone()),
            _ => None,
        };
        let event_generation = event.generation;
        let inbox_enqueued = match &event.event {
            TimelineEvent::Inbox(crate::dock::InboxEvent::Enqueued { item: queued }) => Some(queued.id.clone()),
            _ => None,
        };
        let inbox_ended = match &event.event {
            TimelineEvent::Inbox(crate::dock::InboxEvent::Delivered { id }) => Some((id.clone(), true)),
            TimelineEvent::Inbox(crate::dock::InboxEvent::Cancelled { id }) => Some((id.clone(), false)),
            _ => None,
        };
        let held = || SessionTimeline::new(session.clone());
        let timeline = self.snapshot.timelines.entry(session.clone()).or_insert_with(held);
        let is_known = user_message.as_ref().is_some_and(|message_id| timeline.message(message_id).is_some());
        let begins = match &event.event {
            TimelineEvent::ExecutionStarted { turn_id } if !timeline.is_running() => Some(turn_id.clone()),
            _ => None,
        };
        let outcome = timeline.apply_live(event, &self.trusted);
        if outcome == LiveOutcome::Applied {
            if let Some(turn) = begins {
                self.call_begins(&session, turn.as_ref().map(|turn| turn.as_str()));
            }
            if let Some(item) = inbox_enqueued {
                self.on_outgoing_inbox_enqueued(event_generation, &item);
            }
            if let Some((id, is_delivered)) = inbox_ended
                && let Ok(message_id) = MessageId::new(id.as_str())
            {
                if is_delivered {
                    self.snapshot.finds_what_was_called(&session);
                    self.settle_outgoing_delivered(&message_id);
                } else {
                    let externally_cancelled = self.snapshot.outgoing.get(&message_id).is_some_and(|rec| {
                        matches!(rec.wish, OutgoingWish::None | OutgoingWish::Now)
                            && matches!(rec.active_step, None | Some(ActiveStep::Save { .. }))
                            && matches!(rec.place, OutgoingPlace::There { engine } if !self.snapshot.engines.is_revoked(engine))
                    });
                    if externally_cancelled {
                        self.snapshot.outgoing.remove(&message_id);
                        self.snapshot.sync_outgoing_to_unsent();
                    }
                }
            }
            if let Some(message_id) = user_message {
                self.settle_seen(&message_id);
                self.settle_outgoing_delivered(&message_id);
                if !is_known {
                    self.ends_overtaken_revert(&session);
                    if !self.snapshot.is_admitted(&message_id) {
                        self.look_for_commands(&session);
                    }
                }
            }
            if let Some(moved_to) = checkpoint_moved {
                self.reconcile_moving_checkpoint(&session, moved_to.as_ref());
            }
            if is_all_carried_out {
                self.snapshot.unsent.summaries.remove(&session);
            }
            if is_stopped {
                self.snapshot.finds_who_stopped(&session);
            }
            if is_turn_ended {
                self.snapshot.forgets_what_was_carried_out(&session);
                self.retry_waiting_revert(&session);
            }
        }
        self.settle_undone(&session);
        outcome
    }

    /// Merges a history snapshot (snapshot first, then the buffered live events newer than it).
    /// Every user message it holds settles the kept submission with that id, so an admitted
    /// prompt is shown once and a draft edited while offline is kept. The chat goes on in the tier and on
    /// the model of the last of them, also when an earlier run of this host sent it.
    pub fn apply_history(
        &mut self,
        session: SessionId,
        mut snapshot: HistorySnapshot,
    ) -> Result<MergeReport, DomainError> {
        let (last, last_model) = (snapshot.last_agent.take(), snapshot.last_model.take());
        // It is in the chat to be sent and not in the queue any more, as soon as the engine hears of it.
        let is_left = |item: &crate::QueuedPrompt| {
            MessageId::new(item.id.as_str()).is_ok_and(|id| self.snapshot.engines.is_left(&id))
        };
        snapshot.inbox.retain(|item| !is_left(item));
        let held = || SessionTimeline::new(session.clone());
        let timeline = self.snapshot.timelines.entry(session.clone()).or_insert_with(held);
        let mut report = timeline.apply_history(snapshot, &self.trusted).ok_or(DomainError::StaleSnapshot)?;
        if let Some(last) = last {
            self.found_agent(&session, last);
        }
        if let Some(last) = last_model {
            self.found_model(&session, last);
        }
        for message_id in &report.user_messages {
            self.settle_seen(message_id);
            self.settle_outgoing_delivered(message_id);
        }
        self.look_for_commands(&session);
        self.snapshot.finds_what_was_called(&session);
        self.snapshot.finds_who_stopped(&session);
        self.snapshot.forgets_what_was_carried_out(&session);
        self.settle_undone(&session);
        report.needs_another_snapshot |= self.reconcile_moving_from_history(&session);
        if let Some(timeline) = self.snapshot.timeline(&session) {
            let delivered: BTreeSet<MessageId> = timeline
                .messages()
                .iter()
                .filter(|message| message.role == MessageRole::User)
                .map(|message| message.id.clone())
                .collect();
            for message_id in delivered {
                self.settle_outgoing_delivered(&message_id);
            }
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
        let mut prepared = self.prepare_prompt_submission(key, directory, origin, ids)?;
        let message_id = prepared.submission.message_id.clone();
        self.begin_prompt_submission(prepared.clone());
        loop {
            let send = |submission: &_, looked: Option<Looked<'_>>| send_prepared(ports, submission, looked);
            let receipt = send_what_did_not_arrive(ports, &prepared, send);
            // Nobody writes anything down here.
            let Some(HeldBack::Command(command)) = receipt.held_back else {
                return self.settle_prompt_submission(&message_id, receipt);
            };
            prepared.commands.insert(message_id.clone(), command);
        }
    }

    /// The submission the draft of `key` goes out as. From here on that is the draft of the next message, and this
    /// one waits: it is handed to the engine ([`Self::begin_prompt_submission`]) or given back
    /// ([`Self::give_back`]). One that did not arrive keeps its message id as long as nothing in it was changed; the
    /// same words sent while it is on its way are another message.
    pub fn prepare_prompt_submission(
        &mut self,
        key: &DraftKey,
        directory: CanonicalDirectory,
        origin: PromptOrigin,
        ids: &dyn IdMintPort,
    ) -> Result<PreparedPrompt, DomainError> {
        self.prepare_with_comments(key, directory, origin, ids, &|_| false)
    }

    /// [`Self::prepare_prompt_submission`], where `is_outdated` says of a commented line whether its turn or its
    /// file changed since.
    pub fn prepare_with_comments(
        &mut self,
        key: &DraftKey,
        directory: CanonicalDirectory,
        origin: PromptOrigin,
        ids: &dyn IdMintPort,
        is_outdated: &dyn Fn(&CommentedLine) -> bool,
    ) -> Result<PreparedPrompt, DomainError> {
        let has_comments = !self.snapshot.comments_of(key).is_empty();
        let draft = self.snapshot.drafts.get(key).cloned().or_else(|| has_comments.then(Draft::default));
        let draft = draft.ok_or(DomainError::NoDraft)?;
        let mut comments = self.snapshot.claimed(key, &draft.text, is_outdated);
        let again = self.sent_before(key, &directory, &comments);
        // It is known to call nothing.
        comments.is_sure |= again.is_some();
        let mut parts = self.prompt_parts(key, &draft, again);
        parts.extend(comments.part());
        // The chat that a message which came back may have begun is begun once.
        let may_be_begun = || {
            let sent = self.snapshot.latest_submission(key).filter(|sent| self.snapshot.came_back(sent))?;
            sent.submission.session_id.clone().filter(|_| sent.submission.directory == directory)
        };
        let begins = self.lifted.as_ref().filter(|lifted| lifted.key == *key).and_then(|lifted| lifted.begins.clone());
        let named = key.session.clone().or_else(|| begins.clone());
        let of_it = named.or_else(|| again?.submission.session_id.clone());
        let session_id = of_it.or_else(|| self.snapshot.begins(key, &directory)).or_else(may_be_begun);
        let is_unclear = again.is_some_and(SubmissionRecord::is_unknown);
        let input = PromptInput {
            message_id: again.map(|sent| sent.submission.message_id.clone()),
            session_id,
            directory,
            origin,
            text: draft.text.clone(),
            parts,
            agent: self.agent_to_name(key, &draft),
            tier: self.snapshot.tier(key),
            model: draft.model.clone(),
            variant: draft.variant.clone(),
        };
        let submission = prepare_submission(input, ids)?;
        let pressed = self.snapshot.unsent.next_press();
        let (starts_chat, ends_edit) = (key.session.is_none(), self.snapshot.aside.contains_key(key));
        let key = if let Some(chat) = begins {
            self.snapshot.drafts.remove(key);
            self.snapshot.chat_is_to_begin(chat.clone(), submission.directory.clone(), &submission.text);
            DraftKey { session: Some(chat), ..key.clone() }
        } else {
            key.clone()
        };
        let (repeats, unclear) = self.repeats(&key, &submission.message_id);
        let commands = self.snapshot.commands_of(unclear.iter().map(|sent| &sent.submission.message_id));
        let prepared = PreparedPrompt {
            key,
            pressed,
            whose: self.whose_is_pressed_now(),
            submission,
            confirmed: draft,
            starts_chat,
            commands,
            ends_edit,
            comments,
            repeats,
            unclear,
            there: BTreeSet::new(),
            is_unclear,
        };
        if let Some(lifted) = self.lifted.as_ref().filter(|lifted| lifted.key == prepared.key) {
            let message = prepared.submission.message_id.clone();
            self.snapshot.goes_on.insert(message, lifted.goes_on.clone());
        }
        self.take_for_sending(&prepared);
        if let Some(session) = &prepared.submission.session_id {
            self.overtakes_revert(session);
        }
        Ok(prepared)
    }

    /// Records that `prepared` is on its way to the engine.
    pub fn begin_prompt_submission(&mut self, prepared: PreparedPrompt) {
        let PreparedPrompt { key, pressed, whose, submission, confirmed, starts_chat, .. } = prepared;
        let PreparedPrompt { ends_edit, comments, .. } = prepared;
        let (repeats, unclear, message_id) = (prepared.repeats, prepared.unclear, submission.message_id.clone());
        let engine_gen = self
            .snapshot
            .outgoing
            .get(&message_id)
            .and_then(|rec| match rec.place {
                OutgoingPlace::Going { engine } => Some(engine),
                _ => None,
            })
            .unwrap_or_else(|| codepuppy_contracts::entities::EngineGeneration::new(1));
        if let Some(rec) = self.snapshot.outgoing.get_mut(&message_id) {
            rec.key = key.clone();
            rec.submission = submission.clone();
            rec.confirmed = confirmed.clone();
            rec.place = OutgoingPlace::Going { engine: engine_gen };
            if rec.active_step.is_none() {
                rec.active_step = Some(ActiveStep::Send { engine: engine_gen });
            }
        } else {
            let mut rec = OutgoingRecord {
                key: key.clone(),
                pressed,
                whose: whose.clone(),
                submission: submission.clone(),
                confirmed: confirmed.clone(),
                comments: comments.clone(),
                place: OutgoingPlace::Going { engine: engine_gen },
                wish: OutgoingWish::None,
                starts_chat,
                ends_edit,
                repeats: repeats.clone(),
                unclear: unclear.clone(),
                is_unclear: prepared.is_unclear,
                model_decided: submission.model.is_some(),
                from_restart: false,
                is_of_unread: false,
                held_since: None,
                saved_for: Some(engine_gen),
                disk_dirty: true,
                is_unwritten: false,
                active_step: Some(ActiveStep::Send { engine: engine_gen }),
                failures: 0,
                retry_at_ms: None,
                chat_was: ChatWas::AtRest,
                is_replaced: false,
                is_to_edit: false,
                has_begun: false,
                beside: BTreeSet::new(),
            };
            rec.clear_backoff();
            self.snapshot.outgoing.insert(message_id.clone(), rec);
        }
        self.snapshot.sync_outgoing_to_unsent();
        if self.snapshot.is_admitted(&message_id) {
            // It was sent before and the engine has said meanwhile that it has it.
            return self.let_go(&key);
        }
        self.supersede_latest(&key, &message_id);
        self.snapshot.forget_timed_out(&ElicitationOwner::Global);
        if let Some(session) = &submission.session_id {
            self.snapshot.forget_timed_out(&ElicitationOwner::Session(session.clone()));
            let (directory, text) = (submission.directory.clone(), submission.text.as_str());
            if starts_chat {
                self.snapshot.chat_is_to_begin(session.clone(), directory, text);
            } else {
                self.snapshot.chat_used(session.clone(), directory, Some(text));
            }
        }
        if let Some(session) = submission.session_id.as_ref().filter(|_| starts_chat) {
            // The prompt starts the session, so nobody gave it another agent or model before, nor said anything there.
            self.snapshot.begun.insert(session.clone());
            let started = LastAgent { message_id: message_id.clone(), agent: submission.agent.clone() };
            self.snapshot.last_agents.entry(session.clone()).or_insert((pressed, started));
            if let Some(started) = self.snapshot.last_model(&submission) {
                self.snapshot.last_models.entry(session.clone()).or_insert((pressed, started));
            }
        }
        let seq = self.next_tier_seq();
        let Snapshot { outgoing, submissions, .. } = &self.snapshot;
        self.handed_over.retain(|sent, _| outgoing.contains_key(sent) || submissions.contains_key(sent));
        self.handed_over.insert(message_id.clone(), seq.clone());
        let before = self.snapshot.submissions.get(&message_id);
        let (unconfirmed, sent_before, sent_before_seq) = match before {
            Some(before) if before.is_on_its_way() => {
                (before.unconfirmed, before.sent_before.clone(), before.sent_before_seq.clone())
            }
            // It can arrive still, also when a later attempt was refused.
            Some(before) if before.is_unknown() => {
                let sent = before.sent_before.as_ref().filter(|sent| is_wider(sent, &before.submission));
                let sent = sent.unwrap_or(&before.submission).clone();
                let cause = match before.state {
                    SubmissionState::Unconfirmed { cause } => Some(cause),
                    _ => before.unconfirmed,
                };
                (cause, Some(sent), Some(before.seq.clone()))
            }
            _ => (None, None, None),
        };
        let state = SubmissionState::Sending;
        let is_stopped = false;
        let record = SubmissionRecord {
            key,
            pressed,
            whose,
            submission,
            confirmed,
            state,
            unconfirmed,
            seq,
            sent_before,
            sent_before_seq,
            repeats,
            unclear,
            ends_edit,
            is_stopped,
            comments,
        };
        // One that was refused is over with the message that was made of it.
        for repeated in &record.repeats {
            let submissions = &mut self.snapshot.submissions;
            let is_over = |sent: &SubmissionRecord| matches!(sent.state, SubmissionState::Rejected { .. });
            if submissions.get(&repeated.message).is_some_and(|sent| is_over(sent) && !sent.is_unknown()) {
                submissions.remove(&repeated.message);
            }
        }
        self.snapshot.submissions.insert(message_id, record);
    }

    /// The prompt `message_id` was not handed to the engine this time and will not be: it is no submission, and
    /// what it said is in its draft again. Anything already known of it stays, and so does that nobody knows what
    /// became of it before: that an earlier attempt got no answer, or that the queue it was in is an engine's still. That
    /// queue lets go of it, whoever is signed in: the user has it in the input and sends it from there.
    pub fn prompt_not_sent(&mut self, message_id: &MessageId) {
        let Snapshot { submissions, outgoing, .. } = &mut self.snapshot;
        let Some(record) = submissions.get_mut(message_id).filter(|sent| sent.is_on_its_way()) else { return };
        let may_be_there = outgoing.get(message_id).is_some_and(|rec| rec.is_unclear);
        // One that got no answer before is asked for as it goes out again.
        let waits_there = may_be_there && record.unconfirmed.is_none();
        let is_unknown =
            record.unconfirmed.or_else(|| may_be_there.then_some(AmbiguousSendCause::DurabilityUnconfirmed));
        record.forget_last_attempt();
        // Nothing of it is on its way any more, whatever else is known of it.
        record.state = is_unknown.map_or(SubmissionState::Rejected { error: DefiniteSendError::Conflict }, |cause| {
            SubmissionState::Unconfirmed { cause }
        });
        let begins = record.submission.session_id.clone().filter(|_| record.key.session.is_none());
        self.comes_back(message_id);
        if is_unknown.is_none() {
            self.snapshot.submissions.remove(message_id);
            self.snapshot.outgoing.remove(message_id);
            self.release_unused_latest(message_id);
            begins.into_iter().for_each(|session| self.snapshot.chat_not_begun(&session));
        } else {
            let (mut drop_copy, mut left) = (None, None);
            if let Some(rec) = self.snapshot.outgoing.get_mut(message_id) {
                let engine =
                    rec.place.engine().unwrap_or_else(|| codepuppy_contracts::entities::EngineGeneration::new(1));
                rec.active_step = None;
                rec.is_unclear = true;
                rec.disk_dirty = true;
                if rec.wish == OutgoingWish::Drop {
                    rec.place = OutgoingPlace::Leaving { engine, step: LeavingStep::Withdraw };
                    drop_copy = Some(rec.clone());
                } else {
                    rec.place = OutgoingPlace::Unknown { engine, fence: UnknownFence::Untouched };
                    left = waits_there.then(|| rec.clone());
                }
            }
            if let Some(rec_copy) = drop_copy {
                self.removes_draft_of(message_id, &rec_copy);
            }
            if let Some(rec) = left {
                self.snapshot.is_left_in_the_queue(&rec);
            }
        }
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// The user stops what a message on its way to `session` calls. `None` when there is none, or it was stopped
    /// already.
    pub fn stop_call(&mut self, session: &SessionId) -> Option<EngineControl> {
        let message = self.snapshot.call_in(session).filter(|call| !call.is_stopped)?.submission.message_id.clone();
        self.snapshot.submissions.get_mut(&message)?.is_stopped = true;
        let is_with_engine = |rec: &OutgoingRecord| matches!(rec.active_step, Some(ActiveStep::Send { .. }));
        if self.snapshot.outgoing.get(&message).is_some_and(|rec| !is_with_engine(rec)) {
            // What it calls is only being written down.
            self.set_outgoing_wish(&message, OutgoingWish::BackToDraft);
        }
        Some(EngineControl::StopCommand { session: session.clone(), message })
    }

    /// Whether the user stopped the message `message_id` before it did anything, by what its send came back with.
    /// It was not sent then, and what it said is in its draft again.
    pub fn settle_stopped(&mut self, message_id: &MessageId, receipt: &PromptReceipt) -> bool {
        let left_nothing = receipt.command.is_some() && receipt.probed == Some(ReconcileOutcome::Absent);
        let stopped = self.snapshot.submissions.get_mut(message_id).filter(|record| {
            record.is_stopped && record.is_on_its_way() && (left_nothing || receipt.definitely_refused())
        });
        let Some(record) = stopped else { return false };
        record.unconfirmed = None;
        self.prompt_not_sent(message_id);
        true
    }

    /// Applies what a send came back with to the submission it was for. The event stream may have
    /// settled it first: what is already certain (admitted, or definitely refused) stays.
    pub fn settle_prompt_submission(
        &mut self,
        message_id: &MessageId,
        receipt: PromptReceipt,
    ) -> Result<SubmitOutcome, DomainError> {
        let outcome = self.settle_prompt_submission_inner(message_id, receipt)?;
        // All of it can be with the one it repeats, and that is settled.
        if !matches!(&outcome, SubmitOutcome::Admitted { message_id: of, .. } if of != message_id) {
            self.sync_outgoing_after_send_settled(message_id, &outcome);
        }
        Ok(outcome)
    }

    fn settle_prompt_submission_inner(
        &mut self,
        message_id: &MessageId,
        receipt: PromptReceipt,
    ) -> Result<SubmitOutcome, DomainError> {
        if let Some(last) = receipt.arrived.last() {
            receipt.arrived.iter().for_each(|earlier| self.is_there_after_all(earlier, message_id));
            let is_left = self.earlier_arrived(message_id, &receipt.arrived);
            for earlier in &receipt.arrived {
                // One the engine reported meanwhile is settled.
                if let Ok(settled) = self.settle_admitted(earlier) {
                    self.sync_outgoing_after_send_settled(earlier, &settled);
                }
            }
            if !is_left {
                return self.settle_admitted(last);
            }
        }
        let sent = self.snapshot.submissions.get(message_id).and_then(|record| record.submission.session_id.as_ref());
        if let (Some(chat), Some(sent)) = (sent.or(self.snapshot.admitted_in(message_id)), receipt.command.clone()) {
            // What it was known by as it went out says no more than what is known of it since.
            let of = CommandSent {
                chat: chat.clone(),
                pressed: self.snapshot.press_of(message_id),
                sent,
                may_run: true,
                is_not_found: false,
                said: None,
                made: BTreeSet::new(),
                alike: BTreeSet::new(),
            };
            let of = self.snapshot.commands.entry(message_id.clone()).or_insert(of);
            (of.may_run, of.is_not_found) = (true, false);
            self.snapshot.finds_those_alike(message_id);
        }
        self.message_called(message_id, receipt.called);
        if self.snapshot.is_admitted(message_id) {
            return self.settle_admitted(message_id);
        }
        let found_before_send = receipt.found_before_send;
        let failure = match receipt {
            PromptReceipt { admission: PromptAdmission::Rejected { failure }, probed, .. }
                if probed != Some(ReconcileOutcome::Accepted) =>
            {
                failure
            }
            _ => {
                if found_before_send && let Some(record) = self.snapshot.submissions.get_mut(message_id) {
                    record.forget_last_attempt();
                }
                return self.settle_admitted(message_id);
            }
        };
        let record = self.snapshot.submissions.get_mut(message_id).ok_or(DomainError::UnknownSubmission)?;
        let (message_id, was_on_its_way) = (message_id.clone(), record.is_on_its_way());
        let (key, confirmed) = (record.key.clone(), record.confirmed.clone());
        let error = match (failure, record.state) {
            (SendFailure::Definite { error }, _) | (_, SubmissionState::Rejected { error }) => error,
            (SendFailure::Ambiguous { cause, .. }, _) => {
                record.state = SubmissionState::Unconfirmed { cause };
                // The files may have reached the engine.
                self.snapshot.media.mark_sent(&key, &message_id, &confirmed.attachments);
                if was_on_its_way {
                    self.comes_back(&message_id);
                }
                return Ok(SubmitOutcome::Unconfirmed { message_id, cause, recovery: ambiguous_recovery(cause) });
            }
        };
        record.state = SubmissionState::Rejected { error };
        let is_unknown = record.is_unknown();
        self.snapshot.commands.remove(&message_id);
        if was_on_its_way {
            self.comes_back(&message_id);
        }
        // That attempt alone is over.
        self.snapshot.submissions.get_mut(&message_id).map(SubmissionRecord::forget_last_attempt);
        // One that was not the last (or whose window already closed) has nothing left to reconcile on a page and is
        // dropped; the caller learns of the refusal and tells it, whether it is dropped or not.
        let landed_key = self.snapshot.submissions.get(&message_id).map(|record| record.key.clone()).unwrap_or(key);
        let pressed = self.snapshot.press_of(&message_id);
        let mut later = self.snapshot.outgoing.values().filter(|rec| rec.pressed > pressed);
        let is_last = self.snapshot.latest.get(&landed_key) == Some(&message_id)
            && !self.snapshot.is_aside(&message_id)
            && !later.any(|rec| rec.key == landed_key && !rec.is_in_draft());
        let is_closed = self.closed.contains(&landed_key.window);
        let is_shown = is_last && !is_closed;
        if is_closed {
            self.snapshot.latest.retain(|key, latest| *key != landed_key || *latest != message_id);
        }
        // One before it that nobody heard of can arrive still, and a draft that is this message goes out as it.
        if !is_shown && !is_unknown && !self.snapshot.is_in_a_draft(&message_id) {
            self.snapshot.submissions.remove(&message_id);
            self.release_unused_latest(&message_id);
        }
        Ok(SubmitOutcome::Rejected { message_id, error, recovery: definite_recovery(error), is_shown })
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
        let outcome = probe_submission(ports, &record.submission, self.snapshot.command_of(message_id));
        self.settle_reconcile_probe(message_id, outcome)
    }

    /// Applies what a read-only check found. A message that is not found may still come, and sent again it is the
    /// same one. A command that left nothing by now never will: it was not sent.
    pub fn settle_reconcile_probe(
        &mut self,
        message_id: &MessageId,
        outcome: ReconcileOutcome,
    ) -> Result<ReconcileOutcome, DomainError> {
        if self.snapshot.engines.is_left(message_id) {
            // It can be what is taken out of the queue just now.
            return Ok(ReconcileOutcome::StillUnknown);
        }
        if outcome == ReconcileOutcome::Accepted {
            if let Some(record) = self.snapshot.submissions.get_mut(message_id)
                && let Some(previous) = record.sent_before.take()
            {
                record.submission = previous;
            }
            let settled = self.settle_admitted(message_id)?;
            self.sync_outgoing_after_send_settled(message_id, &settled);
        }
        let Snapshot { submissions, commands, .. } = &mut self.snapshot;
        if let Some(record) = submissions.get_mut(message_id).filter(|record| {
            matches!(record.state, SubmissionState::Unconfirmed { .. }) && outcome == ReconcileOutcome::Absent
        }) && commands.remove(message_id).is_some()
        {
            record.state = SubmissionState::Rejected { error: DefiniteSendError::Conflict };
            self.snapshot.outgoing.remove(message_id);
            self.snapshot.sync_outgoing_to_unsent();
        }
        Ok(outcome)
    }

    /// The user goes on to another new chat while the one started from `slot` has no answer yet. That one is
    /// its session's from now on, with everything it left in the slot, and its answer touches the slot no
    /// more. A prompt that was refused started nothing and stays to be corrected, and so does one of an earlier run
    /// whose chat no engine has shown yet: nobody could go back to it. Returns the session.
    pub fn leave_unanswered_chat(&mut self, slot: &DraftKey) -> Option<SessionId> {
        let sent = self.snapshot.latest_submission(slot);
        let unanswered = sent.filter(|record| !matches!(record.state, SubmissionState::Rejected { .. }));
        let session = unanswered.and_then(|record| record.submission.session_id.clone())?;
        self.snapshot.chats.get(&session)?;
        self.bind_chat(slot, &session);
        Some(session)
    }

    /// The engine says something of `session` while the message that starts that chat has no answer yet: the new
    /// chat it was written in is that session from now on.
    pub fn chat_has_begun(&mut self, session: &SessionId) {
        let of_session = |sent: &&SubmissionRecord| sent.submission.session_id.as_ref() == Some(session);
        let is_slot = |slot: &&DraftKey| slot.session.is_none();
        let slot = self.snapshot.submissions.values().filter(of_session).map(|sent| &sent.key).find(is_slot).cloned();
        if let Some(slot) = slot {
            self.bind_chat(&slot, session);
            self.started.push(StartedChat { slot, session: session.clone() });
        }
    }

    /// [`Self::leave_unanswered_chat`] for a first prompt that was not handed to the engine yet.
    pub fn leave_unsent_chat(&mut self, prepared: &mut PreparedPrompt) -> Option<SessionId> {
        let PromptSubmissionSnapshot { session_id, directory, text, .. } = &prepared.submission;
        let session = session_id.clone().filter(|_| prepared.key.session.is_none())?;
        self.snapshot.chat_is_to_begin(session.clone(), directory.clone(), text);
        self.bind_chat(&prepared.key, &session);
        prepared.key.session = Some(session.clone());
        Some(session)
    }

    /// [`Self::leave_unsent_chat`] by [`MessageId`] in [`Snapshot::outgoing`].
    pub fn leave_unsent_outgoing(&mut self, id: &MessageId) -> Option<SessionId> {
        let (key, session, directory, text) = {
            let rec = self.snapshot.outgoing.get(id)?;
            let session = rec.submission.session_id.clone().filter(|_| rec.key.session.is_none())?;
            (rec.key.clone(), session, rec.submission.directory.clone(), rec.submission.text.clone())
        };
        self.snapshot.chat_is_to_begin(session.clone(), directory, &text);
        self.bind_chat(&key, &session);
        Some(session)
    }

    /// The new chat of `slot` became `session`, in this one step: the submissions sent there from the slot,
    /// and what was typed, attached and chosen since, are the session's own, with the transcripts under
    /// way. Nothing of it is left for the next new chat. Only words typed in both places stay where they
    /// were typed.
    pub(crate) fn bind_chat(&mut self, slot: &DraftKey, session: &SessionId) {
        let bound = DraftKey { session: Some(session.clone()), ..slot.clone() };
        for record in self.snapshot.submissions.values_mut() {
            if &record.key == slot && record.submission.session_id.as_ref() == Some(session) {
                record.key = bound.clone();
            }
        }
        for rec in self.snapshot.outgoing.values_mut() {
            if &rec.key == slot && rec.submission.session_id.as_ref() == Some(session) {
                rec.key = bound.clone();
            }
        }
        let follows = self.snapshot.latest_submission(slot).is_some_and(|record| record.key == bound);
        if follows && let Some(latest) = self.snapshot.latest.remove(slot) {
            self.snapshot.latest.insert(bound.clone(), latest);
        }
        self.hand_over(slot, &bound);
        self.snapshot.sync_outgoing_to_unsent();
    }

    /// The new chat of `from` is in the folder of `to` now, with everything written in it. A message that waits or
    /// is on its way stays with the chat it starts, and so does what was written since.
    fn move_new_chat(&mut self, from: &DraftKey, to: &DraftKey) {
        let sent = self.snapshot.latest_submission(from);
        let is_unknown = sent.is_some_and(|record| matches!(record.state, SubmissionState::Unconfirmed { .. }));
        if !is_unknown && self.snapshot.sent_from(from).next().is_none() {
            self.hand_over(from, to);
        }
    }

    /// What was typed, attached and chosen in the chat of `from` is in that of `to` now. What `to` has of its own
    /// stays there.
    pub(crate) fn hand_over(&mut self, from: &DraftKey, to: &DraftKey) {
        if let Some(tier) = self.snapshot.chosen_tiers.remove(from) {
            self.snapshot.chosen_tiers.entry(to.clone()).or_insert(tier);
        }
        if let Some(pick) = self.snapshot.picked_models.remove(from) {
            self.snapshot.picked_models.entry(to.clone()).or_insert(pick);
        }
        if self.snapshot.drafts.get(to).is_none_or(Draft::is_blank) {
            self.typed.moved(from, to, &mut self.snapshot.unsent);
            if let Some(back) = self.back.remove(from) {
                self.back.insert(to.clone(), back);
            }
            if let Some(draft) = self.snapshot.drafts.remove(from) {
                self.snapshot.drafts.insert(to.clone(), draft);
            }
            if let Some(comments) = self.snapshot.comments.remove(from) {
                self.snapshot.change_comments(to, |now| drop(now.splice(..0, comments)));
            }
            if let Some(aside) = self.snapshot.aside.remove(from) {
                self.snapshot.aside.entry(to.clone()).or_insert(aside);
            }
            if self.composing.remove(from) {
                self.composing.insert(to.clone());
            }
        }
        self.keep_draft(from);
        self.keep_draft(to);
        self.files_go_along(from, to);
    }

    /// Builds the `Compact` control for the chat of `key` in `directory` using the tier currently shown to
    /// the user, and records the pending tier switch so [`Command::CompactAnswered`] can confirm it.
    pub fn compact_chat(&mut self, key: &DraftKey, directory: CanonicalDirectory) -> Option<EngineControl> {
        let session = key.session.clone()?;
        let tier = self.snapshot.tier(key);
        if let Some(tier) = tier {
            self.asks_for_tier(key.clone(), session.clone(), None, tier);
        }
        Some(EngineControl::Compact { session, directory, tier })
    }

    /// The user edits the message `message` of the chat of `key` to send it again. The chat goes back to before
    /// it, which is the engine's to do; the composer gets its text then, which goes on mentioning the files it did, and
    /// the other files that went along. A message of files alone gives those. `address` is the address of a file by its
    /// path in the folder of the chat. `None` when there is nothing to edit, or a request for this chat is currently in
    /// flight. A waiting wish for another message is dropped and reported before starting this one.
    pub fn edit_message(
        &mut self,
        key: &DraftKey,
        message: &MessageId,
        address: impl Fn(&str) -> String,
    ) -> Option<EngineControl> {
        let session = key.session.as_ref()?;
        if let Some(moving) = self.snapshot.moving.get(session) {
            if moving.phase == MovingPhase::InFlight {
                return None;
            }
            self.drop_waiting_revert_on(session, CheckpointDropReason::ChatChanged);
        }
        let chat = self.snapshot.timeline(session)?;
        let (generation, since) = (chat.generation(), (chat.last_said().cloned(), chat.checkpoint().cloned()));
        let called = chat.message(message).and_then(|message| self.snapshot.called(message));
        let (text, edited_comments) =
            match (called.and_then(|call| call.written()), chat.written_and_comments_in(message)) {
                (Some(written), found) => (written, found.map(|(_, comments)| comments).unwrap_or_default()),
                (None, None) if chat.message(message).is_some_and(TimelineMessage::files_go_again) => {
                    (String::new(), Vec::new())
                }
                (None, found) => found?,
            };
        let said = Draft::of_message(text, &chat.sent_with(message), address);
        let edited = Some((said, self.snapshot.drafts.get(key).cloned().unwrap_or_default()));
        let before_comments = self.snapshot.comments_of(key).to_vec();
        self.snapshot.moving.insert(
            session.clone(),
            MovingChat {
                key: key.clone(),
                message: Some(message.clone()),
                edited,
                edited_comments,
                before_comments,
                phase: MovingPhase::InFlight,
                since,
                generation,
                is_overtaken: false,
                retries: 0,
            },
        );
        Some(EngineControl::Revert { session: session.clone(), message: message.clone() })
    }

    /// The user leaves the chat of `key` as it was before it was taken back. `None` when it was not, or a request
    /// is currently in flight.
    pub fn undo_edit(&mut self, key: &DraftKey) -> Option<EngineControl> {
        let session = key.session.as_ref()?;
        if let Some(moving) = self.snapshot.moving.get(session) {
            if moving.phase == MovingPhase::InFlight {
                return None;
            }
            self.drop_waiting_revert_on(session, CheckpointDropReason::ChatChanged);
        }
        let timeline = self.snapshot.timeline(session)?;
        let since = (timeline.last_said().cloned(), Some(timeline.checkpoint()?.clone()));
        let generation = timeline.generation();
        self.snapshot.moving.insert(
            session.clone(),
            MovingChat {
                key: key.clone(),
                message: None,
                edited: None,
                edited_comments: Vec::new(),
                before_comments: Vec::new(),
                phase: MovingPhase::InFlight,
                since,
                generation,
                is_overtaken: false,
                retries: 0,
            },
        );
        self.set_undone(session, true);
        Some(EngineControl::Unrevert { session: session.clone() })
    }

    /// Drains plain notices for go-back wishes that failed or were dropped while waiting.
    pub fn take_checkpoint_notices(&mut self) -> Vec<CheckpointNotice> {
        std::mem::take(&mut self.checkpoint_notices)
    }

    /// What the edited message said and took along takes the place of the draft, which is put aside for as long as it
    /// is edited. `Busy` waits for the engine's turn-ended event (at most one retry, never on a timer); `Unconfirmed`
    /// waits for a chat history read to check whether the revert took effect before deciding.
    fn checkpoint_answered(&mut self, session: &SessionId, result: Result<(), ControlFailure>) {
        let Some(mut moving) = self.snapshot.moving.remove(session) else {
            return;
        };
        if moving.edited.is_none() {
            match result {
                Ok(()) => self.edits_undone(session),
                // Its chat says what became of it.
                Err(ControlFailure::Unconfirmed) => {}
                Err(ControlFailure::Refused | ControlFailure::EngineOffline | ControlFailure::Busy) => {
                    self.set_undone(session, false);
                }
            }
            return;
        }
        match result {
            Ok(()) => self.apply_revert_to_draft(moving),
            Err(ControlFailure::Busy) => {
                if moving.retries == 0 {
                    moving.phase = MovingPhase::WaitingForTurnEnd;
                    self.snapshot.moving.insert(session.clone(), moving);
                    self.ends_overtaken_revert(session);
                } else {
                    self.checkpoint_notices
                        .push(CheckpointNotice { key: moving.key, reason: CheckpointDropReason::Busy });
                }
            }
            Err(ControlFailure::Unconfirmed) => {
                moving.phase = MovingPhase::ReconcilingUnconfirmed { is_read_again: false };
                self.snapshot.moving.insert(session.clone(), moving);
            }
            Err(ControlFailure::Refused) => {
                self.checkpoint_notices
                    .push(CheckpointNotice { key: moving.key, reason: CheckpointDropReason::Refused });
            }
            Err(ControlFailure::EngineOffline) => {
                self.checkpoint_notices
                    .push(CheckpointNotice { key: moving.key, reason: CheckpointDropReason::EngineOffline });
            }
        }
    }

    /// Swaps the reverted message's content into the composer if the user has not edited the composer since.
    fn apply_revert_to_draft(&mut self, moving: MovingChat) {
        let MovingChat { key, message: of, edited, edited_comments, before_comments, .. } = moving;
        let Some((edited, before)) = edited else { return };
        let now = self.snapshot.drafts.get(&key).cloned().unwrap_or_default();
        let now_comments = self.snapshot.comments_of(&key).to_vec();
        if (&now.text, &now.attachments) != (&before.text, &before.attachments) || now_comments != before_comments {
            return;
        }
        let before = match self.snapshot.aside.remove(&key) {
            Some(aside) if aside.is_untouched(&now, &now_comments) => aside.before,
            edit => {
                // What was made of the last message that was edited is unsent as well.
                if let Some(edit) = edit {
                    self.snapshot.aside.insert(key.clone(), edit);
                    self.end_edit(&key);
                }
                self.makes_room_for_edit(&key)
            }
        };
        self.snapshot.clear_comments(&key);
        for crate::comments::RestoredComment { line, note } in edited_comments {
            self.comment(&key, line, note);
        }
        let placed_comments = self.snapshot.comments_of(&key).to_vec();
        let Draft { text, attachments, mentions, revisions, .. } = edited.clone();
        self.snapshot
            .aside
            .insert(key.clone(), Aside { of, before, edited, edited_comments: placed_comments, is_undone: false });
        // It is none of those that came back, also where it says what one of them did.
        self.back.remove(&key);
        self.edit_draft(key.clone(), |draft| {
            (draft.text, draft.attachments, draft.mentions, draft.revisions) = (text, attachments, mentions, revisions);
            draft.made_of = None;
            draft.awaits_files_of.clear();
        });
        // Also when the message says what was there.
        self.keep_draft(&key);
    }

    /// Sends a waiting `Revert` wish once more after the engine reported the turn of `session` ended.
    fn retry_waiting_revert(&mut self, session: &SessionId) {
        let Some(phase_and_retries) = self.snapshot.moving.get(session).map(|m| (m.phase, m.retries)) else { return };
        if phase_and_retries.0 != MovingPhase::WaitingForTurnEnd {
            return;
        }
        if phase_and_retries.1 > 0 {
            if let Some(moving) = self.snapshot.moving.remove(session) {
                self.checkpoint_notices.push(CheckpointNotice { key: moving.key, reason: CheckpointDropReason::Busy });
            }
            return;
        }
        let Some(moving) = self.snapshot.moving.get_mut(session) else { return };
        let Some(message) = moving.message.clone() else { return };
        moving.retries += 1;
        moving.phase = MovingPhase::InFlight;
        self.effects.push(SessionEffect::Control(EngineControl::Revert { session: session.clone(), message }));
    }

    /// Reconciles a live `CheckpointMoved` event against a waiting/unconfirmed `Revert` wish.
    fn reconcile_moving_checkpoint(&mut self, session: &SessionId, moved_to: Option<&MessageId>) {
        let Some(phase) = self.snapshot.moving.get(session).map(|m| m.phase) else { return };
        if phase == MovingPhase::InFlight {
            return;
        }
        let target = self.snapshot.moving.get(session).and_then(|m| m.message.clone());
        if phase != MovingPhase::WaitingForTurnEnd && target.as_ref() == moved_to {
            if let Some(moving) = self.snapshot.moving.remove(session) {
                self.apply_revert_to_draft(moving);
            }
        } else if moved_to.is_some() {
            self.drop_waiting_revert_on(session, CheckpointDropReason::ChatChanged);
        }
    }

    /// Ends a `Revert` wish that waits in `session` once the user said something there since it was made: going back would
    /// take that away. One whose answer was lost may have taken effect before, which its history tells first.
    fn ends_overtaken_revert(&mut self, session: &SessionId) -> bool {
        let is_told_first = MovingPhase::ReconcilingUnconfirmed { is_read_again: false };
        let is_overtaken = |(moving, chat): (&MovingChat, &SessionTimeline)| {
            let is_overtaken = moving.is_overtaken || moving.since.0.as_ref() != chat.last_said();
            moving.phase != is_told_first && is_overtaken
        };
        let waits = self.snapshot.moving.get(session).zip(self.snapshot.timeline(session));
        let ends = waits.is_some_and(is_overtaken);
        if ends {
            self.drop_waiting_revert_on(session, CheckpointDropReason::ChatChanged);
        }
        ends
    }

    /// Reconciles a waiting/unconfirmed `Revert` wish against a newly arrived history snapshot of `session`. Returns
    /// whether that has to be read again, as it does not say what became of the wish.
    fn reconcile_moving_from_history(&mut self, session: &SessionId) -> bool {
        let Some(timeline) = self.snapshot.timelines.get(session) else { return false };
        let Some(moving) = self.snapshot.moving.get_mut(session) else { return false };
        let (is_known, rests) = (timeline.is_checkpoint_known(), timeline.status().rests());
        if let (MovingPhase::ReconcilingUnconfirmed { is_read_again }, Some(target)) = (moving.phase, &moving.message) {
            if timeline.checkpoint() == Some(target) || timeline.message(target).is_none() {
                let moving = self.snapshot.moving.remove(session);
                moving.into_iter().for_each(|moving| self.apply_revert_to_draft(moving));
                return false;
            }
            moving.phase = MovingPhase::ReconcilingUnconfirmed { is_read_again: true };
            if !is_known && !is_read_again {
                return true;
            }
            if is_known && timeline.checkpoint() != moving.since.1.as_ref() {
                self.drop_waiting_revert_on(session, CheckpointDropReason::ChatChanged);
            }
        }
        if self.ends_overtaken_revert(session) {
            return false;
        }
        let Some(moving) = self.snapshot.moving.get_mut(session) else { return false };
        match moving.phase {
            MovingPhase::ReconcilingUnconfirmed { .. } if is_known && moving.retries > 0 => {
                let reason = if rests { CheckpointDropReason::Refused } else { CheckpointDropReason::Busy };
                self.drop_waiting_revert_on(session, reason);
            }
            MovingPhase::ReconcilingUnconfirmed { .. } if is_known => {
                moving.phase = MovingPhase::WaitingForTurnEnd;
            }
            _ => {}
        }
        if rests {
            self.retry_waiting_revert(session);
        }
        false
    }

    /// The user writes on in `session`, which ends a `Revert` wish there: one that waits now, and one that is under way as
    /// soon as its request comes back undone.
    fn overtakes_revert(&mut self, session: &SessionId) {
        if let Some(moving) = self.snapshot.moving.get_mut(session) {
            moving.is_overtaken = true;
        }
        self.drop_waiting_revert_on(session, CheckpointDropReason::ChatChanged);
    }

    /// Drops a waiting or reconciling `Revert` wish on `session` (leaving any in-flight request untouched) and
    /// records a plain notice.
    fn drop_waiting_revert_on(&mut self, session: &SessionId, reason: CheckpointDropReason) {
        if self.snapshot.moving.get(session).is_some_and(|m| m.edited.is_some() && m.phase != MovingPhase::InFlight)
            && let Some(moving) = self.snapshot.moving.remove(session)
        {
            self.checkpoint_notices.push(CheckpointNotice { key: moving.key, reason });
        }
    }

    /// Drops any `Revert` wish on `session` (including in-flight when the chat disappears) and records a notice.
    fn drop_moving_revert(&mut self, session: &SessionId, reason: CheckpointDropReason) {
        if self.snapshot.moving.get(session).is_some_and(|m| m.edited.is_some())
            && let Some(moving) = self.snapshot.moving.remove(session)
        {
            self.checkpoint_notices.push(CheckpointNotice { key: moving.key, reason });
        }
    }

    /// Drops every `Revert` wish matching `predicate` across all chats and records a plain notice for each.
    fn drop_waiting_reverts(&mut self, predicate: impl Fn(&MovingChat) -> bool, reason: CheckpointDropReason) {
        let drop_ids: Vec<SessionId> = self
            .snapshot
            .moving
            .iter()
            .filter(|(_, moving)| moving.edited.is_some() && predicate(moving))
            .map(|(session, _)| session.clone())
            .collect();
        for session in drop_ids {
            if let Some(moving) = self.snapshot.moving.remove(&session) {
                self.checkpoint_notices.push(CheckpointNotice { key: moving.key, reason });
            }
        }
    }

    /// The chat `session` is at its end again: every composer has what was there before an old message was edited in
    /// it, with what the user wrote since behind that.
    fn edits_undone(&mut self, session: &SessionId) {
        let of_session = |key: &&DraftKey| key.session.as_ref() == Some(session);
        let keys: Vec<DraftKey> = self.snapshot.aside.keys().filter(of_session).cloned().collect();
        for key in keys {
            let (edited, edited_comments) = self
                .snapshot
                .aside
                .get(&key)
                .map(|aside| (aside.edited.clone(), aside.edited_comments.clone()))
                .unwrap_or_default();
            self.edit_draft(key.clone(), |now| {
                if now.text == edited.text {
                    now.text.clear();
                    now.mentions.clear();
                    now.attachments.retain(|file| !edited.attachments.contains(file));
                    now.prune_revisions();
                }
            });
            if !edited_comments.is_empty() {
                self.snapshot.change_comments(&key, |now| {
                    now.retain(|comment| !edited_comments.iter().any(|restored| restored.is_same_revision(comment)));
                });
            }
            self.end_edit(&key);
        }
    }

    /// Whether the user takes the edits of the chat `session` back.
    fn set_undone(&mut self, session: &SessionId, is_undone: bool) {
        let of_session = self.snapshot.aside.iter_mut().filter(|(key, _)| key.session.as_ref() == Some(session));
        of_session.for_each(|(_, aside)| aside.is_undone = is_undone);
    }

    /// Puts what was in the composer of `key` before the edit there again, before what was written since.
    fn end_edit(&mut self, key: &DraftKey) {
        let Some(aside) = self.snapshot.aside.remove(key) else { return };
        let before = aside.before.filter(|_| self.snapshot.unsent.before(&aside).is_some());
        if let Some(id) = before.filter(|_| self.is_empty(key)) {
            self.take(id, key);
            return self.release_attachments(key);
        }
        let written = before.and_then(|id| self.joins(id)).unwrap_or_default();
        self.goes_before(written, key);
    }

    /// The user took an edit back and nobody heard what became of it: the chat `session` says it. One that is at its end
    /// without the message went on past the edit, whose words are nowhere but in the composer.
    fn settle_undone(&mut self, session: &SessionId) {
        let Some(chat) = self.snapshot.timeline(session).filter(|chat| chat.is_at_end()) else { return };
        let is_there = |aside: &Aside| aside.of.as_ref().is_none_or(|of| chat.message(of).is_some());
        let is_over = |(key, aside): (&DraftKey, &Aside)| {
            aside.is_undone && key.session.as_ref() == Some(session) && is_there(aside)
        };
        if self.snapshot.aside.iter().any(is_over) {
            self.edits_undone(session);
        }
    }

    /// Goes on with what was done in `since`, which began empty when this one was put aside: the words of a draft
    /// are behind those it had and its files beside them, with their transcripts under way. What was picked
    /// since counts instead of what was picked before. What waits to be handed to the engine goes on waiting.
    pub fn go_on_after(&mut self, mut since: SessionService) {
        since.put_comments_down();
        if let AccountSeen::Known(here) = &since.account_seen {
            self.account_is(here.clone());
        }
        let SessionService { snapshot: mut since, effects, started, closed, typed, composing, .. } = since;
        since.presses_go_on_from(self.snapshot.unsent.pressed_last());
        self.snapshot.unsent.goes_on_from(since.unsent.pressed_last());
        for (message, rec) in since.outgoing {
            self.goes_on_outgoing(message, rec);
        }
        self.snapshot.engines.go_on_after(since.engines);
        self.snapshot.commands.extend(since.commands);
        self.snapshot.turns.extend(since.turns);
        // That heard which of those that began before are over.
        self.snapshot.changes = since.changes;
        self.snapshot.goes_on.extend(since.goes_on);
        for (key, draft) in since.drafts {
            self.edit_draft(key, |had| had.goes_on_with(draft));
        }
        self.comments_join(since.comments);
        since.writing.into_values().for_each(|writing| self.leave_writing(writing));
        let cancelled = self.snapshot.media.go_on_after(since.media);
        self.effects.extend(cancelled.into_iter().map(SessionEffect::Prefetch).chain(effects));
        self.snapshot.picked_models.extend(since.picked_models);
        self.snapshot.chosen_tiers.extend(since.chosen_tiers);
        self.snapshot.viewports.extend(since.viewports);
        self.snapshot.chats_used_since(since.chats);
        self.started.extend(started);
        self.drafts_join(&since.unsent, &typed, since.aside);
        self.composing = composing;
        closed.into_iter().for_each(|window| self.window_closed(window));
        self.composers(|_| true).iter().for_each(|key| self.keep_draft(key));
        self.keep_drafts();
    }

    pub(crate) fn edit_draft(&mut self, key: DraftKey, edit: impl FnOnce(&mut Draft)) {
        let mut draft = self.snapshot.drafts.remove(&key).unwrap_or_default();
        let before = draft.text.clone();
        edit(&mut draft);
        let is_typed = draft.text != before;
        if draft != Draft::default() {
            self.snapshot.drafts.insert(key.clone(), draft);
        }
        // A file that comes or goes says nothing about what another window typed in this chat.
        if is_typed {
            if self.snapshot.drafts.get(&key).is_none_or(|draft| draft.text.is_empty()) {
                self.text_is_cleared(&key);
            }
            self.typed.typed(&key);
        }
        self.keep_draft(&key);
        self.release_attachments(&key);
    }

    fn offer_picked(&mut self, key: DraftKey, picked: Picked) {
        let Picked { text, mention, then } = picked;
        self.edit_draft(key, |draft| {
            draft.text = text;
            if let Some(mention) = mention {
                draft.mention(mention);
            }
            if let Then::WorkAs(agent) = then {
                draft.works_as(Some(agent));
            }
        });
    }

    /// The agent the next prompt of `key` goes to, by name.
    pub fn works_as(&self, key: &DraftKey) -> String {
        let draft = self.snapshot.drafts.get(key).cloned().unwrap_or_default();
        self.agent_to_name(key, &draft).unwrap_or_else(|| ENGINE_AGENT.to_owned())
    }

    /// Adds a file to the draft; an audio or video file with its digest starts or joins its
    /// transcript prefetch at once.
    fn attach(&mut self, key: DraftKey, attachment: AttachmentRef, content: Option<Sha256Digest>) {
        let url = attachment.url.clone();
        self.edit_draft(key.clone(), |draft| {
            if !draft.attachments.iter().any(|existing| existing.url == attachment.url) {
                draft.attachments.push(attachment);
            }
        });
        self.content_known(&key, &url, content.map(FileVersion::from));
    }

    /// The file `url` was read for the composer `asked`: whoever has it from there is told.
    fn attachment_read(&mut self, asked: &DraftKey, url: &str, content: Option<FileVersion>) {
        for key in self.snapshot.media.reading_drafts(asked, url) {
            self.snapshot.media.set_reading(&key, url, false);
            self.content_known(&key, url, content);
        }
    }

    /// Records what an attached file is, and starts or joins the transcript of an audio or video file.
    fn content_known(&mut self, key: &DraftKey, url: &str, content: Option<FileVersion>) {
        let Some(version) = content else { return };
        let media = {
            let Some(draft) = self.snapshot.drafts.get_mut(key) else { return };
            let Some(held) = draft.attachments.iter().find(|held| held.url == url) else { return };
            let media = classify_attachment(held.filename.as_deref().unwrap_or(&held.url), &held.mime).media();
            draft.revisions.insert(url.to_owned(), version);
            media
        };
        self.keep_draft(key);
        if let Some((kind, digest)) = media.zip(version.read) {
            let effects = self.snapshot.media.attach(key, url, kind, digest);
            self.effects.extend(effects.into_iter().map(SessionEffect::Prefetch));
        }
    }

    /// What was said in `from` and is said in `to` now has its files there, with what is known of them and paid for.
    /// Whatever else is said in `from` keeps its own.
    pub(crate) fn files_go_along(&mut self, from: &DraftKey, to: &DraftKey) {
        let said = self.files_said_in(to);
        self.snapshot.media.share(from, to, &said);
        self.release_attachments(from);
    }

    /// Lets go of the prefetches of attachments nothing says any more in `key`.
    pub(crate) fn release_attachments(&mut self, key: &DraftKey) {
        let cancelled = self.snapshot.media.release(key, &self.files_said_in(key));
        self.effects.extend(cancelled.into_iter().map(SessionEffect::Prefetch));
    }

    /// The files of `key`: those of its draft, of one put aside there, of the messages that wait beside it, and of those
    /// that did not arrive yet.
    fn files_said_in(&self, key: &DraftKey) -> BTreeSet<String> {
        let lifted = self.lifted.as_ref().filter(|lifted| lifted.key == *key).map(Lifted::holds);
        let (held, held_edit) = lifted.unwrap_or_default();
        let edits = self.snapshot.aside.get(key).into_iter().chain(held_edit);
        let before = edits.filter_map(|aside| self.snapshot.unsent.before(aside)).map(|before| &before.draft);
        let composer = self.snapshot.drafts.get(key).into_iter().chain(held).chain(before);
        let said = composer.chain(self.snapshot.sent_from(key)).chain(self.snapshot.unsent.waiting_for(key));
        said.flat_map(|draft| draft.attachments.iter().map(|attachment| attachment.url.clone())).collect()
    }

    /// The agent the next prompt of `key` names: that of its tier, else the one the user picked. The engine
    /// goes on with the agent a session has until a prompt names another, so an automatic prompt names
    /// `build` whenever the engine is not guaranteed to be in `Auto` (including after any unanswered send of
    /// another tier). Computed anew from the tier of now (U-39).
    pub(crate) fn agent_to_name(&self, key: &DraftKey, draft: &Draft) -> Option<String> {
        let snapshot = &self.snapshot;
        let Some(tier) = snapshot.tier(key) else { return draft.agent.clone() };
        if let Some(agent) = tier.agent_name() {
            return Some(agent.to_owned());
        }
        if draft.agent.is_some() {
            return draft.agent.clone();
        }
        let last = snapshot.pressed_in(key).and_then(|(_, message, _)| snapshot.goes_on.get(message));
        if let Some(on) = last {
            let is_its = PermissionTier::from_agent_name(Some(&on.agent)) == tier;
            return Some(if is_its { on.agent.clone() } else { ENGINE_AGENT.to_owned() });
        }
        if snapshot.needs_tier_switch(key, tier) {
            return Some(ENGINE_AGENT.to_owned());
        }
        let last = key.session.as_ref().map(|session| snapshot.last_agents.get(session));
        let latest = snapshot
            .latest_submission(key)
            .filter(|record| last.flatten().is_none_or(|(since, _)| record.pressed >= *since));
        let sent = latest.and_then(|record| {
            let agent = record.sent_before.as_ref().unwrap_or(&record.submission).agent.as_deref()?;
            // A picked agent the user explicitly took back must not be re-sent as the execution agent.
            (record.confirmed.agent.as_deref() == Some(agent) && draft.agent.is_none())
                .then_some(ENGINE_AGENT)
                .or(Some(agent))
        });
        let named = sent.or_else(|| last.flatten().and_then(|(_, last)| last.agent.as_deref()));
        match named {
            Some(agent) if PermissionTier::from_agent_name(Some(agent)) == tier => Some(agent.to_owned()),
            None if last.is_none_or(|last| last.is_some()) => None,
            _ => Some(ENGINE_AGENT.to_owned()),
        }
    }

    /// The parts of the next submission of `key`: each file, followed by its ready transcript. That of a message which
    /// came back goes along again with the same file: it is paid for, whoever holds the file by now. One that got ready
    /// since is not in what goes out `again`: it says what it did.
    fn prompt_parts(
        &self,
        key: &DraftKey,
        draft: &Draft,
        again: Option<&SubmissionRecord>,
    ) -> Vec<PromptPartSnapshotV1> {
        let back = self.back_in(key);
        let back = back.iter().filter_map(|back| self.snapshot.submissions.get(&back.message));
        let before: Vec<_> = again.map_or_else(|| back.collect(), |sent| vec![sent]);
        let heard = |file: &AttachmentRef| {
            let of = |sent: &&SubmissionRecord| {
                let parts = &sent.submission.parts;
                transcript_of(parts, &file.url).map(|at| parts[at].clone())
            };
            // One that may be another one by now keeps it: only who reads the file knows.
            let had = |sent: &&&SubmissionRecord| {
                let [was, now] = [&sent.confirmed, draft].map(|draft| draft.revisions.get(&file.url));
                was.is_none_or(|was| now.is_some_and(|now| was.may_be_still(*now)))
            };
            before.iter().filter(had).find_map(of)
        };
        let files = draft.parts();
        let mut parts = Vec::with_capacity(files.len());
        for (attachment, file) in draft.attachments.iter().zip(files) {
            parts.push(file);
            let label = attachment.filename.as_deref().unwrap_or(&attachment.url);
            let ready = || {
                let (of, _) = self.snapshot.media.held_by(key, &attachment.url)?;
                let is_it = draft.revisions.get(&attachment.url)?.last_read() == Some(of.digest);
                self.snapshot.media.binding(key, &attachment.url, label).filter(|_| is_it)
            };
            let transcript = if again.is_none() { ready() } else { None };
            parts.extend(transcript.map(|binding| binding.prompt_part()).or_else(|| heard(attachment)));
        }
        parts.extend(mention_parts(&draft.text, &draft.mentions));
        parts
    }

    /// The engine reported a user message with this id: its kept submission was admitted.
    pub(crate) fn settle_seen(&mut self, message_id: &MessageId) {
        if self.snapshot.is_admitted(message_id) {
            return;
        }
        if let Some(mut record) = self.snapshot.submissions.remove(message_id) {
            record.forget_last_attempt();
            self.record_admitted(&record);
        }
    }

    /// The chat `session` has something new. Nothing in it says which message a command made, for the engine takes no
    /// id with one: a command whose answer never came is looked for by what the engine keeps of it.
    fn look_for_commands(&mut self, session: &SessionId) {
        let Snapshot { submissions, commands, .. } = &self.snapshot;
        let is_unknown = |record: &SubmissionRecord| matches!(record.state, SubmissionState::Unconfirmed { .. });
        let in_chat = commands.iter().filter(|(_, of)| &of.chat == session).map(|(id, _)| id);
        self.lost.extend(in_chat.filter(|id| submissions.get(*id).is_some_and(is_unknown)).cloned());
    }

    /// An outcome learned outside a submit call (event stream). Replays are idempotent.
    fn settle(&mut self, message_id: &MessageId, admission: PromptAdmission) -> Result<(), DomainError> {
        if self.snapshot.is_admitted(message_id) {
            return Ok(());
        }
        match admission {
            PromptAdmission::Admitted => {
                let settled = self.settle_admitted(message_id)?;
                self.sync_outgoing_after_send_settled(message_id, &settled);
            }
            PromptAdmission::Rejected { failure: SendFailure::Definite { error } } => {
                let record = self.snapshot.submissions.get_mut(message_id).ok_or(DomainError::UnknownSubmission)?;
                let was_on_its_way = record.is_on_its_way();
                record.state = SubmissionState::Rejected { error };
                if was_on_its_way {
                    self.comes_back(message_id);
                }
                self.snapshot.outgoing.remove(message_id);
                self.snapshot.sync_outgoing_to_unsent();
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
            // Beside the composer it is the message it was.
            && !self.snapshot.is_in_a_draft(&previous)
            && matches!(
                self.snapshot.submissions.get(&previous).map(|record| &record.state),
                Some(SubmissionState::Rejected { .. })
            )
        {
            self.snapshot.submissions.remove(&previous);
        }
    }

    /// The submission was admitted, or the event stream already said so.
    fn settle_admitted(&mut self, message_id: &MessageId) -> Result<SubmitOutcome, DomainError> {
        if let Some(session) = self.snapshot.admitted_in(message_id) {
            let (session_id, message_id) = (Some(session.clone()), message_id.clone());
            return Ok(SubmitOutcome::Admitted { session_id, message_id });
        }
        let record = self.snapshot.submissions.remove(message_id).ok_or(DomainError::UnknownSubmission)?;
        self.record_admitted(&record);
        let PromptSubmissionSnapshot { session_id, message_id, .. } = record.submission;
        Ok(SubmitOutcome::Admitted { session_id, message_id })
    }

    pub(crate) fn next_tier_seq(&mut self) -> HandOver {
        self.snapshot.tier_seq = self.snapshot.tier_seq.saturating_add(1);
        HandOver { count: self.snapshot.tier_seq, earlier: None }
    }

    /// Asks the engine to send the message `item` now that waits in its queue, or has it go to the next engine first.
    fn send_now(&mut self, key: DraftKey, directory: CanonicalDirectory, item: InboxItemId) -> Result<(), DomainError> {
        let session = self.snapshot.session_of(&key).ok_or(DomainError::UnknownSession)?;
        let tier = self.snapshot.tier(&key);
        let is_chosen = tier.is_some_and(|want| self.snapshot.needs_tier_switch(&key, want));
        let kept = MessageId::new(item.as_str()).ok().and_then(|id| self.snapshot.outgoing.get(&id));
        if kept.is_some_and(OutgoingRecord::is_given_up) {
            return Err(DomainError::Dock(crate::DockRefusal::UnknownItem));
        }
        let is_kept = kept.is_some();
        let timeline = self.snapshot.timelines.get_mut(&session).ok_or(DomainError::UnknownSession)?;
        let (asked_in, of, chosen) = (key.clone(), session.clone(), tier.filter(|_| is_chosen));
        let request = SendNow { key, session: of, directory, item: item.clone(), tier, is_chosen, is_kept };
        let effect = timeline.dock_mut().send_now(request).map_err(DomainError::Dock)?;
        self.overtakes_revert(&session);
        let Some(effect) = effect else { return Ok(()) };
        self.wants_now(&item, tier);
        if let Some(tier) = chosen {
            self.asks_for_tier(asked_in, session, Some(item), tier);
        }
        self.effects.push(SessionEffect::Dock(effect));
        Ok(())
    }

    fn asks_for_tier(&mut self, key: DraftKey, session: SessionId, item: Option<InboxItemId>, tier: PermissionTier) {
        let seq = self.next_tier_seq();
        self.snapshot.tiers_asked.push(TierAsked { key, session, item, tier, seq, is_lost: false });
    }

    /// The first request for a tier in `session` that waits for its answer has `result`. Returns it unless nobody knows
    /// what became of it: then it goes on counting.
    fn tier_answered(
        &mut self,
        session: &SessionId,
        item: Option<&InboxItemId>,
        result: Result<(), ControlFailure>,
    ) -> Option<TierAsked> {
        let asked = &mut self.snapshot.tiers_asked;
        let is_it = |asked: &TierAsked| !asked.is_lost && asked.session == *session && asked.item.as_ref() == item;
        let at = asked.iter().position(is_it)?;
        if result == Err(ControlFailure::Unconfirmed) {
            asked[at].is_lost = true;
            return None;
        }
        Some(asked.remove(at))
    }

    /// When `message` went to an engine last, which in an earlier run was with the press `pressed`. Whatever is heard
    /// of it later is of then.
    pub(crate) fn handed_over_at(&self, message: &MessageId, pressed: Press) -> HandOver {
        self.handed_over.get(message).cloned().unwrap_or_else(|| HandOver::earlier(pressed))
    }

    /// The session goes on with the agent an admitted prompt named. The order in which they went to the engine keeps a
    /// late admission from rolling back a later confirmed prompt, `SendNow`, or `Compact`. What the user chose last
    /// stays that, also where the engine took a message in that was sent before.
    fn record_agent(&mut self, session: &SessionId, sent: &SubmissionRecord) {
        let (submission, seq, pressed) = (&sent.submission, sent.seq.clone(), sent.pressed);
        let confirmed_seq = self.snapshot.confirmed_tier_seq.get(session).cloned().unwrap_or_default();
        let is_newer = seq >= confirmed_seq;
        if submission.agent.is_some() && is_newer {
            let since = self.snapshot.last_agents.get(session).map_or(pressed, |(since, _)| pressed.max(*since));
            let last = LastAgent { message_id: submission.message_id.clone(), agent: submission.agent.clone() };
            self.snapshot.last_agents.insert(session.clone(), (since, last));
            self.snapshot.confirmed_tier_seq.insert(session.clone(), seq);
        }
        let tier = self.snapshot.tier_after(submission).filter(|_| is_newer);
        self.is_pressed_last(session, LastPress::new(submission.message_id.clone(), pressed, tier));
    }

    /// The chat `session` got the tier of `now`, which is the last one unless one after it is known.
    pub(crate) fn is_pressed_last(&mut self, session: &SessionId, mut now: LastPress) {
        let last = self.snapshot.last_press.get(session);
        if last.is_none_or(|last| last.pressed <= now.pressed) {
            now.tier = now.tier.or_else(|| last?.tier);
            self.snapshot.last_press.insert(session.clone(), now);
        }
    }

    /// In an earlier run the engine had `session` in the tier of the press `pressed`, whatever went there before that.
    pub(crate) fn was_in_tier_since(&mut self, session: &SessionId, pressed: Press) {
        let confirmed = self.snapshot.confirmed_tier_seq.entry(session.clone()).or_default();
        *confirmed = HandOver::earlier(pressed).max(std::mem::take(confirmed));
    }

    /// Confirms that the engine is now in `tier` for `session` as of `seq` (after `SendNow` or `Compact`
    /// succeeded). Supersedes any earlier unanswered attempts (`<= seq`) and clears `chosen_tiers` if still `tier`.
    fn confirm_tier(
        &mut self,
        key: Option<&DraftKey>,
        session: &SessionId,
        item: Option<&InboxItemId>,
        tier: PermissionTier,
        seq: HandOver,
    ) {
        if self.snapshot.confirmed_tier_seq.get(session).is_some_and(|before| seq < *before) {
            return;
        }
        let needed_switch = key.is_none_or(|key| self.snapshot.needs_tier_switch(key, tier));
        self.snapshot.confirmed_tier_seq.insert(session.clone(), seq.clone());
        if let Some(key) = key
            && self.snapshot.chosen_tiers.get(key) == Some(&tier)
        {
            self.snapshot.chosen_tiers.remove(key);
        }
        // The last message there is by now: whatever comes after it can be in another tier.
        let sent = self.snapshot.submissions.values();
        let sent = sent.filter(|sent| sent.submission.session_id.as_ref() == Some(session) && sent.seq <= seq);
        let sent = sent.max_by_key(|sent| sent.pressed);
        let in_chat = || self.snapshot.timeline(session)?.from_the_first().last().map(|message| message.id.clone());
        let known = || self.snapshot.last_agents.get(session).map(|(_, last)| last.message_id.clone());
        let message_id = item
            .and_then(|item| MessageId::new(item.as_str()).ok())
            .or_else(in_chat)
            .or_else(|| sent.map(|sent| sent.submission.message_id.clone()))
            .or_else(known)
            .or_else(|| self.snapshot.admitted.get(session)?.last().cloned());
        let Some(message_id) = message_id else { return };
        let last = self.snapshot.last_press.get(session).map(|last| last.pressed);
        let pressed = sent.map(|sent| sent.pressed).max(last).unwrap_or_else(|| self.snapshot.press_of(&message_id));
        let press = LastPress::new(message_id.clone(), pressed, Some(tier));
        self.snapshot.last_press.insert(session.clone(), press);
        let keep_picked_agent = (!needed_switch)
            .then(|| {
                self.snapshot
                    .last_agents
                    .get(session)
                    .and_then(|(_, last)| last.agent.as_deref())
                    .filter(|agent| {
                        tier == PermissionTier::Auto && PermissionTier::from_agent_name(Some(agent)) == tier
                    })
                    .map(str::to_owned)
            })
            .flatten();
        let agent = tier.agent_name().map(str::to_owned).or(keep_picked_agent);
        self.snapshot.last_agents.insert(session.clone(), (pressed, LastAgent { message_id, agent }));
    }

    /// The history of `session` says what its last prompt went to, and with that when: whatever an earlier run sent
    /// before it counts no more. What this host sent since counts more, and the engine's own agent stays that, by
    /// whatever name it answered.
    fn found_agent(&mut self, session: &SessionId, mut last: LastAgent) {
        let mut pressed = self.snapshot.press_of(&last.message_id);
        self.was_in_tier_since(session, pressed);
        if let Some((since, known)) = self.snapshot.last_agents.get(session) {
            if !self.snapshot.is_after(session, &last.message_id, *since, &known.message_id) {
                return;
            }
            let is_automatic = PermissionTier::from_agent_name(last.agent.as_deref()) == PermissionTier::Auto;
            if known.agent.is_none() && is_automatic {
                last.agent = None;
            }
            // Whoever sent it, it came after what this run heard of before.
            let before = self.snapshot.last_press.get(session).map(|before| before.pressed);
            pressed = pressed.max(*since).max(before.unwrap_or_default());
        }
        let of_chat = self.snapshot.goes_on.get(&last.message_id).map(|on| on.tier);
        let tier = of_chat.or_else(|| Some(PermissionTier::from_agent_name(last.agent.as_deref())));
        self.is_pressed_last(session, LastPress::new(last.message_id.clone(), pressed, tier));
        self.snapshot.last_agents.insert(session.clone(), (pressed, last));
    }

    /// The history of `session` says on which model its last prompt ran.
    fn found_model(&mut self, session: &SessionId, mut last: LastModel) {
        if let Some(on) = self.snapshot.goes_on.get(&last.message_id) {
            let Some(model) = on.model.clone() else { return };
            (last.model, last.variant) = (model, on.variant.clone());
        }
        let mut pressed = self.snapshot.press_of(&last.message_id);
        if let Some((since, known)) = self.snapshot.last_models.get(session) {
            let found = &last.message_id;
            if found != &known.message_id && !self.snapshot.is_after(session, found, *since, &known.message_id) {
                return;
            }
            pressed = pressed.max(*since);
        }
        self.snapshot.last_models.insert(session.clone(), (pressed, last));
    }

    /// Records the admitted message once in the session projection. What came back of it into its draft goes; the
    /// same words typed again are another message. The first message of a new chat makes it a session.
    pub(crate) fn record_admitted(&mut self, admitted: &SubmissionRecord) {
        let sent = admitted;
        let SubmissionRecord { key, submission, confirmed, ends_edit, .. } = sent;
        let message_id = &submission.message_id;
        if let Some(session) = &submission.session_id {
            let admitted = self.snapshot.admitted.entry(session.clone()).or_default();
            if !admitted.contains(message_id) {
                admitted.push(message_id.clone());
            }
            // One that is attached as well was sent as that.
            let files = confirmed.named.iter().chain(&confirmed.revisions).map(|(url, file)| (url.clone(), *file));
            self.snapshot.sent_files.entry(message_id.clone()).or_default().extend(files);
            self.record_agent(session, sent);
            let is_last = self.snapshot.last_models.get(session).is_none_or(|(since, _)| *since <= sent.pressed);
            if let Some(last) = self.snapshot.last_model(submission).filter(|_| is_last) {
                self.snapshot.last_models.insert(session.clone(), (sent.pressed, last));
            }
        }
        let admitted_tier = tier_of_submission(submission)
            .unwrap_or_else(|| PermissionTier::from_agent_name(submission.agent.as_deref()));
        let tier_still_current = submission
            .session_id
            .as_ref()
            .and_then(|session| {
                let confirmed_seq = self.snapshot.confirmed_tier_seq.get(session).cloned().unwrap_or_default();
                self.snapshot.last_agents.get(session).map(|(_, last)| (confirmed_seq, last))
            })
            .is_some_and(|(confirmed_seq, last)| {
                sent.seq >= confirmed_seq && PermissionTier::from_agent_name(last.agent.as_deref()) == admitted_tier
            });
        // What the composer has was not sent with one from beside it.
        let is_of_composer = !self.snapshot.goes_on.contains_key(message_id);
        if is_of_composer && tier_still_current && self.snapshot.chosen_tiers.get(key) == Some(&admitted_tier) {
            self.snapshot.chosen_tiers.remove(key);
        }
        let model_still_current = submission
            .session_id
            .as_ref()
            .and_then(|session| self.snapshot.last_models.get(session))
            .is_none_or(|(since, _)| *since <= sent.pressed);
        let picked = self.snapshot.picked_models.get(key);
        if is_of_composer
            && model_still_current
            && picked.is_some_and(|pick| {
                (Some(pick.model.engine_ref()), &pick.variant) == (submission.model.clone(), &submission.variant)
            })
        {
            self.snapshot.picked_models.remove(key);
        }
        if self.snapshot.latest.get(key) == Some(message_id) {
            self.snapshot.latest.remove(key);
        }
        self.snapshot.media.mark_sent(key, message_id, &confirmed.attachments);
        self.has_arrived(sent);
        if *ends_edit {
            // What waited for the edited message to go out is still unsent.
            self.end_edit(key);
        }
        self.snapshot.keep_unsent(key, &mut self.typed);
        if let Some(session) = submission.session_id.as_ref().filter(|_| key.session.is_none()) {
            self.bind_chat(key, session);
            self.started.push(StartedChat { slot: key.clone(), session: session.clone() });
            self.let_go(&DraftKey { session: Some(session.clone()), ..key.clone() });
        }
        self.let_go(key);
    }
}

impl Draft {
    /// What said `text` and had `files` as a message, to be sent once more: it goes on mentioning the files it did, and the
    /// others are attached. `address` is the address of a file by its path in the folder of the chat.
    pub(crate) fn of_message(text: String, files: &[&AttachmentPart], address: impl Fn(&str) -> String) -> Self {
        let named = files.iter().filter_map(|file| Some((file.url.as_str(), file.filename.as_deref()?)));
        let mentions = files_named_in(&text, named, &address);
        let is_mentioned = |url: &str| {
            mentions.iter().any(|mention| matches!(&mention.of, Mentioned::File { url: of, .. } if of == url))
        };
        let beside = files.iter().filter(|file| !is_mentioned(&file.url));
        let attachments = beside.filter_map(|file| attached_again(file, &address)).collect();
        Self { text, attachments, mentions, ..Self::default() }
    }
}

/// The attachment that sends the file `sent` once more. `address` is the address of a file by its path in the folder of
/// the chat. `None` when nobody knows where it is.
pub(crate) fn attached_again(sent: &AttachmentPart, address: impl Fn(&str) -> String) -> Option<AttachmentRef> {
    if !sent.may_go_again() {
        return None;
    }
    let AttachmentPart { mime, url, filename, .. } = sent.clone();
    // What went along as it was is in the address itself. Any other file is read again, which finds out what it is.
    let (mime, url) = match url.as_str() {
        whole if whole.starts_with("data:") => (mime, url),
        file if file.starts_with("file:") => (String::new(), url),
        path => (String::new(), address(path)),
    };
    Some(AttachmentRef { mime, url, filename })
}
